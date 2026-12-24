//! The playback thread behind `VideoDecoder`: commands, the play clock, keeping
//! sound and picture together, seeking, and handing out frames on time.
//! Must not be called from the UI thread.

use std::collections::VecDeque;
use std::ops::ControlFlow::{self, Break, Continue};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use super::decoder::{Link, PlayerCmd};
use egui::ColorImage;
use super::frame_pool::buffer_capacity_for_dims;
use super::video_reader::VideoReader;
use crate::win_ffi::{display_refresh_hz, HighResTimer, TimerPeriodGuard};

mod sound;

use sound::Sound;

/// After this many broken frames in a row, the clip counts as over.
const MAX_DECODE_ERRORS: u32 = 8;

struct Frame {
    pts: f32,
    picture: ColorImage,
}

/// Where playing is. Stopped while paused.
struct Clock {
    began: Option<(Instant, f32)>,
    rate: f32,
}

impl Clock {
    fn now(&self) -> Option<f32> {
        self.began.map(|(at, from)| from + at.elapsed().as_secs_f32() * self.rate)
    }

    fn start(&mut self, from: f32) {
        self.began = Some((Instant::now(), from));
    }
}

struct Worker {
    link: Link,
    ctx: Option<egui::Context>,
    cmds: Receiver<PlayerCmd>,
    video: VideoReader,
    sound: Sound,
    clock: Clock,
    playing: bool,
    opened: Instant,
    /// Where to go next, if a seek is waiting.
    seek: Option<f32>,
    /// Length of the clip; grows if more turns up than expected.
    total: f32,

    /// Decoded frames waiting for their moment, and how many to hold.
    queue: VecDeque<Frame>,
    queue_max: usize,
    eof: bool,
    decode_errors: u32,
    /// A picture came since the clip last began.
    gave_picture: bool,
    /// Time of the newest decoded frame, and of the clip when one was last shown.
    decoded: f32,
    shown: f32,
    keyframes: Vec<f32>,
    /// The last jump to a keyframe made to catch up.
    caught_up: Option<(Instant, f32)>,
    last_seek: Option<Instant>,
    last_sync: Instant,

    display_hz: u32,
    last_hz_check: Instant,
    timer: Option<HighResTimer>,
    fine_timer: Option<TimerPeriodGuard>,
}

pub(super) fn run(
    path: PathBuf,
    dur_hint: f32,
    cmds: Receiver<PlayerCmd>,
    link: Link,
    ctx: Option<egui::Context>,
) {
    if !super::decoder::wait_for_room(&link.cancel) {
        return;
    }
    let sound = Sound::load(path.clone(), dur_hint, link.gain_bits.clone(), link.cancel.clone());
    let Ok(video) = VideoReader::open(&path) else {
        link.cancel.store(true, Ordering::Release);
        link.with(|g| {
            g.preload_ready = true;
            g.preload_progress = 1.0;
            g.open_failed = true;
        });
        if let Some(c) = &ctx {
            c.request_repaint();
        }
        return;
    };
    link.with(|g| g.native_dims = video.size());
    let now = Instant::now();
    let mut w = Worker {
        ctx,
        cmds,
        sound,
        clock: Clock { began: None, rate: 1.0 },
        playing: true,
        opened: now,
        seek: None,
        total: dur_hint.max(0.1),
        queue: VecDeque::new(),
        queue_max: 0,
        eof: false,
        decode_errors: 0,
        gave_picture: false,
        decoded: 0.0,
        shown: 0.0,
        keyframes: crate::remuxer::probe_mp4_keyframe_times(&path),
        caught_up: None,
        last_seek: None,
        last_sync: now,
        display_hz: display_refresh_hz(),
        last_hz_check: now,
        timer: HighResTimer::new(),
        fine_timer: None,
        video,
        link,
    };
    if w.preload().is_continue() {
        w.begin();
        while w.step().is_continue() {}
    }
}

impl Worker {
    /// Decodes the first frames, so playing starts without a hitch.
    fn preload(&mut self) -> ControlFlow<()> {
        self.take_commands()?;
        self.size_queue();
        let frames = self.queue_max.min(4);
        for i in 1..=frames {
            self.take_commands()?;
            // Opened at a place in the middle: one frame is enough to warm up.
            if self.seek.is_some() && i > 1 {
                break;
            }
            let after = self.queue.back().map_or(0.0, |f| f.pts + self.frame_gap());
            if !self.decode(after, Duration::from_millis(28)) {
                break;
            }
            self.link.with(|g| g.preload_progress = 0.75 * i as f32 / frames as f32);
        }
        Continue(())
    }

    /// Shows the first frame.
    fn begin(&mut self) {
        if let Some(t) = self.seek.take() {
            self.go_to(t, true);
        } else if let Some(first) = self.queue.pop_front() {
            self.show(first.picture, 0.0);
        }
        self.link.with(|g| {
            g.preload_progress = 1.0;
            g.preload_ready = true;
        });
        self.repaint();
        if self.playing {
            self.fine_timer = Some(TimerPeriodGuard::acquire_1ms());
        }
    }

    fn step(&mut self) -> ControlFlow<()> {
        self.take_rate();
        self.take_sound();
        self.take_commands()?;
        if let Some(t) = self.seek.take() {
            self.go_to(t, true);
        } else if self.playing {
            self.play();
        } else {
            return self.idle();
        }
        Continue(())
    }

    // -- Commands ---------------------------------------------------------

    fn take_commands(&mut self) -> ControlFlow<()> {
        while let Ok(cmd) = self.cmds.try_recv() {
            self.handle(cmd)?;
        }
        if self.link.cancel.load(Ordering::Acquire) {
            return Break(());
        }
        Continue(())
    }

    fn handle(&mut self, cmd: PlayerCmd) -> ControlFlow<()> {
        match cmd {
            PlayerCmd::Stop => return Break(()),
            PlayerCmd::SetPlaying(on) if on != self.playing => {
                self.playing = on;
                // `play` starts the clock and the sound where the picture is.
                self.fine_timer = on.then(TimerPeriodGuard::acquire_1ms);
                if !on {
                    self.sound.flush();
                    let at = self.position();
                    self.link.with(|g| g.pos_secs = at);
                }
                self.clock.began = None;
            }
            PlayerCmd::SetPlaying(_) => {}
            PlayerCmd::Seek(t) => self.seek = Some(t),
            PlayerCmd::SetTargetDims(w, h) => {
                let before = self.video.effective_out_dims();
                self.video.set_target_dims(w, h);
                // The picture that stands still is made again in the new size.
                if !self.playing && self.seek.is_none() && self.video.effective_out_dims() != before {
                    self.seek = Some(self.position());
                }
                let (w, h) = self.video.effective_out_dims();
                self.queue_max = buffer_capacity_for_dims(w, h);
            }
            PlayerCmd::SetTrackVolumes(v) => self.sound.wishes.volumes = v,
            PlayerCmd::SetMuted(tracks) => {
                self.sound.wishes.muted = tracks;
                self.sound.requeue(self.position());
            }
        }
        Continue(())
    }

    /// A new speed restarts the clock from where it is, so nothing jumps.
    fn take_rate(&mut self) {
        let rate = f32::from_bits(self.link.rate_bits.load(Ordering::Acquire));
        if (rate - self.clock.rate).abs() > 0.001 {
            let at = self.position();
            self.clock.rate = rate;
            if self.clock.began.is_some() {
                self.clock.start(at);
            }
            self.sound.restart(at);
            self.last_sync = Instant::now();
        }
    }

    fn take_sound(&mut self) {
        if !self.sound.loading() {
            return;
        }
        if let Some(tracks) = self.sound.poll(self.position()) {
            self.total = self.total.max(self.sound.secs());
            self.last_sync = Instant::now();
            self.link.with(|g| {
                g.audio_tracks = tracks;
                g.audio_tracks_gen += 1;
            });
        }
    }

    // -- Playing ----------------------------------------------------------

    /// Paused: fills the queue, then sleeps until something is asked.
    fn idle(&mut self) -> ControlFlow<()> {
        let filling = !self.eof && self.queue.len() < self.queue_max;
        // While someone drags along the timeline, the next seek comes first.
        if filling && self.last_seek.is_none_or(|t| t.elapsed() >= Duration::from_millis(80)) {
            self.decode(0.0, Duration::from_millis(40));
            return Continue(());
        }
        let wait = if filling {
            80
        } else if self.sound.loading() {
            50
        } else {
            return self.cmds.recv().map_or(Break(()), |cmd| self.handle(cmd));
        };
        match self.cmds.recv_timeout(Duration::from_millis(wait)) {
            Ok(cmd) => self.handle(cmd),
            Err(RecvTimeoutError::Timeout) => Continue(()),
            Err(RecvTimeoutError::Disconnected) => Break(()),
        }
    }

    fn play(&mut self) {
        if self.clock.began.is_none() {
            // The picture is there at once; it moves as soon as it can be heard.
            if !self.sound.ready() && self.opened.elapsed() < Duration::from_millis(400) {
                return thread::sleep(Duration::from_millis(4));
            }
            let at = self.position();
            self.sound.restart(at);
            self.shown = at;
            self.last_sync = Instant::now();
            self.clock.start(at);
        }
        self.follow_sound();
        let now = self.now();
        if now >= self.total || (self.eof && self.queue.is_empty()) {
            // Not one picture all the way: it would go round for nothing.
            if !std::mem::take(&mut self.gave_picture) {
                return self.give_up();
            }
            return self.go_to(0.0, false);
        }

        if !self.show_due(now) {
            self.link.with(|g| g.pos_secs = now);
        }
        self.sound.feed(now, self.clock.rate);

        if !self.eof && self.queue.len() < self.queue_max {
            self.catch_up();
            self.decode_ahead();
        }
        let now = self.now();
        if !self.show_due(now) && (self.eof || self.queue.len() >= self.queue_max) {
            self.wait_for_next(now);
        }
    }

    fn give_up(&mut self) {
        crate::log::warn("player", "the clip gives no pictures; stopped");
        self.playing = false;
        self.eof = true;
        self.clock.began = None;
        self.fine_timer = None;
        self.sound.flush();
        self.link.with(|g| g.open_failed = true);
        self.repaint();
    }

    /// The moment to show: never earlier than what was shown already.
    fn now(&self) -> f32 {
        self.clock.now().unwrap_or(self.shown).max(self.shown)
    }

    fn position(&self) -> f32 {
        match self.clock.now() {
            Some(t) => t.clamp(0.0, self.total),
            None => self.link.with(|g| g.pos_secs).unwrap_or(0.0),
        }
    }

    /// Nudges the clock towards what is being heard, in steps too small to see.
    fn follow_sound(&mut self) {
        let Some((began, from)) = self.clock.began else { return };
        if began.elapsed() < Duration::from_millis(500) || self.last_sync.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.last_sync = Instant::now();
        if let Some(heard) = self.sound.heard(self.clock.rate) {
            let drift = heard - self.now();
            if (0.025..0.75).contains(&drift.abs()) {
                self.clock.began = Some((began, from + (drift * 0.25).clamp(-0.010, 0.010)));
            }
        }
    }

    /// Jumps to `t`. A seek that was asked for gives way to a newer one.
    fn go_to(&mut self, t: f32, asked: bool) {
        let t = t.clamp(0.0, self.total);
        self.sound.restart(t);
        self.clear_queue();
        self.eof = false;
        self.decode_errors = 0;
        self.caught_up = None;
        let link = self.link.clone();
        let seq = link.seek_seq.load(Ordering::Acquire);
        if asked {
            self.last_seek = Some(Instant::now());
        }
        let newest = asked.then_some((link.seek_seq.as_ref(), seq));
        self.decoded = t;
        if let Some((pts, picture)) = self.video.seek_and_land(t, &link.pool, &link.cancel, newest) {
            self.decoded = pts.clamp(0.0, self.total);
            self.show(picture, t);
        } else {
            link.with(|g| g.pos_secs = t);
        }
        if asked {
            link.with(|g| g.landed_seq = seq);
        }
        self.shown = t;
        self.last_sync = Instant::now();
        // While stopped, `play` starts it.
        if self.clock.began.is_some() {
            self.clock.start(t);
        }
    }

    // -- Frames -----------------------------------------------------------

    /// The shortest time between two frames worth decoding for this screen.
    fn frame_gap(&self) -> f32 {
        let hz = if self.link.unfocused.load(Ordering::Acquire) { self.display_hz.min(60) } else { self.display_hz };
        1.0 / (hz.max(30) as f32 * 1.15)
    }

    fn decode(&mut self, after: f32, at_most: Duration) -> bool {
        match self.video.read_next_frame_paced(&self.link.pool, after, at_most, &self.link.cancel) {
            Ok(Some((pts, picture))) => {
                self.decode_errors = 0;
                self.total = self.total.max(pts);
                self.decoded = pts;
                self.queue.push_back(Frame { pts, picture });
                return true;
            }
            Ok(None) => self.eof = true,
            Err(()) => {
                self.decode_errors += 1;
                if self.decode_errors == 1 {
                    crate::log::warn("player", "could not decode a frame; trying again");
                }
                if self.decode_errors >= MAX_DECODE_ERRORS {
                    self.eof = true;
                } else {
                    thread::sleep(Duration::from_millis(8));
                }
            }
        }
        false
    }

    fn decode_ahead(&mut self) {
        if self.last_hz_check.elapsed() >= Duration::from_secs(2) {
            self.last_hz_check = Instant::now();
            self.display_hz = display_refresh_hz();
        }
        let frames = if matches!(self.queue.len(), 1 | 2) { 2 } else { 1 };
        for _ in 0..frames {
            let now = self.now();
            let first = self.decoded <= 0.0 && self.queue.is_empty();
            let mut after = if first { 0.0 } else { self.decoded + self.frame_gap() };
            // Running late: skip to what is due now.
            if now > self.decoded + 0.012 {
                after = after.max(now - 0.004);
            }
            if !self.decode(after, Duration::from_millis(28)) {
                break;
            }
        }
    }

    /// Far behind: jump to the next keyframe instead of decoding all between.
    fn catch_up(&mut self) {
        let now = self.now();
        if now - self.decoded <= 0.22 {
            return;
        }
        let due = |k: f32| k > self.decoded + 0.08 && k <= now + 0.06;
        let Some(key) = self.keyframes.iter().copied().rev().find(|&k| due(k)) else { return };
        if self.caught_up.is_some_and(|(at, k)| at.elapsed() < Duration::from_millis(250) || (k - key).abs() <= 0.01) {
            return;
        }
        self.clear_queue();
        self.video.seek(key + 0.005);
        self.decoded = (key - self.frame_gap()).max(0.0);
        self.caught_up = Some((Instant::now(), key));
    }

    /// Shows the newest frame that is due, if any.
    fn show_due(&mut self, now: f32) -> bool {
        let mut due = None;
        while self.queue.front().is_some_and(|f| f.pts <= now) {
            let skipped = std::mem::replace(&mut due, self.queue.pop_front());
            self.recycle(skipped);
        }
        let Some(frame) = due else { return false };
        self.shown = now;
        self.show(frame.picture, now);
        true
    }

    fn show(&mut self, picture: ColorImage, at: f32) {
        self.gave_picture = true;
        if self.link.hand_out(picture, at) {
            self.repaint();
        }
    }

    fn wait_for_next(&self, now: f32) {
        // In units of 100 ns: 0.5 to 4 ms.
        let wait = self.queue.front().map_or(20_000, |f| ((f.pts - now) * 10_000_000.0).clamp(5_000.0, 40_000.0) as i64);
        match &self.timer {
            Some(t) => t.wait_100ns(wait),
            None => thread::sleep(Duration::from_micros((wait / 10) as u64)),
        }
    }

    fn size_queue(&mut self) {
        let (w, h) = self.video.effective_out_dims();
        self.queue_max = buffer_capacity_for_dims(w, h);
        self.link.pool.preallocate(w as usize * h as usize, self.queue_max);
    }

    fn clear_queue(&mut self) {
        while let Some(f) = self.queue.pop_front() {
            self.recycle(Some(f));
        }
    }

    fn recycle(&self, frame: Option<Frame>) {
        if let Some(Frame { picture: img, .. }) = frame {
            self.link.pool.recycle_image(img);
        }
    }

    fn repaint(&self) {
        if let Some(c) = &self.ctx {
            c.request_repaint();
        }
    }
}
