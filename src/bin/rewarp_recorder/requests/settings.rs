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
        source_changed();
        g.forget_footage_names();
        if let Ok(mut sink) = g.packet_sink.lock() {
            sink.start_fresh = true;
        }
        recording
    };
    finish_recording(core, recording);
    done(&mut *lock(core)?, "Capture source updated".to_owned())
}

/// Fits new settings to the card. What was not changed stays: the usual card may
/// be off right now, with one that can do less standing in for it.
fn limit_what_changed(old: &AppConfig, new: &mut AppConfig, hardware: &HardwareInfo, same_card: bool) {
    if same_card && same_stream(old, new) {
        return;
    }
    let codec = new.video.codec;
    sanitize_config_for_hardware(new, hardware);
    if same_card && codec == old.video.codec {
        new.video.codec = codec;
    }
}

pub(super) fn update(core: &Core, mut new: AppConfig) -> Answer {
    // Another graphics card to record on. Looked at before the lock, as that
    // takes a moment.
    let gpu = lock(core)?.config.video.gpu.clone();
    let other_card = (gpu != new.video.gpu).then(|| rewarp::capture::detect_hardware(&new.video.gpu));
    let mut g = lock(core)?;
    // These belong to the recorder; the window may know old ones.
    new.speed.pixels_per_sec = g.config.speed.pixels_per_sec;
    new.speed.measured_on = g.config.speed.measured_on.clone();
    new.speed.h264_at_120 = g.config.speed.h264_at_120;
    // All of these have a request of their own, and can have changed just now.
    new.replay.switch_like(&g.config.replay);
    new.sound.mic.on = g.config.sound.mic.on;
    let library = &g.config.library;
    new.library.folder.clone_from(&library.folder);
    (new.library.limit_gb, new.library.delete_oldest) = (library.limit_gb, library.delete_oldest);
    let same_card = other_card.is_none();
    if let Some(mut found) = other_card {
        use_measurement(&mut new, &mut found);
        rewarp::log::info("hardware", &describe(&found, &new));
        g.hardware = found;
    }
    let wanted = (new.video.resolution, new.video.fps);
    limit_what_changed(&g.config, &mut new, &g.hardware, same_card);
    let budget = g.hardware.pixels_per_sec;
    let lowered = (budget > 0 && wanted != (new.video.resolution, new.video.fps)).then(|| {
        format!(
            "Using {} {} — your GPU encoder tops out at ~{:.0} Mpix/s",
            new.video.resolution.label(),
            new.video.fps.compact_label(),
            budget as f64 / 1_000_000.0
        )
    });

    let records_desktop = g.manual_source.as_deref() == Some("Desktop");
    let (was, is) = (&g.config.replay, &new.replay);
    let desktop_now = is.desktop && !was.desktop;
    let desktop_only = is.desktop && was.follow_games && !is.follow_games;
    let games_first = is.follow_games && !was.follow_games && g.active_game.is_some();
    let no_desktop = !is.desktop && was.desktop;
    g.desktop_after_recording &= !no_desktop;
    if records_desktop && (no_desktop || games_first) {
        g.manual_source = None;
        g.game_since = std::time::Instant::now();
    } else if !records_desktop && (desktop_only || desktop_now && !(is.follow_games && g.active_game.is_some())) {
        g.manual_source = Some("Desktop".to_owned());
        new.replay.switch(true);
    }

    let mut live = effective_config(&new, g.profile_game.as_deref(), &g.hardware);
    live.replay.length = g.length_to_keep(live.replay.length);
    // A running recording goes on: its file can change format on the way, and
    // each format becomes a clip of its own.
    if let Ok(mut sink) = g.packet_sink.lock() {
        sink.keep_replay = new.replay.on;
        // What is recorded stays: a clip saved next still has it.
        sink.ring_buffer.set_budget(live.total_replay_window_secs(), replay_budget(&live, g.capture_dims));
        sink.sync_stats();
    }
    rewarp::audio::set_sounds(&new);
    rewarp::ui_kit::theme::color::follow(&new.app);
    let old = std::mem::replace(&mut g.config, new.clone());
    // Before the slow work below: by its end a hotkey may have changed them.
    g.save_settings();
    source_changed();
    let changed = rewarp::report::settings_changes(&old, &new);
    if !changed.is_empty() {
        rewarp::log::info("settings", &changed);
    }

    g.clips_dirty = true;
    drop(g);
    let layout = new.library.layout();
    if layout != old.library.layout() {
        // Once; new clips go to the right place by themselves.
        let failed = file_all_away(core, Path::new(&new.library.folder), layout);
        if failed > 0 {
            rewarp::log::warn("library", &format!("{failed} clip(s) could not be moved to their new folders"));
        }
    }

    if hotkeys(&old) != hotkeys(&new) {
        post_to_tray(WM_REBIND_HOTKEYS);
    }
    if old.screenshots.bar != new.screenshots.bar {
        snip::restyle(new.screenshots.bar);
    }
    done(&mut *lock(core)?, lowered.unwrap_or_else(|| "Settings applied".to_owned()))
}

/// Everything the registered hotkeys depend on.
fn hotkeys(c: &AppConfig) -> (bool, [&str; 8]) {
    let keys = [
        &c.keys.save_clip,
        &c.keys.mic,
        &c.keys.bookmark,
        &c.keys.record,
        &c.keys.replay,
        &c.keys.screenshot,
        &c.keys.quick_screenshot,
        &c.keys.talk,
    ];
    (c.sound.mic.push_to_talk, keys.map(String::as_str))
}

pub(super) fn measure_encoder(core: &Core) -> Answer {
    let (mut hardware, mut config) = {
        let g = lock(core)?;
        (g.hardware.clone(), g.config.clone())
    };
    let measured = pause_capture_and_probe(&mut hardware, &mut config);
    let mut g = lock(core)?;
    let message = if measured {
        apply_encode_budget(&mut g, hardware);
        let speed = g.hardware.pixels_per_sec as f64 / 1_000_000.0;
        format!("Encoder check: ~{speed:.0} Mpix/s ({})", g.hardware.gpu.name)
    } else {
        "Encoder check could not capture the desktop — try again while it is visible".to_owned()
    };
    done(&mut g, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::capture::Codecs;
    use rewarp::config::{FrameRate, Resolution, VideoCodec};

    #[test]
    fn a_card_standing_in_changes_nothing_by_itself() {
        // AV1 was chosen on the main card, which is off for the moment.
        let codecs = Codecs { h264: true, hevc: true, av1: false };
        let stand_in = HardwareInfo { codecs, pixels_per_sec: 130_000_000, ..HardwareInfo::default() };
        let mut old = AppConfig::default();
        (old.video.codec, old.video.resolution) = (VideoCodec::Av1, Resolution::P1440);
        let mut new = old.clone();
        new.video.pointer = !old.video.pointer;
        let wanted = new.clone();
        limit_what_changed(&old, &mut new, &stand_in, true);
        assert_eq!(new, wanted);

        new.video.fps = FrameRate::Fps120;
        limit_what_changed(&old, &mut new, &stand_in, true);
        assert_eq!(new.video.codec, VideoCodec::Av1);
        assert_ne!((new.video.resolution, new.video.fps), (Resolution::P1440, FrameRate::Fps120));

        // Another card was picked: from now on it is the one that counts.
        let mut new = old.clone();
        limit_what_changed(&old, &mut new, &stand_in, false);
        assert_eq!(new.video.codec, VideoCodec::Hevc);
    }
}
