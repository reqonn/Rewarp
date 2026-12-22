//! New settings, and what has to follow from them.

use super::*;

pub(super) fn set_source(core: &Core, source: Option<String>) -> Answer {
    let recording = {
        let mut g = lock(core)?;
        if g.manual_source == source {
            return done(&mut g, None);
        }
        // Another picture would not fit into the running recording.
        let recording = stop_recording_locked(&mut g);
        g.manual_source = source;
        if let Ok(mut sink) = g.packet_sink.lock() {
            sink.start_fresh = true;
        }
        recording
    };
    finish_recording(core, recording);
    done(&mut *lock(core)?, "Capture source updated".to_owned())
}

pub(super) fn update(core: &Core, mut new: AppConfig) -> Answer {
    let mut g = lock(core)?;
    // These belong to the recorder; the window may know old ones.
    new.encode_budget_pixels_per_sec = g.config.encode_budget_pixels_per_sec;
    new.encode_budget_gpu = g.config.encode_budget_gpu.clone();
    new.h264_120fps_ok = g.config.h264_120fps_ok;
    let wanted = (new.resolution, new.fps);
    sanitize_config_for_hardware(&mut new, &g.hardware);
    let budget = g.hardware.encode_budget_pixels_per_sec;
    let lowered = (budget > 0 && wanted != (new.resolution, new.fps)).then(|| {
        format!(
            "Using {} {} — your GPU encoder tops out at ~{:.0} Mpix/s",
            new.resolution.label(),
            new.fps.compact_label(),
            budget as f64 / 1_000_000.0
        )
    });

    let records_desktop = g.manual_source.as_deref() == Some("Desktop");
    if new.auto_start_capture && !g.config.auto_start_capture && g.manual_source.is_none() {
        g.manual_source = Some("Desktop".to_owned());
        new.replay_on = true;
    } else if !new.auto_start_capture && g.config.auto_start_capture && records_desktop {
        g.manual_source = None;
    }

    let live = effective_config(&new, g.profile_game.as_deref(), &g.hardware);
    // A running recording goes on: its file can change format on the way, and
    // each format becomes a clip of its own.
    if let Ok(mut sink) = g.packet_sink.lock() {
        sink.keep_replay = new.replay_on;
        // What is recorded stays: a clip saved next still has it.
        sink.ring_buffer.set_budget(live.total_replay_window_secs(), replay_budget(&live, g.capture_dims));
        sink.sync_stats();
    }
    rewarp::mic_fx::set_mic_on(new.mic_enabled);
    rewarp::audio::set_sounds(&new);
    let old = std::mem::replace(&mut g.config, new.clone());
    let changed = rewarp::report::settings_changes(&old, &new);
    if !changed.is_empty() {
        rewarp::log::info("settings", &changed);
    }

    let other_folder = old.clips_folder != new.clips_folder;
    g.clips_folder_left(&old.clips_folder);
    g.clips_dirty = true;
    drop(g);
    if new.real_files && !old.real_files {
        // Once; from now on moves and renames keep the files in step.
        let failed = file_into_real_folders(core, Path::new(&new.clips_folder));
        if failed > 0 {
            rewarp::log::warn("library", &format!("real files: {failed} clip(s) could not be moved"));
        }
    }
    if other_folder {
        if let Err(e) = super::clips::sync(Path::new(&new.clips_folder)) {
            lock(core)?.push_event(e);
        }
        lock(core)?.clips_dirty = true;
    }

    let limit = |c: &AppConfig| (c.max_storage_gb, c.auto_delete_oldest);
    if other_folder || limit(&old) != limit(&new) {
        let core = core.clone();
        thread::spawn(move || enforce_quota(&core, None));
    }
    if hotkeys(&old) != hotkeys(&new) {
        post_to_tray(WM_REBIND_HOTKEYS);
    }
    let _ = new.save_to_dir(&AppConfig::app_data_dir());
    if old.start_with_windows != new.start_with_windows {
        if let Ok(exe) = std::env::current_exe() {
            if let Err(e) = set_start_with_windows(new.start_with_windows, &exe) {
                lock(core)?.push_event(e);
            }
        }
    }
    done(&mut *lock(core)?, lowered.unwrap_or_else(|| "Settings applied".to_owned()))
}

/// Everything the registered hotkeys depend on.
fn hotkeys(c: &AppConfig) -> (bool, [&str; 7]) {
    let keys = [
        &c.hotkey_save_clip,
        &c.hotkey_toggle_mic,
        &c.hotkey_add_bookmark,
        &c.hotkey_toggle_recording,
        &c.hotkey_toggle_replay,
        &c.hotkey_screenshot,
        &c.hotkey_push_to_talk,
    ];
    (c.mic_push_to_talk, keys.map(String::as_str))
}

pub(super) fn measure_encoder(core: &Core) -> Answer {
    let (mut hardware, mut config) = {
        let g = lock(core)?;
        (g.hardware.clone(), g.config.clone())
    };
    let measured = pause_capture_and_probe(&mut hardware, &mut config);
    let mut g = lock(core)?;
    let recording = if measured { apply_encode_budget(&mut g, hardware) } else { None };
    let message = if measured {
        let speed = g.hardware.encode_budget_pixels_per_sec as f64 / 1_000_000.0;
        format!("Encoder check: ~{speed:.0} Mpix/s ({})", g.hardware.gpu_name)
    } else {
        "Encoder check could not capture the desktop — try again while it is visible".to_owned()
    };
    let answer = done(&mut g, message);
    drop(g);
    finish_recording(core, recording);
    answer
}
