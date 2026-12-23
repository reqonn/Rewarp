//! What the graphics card can do, and keeping the settings within it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::ring_buffer::Room;
use rewarp::capture::{detect_hardware, probe_encode_budget, HardwareInfo};
use rewarp::config::{AppConfig, EncoderPreference, FrameRate, Resolution, VideoCodec};
use rewarp::log;
use rewarp::recorder::RecordingSpooler;

use super::core::{hold, Core, DaemonCore};
use super::lifecycle::{catching, sleep_unless_stopped, Claim};

const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;

/// Asks the capture loop to let go of the encoder.
pub(super) static PROBE_ACTIVE: AtomicBool = AtomicBool::new(false);
/// The capture loop's answer that it has.
pub(super) static PROBE_CAPTURE_IDLE: AtomicBool = AtomicBool::new(false);

const CAPTURE_LETS_GO_WITHIN: Duration = Duration::from_millis(1500);

/// Whether the last measurement found H.264 good for 120 fps, until it is
/// applied. The measured settings themselves do not reach
/// `apply_encode_budget`, so this carries the answer over.
static MEASURED_H264_120FPS: Mutex<Option<bool>> = Mutex::new(None);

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
/// user's choice must survive that. `effective_config` still limits what is
/// really captured.
pub(super) fn sanitize_config_for_hardware(config: &mut AppConfig, hardware: &HardwareInfo) {
    if hardware.has_encoder() {
        limit(config, hardware);
    }
}

fn limit(config: &mut AppConfig, hardware: &HardwareInfo) {
    let maker = match config.video.encoder {
        EncoderPreference::Auto => None,
        EncoderPreference::Nvenc => Some(NVIDIA),
        EncoderPreference::Amf => Some(AMD),
        EncoderPreference::Qsv => Some(INTEL),
    };
    if maker.is_some_and(|maker| maker != hardware.gpu.vendor) {
        config.video.encoder = EncoderPreference::Auto;
    }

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
        if !matches!(config.video.resolution, Resolution::P720 | Resolution::P1080) {
            config.video.resolution = Resolution::P1080;
        }
        if config.video.fps == FrameRate::Fps120 {
            config.video.fps = FrameRate::Fps60;
        }
    } else if config.video.resolution == Resolution::Native {
        // The screen may be 4K. If that is too much, 1440p is still the same
        // picture on every screen up to that size.
        let largest = AppConfig {
            video: rewarp::config::VideoSettings { resolution: Resolution::K4, ..config.video.clone() },
            ..config.clone()
        };
        if !largest.fits_encode_budget(budget) {
            config.video.resolution = Resolution::P1440;
        }
    }
}

/// Whether both settings give the same video.
pub(super) fn same_stream(a: &AppConfig, b: &AppConfig) -> bool {
    (a.video.resolution, a.video.fps, a.video.codec) == (b.video.resolution, b.video.fps, b.video.codec)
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
    Claim::take(&PROBE_ACTIVE).is_some_and(|claim| measure(&claim, hardware, config))
}

/// The capture stays paused for as long as the claim lives.
fn measure(_paused: &Claim, hardware: &mut HardwareInfo, config: &mut AppConfig) -> bool {
    let give_up = Instant::now() + CAPTURE_LETS_GO_WITHIN;
    while !PROBE_CAPTURE_IDLE.load(Ordering::Acquire) && Instant::now() < give_up {
        thread::sleep(Duration::from_millis(10));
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
    let before = core.config.clone();
    let h264_120fps = hold(&MEASURED_H264_120FPS).take().unwrap_or(before.speed.h264_at_120);
    note_budget(&mut core.config, &hardware, h264_120fps);
    core.hardware = hardware;
    sanitize_config_for_hardware(&mut core.config, &core.hardware);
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

/// Measures the encoder once if that was never done for this card. Waits for
/// a running or starting recording, since measuring pauses the capture.
pub(super) fn measure_on_first_start(core: &Core, stop: &AtomicBool) {
    if !sleep_unless_stopped(stop, FIRST_LOOK_AFTER) {
        return;
    }
    wait_for_the_driver(core, stop);
    let (claim, mut hardware, mut config) = loop {
        {
            let c = hold(core);
            if c.hardware.pixels_per_sec > 0 {
                return;
            }
            // Claimed under the lock, so that no recording starts between the
            // check and the claim. One that starts later gets its first
            // picture when the measurement is over.
            let claim = if c.recording_wanted() { None } else { Claim::take(&PROBE_ACTIVE) };
            if let Some(claim) = claim {
                break (claim, c.hardware.clone(), c.config.clone());
            }
        }
        if !sleep_unless_stopped(stop, Duration::from_millis(500)) {
            return;
        }
    };
    let measured = catching(|| Ok(measure(&claim, &mut hardware, &mut config)));
    drop(claim);
    match measured {
        Ok(true) => {
            apply_encode_budget(&mut hold(core), hardware);
        }
        Ok(false) => log::info("hardware", "the encoder could not be measured now"),
        Err(e) => log::error("hardware", &format!("measuring the encoder: {e}")),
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
        let mut found = detect_hardware();
        if found.has_encoder() {
            log::info("hardware", &format!("{} is ready now", found.gpu.name));
            let mut c = hold(core);
            if c.config.speed.measured_on == found.measured_as() {
                found.pixels_per_sec = c.config.speed.pixels_per_sec;
            }
            c.hardware = found;
            c.fit_buffer();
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
    fn an_encoder_of_another_maker_becomes_auto() {
        let mut mine = AppConfig {
            video: rewarp::config::VideoSettings { encoder: EncoderPreference::Nvenc, ..Default::default() },
            ..AppConfig::default()
        };
        sanitize_config_for_hardware(&mut mine, &card());
        assert_eq!(mine.video.encoder, EncoderPreference::Nvenc);
        mine.video.encoder = EncoderPreference::Amf;
        sanitize_config_for_hardware(&mut mine, &card());
        assert_eq!(mine.video.encoder, EncoderPreference::Auto);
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
