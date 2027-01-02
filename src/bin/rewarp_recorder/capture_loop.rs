//! The thread that captures the picture and hands the packets on, and the one
//! that puts them into the replay buffer and the recording.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

use rewarp::game_detector::{is_kept_out_of_recordings, window_in_front};
use rewarp::ipc::CaptureTrouble;

use super::notice::Trouble;
use super::*;

mod silence;
#[cfg(test)]
mod size_test;

use silence::{Seen, Silence};

/// Set when a recording starts; the capture loop forwards it to the encoder.
pub(super) static FORCE_IDR_REQUEST: AtomicBool = AtomicBool::new(false);

/// What the capture threads hand to the replay buffer and the recording.
pub(super) enum SinkMsg {
    /// The encoder was opened: the video after this has this format.
    Stream(StreamFormat),
    Packets(Vec<EncodedPacket>),
}

fn run_packet_sink(sink: &Mutex<PacketSink>, packets: &Receiver<SinkMsg>) {
    for msg in packets {
        let Ok(mut sink) = sink.lock() else { continue };
        match msg {
            SinkMsg::Stream(format) => {
                sink.format = Some(format);
                if std::mem::take(&mut sink.start_fresh) {
                    sink.ring_buffer.clear();
                }
                sink.ring_buffer.begin_stream(format);
                if let Some(spooler) = &sink.recording_spooler {
                    spooler.begin_stream(format);
                }
            }
            SinkMsg::Packets(batch) => {
                let was_empty = sink.keep_replay && sink.ring_buffer.total_bytes() == 0;
                for packet in batch {
                    if let Some(spooler) = &sink.recording_spooler {
                        spooler.push(packet.clone());
                    }
                    if sink.keep_replay {
                        sink.ring_buffer.push(packet);
                    }
                }
                sink.sync_stats();
                if was_empty && sink.ring_buffer.total_bytes() != 0 {
                    FIRST_PACKET.wake();
                }
            }
        }
    }
}

/// Keeps the replay within the memory it may use, see `Overflow`. Has a
/// thread of its own, as a drive can take its time.
fn run_overflow(core: &Core, sink: &Mutex<PacketSink>, stop: impl Fn() -> bool) {
    const LOOK_EVERY: Duration = Duration::from_millis(250);
    /// After the drive took nothing: soon while memory still holds it all,
    /// later once footage had to go.
    const TRY_SOON: Duration = Duration::from_secs(5);
    const TRY_LATER: Duration = Duration::from_secs(60);
    rewarp::win_ffi::lower_thread_priority();
    let folder = hold(core).data_dir().join("replay");
    let mut overflow = Overflow::new(folder);
    let (mut failed_at, mut told) = (None::<Instant>, false);
    while !stop() {
        thread::sleep(LOOK_EVERY);
        let (empty, drive_ok) = {
            let sink = hold(sink);
            (sink.ring_buffer.total_bytes() == 0, sink.ring_buffer.drive_ok())
        };
        if !drive_ok {
            failed_at.get_or_insert_with(Instant::now);
            if !std::mem::replace(&mut told, true) {
                rewarp::log::warn("capture", "the drive does not keep up with the replay, so it is shorter now");
                hold(core).push_event("No room for the replay on the drive, so clips can be shorter".to_owned());
            }
        }
        if empty {
            overflow.rest();
            FIRST_PACKET.wait(None);
            continue;
        }
        if failed_at.is_some_and(|t| t.elapsed() < if drive_ok { TRY_SOON } else { TRY_LATER }) {
            continue;
        }
        if !drive_ok {
            hold(sink).ring_buffer.set_drive_ok(true);
        }
        match overflow.relieve(sink, |sink| &mut sink.ring_buffer) {
            Ok(()) => failed_at = None,
            Err(e) => {
                if !drive_ok {
                    hold(sink).ring_buffer.set_drive_ok(false);
                }
                if failed_at.replace(Instant::now()).is_none() {
                    rewarp::log::warn("capture", &format!("replay stays in memory: {e}"));
                }
            }
        }
    }
}

/// What to capture right now, and how.
pub(super) struct Live {
    pub(super) cfg: AppConfig,
    pub(super) hardware: HardwareInfo,
    card_is_back: u32,
    /// Nothing is captured while there is no game and no need for the desktop.
    pub(super) capturing: bool,
    /// The game's window; `None` for the desktop.
    pub(super) window: Option<isize>,
    /// A recording runs, not only the replay.
    recording: bool,
    /// Only this part of the desktop.
    area: Option<ScreenArea>,
    taken: Instant,
}

impl Live {
    /// Looks at the core again every now and then. While something is captured
    /// it does not wait for it: a moment later is fine, a missing frame is not.
    pub(super) fn refresh(live: &mut Option<Self>, core: &Mutex<DaemonCore>) -> bool {
        let guard = match live {
            Some(l) if l.capturing && l.taken.elapsed() < Duration::from_millis(200) => return false,
            Some(l) if l.capturing => core.try_lock().ok(),
            _ => core.lock().ok(),
        };
        let Some(mut g) = guard else { return false };
        let desktop = g.records_desktop();
        let area = g.area.clone();
        let recording = g.recording_active.load(Ordering::Relaxed);
        let wanted = g.config.replay.on || recording || area.is_some();
        let capturing = wanted && (g.active_game.is_some() || desktop);
        g.capture_active = capturing;
        if capturing && g.last_recorded.as_deref() != g.source_name() {
            g.last_recorded = g.source_name().map(str::to_owned);
        }
        let mut cfg = g.live_config();
        cfg.replay.length = g.length_to_keep(cfg.replay.length);
        if let Some(area) = &area {
            cfg.video.screen.clone_from(&area.screen);
        }
        *live = Some(Self {
            cfg,
            hardware: g.hardware.clone(),
            card_is_back: g.card_is_back,
            capturing,
            window: g.active_hwnd.filter(|_| !desktop),
            recording,
            area,
            taken: Instant::now(),
        });
        true
    }
}

/// Everything the capture pipeline is opened for. Another one needs a new one.
#[derive(PartialEq)]
struct OpenedFor {
    resolution: rewarp::config::Resolution,
    fps: u32,
    codec: VideoCodec,
    rate: (rewarp::config::RateControl, u32, u32, u32),
    /// The card can change by itself: laptops switch one off and on.
    card: String,
    card_is_back: u32,
    sharpen: rewarp::config::SharpenLevel,
    eco: rewarp::config::EcoMode,
    window: Option<isize>,
    window_is_there: bool,
    monitor: String,
    area: Option<ScreenArea>,
    /// The handle of the recorded screen. It is a new one after the screen was
    /// unplugged, and the old one then shows a still picture for ever.
    screen: Option<isize>,
    cursor: bool,
}

impl OpenedFor {
    fn new(live: &Live, screen: Option<isize>) -> Self {
        let cfg = &live.cfg;
        Self {
            resolution: cfg.video.resolution,
            fps: cfg.video.fps.as_u32(),
            codec: cfg.video.codec,
            rate: (cfg.video.rate_control, cfg.video.quality, cfg.video.mbps, cfg.video.max_mbps),
            card: live.hardware.gpu.name.clone(),
            card_is_back: live.card_is_back,
            sharpen: cfg.video.sharpen,
            eco: cfg.video.eco,
            window: live.window,
            window_is_there: live.window.is_some_and(is_window_alive),
            monitor: cfg.video.screen.clone(),
            area: live.area.clone(),
            screen,
            cursor: cfg.video.pointer,
        }
    }
}

/// Frames come at a steady rate even when nothing moves. None at all for this
/// long means the GPU or the encoder is gone (driver reset, sleep).
const STALLED: Duration = Duration::from_secs(3);
const LOOK_FOR_SCREEN: Duration = Duration::from_secs(1);
/// While nothing is recorded a change wakes the capture at once. This is in
/// case one was missed.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(2);
/// The game watch notices a closed game sooner than this, and only then it is
/// known what to record instead. Until then the capture stays as it is.
const WINDOW_GONE: Duration = Duration::from_secs(2);

/// Since when the recorded window is gone.
#[derive(Default)]
struct Gone(Option<Instant>);

impl Gone {
    /// Whether a window that is gone still counts as there.
    /// `was_there`: the capture runs and was opened for it.
    fn just_now(&mut self, was_there: bool, is_there: bool, now: Instant) -> bool {
        if is_there || !was_there {
            self.0 = None;
            return false;
        }
        now.duration_since(*self.0.get_or_insert(now)) < WINDOW_GONE
    }
}

fn size_of(pipeline: &GpuCapturePipeline) -> (u32, u32) {
    (pipeline.width, pipeline.height)
}

struct Capture {
    core: Arc<Mutex<DaemonCore>>,
    sink: Arc<Mutex<PacketSink>>,
    packets: SyncSender<SinkMsg>,
    pipeline: Option<GpuCapturePipeline>,
    opened_for: Option<OpenedFor>,
    /// The screen to record, and when that was last looked up.
    screen: Option<(Instant, String, Option<isize>)>,
    /// When opening it last failed, also when only the encoder was missing.
    failed_at: Option<Instant>,
    /// How long until the next try; longer every time.
    retry_after: Duration,
    /// Sizes it was opened anew for, and when: a source that keeps changing
    /// back and forth must not keep it busy.
    resized_to: Option<(u32, u32)>,
    resized_at: Option<Instant>,
    /// The chosen card cannot copy the screen of this game, so this one, which
    /// shows it, records.
    screens_card: Option<HardwareInfo>,
    gone: Gone,
    /// The size the running recording has.
    recorded_size: Option<(u32, u32)>,
    /// Size of the video, also while the pipeline is opened anew.
    dims: (u32, u32),
    /// Length and memory of the replay buffer.
    buffer: Option<(u32, Room)>,
    last_video: Instant,
    stall_limit: Duration,
    silence: Silence,
    /// The game keeps its window out of all recordings.
    forbidden: bool,
    pace: Pacer,
}

/// Ends the sound thread together with the capture, also after a crash. The
/// capture is then started again and would otherwise record all sound twice.
#[derive(Default)]
struct Over(Arc<AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        AUDIO_CHANGE.wake();
        FIRST_PACKET.wake();
    }
}

pub(super) fn run_capture_loop(core: &Arc<Mutex<DaemonCore>>, stop: &Arc<AtomicBool>) {
    rewarp::win_ffi::boost_current_thread_priority();
    rewarp::log::info("capture", "video capture thread priority=ABOVE_NORMAL");
    let begun = core.lock().map(|mut g| {
        // That of a capture that crashed.
        g.trouble = None;
        g.packet_sink.clone()
    });
    let Ok(sink) = begun else { return };
    let (packets, received) = sync_channel::<SinkMsg>(256);
    let sink_thread = thread::spawn({
        let sink = sink.clone();
        move || run_packet_sink(&sink, &received)
    });
    let over = Over::default();
    let audio_thread = thread::spawn({
        let (core, stop, packets, over) = (core.clone(), stop.clone(), packets.clone(), over.0.clone());
        let stop = move || stop.load(Ordering::Acquire) || over.load(Ordering::Acquire);
        move || {
            // After a crash in a sound driver the footage would be silent.
            while !stop() && catching(|| Ok(run_audio_capture_loop(&core, &stop, &packets))).is_err() {
                rewarp::log::warn("audio", "the sound capture had a problem and starts again");
                thread::sleep(Duration::from_secs(1));
            }
        }
    });

    let overflow_thread = thread::spawn({
        let (core, sink, stop, over) = (core.clone(), sink.clone(), stop.clone(), over.0.clone());
        move || run_overflow(&core, &sink, || stop.load(Ordering::Acquire) || over.load(Ordering::Acquire))
    });

    // Windows' fast clock costs power, so only while there is something to capture.
    let mut fast_clock = None;
    let mut capture = Capture::new(core.clone(), sink, packets);
    let mut live: Option<Live> = None;
    // Without the thread that keeps the packets nothing would be recorded: the
    // capture ends then and is started again.
    while !stop.load(Ordering::Acquire) && !sink_thread.is_finished() {
        // The encoder is being measured, and has to be free for that.
        let measuring = PROBE_ACTIVE.load(Ordering::Acquire);
        if measuring {
            capture.pipeline = None;
        }
        PROBE_CAPTURE_IDLE.store(measuring, Ordering::Release);
        if measuring {
            PROBE_READY.wake();
            VIDEO_CHANGE.wait(None);
            continue;
        }
        let refreshed = Live::refresh(&mut live, core);
        match &live {
            None => thread::sleep(Duration::from_millis(50)),
            Some(live) if !live.capturing => {
                fast_clock = None;
                let expires = capture.rest(live).unwrap_or(LOOK_AGAIN);
                VIDEO_CHANGE.wait(Some(expires.min(LOOK_AGAIN)));
            }
            Some(live) => {
                fast_clock.get_or_insert_with(rewarp::win_ffi::TimerPeriodGuard::acquire_1ms);
                if refreshed {
                    capture.fit_buffer(&live.cfg);
                    capture.forbidden = live.window.is_some_and(is_kept_out_of_recordings);
                }
                rewarp::capture::lap("the settings");
                capture.tick(live);
            }
        }
    }
    drop(capture);
    // Only now: the others stop when it does.
    drop(over);
    let _ = overflow_thread.join();
    let _ = audio_thread.join();
    let _ = sink_thread.join();
}

impl Capture {
    fn new(core: Core, sink: Arc<Mutex<PacketSink>>, packets: SyncSender<SinkMsg>) -> Self {
        Self {
            core,
            sink,
            packets,
            pipeline: None,
            opened_for: None,
            screen: None,
            failed_at: None,
            retry_after: RETRY,
            resized_to: None,
            resized_at: None,
            screens_card: None,
            gone: Gone::default(),
            recorded_size: None,
            dims: (0, 0),
            buffer: None,
            last_video: Instant::now(),
            stall_limit: STALLED,
            silence: Silence::default(),
            forbidden: false,
            pace: Pacer::new(60),
        }
    }

    /// Nothing to capture. Footage of a game that was closed can be saved for
    /// a while.
    fn rest(&mut self, live: &Live) -> Option<Duration> {
        self.follow_recording(live);
        self.tell(Seen::Works);
        let stopped = self.pipeline.take().is_some();
        if stopped {
            self.pace.restart();
        }
        let replay_off = stopped && !live.cfg.replay.on;
        if replay_off {
            self.opened_for = None;
        }
        let mut sink = hold(&self.sink);
        let end = sink.ring_buffer.video_end_100ns();
        let expiry = end.map(|t| t.saturating_add(KEEP_FOOTAGE_SECS * 10_000_000));
        let remaining = expiry.map(|t| t.saturating_sub(qpc_now_100ns()));
        if replay_off || remaining.is_some_and(|ticks| ticks <= 0) {
            sink.ring_buffer.clear();
            sink.sync_stats();
            return None;
        }
        remaining.map(|ticks| Duration::from_nanos((ticks as u64).saturating_mul(100)))
    }

    /// The next recording has a size of its own. One that waits for its game
    /// to come back goes on with the one it has.
    fn follow_recording(&mut self, live: &Live) {
        if !live.recording {
            self.recorded_size = None;
        }
    }

    /// Gives the replay buffer the length that is set (a game can have its
    /// own) and the memory for it.
    fn fit_buffer(&mut self, cfg: &AppConfig) {
        let wanted = (cfg.total_replay_window_secs(), replay_budget(cfg, self.dims));
        if self.buffer != Some(wanted) {
            if let Ok(mut sink) = self.sink.lock() {
                sink.ring_buffer.set_budget(wanted.0, wanted.1);
                self.buffer = Some(wanted);
            }
        }
    }

    /// One frame.
    fn tick(&mut self, live: &Live) {
        let mut wanted = OpenedFor::new(live, self.screen_of(live));
        let works = self.pipeline.as_ref().is_some_and(GpuCapturePipeline::has_hardware_encoder);
        let had = self.opened_for.as_ref().filter(|had| works && had.window == wanted.window);
        let was_there = had.is_some_and(|had| had.window_is_there);
        wanted.window_is_there |= self.gone.just_now(was_there, wanted.window_is_there, Instant::now());
        let changed = self.opened_for.as_ref() != Some(&wanted);
        self.follow_recording(live);
        let retry = !works && self.failed_at.is_none_or(|t| t.elapsed() >= self.retry_after);
        if changed {
            self.screens_card = None;
            self.retry_after = RETRY;
        }
        if changed || retry {
            self.resized_to = None;
            self.open(live, None);
            self.opened_for = Some(wanted);
        }
        if live.recording && self.recorded_size.is_none() {
            self.recorded_size = self.pipeline.as_ref().map(size_of);
        }
        self.encode_frame();
        self.follow_size(live);
        self.restart_if_stalled();
        self.tell(self.seen(live));
        self.pace.set_fps(self.pipeline.as_ref().map_or(live.cfg.video.fps.as_u32(), |p| p.fps));
        rewarp::capture::lap("the recorder");
        self.pace.wait();
        rewarp::capture::lap("the clock");
    }

    /// How the capture looks right now.
    fn seen(&self, live: &Live) -> Seen {
        if self.silence.is_video_coming(Instant::now()) {
            return if self.forbidden { Seen::Fails(CaptureTrouble::Forbidden) } else { Seen::Works };
        }
        let without_picture = |p: &GpuCapturePipeline| p.has_hardware_encoder() && !p.has_seen_picture();
        if !self.pipeline.as_ref().is_some_and(without_picture) {
            Seen::Fails(CaptureTrouble::NoEncoder)
        } else if live.window.is_some_and(|hwnd| hwnd != window_in_front()) {
            Seen::Hidden
        } else {
            Seen::Fails(CaptureTrouble::NoPicture)
        }
    }

    /// Tells the user when the capture does not work for a while.
    fn tell(&mut self, seen: Seen) {
        let now = Instant::now();
        if !self.silence.look(seen, now) {
            return;
        }
        let trouble = self.silence.trouble();
        hold(&self.core).trouble = trouble;
        let Some(why) = trouble else { return rewarp::log::info("capture", "the capture works again") };
        rewarp::log::warn("capture", &format!("nothing has been captured for a while: {}", why.why()));
        if self.silence.is_news(now) {
            notice::trouble(&self.core, Trouble::Capture(why));
        }
    }

    /// The screen that is recorded, if it is not a window. Looked up once a
    /// second.
    fn screen_of(&mut self, live: &Live) -> Option<isize> {
        if live.window.is_some() {
            return None;
        }
        let name = &live.cfg.video.screen;
        match &self.screen {
            Some((at, of, screen)) if of == name && at.elapsed() < LOOK_FOR_SCREEN => *screen,
            _ => {
                let screen = rewarp::win_ffi::screen_or_main(name);
                self.screen = Some((Instant::now(), name.clone(), screen));
                screen
            }
        }
    }

    fn encode_frame(&mut self) {
        let Some(pipeline) = &mut self.pipeline else { return };
        if FORCE_IDR_REQUEST.swap(false, Ordering::AcqRel) {
            pipeline.request_force_idr();
        }
        if SCREENSHOT_REQUESTED.swap(false, Ordering::AcqRel) {
            if let Some(tx) = SCREENSHOT_PENDING.try_lock().ok().and_then(|mut s| s.take()) {
                pipeline.request_screenshot(tx);
            }
        }
        #[cfg(feature = "auto-clips")]
        if WORDS_REQUESTED.swap(false, Ordering::AcqRel) {
            if let Some(tx) = WORDS_PENDING.try_lock().ok().and_then(|mut s| s.take()) {
                pipeline.request_part(tx, Some(rewarp::auto_clip::words::WHOLE));
            }
        }
        let packets = pipeline.capture_and_encode_frame();
        if !packets.is_empty() {
            self.last_video = Instant::now();
            self.silence.video_came(self.last_video);
            self.stall_limit = STALLED;
            if self.packets.try_send(SinkMsg::Packets(packets)).is_err() {
                // Frames are missing now; nothing plays until the next key one.
                pipeline.request_force_idr();
            }
        }
    }

    /// Opens the pipeline anew when the source got another size and the video
    /// is to have that too.
    fn follow_size(&mut self, live: &Live) {
        let Some(pipeline) = self.pipeline.as_mut().filter(|p| p.reinit_pending) else { return };
        if self.resized_at.is_some_and(|t| t.elapsed() < RETRY) {
            return;
        }
        let size = pipeline.reinit_dims;
        // Without its window the size of the screen would count. The game may
        // open another one.
        if live.window.is_some_and(|hwnd| !is_window_alive(hwnd)) {
            return;
        }
        // Waits until the recording is over.
        if pipeline.other_card.is_none() && size.is_some() && self.recorded_size.is_some() && pipeline.suits_recording() {
            return;
        }
        if let Some(card) = pipeline.other_card.take() {
            rewarp::log::info("capture", &format!("the game's screen is on another graphics card: recording on {card}"));
            self.screens_card = Some(rewarp::capture::detect_hardware(&card));
            self.resized_at = Some(Instant::now());
            self.open(live, size);
            return;
        }
        if size.is_some() && size == self.resized_to {
            // That did not help the last time.
            pipeline.reinit_pending = false;
            return;
        }
        self.resized_to = size;
        self.resized_at = Some(Instant::now());
        self.open(live, size);
    }

    fn restart_if_stalled(&mut self) {
        let Some(pipeline) = self.pipeline.as_ref().filter(|p| p.has_hardware_encoder()) else { return };
        if self.last_video.elapsed() < self.stall_limit {
            return;
        }
        let lost = pipeline.lost_card();
        let why = lost.as_ref().map_or(String::new(), |e| format!(" (the graphics driver stopped: {e})"));
        rewarp::log::warn("capture", &format!("no video for {} s; restarting capture{why}", self.stall_limit.as_secs()));
        let next_encoder = lost.is_none() && pipeline.try_next_encoder();
        self.pipeline = None;
        self.failed_at = None;
        self.last_video = Instant::now();
        // Less often if that does not help, unless another encoder gets its chance.
        self.stall_limit = if next_encoder { STALLED } else { (self.stall_limit * 2).min(Duration::from_secs(60)) };
    }

    /// `size`: the source's, when it is known better than Windows tells.
    fn open(&mut self, live: &Live, size: Option<(u32, u32)>) {
        // The old one first: some encoders allow one at a time.
        self.pipeline = None;
        let source = Source {
            window: live.window,
            size_hint: size,
            recorded_size: self.recorded_size,
            area: live.area.as_ref().map(|area| area.rect),
            ..Source::default()
        };
        let own = self.screens_card.as_mut().map(|card| (config_for_card(&live.cfg, card), card));
        let (cfg, hardware) = own.as_ref().map_or((&live.cfg, &live.hardware), |(cfg, card)| (cfg, &**card));
        self.pipeline = GpuCapturePipeline::open(cfg, hardware, source);
        if let (Some(size), Some(pipeline)) = (&mut self.recorded_size, &self.pipeline) {
            *size = size_of(pipeline);
        }
        let cfg = cfg.clone();
        let encodes = self.pipeline.as_ref().is_some_and(GpuCapturePipeline::has_hardware_encoder);
        self.failed_at = (!encodes).then(Instant::now);
        let first_try = self.retry_after == RETRY;
        // Without a picture the window may just not be ready, so only a missing
        // encoder (driver restart, too many in use) is asked for less and less.
        self.retry_after = match (encodes, &self.pipeline) {
            (false, Some(_)) => (self.retry_after * 2).min(Duration::from_secs(60)),
            _ => RETRY,
        };
        self.last_video = Instant::now();
        self.pace.restart();
        let Some(pipeline) = &self.pipeline else { return };

        let cfg = &cfg;
        let (width, height, codec) = (pipeline.width, pipeline.height, pipeline.active_codec);
        // On purpose elsewhere counts as right.
        let recorded_on = if self.screens_card.is_some() { live.hardware.measured_as() } else { pipeline.recorded_on.clone() };
        // The footage so far stays in the buffer; this only marks where the
        // new stream begins.
        let format = StreamFormat { width, height, fps: cfg.video.fps.as_u32(), codec };
        let _ = self.packets.send(SinkMsg::Stream(format));
        let mut news: Vec<String> = Vec::new();
        if !encodes && first_try {
            news.push("No hardware video encoder available for this codec".to_owned());
        }
        if pipeline.hdr_active && first_try {
            news.push("HDR display detected — GPU HDR-to-SDR tone mapping active.".to_owned());
        }
        if first_try && live.area.is_none() && !cfg.video.resolution.is_native() && cfg.video.resolution.dimensions().is_some_and(|(w, h)| width < w && height < h) {
            let chosen = cfg.video.resolution.label();
            news.push(format!("Recording at {width}x{height} — the capture source is smaller than {chosen}"));
        }
        self.dims = (width, height);
        self.fit_buffer(cfg);
        if let Ok(mut sink) = self.sink.lock() {
            sink.ring_buffer.preallocate();
        }
        if let Ok(mut g) = self.core.lock() {
            g.capture_dims = (width, height);
            g.recorded_on = recorded_on;
            g.area_captured.clone_from(&live.area);
            g.capture_codec = Some(codec);
            news.into_iter().for_each(|n| g.push_event(n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_just_closed_changes_nothing_yet() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut gone = Gone::default();
        assert!(!gone.just_now(true, true, start), "it is there");
        assert!(gone.just_now(true, false, after(10)));
        assert!(gone.just_now(true, false, after(1900)));
        assert!(!gone.just_now(true, false, after(2010)), "nobody noticed: go on without it");
        // The next one gets the same time.
        assert!(!gone.just_now(false, false, after(2020)));
        assert!(gone.just_now(true, false, after(5000)));
        assert!(gone.just_now(true, false, after(6900)));
        // Not one that was gone before the capture started.
        assert!(!gone.just_now(false, false, after(7000)));
    }
}
