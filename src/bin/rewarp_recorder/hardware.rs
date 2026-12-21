//! What this PC can encode, measured once and remembered.

use super::*;

/// What is really captured: `cfg` with the game's own settings on top, lowered
/// to what this GPU can do. Compare these, never the plain settings.
pub(super) fn effective_config(cfg: &AppConfig, game: Option<&str>, hw: &HardwareInfo) -> AppConfig {
    let mut live = cfg.for_game(game);
    sanitize_config_for_hardware(&mut live, hw);
    live
}

pub(super) fn same_stream(a: &AppConfig, b: &AppConfig) -> bool {
    a.resolution == b.resolution && a.fps == b.fps && a.codec == b.codec
}

/// How much memory the replay buffer may take for what is really captured.
pub(super) fn replay_budget(cfg: &AppConfig, dims: (u32, u32)) -> usize {
    let source = if dims.0 > 0 && dims.1 > 0 { dims } else { (1920, 1080) };
    cfg.ring_buffer_budget_bytes_for(source)
}

pub(super) fn sanitize_config_for_hardware(cfg: &mut AppConfig, hw: &HardwareInfo) {
    if !hw.is_encoder_supported(cfg.encoder_preference) {
        cfg.encoder_preference = EncoderPreference::Auto;
    }
    if !hw.is_codec_supported(cfg.codec) {
        cfg.codec = if hw.supports_hevc {
            VideoCodec::Hevc
        } else {
            VideoCodec::H264
        };
    }
    if !hw.supports_h264 && !hw.supports_hevc && !hw.supports_av1 {
        // No video encoder on the card: the processor encodes, next to the
        // game. More than 1080p at 60 fps would cost the game frames.
        if !matches!(cfg.resolution, rewarp::config::Resolution::P720 | rewarp::config::Resolution::P1080) {
            cfg.resolution = rewarp::config::Resolution::P1080;
        }
        if cfg.fps == rewarp::config::FrameRate::Fps120 {
            cfg.fps = rewarp::config::FrameRate::Fps60;
        }
    }
    cfg.downgrade_to_encode_budget(hw.encode_budget_pixels_per_sec);
}

pub(super) static PROBE_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(super) static PROBE_CAPTURE_IDLE: AtomicBool = AtomicBool::new(false);

pub(super) struct ProbePauseGuard;

impl Drop for ProbePauseGuard {
    fn drop(&mut self) {
        PROBE_ACTIVE.store(false, Ordering::Release);
    }
}

pub(super) fn pause_capture_and_probe(hardware: &mut HardwareInfo, config: &mut AppConfig) -> bool {
    PROBE_ACTIVE.store(true, Ordering::Release);
    let _guard = ProbePauseGuard;
    let deadline = Instant::now() + Duration::from_millis(1500);
    while !PROBE_CAPTURE_IDLE.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    measure_encode_budget(hardware, config)
}

pub(super) fn apply_cached_encode_budget(hardware: &mut HardwareInfo, config: &mut AppConfig) {
    if config.encode_budget_pixels_per_sec > 0 && config.encode_budget_gpu == hardware.gpu_name {
        hardware.encode_budget_pixels_per_sec = config.encode_budget_pixels_per_sec;
    }
}

pub(super) fn measure_encode_budget(hardware: &mut HardwareInfo, config: &mut AppConfig) -> bool {
    let prev_budget = hardware.encode_budget_pixels_per_sec;
    hardware.encode_budget_pixels_per_sec = 0;
    let (measured, h264_120_ok) = rewarp::capture::probe_encode_budget(hardware);
    if measured == 0 {
        hardware.encode_budget_pixels_per_sec = prev_budget;
        return false;
    }
    hardware.encode_budget_pixels_per_sec = measured;
    config.encode_budget_pixels_per_sec = measured;
    config.encode_budget_gpu = hardware.gpu_name.clone();
    config.h264_120fps_ok = h264_120_ok;
    true
}

pub(super) fn apply_encode_budget(
    g: &mut DaemonCore,
    hardware: HardwareInfo,
) -> Option<RecordingSpooler> {
    let old_live = g.live_config();
    g.hardware = hardware;
    let mut new_cfg = g.config.clone();
    new_cfg.encode_budget_pixels_per_sec = g.hardware.encode_budget_pixels_per_sec;
    new_cfg.encode_budget_gpu = g.hardware.gpu_name.clone();
    let hw = g.hardware.clone();
    sanitize_config_for_hardware(&mut new_cfg, &hw);
    let stream_changed = !same_stream(&old_live, &effective_config(&new_cfg, g.profile_game.as_deref(), &hw));
    let stop_rec = if stream_changed && g.recording_active.load(Ordering::Relaxed) {
        stop_recording_locked(g)
    } else {
        None
    };
    if let Ok(mut sink) = g.packet_sink.lock() {
        sink.keep_replay = new_cfg.replay_on;
        let live = effective_config(&new_cfg, g.profile_game.as_deref(), &hw);
        sink.ring_buffer.set_budget(live.total_replay_window_secs(), replay_budget(&live, g.capture_dims));
        sink.sync_stats();
    }
    rewarp::audio::set_sounds(&new_cfg);
    g.config = new_cfg;
    let _ = g.config.save_to_dir(&AppConfig::app_data_dir());
    let budget = g.hardware.encode_budget_pixels_per_sec as f64 / 1_000_000.0;
    g.push_event(if stream_changed {
        format!(
            "Encoder capacity: ~{budget:.0} Mpix/s — switched to {} {}",
            g.config.resolution.label(),
            g.config.fps.compact_label()
        )
    } else {
        format!("Encoder capacity: ~{budget:.0} Mpix/s")
    });
    stop_rec
}
