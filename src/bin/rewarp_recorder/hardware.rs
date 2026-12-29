//! What the graphics card can do, and keeping the settings within it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::thread;
use std::time::{Duration, Instant};

use rewarp::ring_buffer::Room;
use rewarp::capture::{detect_hardware, detect_hardware_anew, probe_encode_budget, HardwareInfo};
use rewarp::config::{AppConfig, EncoderSpeed, FrameRate, Resolution, VideoCodec};
use rewarp::gpu::CardWatch;
use rewarp::log;
use rewarp::recorder::RecordingSpooler;

use super::core::{hold, Core, DaemonCore};
use super::lifecycle::{catching, sleep_unless_stopped, stopped, Claim, Signal, VIDEO_CHANGE};

/// Asks the capture loop to let go of the encoder.
pub(super) static PROBE_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The capture loop's answer that it has.
pub(super) static PROBE_READY: Signal = Signal::new();
pub(super) static PROBE_CAPTURE_IDLE: AtomicBool = AtomicBool::new(false);

const CAPTURE_LETS_GO_WITHIN: Duration = Duration::from_millis(1500);

/// Whether the last measurement found H.264 good for 120 fps, until it is
/// applied. The measured settings themselves do not reach
/// `apply_encode_budget`, so this carries the answer over.
static MEASURED_H264_120FPS: Mutex<Option<bool>> = Mutex::new(None);

/// What was measured since the start, by card: with two of them, each switch
/// would otherwise pause the replay to measure again. Only the last one is saved.
static MEASURED: Mutex<BTreeMap<String, EncoderSpeed>> = Mutex::new(BTreeMap::new());

/// Gives a card what was measured on it. A measurement is only worth something
/// for the card it was made on.
pub(super) fn use_measurement(config: &mut AppConfig, hardware: &mut HardwareInfo) {
    let mut measured = hold(&MEASURED);
    if config.speed.pixels_per_sec > 0 {
        measured.insert(config.speed.measured_on.clone(), config.speed.clone());
    }
    if let Some(own) = measured.get(&hardware.measured_as()) {
        hardware.pixels_per_sec = own.pixels_per_sec;
        config.speed = own.clone();
    }
}

/// `config` within what another card can do, for a game only that one can record.
pub(super) fn config_for_card(config: &AppConfig, card: &mut HardwareInfo) -> AppConfig {
    let mut own = config.clone();
    use_measurement(&mut own, card);
    limit(&mut own, card);
    own
}

/// For the log. A report takes the name of the card from the start of it.
pub(super) fn describe(hardware: &HardwareInfo, config: &AppConfig) -> String {
    let yes_no = |able: bool| if able { "yes" } else { "no" };
    let cards: Vec<_> = hardware.cards.iter().map(|card| card.name.as_str()).collect();
    format!(
        "{} ({} MB), video encoders: H.264 {}, HEVC {}, AV1 {}; capture {} at {} fps, {}; chosen: {}; all graphics cards: {}",
        hardware.gpu.name,
        hardware.gpu.vram_mb,
        yes_no(hardware.codecs.h264),
        yes_no(hardware.codecs.hevc),
        yes_no(hardware.codecs.av1),
        config.video.resolution.label(),
        config.video.fps.as_u32(),
        config.video.codec.short_name(),
        if config.video.gpu.is_empty() { "Automatic" } else { &config.video.gpu },
        cards.join(", "),
    )
}

/// The settings to capture `game` with, limited to the hardware.
pub(super) fn effective_config(
    config: &AppConfig,
    game: Option<&str>,
    hardware: &HardwareInfo,
) -> AppConfig {
    let mut live = config.for_game(game);
    limit(&mut live, hardware);
    live
}

/// Limits the user's own settings, which are then saved. A card without any
/// encoder is left out: more likely its driver was not ready yet, and the
/// user's choice must survive that. So is one that stands in while the chosen
/// card is off. `effective_config` still limits what is really captured.
pub(super) fn sanitize_config_for_hardware(config: &mut AppConfig, hardware: &HardwareInfo) {
    if hardware.has_encoder() && hardware.is_the_chosen(&config.video.gpu) {
        limit(config, hardware);
    }
}

fn limit(config: &mut AppConfig, hardware: &HardwareInfo) {
    let can_encode = match config.video.codec {
        VideoCodec::H264 => hardware.codecs.h264,
        VideoCodec::Hevc => hardware.codecs.hevc,
        VideoCodec::Av1 => hardware.codecs.av1,
    };
    if !can_encode {
        config.video.codec = if hardware.codecs.hevc { VideoCodec::Hevc } else { VideoCodec::H264 };
    }

    let budget = hardware.pixels_per_sec;
    if !hardware.has_encoder() && !config.video.own_choice {
        limit_for_processor(config, budget);
    }
    config.downgrade_to_encode_budget(budget);
}

/// The processor records, next to a game. Until its speed is measured it gets
/// no more than 1080p at 60 fps.
fn limit_for_processor(config: &mut AppConfig, budget: u64) {
    if budget == 0 {
        let resolution = match config.video.resolution {
            Resolution::P720 => Resolution::P720,
            _ => Resolution::P1080,
        };
        let fps = match config.video.fps {
            faster if faster.as_u32() > 60 => FrameRate::Fps60,
            slower => slower,
        };
        config.video.set_size(resolution, fps);
    } else if config.video.resolution == Resolution::Native {
        // The screen may be 4K. If that is too much, 1440p is still the same
        // picture on every screen up to that size.
        let largest = AppConfig {
            video: rewarp::config::VideoSettings { resolution: Resolution::K4, ..config.video.clone() },
            ..config.clone()
        };
        if !largest.fits_encode_budget(budget) {
            config.video.set_size(Resolution::P1440, config.video.fps);
        }
    }
}

/// Whether both settings give the same video.
pub(super) fn same_stream(a: &AppConfig, b: &AppConfig) -> bool {
    (a.video.resolution, a.video.fps.as_u32(), a.video.codec)
        == (b.video.resolution, b.video.fps.as_u32(), b.video.codec)
}

/// Memory for the replay buffer at the size of the video, (0, 0) while that
/// is unknown.
pub(super) fn replay_budget(config: &AppConfig, dims: (u32, u32)) -> Room {
    let known = dims.0 > 0 && dims.1 > 0;
    config.replay_room(if known { dims } else { (1920, 1080) })
}

/// Measures how much the encoder can take and notes it in copies of the
/// hardware and settings. Capture pauses for some seconds, so never call this
/// under a lock. False when nothing could be measured.
pub(super) fn pause_capture_and_probe(hardware: &mut HardwareInfo, config: &mut AppConfig) -> bool {
    Claim::take(&PROBE_ACTIVE).is_some_and(|claim| measure(claim, hardware, config))
}

/// The capture stays paused for as long as the claim lives.
fn measure(claim: Claim, hardware: &mut HardwareInfo, config: &mut AppConfig) -> bool {
    let _paused = claim.wake_on_release(&VIDEO_CHANGE);
    VIDEO_CHANGE.wake();
    let give_up = Instant::now() + CAPTURE_LETS_GO_WITHIN;
    while !PROBE_CAPTURE_IDLE.load(Ordering::Acquire) && Instant::now() < give_up {
        PROBE_READY.wait(Some(give_up.saturating_duration_since(Instant::now())));
    }
    let (budget, h264_120fps) = probe_encode_budget(hardware);
    if budget == 0 {
        return false;
    }
    hardware.pixels_per_sec = budget;
    note_budget(config, hardware, h264_120fps);
    *hold(&MEASURED_H264_120FPS) = Some(h264_120fps);
    true
}

fn note_budget(config: &mut AppConfig, hardware: &HardwareInfo, h264_120fps: bool) {
    config.speed.pixels_per_sec = hardware.pixels_per_sec;
    config.speed.measured_on = hardware.measured_as();
    config.speed.h264_at_120 = h264_120fps;
}

/// Puts a measurement to use. A running recording goes on in the new format,
/// so there is never one to hand back; the kept callers expect the type.
pub(super) fn apply_encode_budget(
    core: &mut DaemonCore,
    hardware: HardwareInfo,
) -> Option<RecordingSpooler> {
    put_measurement_to_use(core, hardware, true)
}

/// `lower_settings`: the user's own are to fit this card from now on. Not for
/// one that may only stand in for a while; then just the capture is limited.
fn put_measurement_to_use(
    core: &mut DaemonCore,
    hardware: HardwareInfo,
    lower_settings: bool,
) -> Option<RecordingSpooler> {
    let before = core.config.clone();
    let h264_120fps = hold(&MEASURED_H264_120FPS).take().unwrap_or(before.speed.h264_at_120);
    if core.hardware.measured_as() != hardware.measured_as() {
        // Another card was chosen meanwhile. That one is measured next.
        return None;
    }
    note_budget(&mut core.config, &hardware, h264_120fps);
    // Only the speed: the list of cards may be newer than this copy.
    core.hardware.pixels_per_sec = hardware.pixels_per_sec;
    if lower_settings {
        sanitize_config_for_hardware(&mut core.config, &core.hardware);
    }
    core.fit_buffer();
    core.save_settings();

    let mut event = format!("Encoder capacity: ~{} Mpix/s", core.hardware.pixels_per_sec / 1_000_000);
    if !same_stream(&before, &core.config) {
        let (size, fps) = (core.config.video.resolution.label(), core.config.video.fps.compact_label());
        event += &format!(" — switched to {size} {fps}");
    }
    core.push_event(event);
    None
}

const FIRST_LOOK_AFTER: Duration = Duration::from_secs(2);
const DRIVER_RETRIES_SECS: [u64; 4] = [5, 10, 20, 40];

/// How often it looks whether there is something to measure.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// When to look again after a card came or went. Its driver can take a while
/// until the encoder is there, and Windows does not tell about that.
const LOOKS_AFTER_SECS: [u64; 3] = [2, 8, 25];

/// Follows the graphics cards while they are switched off and on, and measures
/// the encoder of each one that records. Both wait for a running or starting
/// recording.
pub(super) fn watch_hardware(core: &Core, stop: &Arc<AtomicBool>) {
    let watch = CardWatch::new();
    if let Err(e) = &watch {
        log::warn("capture", &format!("changes of the graphics cards are not noticed: {e}"));
    }
    if !sleep_unless_stopped(stop, FIRST_LOOK_AFTER) {
        return;
    }
    wait_for_the_driver(core, stop);
    let looks = || LOOKS_AFTER_SECS.map(|secs| Instant::now() + Duration::from_secs(secs)).to_vec();
    // At sign-in the chosen or the main card may still be starting.
    let as_chosen = {
        let c = hold(core);
        let wanted = match c.config.video.gpu.as_str() {
            "" => c.hardware.cards.first().map_or("", |main| main.name.as_str()),
            chosen => chosen,
        };
        c.hardware.is_the_chosen(wanted)
    };
    let mut to_come = if as_chosen { Vec::new() } else { looks() };
    let mut not_measurable = None;
    while !stopped(stop) {
        let news = match &watch {
            Ok(watch) => watch.changed_within(LOOK_EVERY),
            Err(_) => {
                sleep_unless_stopped(stop, LOOK_EVERY);
                false
            }
        };
        if news {
            to_come = looks();
        }
        let is_due = to_come.first().is_some_and(|at| *at <= Instant::now());
        if is_due && !hold(core).recording_wanted() && look_again(core) {
            to_come.retain(|at| *at > Instant::now());
        }
        measure_if_new(core, &mut not_measurable);
    }
}

/// It was gone or not ready for a while, and the capture runs elsewhere. After a
/// restart of the driver that can be the processor.
fn go_back_to(c: &mut DaemonCore, found: &HardwareInfo) {
    if !c.recorded_on.is_empty() && c.recorded_on != found.measured_as() {
        c.recorded_on = found.measured_as();
        c.card_is_back += 1;
    }
}

/// After a card came or went. The settings of the user stay as they are, since
/// the card may be back soon; `effective_config` limits what is captured.
/// False if a recording began meanwhile, which must not change cards.
fn look_again(core: &Core) -> bool {
    let wanted = hold(core).config.video.gpu.clone();
    let mut found = detect_hardware_anew(&wanted);
    let mut c = hold(core);
    if c.recording_wanted() {
        return false;
    }
    // With another choice the settings have looked themselves.
    if c.config.video.gpu != wanted {
        return true;
    }
    go_back_to(&mut c, &found);
    let known = HardwareInfo { pixels_per_sec: 0, ..c.hardware.clone() };
    if known == found {
        return true;
    }
    use_measurement(&mut c.config, &mut found);
    c.hardware = found;
    log::info("hardware", &describe(&c.hardware, &c.config));
    c.fit_buffer();
    c.save_settings();
    true
}

/// Measures the encoder if that was never done for this card. One that could
/// not be measured is not tried again.
fn measure_if_new(core: &Core, not_measurable: &mut Option<String>) {
    let (claim, mut hardware, mut config) = {
        let c = hold(core);
        if c.hardware.pixels_per_sec > 0 || c.recording_wanted() {
            return;
        }
        if not_measurable.as_ref() == Some(&c.hardware.measured_as()) {
            return;
        }
        // Claimed under the lock, so that no recording starts between the
        // check and the claim. One that starts later gets its first
        // picture when the measurement is over.
        let Some(claim) = Claim::take(&PROBE_ACTIVE) else { return };
        (claim, c.hardware.clone(), c.config.clone())
    };
    let card = hardware.measured_as();
    let measured = catching(|| Ok(measure(claim, &mut hardware, &mut config)));
    match measured {
        Ok(true) => {
            let mut c = hold(core);
            // The settings are fitted once, to the first card, and to one that
            // was chosen. Another one may only stand in for a while.
            let to_fit = c.config.speed.pixels_per_sec == 0 || !c.config.video.gpu.is_empty();
            put_measurement_to_use(&mut c, hardware, to_fit);
        }
        Ok(false) => {
            *not_measurable = Some(card);
            log::info("capture", "the encoder could not be measured now");
        }
        Err(e) => {
            *not_measurable = Some(card);
            log::error("capture", &format!("measuring the encoder: {e}"));
        }
    }
}

/// At sign-in the recorder can be faster than the graphics driver. Looks
/// again a few times when no encoder was found.
fn wait_for_the_driver(core: &Core, stop: &AtomicBool) {
    for secs in DRIVER_RETRIES_SECS {
        let ready = hold(core).hardware.has_encoder();
        if ready || !sleep_unless_stopped(stop, Duration::from_secs(secs)) {
            return;
        }
        let wanted = hold(core).config.video.gpu.clone();
        let mut found = detect_hardware(&wanted);
        if found.has_encoder() {
            log::info("hardware", &format!("{} (ready now)", found.gpu.name));
            let mut c = hold(core);
            if c.config.video.gpu == wanted {
                go_back_to(&mut c, &found);
                use_measurement(&mut c.config, &mut found);
                c.hardware = found;
                c.fit_buffer();
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{one_at_a_time, TestCore};
    use super::*;
    use rewarp::capture::{Codecs, Gpu};
    use rewarp::config::{ClipLength, RateControl};

    const NVIDIA: u32 = 0x10DE;

    #[test]
    fn the_capture_goes_back_once_to_a_card_that_is_ready() {
        let core = TestCore::new();
        let mut c = core.hold();
        let found = card();
        go_back_to(&mut c, &found);
        assert_eq!(c.card_is_back, 0, "nothing is recorded yet");
        c.recorded_on = format!("{} (processor)", found.gpu.name);
        go_back_to(&mut c, &found);
        go_back_to(&mut c, &found);
        assert_eq!((c.card_is_back, &c.recorded_on), (1, &found.measured_as()));
    }

    fn card() -> HardwareInfo {
        HardwareInfo {
            codecs: Codecs { h264: true, hevc: true, ..Default::default() },
            gpu: Gpu { vendor: NVIDIA, ..Default::default() },
            ..Default::default()
        }
    }

    fn config(resolution: Resolution, fps: FrameRate, codec: VideoCodec) -> AppConfig {
        AppConfig {
            video: rewarp::config::VideoSettings { resolution, fps, codec, ..Default::default() },
            ..AppConfig::default()
        }
    }

    #[test]
    fn a_chosen_card_that_is_off_keeps_the_settings() {
        // AV1 on NVIDIA was chosen, and AMD without AV1 stands in for it.
        let mut mine = config(Resolution::P1440, FrameRate::Fps60, VideoCodec::Av1);
        mine.video.gpu = "GeForce".into();
        let named = |name: &str| HardwareInfo { gpu: Gpu { name: name.into(), ..Default::default() }, ..card() };
        let stand_in = named("Radeon");
        let before = mine.clone();
        sanitize_config_for_hardware(&mut mine, &stand_in);
        assert_eq!(mine, before);
        assert_eq!(effective_config(&mine, None, &stand_in).video.codec, VideoCodec::Hevc);
        sanitize_config_for_hardware(&mut mine, &named("GeForce"));
        assert_eq!(mine.video.codec, VideoCodec::Hevc);
        assert_eq!(mine.video.gpu, "GeForce");
    }

    #[test]
    fn measuring_a_stand_in_leaves_the_settings_alone() {
        let core = TestCore::new();
        let mut c = core.hold();
        (c.config.video.resolution, c.config.video.codec) = (Resolution::K4, VideoCodec::Av1);
        let before = c.config.video.clone();
        let weak = HardwareInfo { pixels_per_sec: 70_000_000, ..c.hardware.clone() };
        put_measurement_to_use(&mut c, weak, false);
        assert_eq!(c.config.video, before);
        assert_eq!(c.hardware.pixels_per_sec, 70_000_000);
        let live = c.live_config().video;
        assert!(live.codec == VideoCodec::Hevc && live.resolution != Resolution::K4);
    }

    /// Records the main screen with `REWARP_TEST_GPU` chosen for
    /// `REWARP_TEST_SECS`, while somebody switches that card off and on.
    #[test]
    #[ignore = "records the screen, and a card has to be switched off and on by hand"]
    fn follows_a_card_that_goes_and_comes_back() {
        use crate::capture_loop::run_capture_loop;
        let chosen = std::env::var("REWARP_TEST_GPU").unwrap_or_default();
        let secs = std::env::var("REWARP_TEST_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        let core = TestCore::new();
        {
            let mut c = core.hold();
            c.config.video.gpu.clone_from(&chosen);
            c.config.replay.on = true;
            c.manual_source = Some("Desktop".into());
            c.hardware = detect_hardware(&chosen);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let threads = [run_capture_loop as fn(&Core, &Arc<AtomicBool>), watch_hardware].map(|work| {
            let (core, stop) = (core.arc(), stop.clone());
            thread::spawn(move || work(&core, &stop))
        });
        let start = Instant::now();
        let mut last = String::new();
        let mut cards = Vec::new();
        while start.elapsed() < Duration::from_secs(secs) {
            let now = {
                let c = core.hold();
                let end = hold(&c.packet_sink).ring_buffer.video_end_100ns().unwrap_or(0);
                let flows = rewarp::win_ffi::qpc_now_100ns() - end < 10_000_000;
                if flows && cards.last() != Some(&c.recorded_on) {
                    cards.push(c.recorded_on.clone());
                }
                format!("should be on {}, is on {}, video {}, {} cards", c.hardware.measured_as(), c.recorded_on,
                    if flows { "flows" } else { "stands" }, c.hardware.cards.len())
            };
            if now != last {
                println!("{:5.1} s: {now}", start.elapsed().as_secs_f32());
                last = now;
            }
            thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Ordering::Release);
        threads.into_iter().for_each(|t| t.join().unwrap());
        println!("{:?}", core.events());
        assert_eq!(core.hold().config.video.gpu, chosen);
        assert!(cards.len() >= 3 && cards.first() == cards.last(), "{cards:?}");
    }

    #[test]
    fn each_card_keeps_its_own_measurement() {
        let named = |name: &str| HardwareInfo { gpu: Gpu { name: name.into(), ..Default::default() }, ..card() };
        let speed = |name: &str, pixels_per_sec| EncoderSpeed { pixels_per_sec, measured_on: name.into(), h264_at_120: true };
        let (mut one, mut two) = (named("measured one"), named("measured two"));
        let mut mine = AppConfig { speed: speed("measured one", 11), ..AppConfig::default() };
        use_measurement(&mut mine, &mut two);
        assert_eq!(two.pixels_per_sec, 0);
        mine.speed = speed("measured two", 22);
        use_measurement(&mut mine, &mut one);
        assert_eq!((one.pixels_per_sec, mine.speed.measured_on.as_str()), (11, "measured one"));
        use_measurement(&mut mine, &mut two);
        assert_eq!((two.pixels_per_sec, mine.speed.measured_on.as_str()), (22, "measured two"));
    }

    #[test]
    fn a_format_the_card_lacks_is_replaced() {
        let mut av1 = config(Resolution::P1080, FrameRate::Fps60, VideoCodec::Av1);
        sanitize_config_for_hardware(&mut av1, &card());
        assert_eq!(av1.video.codec, VideoCodec::Hevc);
        sanitize_config_for_hardware(&mut av1, &HardwareInfo {
            codecs: Codecs { hevc: false, ..card().codecs.clone() },
            ..card()
        });
        assert_eq!(av1.video.codec, VideoCodec::H264);
    }

    #[test]
    fn without_an_encoder_only_the_capture_is_limited() {
        let none = HardwareInfo { codecs: Codecs { h264: false, hevc: false, ..card().codecs.clone() }, ..card() };
        let chosen = config(Resolution::K4, FrameRate::Fps120, VideoCodec::Hevc);
        let live = effective_config(&chosen, None, &none);
        assert!(same_stream(&live, &config(Resolution::P1080, FrameRate::Fps60, VideoCodec::H264)));
        let small = config(Resolution::P720, FrameRate::Fps30, VideoCodec::H264);
        assert!(same_stream(&effective_config(&small, None, &none), &small));

        let mut saved = chosen.clone();
        sanitize_config_for_hardware(&mut saved, &none);
        assert_eq!(saved, chosen);
    }

    #[test]
    fn a_measured_processor_records_what_it_can() {
        use {FrameRate::*, Resolution::*};
        // Measured on a PC with an RX 6500 XT.
        let pc = HardwareInfo {
            codecs: Codecs { h264: false, hevc: false, ..card().codecs.clone() },
            pixels_per_sec: 405_498_695,
            ..card()
        };
        let live = |size, fps, ok| {
            let chosen = AppConfig {
                speed: rewarp::config::EncoderSpeed {
                    h264_at_120: ok,
                    ..config(size, fps, VideoCodec::H264).speed.clone()
                },
                ..config(size, fps, VideoCodec::H264)
            };
            let live = effective_config(&chosen, None, &pc);
            (live.video.resolution, live.video.fps)
        };
        assert_eq!(live(P1440, Fps60, false), (P1440, Fps60));
        assert_eq!(live(K4, Fps30, false), (K4, Fps30));
        assert_eq!(live(K4, Fps60, false), (P1440, Fps60));
        assert_eq!(live(Native, Fps60, false), (P1440, Fps60));
        assert_eq!(live(Native, Fps30, false), (Native, Fps30));
        assert_eq!(live(P1080, Fps120, true), (P1080, Fps120));
        assert_eq!(live(P1080, Fps120, false), (P1080, Fps60));
    }

    #[test]
    fn card_and_processor_are_measured_apart() {
        let none = HardwareInfo { codecs: Codecs { h264: false, hevc: false, ..card().codecs.clone() }, ..card() };
        assert_eq!(card().measured_as(), card().gpu.name);
        assert_ne!(none.measured_as(), card().measured_as());
    }

    #[test]
    fn the_buffer_follows_the_real_size() {
        // Only constant quality depends on the size, and a short clip stays
        // below the ceiling on every PC.
        let config = AppConfig {
            video: rewarp::config::VideoSettings {
                resolution: Resolution::Native,
                rate_control: RateControl::Cqp,
                ..Default::default()
            },
            replay: rewarp::config::ReplaySettings { length: ClipLength::Sec30, ..Default::default() },
            ..AppConfig::default()
        };
        assert_eq!(replay_budget(&config, (0, 0)), replay_budget(&config, (1920, 1080)));
        assert!(replay_budget(&config, (3840, 2160)).total > replay_budget(&config, (0, 0)).total);
    }

    #[test]
    fn a_picked_size_is_recorded_whatever_was_measured() {
        let none = Codecs { h264: false, hevc: false, ..card().codecs.clone() };
        for speed in [0, 100_000_000] {
            let pc = HardwareInfo { codecs: none.clone(), pixels_per_sec: speed, ..card() };
            let mut chosen = config(Resolution::K4, FrameRate::Fps120, VideoCodec::H264);
            chosen.video.own_choice = true;
            assert!(same_stream(&effective_config(&chosen, None, &pc), &chosen));
        }
    }

    #[test]
    fn a_measurement_reaches_the_settings() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let mut hardware = core.hold().hardware.clone();
        hardware.pixels_per_sec = 500_000_000;
        *hold(&MEASURED_H264_120FPS) = Some(true);

        assert!(apply_encode_budget(&mut core.hold(), hardware).is_none());
        let c = core.hold();
        assert_eq!(c.config.speed.pixels_per_sec, 500_000_000);
        assert_eq!(c.config.speed.measured_on, c.hardware.gpu.name);
        assert!(c.config.speed.h264_at_120);
        drop(c);
        assert_eq!(core.events()[0], "Encoder capacity: ~500 Mpix/s");
    }

    #[test]
    fn a_weak_card_lowers_the_settings_and_says_so() {
        let _turn = one_at_a_time();
        let core = TestCore::new();
        let weak = HardwareInfo { pixels_per_sec: 130_000_000, ..core.hold().hardware.clone() };
        core.hold().config.video.resolution = Resolution::P1440;
        core.hold().recording_active.store(true, Ordering::Release);
        assert!(apply_encode_budget(&mut core.hold(), weak).is_none());
        assert!(core.hold().is_recording());
        assert_eq!(
            core.events()[0],
            "Encoder capacity: ~130 Mpix/s — switched to 1080p 60fps"
        );
    }
}
