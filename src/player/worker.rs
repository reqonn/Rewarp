//! The playback thread behind `ClipPlayer`: commands, the play clock, keeping
//! sound and picture together, seeking, and handing out frames on time.
//! Must not be called from the UI thread.

use std::collections::VecDeque;
use std::ops::ControlFlow::{self, Break, Continue};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use egui::ColorImage;

use super::decoder::{How, Link, PlayerAsk, Trouble};
use super::video_reader::{missing_decoder, Landed, VideoReader};
use crate::win32::{refresh_rate, FineClock, FineTimer};

mod smooth;
mod sound;

use smooth::Smooth;
pub use smooth::Smoothing;
use sound::Sound;

/// A shorter stretch does not play by itself.
const SHORTEST: f32 = 0.05;
/// After this many broken frames in a row, the clip counts as over.
const MAX_DECODE_ERRORS: u32 = 8;
/// A jump that takes too long goes on in steps while paused, so that a click is
/// never waited for.
const JUMP_STEP: Duration = Duration::from_millis(60);
/// How often sound is passed on while no pictures are needed. Less than what
/// is queued ahead.
const UNSEEN_STEP: Duration = Duration::from_millis(40);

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
    path: PathBuf,
    secs_hint: f32,
    how: How,
    link: Link,
    ctx: Option<egui::Context>,
    cmds: Receiver<PlayerAsk>,
    video: VideoReader,
    smooth: Smooth,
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
    /// The window was minimized, so there are pictures nobody decoded.
    missed: bool,
    /// Time of the newest decoded frame, and of the clip when one was last shown.
    decoded: f32,
    shown: f32,
    /// The stretch started over here. What begins earlier was cut off.
    not_before: f32,
    keyframes: Vec<f32>,
    /// The last jump to a keyframe made to catch up.
    caught_up: Option<(Instant, f32)>,
    last_seek: Option<Instant>,
    /// Where a jump wants to get to that took too long, and which one it was.
    landing: Option<(f32, u64)>,
    last_sync: Instant,

    display_hz: u32,
    last_hz_check: Instant,
    timer: Option<FineTimer>,
    fine_timer: Option<FineClock>,
}

fn cannot_open(path: &Path, why: &str, link: &Link) {
    let (trouble, more) = match missing_decoder(path) {
        Some(format) => (Some(Trouble::NoDecoder(format)), format!(" (Windows has no decoder for {format})")),
        None => (path.try_exists().is_ok_and(|there| !there).then_some(Trouble::NoFile), String::new()),
    };
    crate::log::warn("player", &format!("a clip cannot be opened: {why}{more}"));
    link.cancel.store(true, Ordering::Release);
    link.with(|g| {
        g.sound_ready = true;
        g.sound_progress = 1.0;
        g.open_failed = true;
        g.trouble = trouble;
    });
}

pub(super) fn run(
    path: PathBuf,
    secs_hint: f32,
    how: How,
    cmds: Receiver<PlayerAsk>,
    link: Link,
    ctx: Option<egui::Context>,
) {
    if !super::room::wait_for_room(&link.cancel) {
        return;
    }
    let sound = if how.sound {
        Sound::load(path.clone(), secs_hint, 0.0, link.gain_bits.clone(), link.cancel.clone())
    } else {
        Sound::none()
    };
    let video = match VideoReader::open(&path) {
        Ok(video) => video,
        Err(why) => {
            cannot_open(&path, &why, &link);
            if let Some(c) = &ctx {
                c.request_repaint();
            }
            return;
        }
    };
    link.with(|g| g.full_size = video.size());
    let now = Instant::now();
    let mut w = Worker {
        ctx,
        cmds,
        smooth: Smooth::default(),
        sound,
        clock: Clock { began: None, rate: 1.0 },
        playing: true,
        opened: now,
        seek: None,
        total: secs_hint.max(0.1),
        queue: VecDeque::new(),
        queue_max: 0,
        eof: false,
        decode_errors: 0,
        gave_picture: false,
        missed: false,
        decoded: 0.0,
        shown: 0.0,
        not_before: 0.0,
        keyframes: crate::clip_file::key_frame_times(&path),
        caught_up: None,
        last_seek: None,
        landing: None,
        last_sync: now,
        display_hz: refresh_rate(),
        last_hz_check: now,
        timer: FineTimer::new(),
        fine_timer: None,
        how,
        path,
        secs_hint,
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
        self.order_pictures();
        let frames = self.queue_max.min(4);
        for i in 1..=frames {
            self.take_commands()?;
            self.order_pictures();
            // Opened at a place in the middle: one frame is enough to warm up.
            if self.seek.is_some() && i > 1 {
                break;
            }
            let after = self.queue.back().map_or(0.0, |f| f.pts + self.frame_gap());
            if !self.decode(after, Duration::from_millis(28)) {
                break;
            }
            self.link.with(|g| g.sound_progress = 0.75 * i as f32 / frames as f32);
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
            g.sound_progress = 1.0;
            g.sound_ready = true;
        });
        self.repaint();
        if self.playing {
            self.fine_timer = Some(FineClock::one_ms());
        }
    }

    fn step(&mut self) -> ControlFlow<()> {
        self.take_rate();
        self.take_sound();
        self.take_commands()?;
        self.order_pictures();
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

    fn handle(&mut self, cmd: PlayerAsk) -> ControlFlow<()> {
        match cmd {
            PlayerAsk::End => return Break(()),
            PlayerAsk::Play(on) if on != self.playing => {
                self.playing = on;
                // `play` starts the clock and the sound where the picture is.
                self.fine_timer = on.then(FineClock::one_ms);
                if !on {
                    self.sound.flush();
                    let at = self.position();
                    self.link.with(|g| g.at_secs = at);
                }
                self.clock.began = None;
            }
            PlayerAsk::Play(_) => {}
            PlayerAsk::GoTo(t) => self.seek = Some(t),
            PlayerAsk::Size(w, h) => self.set_size((w, h)),
            PlayerAsk::Smoothness(amount) => self.set_smoothness(amount),
            PlayerAsk::Volumes(v) => self.sound.wishes.volumes = v,
            PlayerAsk::Mute(tracks) => {
                self.sound.wishes.muted = tracks;
                self.sound.requeue(self.position());
            }
            PlayerAsk::Sound => {
                let (gain, cancel) = (self.link.gain_bits.clone(), self.link.cancel.clone());
                let (at, wishes) = (self.position(), std::mem::take(&mut self.sound.wishes));
                self.sound = Sound::load(self.path.clone(), self.secs_hint, at, gain, cancel);
                self.sound.wishes = wishes;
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
                g.sound_tracks = tracks;
                g.sound_tracks_rev += 1;
            });
        }
    }

    // -- Playing ----------------------------------------------------------

    /// Paused: fills the queue, then sleeps until something is asked.
    fn idle(&mut self) -> ControlFlow<()> {
        if let Some((t, seq)) = self.landing.take() {
            let cancel = &self.link.cancel;
            let landed = self.video.land(t, JUMP_STEP, &self.link.pool, || cancel.load(Ordering::Acquire));
            self.land(landed, t, seq);
            return Continue(());
        }
        let filling = !self.eof && self.queue.len() < self.queue_max;
        // While someone drags along the timeline, the next seek comes first.
        if filling && self.last_seek.is_none_or(|t| t.elapsed() >= Duration::from_millis(80)) {
            self.decode(0.0, Duration::from_millis(40));
            return Continue(());
        }
        let wait = if filling {
            80
        } else if self.sound.loading() || self.smooth.waits() {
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
        if let Some((_, seq)) = self.landing.take() {
            // The pictures from there on come by themselves.
            self.link.with(|g| g.landed_seq = seq);
        }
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
        let (from, to) = self.range();
        if now >= to || (self.eof && self.queue.is_empty()) {
            // Not one picture all the way: it would go round for nothing.
            if !std::mem::take(&mut self.gave_picture) {
                return self.give_up();
            }
            return self.go_to(from, false);
        }

        if !self.show_due(now) {
            self.link.with(|g| g.at_secs = now);
        }
        self.sound.feed(now, self.clock.rate);

        if self.link.unseen.load(Ordering::Acquire) {
            self.missed = true;
            return thread::sleep(UNSEEN_STEP);
        }
        if std::mem::take(&mut self.missed) {
            self.go_on_with_pictures(now);
        }
        if !self.eof && self.queue.len() < self.queue_max {
            self.catch_up();
            self.decode_ahead();
        }
        let now = self.now();
        if !self.show_due(now) && (self.eof || self.queue.len() >= self.queue_max) {
            self.wait_for_next(now);
        }
    }

    /// The stretch that plays over and over.
    fn range(&self) -> (f32, f32) {
        let [from, to] = [0, 1].map(|i| f32::from_bits(self.link.range_bits[i].load(Ordering::Relaxed)));
        let to = to.min(self.total);
        if to - from > SHORTEST { (from, to) } else { (0.0, self.total) }
    }

    /// After a while with the sound only, which goes on undisturbed.
    fn go_on_with_pictures(&mut self, now: f32) {
        self.clear_queue();
        self.video.seek(now);
        self.decoded = (now - self.frame_gap()).max(0.0);
        self.eof = false;
        self.caught_up = None;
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
            None => self.link.with(|g| g.at_secs).unwrap_or(0.0),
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
        self.measure_anew();
        self.eof = false;
        self.missed = false;
        self.decode_errors = 0;
        self.caught_up = None;
        let link = self.link.clone();
        let seq = link.seek_count.load(Ordering::Acquire);
        if asked {
            self.last_seek = Some(Instant::now());
        }
        let newest = asked.then_some((link.seek_count.as_ref(), seq));
        self.decoded = t;
        self.not_before = if asked { 0.0 } else { t };
        self.landing = None;
        let landed = self.video.jump_to(t, self.how.longest_jump, &link.pool, &link.cancel, newest);
        if landed.as_ref().is_none_or(|landed| landed.picture.is_none()) {
            link.with(|g| g.at_secs = t);
        }
        if asked {
            self.land(landed, t, seq);
        } else if let Some(landed) = landed {
            self.decoded = landed.pts.clamp(0.0, self.total);
            match landed.picture {
                Some(picture) if landed.there => self.show(picture, t),
                // The old picture stays until the first right one is there.
                Some(picture) => link.pool.take_image_back(picture),
                None => {}
            }
        }
        self.shown = t;
        self.last_sync = Instant::now();
        // While stopped, `play` starts it.
        if self.clock.began.is_some() {
            self.clock.start(t);
        }
    }

    /// Shows what a jump got to. The jump is over with the right picture.
    fn land(&mut self, landed: Option<Landed>, t: f32, seq: u64) {
        let there = landed.as_ref().is_none_or(|landed| landed.there);
        if let Some(landed) = landed {
            self.decoded = landed.pts.clamp(0.0, self.total);
            if let Some(picture) = landed.picture {
                self.show(picture, t);
            }
        }
        if there {
            self.link.with(|g| g.landed_seq = seq);
        } else {
            self.landing = Some((t, seq));
        }
    }

    // -- Frames -----------------------------------------------------------

    /// The shortest time of the clip between two frames worth decoding for this
    /// screen. Slowed down, more of them are seen.
    fn frame_gap(&self) -> f32 {
        let most = if self.link.unfocused.load(Ordering::Acquire) { 60 } else { self.how.most_fps };
        let (most, rate) = if self.smooth.is_on() { (most.min(smooth::MOST_FPS), self.clock.rate) } else { (most, self.clock.rate.min(1.0)) };
        rate / (self.display_hz.min(most).max(30) as f32 * 1.15)
    }

    fn decode(&mut self, after: f32, at_most: Duration) -> bool {
        let began = Instant::now();
        match self.video.next_picture_in_time(&self.link.pool, after, at_most, &self.link.cancel) {
            Ok(Some((pts, picture))) => {
                self.note_work(began.elapsed(), pts);
                self.decode_errors = 0;
                // It may come too late to be shown, but the clip gives some.
                self.gave_picture = true;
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
            self.display_hz = refresh_rate();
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

    /// Shows the newest frame that is due, if any. Decoding can be so late that
    /// it is one from outside of the stretch, which never shows.
    fn show_due(&mut self, now: f32) -> bool {
        let (mut due, (_, to)) = (None, self.range());
        while self.queue.front().is_some_and(|f| f.pts <= now && f.pts < to) {
            let skipped = std::mem::replace(&mut due, self.queue.pop_front());
            self.recycle(skipped);
        }
        let Some(frame) = due else { return false };
        if frame.pts < self.not_before {
            self.recycle(Some(frame));
            return false;
        }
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
            Some(t) => t.wait_for(wait),
            None => thread::sleep(Duration::from_micros((wait / 10) as u64)),
        }
    }

    fn clear_queue(&mut self) {
        while let Some(f) = self.queue.pop_front() {
            self.recycle(Some(f));
        }
    }

    fn recycle(&self, frame: Option<Frame>) {
        if let Some(Frame { picture: img, .. }) = frame {
            self.link.pool.take_image_back(img);
        }
    }

    fn repaint(&self) {
        if let Some(c) = &self.ctx {
            crate::redraw::once(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::decoder::{ClipPlayer, LONGEST_JUMP};
    use crate::test_card::{film, film_with_gaps};
    use crate::test_dir::TestDir;

    /// What was cut off does not flash up in between, neither on a PC that needs
    /// long for every jump.
    #[test]
    fn a_stretch_starts_over_at_its_own_beginning() {
        let dir = TestDir::new("player-range");
        let clip = dir.join("a.mp4");
        if film(&clip, (64, 64), 45, |n, _, _| (16 + n * 5) as u8).is_none() {
            return;
        }
        [LONGEST_JUMP, Duration::ZERO].into_iter().for_each(|longest_jump| go_round(&clip, longest_jump));
    }

    /// Nothing moves in the whole stretch, and the jumps take too long to get there.
    #[test]
    fn a_stretch_inside_of_one_picture_shows_it() {
        let dir = TestDir::new("stays");
        let clip = dir.join("a.mp4");
        let times: Vec<f64> = (0..31).map(|n| f64::from(n) / 30.0).chain([2.0, 2.1]).collect();
        if film_with_gaps(&clip, &times).is_none() {
            return;
        }
        let how = How { most_fps: 60, sound: false, longest_jump: Duration::ZERO };
        let player = ClipPlayer::open(&clip, 1.3, Some(egui::Context::default()), how).unwrap();
        player.set_range(1.2, 1.5);
        // The 31st is as grey as this.
        let is_right = |last: Option<u8>| last.is_some_and(|grey| grey.abs_diff(120) < 4);
        let (mut seen, mut last, began) = (0, None, Instant::now());
        // Long enough for some rounds.
        while began.elapsed() < Duration::from_millis(1500) || !is_right(last) && began.elapsed() < Duration::from_secs(30) {
            last = player.newest_picture(&mut seen).map(|picture| picture[(32, 32)].g()).or(last);
            thread::sleep(Duration::from_millis(2));
        }
        assert!(is_right(last) && !player.open_failed(), "{last:?}");
    }

    fn go_round(clip: &Path, longest_jump: Duration) {
        let how = How { most_fps: 60, sound: false, longest_jump };
        let player = ClipPlayer::open(clip, 1.5, Some(egui::Context::default()), how).unwrap();
        player.set_range(0.81, 1.19);
        let (mut seen, mut numbers, began) = (0, Vec::new(), Instant::now());
        let rounds = |numbers: &[u32]| numbers.windows(2).filter(|w| w[1] < w[0]).count();
        while rounds(&numbers) < 3 && began.elapsed() < Duration::from_secs(20) {
            if let Some(picture) = player.newest_picture(&mut seen) {
                numbers.push((u32::from(picture[(32, 32)].g()) - 14) / 5);
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(rounds(&numbers), 3, "{numbers:?}");
        let inside = numbers.iter().skip_while(|n| **n < 24);
        assert!(inside.clone().count() > 6 && inside.clone().all(|n| (24..36).contains(n)), "{numbers:?}");
    }
}
