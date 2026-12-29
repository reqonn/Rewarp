//! Putting right what a hand-edited or old settings file may contain.

use super::paths::default_clips_folder;
use super::settings::{DEFAULT_MUSIC_APP, DEFAULT_VOICE_APP};
use super::{AppConfig, DEFAULT_DISCORD_APP_ID};
use std::ops::RangeInclusive;

/// Qualities that can be chosen; lower numbers look better.
pub const QP_RANGE: RangeInclusive<u32> = 14..=32;
/// Dynamic photo click delay in milliseconds; 0 follows Windows.
pub const DYNAMIC_DOUBLE_MS_RANGE: RangeInclusive<u32> = 0..=1000;
/// Pixels moved before a Dynamic drag selects an area.
pub const DYNAMIC_DRAG_PX_RANGE: RangeInclusive<u32> = 1..=30;
const COMPRESS_MB_RANGE: RangeInclusive<u32> = 5..=1000;
/// Less would make everything load again all the time.
const LIMIT_MB_RANGE: RangeInclusive<u32> = 64..=65_536;
/// With less, almost every new clip would push out an older one.
const SMALLEST_STORAGE_GB: u32 = 10;
/// The Discord application of the app's former name.
const FORMER_DISCORD_APP_ID: &str = "1574498981218746409";

/// Brings loaded settings into the ranges the app works with. Doing it twice
/// changes nothing more.
pub fn normalize_loaded_config(mut cfg: AppConfig) -> AppConfig {
    cfg.app.discord_id = current_discord_id(&cfg.app.discord_id);
    trim_or(&mut cfg.library.folder, default_clips_folder);
    trim_or(&mut cfg.sound.voice.app, || DEFAULT_VOICE_APP.to_owned());
    trim_or(&mut cfg.sound.music.app, || DEFAULT_MUSIC_APP.to_owned());
    if cfg.library.limit_gb != 0 {
        cfg.library.limit_gb = cfg.library.limit_gb.max(SMALLEST_STORAGE_GB);
    }
    cfg.replay.after_secs = allowed_post_buffer(cfg.replay.after_secs);
    for app in cfg.sound.apps_mut() {
        app.volume = app.volume.min(100);
    }
    cfg.video.quality = limit(cfg.video.quality, &QP_RANGE);
    cfg.screenshots.dynamic_double_ms = limit(cfg.screenshots.dynamic_double_ms, &DYNAMIC_DOUBLE_MS_RANGE);
    cfg.screenshots.dynamic_drag_px = limit(cfg.screenshots.dynamic_drag_px, &DYNAMIC_DRAG_PX_RANGE);
    cfg.sharing.mb = limit(cfg.sharing.mb, &COMPRESS_MB_RANGE);
    let limits = &mut cfg.limits;
    for mb in [&mut limits.replay_mb, &mut limits.editing_mb].into_iter().filter(|mb| **mb != 0) {
        *mb = limit(*mb, &LIMIT_MB_RANGE);
    }
    limits.cpu_percent = limit(limits.cpu_percent, &(10..=100));
    cfg.sound.left_out = tidy_names(&cfg.sound.left_out);
    cfg.app.sounds_off = cfg.app.sounds_off.iter().flat_map(|s| s.split()).collect();
    cfg
}

/// Seconds after the key press that are really kept: 5, 10, 15 or none.
pub(super) fn allowed_post_buffer(secs: u32) -> u32 {
    if matches!(secs, 5 | 10 | 15) {
        secs
    } else {
        0
    }
}

fn current_discord_id(id: &str) -> String {
    match id.trim() {
        "" | FORMER_DISCORD_APP_ID => DEFAULT_DISCORD_APP_ID.to_owned(),
        own => own.to_owned(),
    }
}

fn trim_or(text: &mut String, default: impl FnOnce() -> String) {
    let trimmed = text.trim();
    *text = if trimmed.is_empty() {
        default()
    } else {
        trimmed.to_owned()
    };
}

fn limit(value: u32, range: &RangeInclusive<u32>) -> u32 {
    value.clamp(*range.start(), *range.end())
}

/// Windows does not care about the case of program names, so neither does the
/// search for duplicates.
fn tidy_names(names: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names.iter().map(|name| name.trim()) {
        if !name.is_empty() && !kept.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            kept.push(name.to_owned());
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UiSound;

    #[test]
    fn sounds_that_were_one_are_off_together() {
        let cfg = normalized(|c| c.app.sounds_off = vec![UiSound::Microphone, UiSound::Clip]);
        assert_eq!(cfg.app.sounds_off, [UiSound::MicOn, UiSound::MicOff, UiSound::Clip]);
    }
    use crate::config::ClipLength;

    fn normalized(change: impl FnOnce(&mut AppConfig)) -> AppConfig {
        let mut cfg = AppConfig::default();
        change(&mut cfg);
        let once = normalize_loaded_config(cfg);
        assert_eq!(normalize_loaded_config(once.clone()), once);
        once
    }

    #[test]
    fn defaults_are_already_right() {
        assert_eq!(normalized(|_| ()), AppConfig::default());
    }

    #[test]
    fn numbers_are_limited() {
        for (from, to) in [(0, 0), (1, 10), (5, 10), (10, 10), (9000, 9000)] {
            assert_eq!(normalized(|c| c.library.limit_gb = from).library.limit_gb, to);
        }
        for (from, to) in [(5, 5), (7, 0), (10, 10), (15, 15), (20, 0)] {
            let cfg = normalized(|c| c.replay.after_secs = from);
            assert_eq!(cfg.replay.after_secs, to);
        }
        for (from, to) in [(5, 14), (20, 20), (40, 32)] {
            assert_eq!(normalized(|c| c.video.quality = from).video.quality, to);
        }
        for (from, to) in [(0, 0), (450, 450), (1500, 1000)] {
            let cfg = normalized(|c| c.screenshots.dynamic_double_ms = from);
            assert_eq!(cfg.screenshots.dynamic_double_ms, to);
        }
        for (from, to) in [(0, 1), (12, 12), (31, 30)] {
            let cfg = normalized(|c| c.screenshots.dynamic_drag_px = from);
            assert_eq!(cfg.screenshots.dynamic_drag_px, to);
        }
        for (from, to) in [(0, 0), (1, 64), (256, 256)] {
            assert_eq!(normalized(|c| c.limits.replay_mb = from).limits.replay_mb, to);
        }
        assert_eq!(normalized(|c| c.limits.cpu_percent = 0).limits.cpu_percent, 10);
        for (from, to) in [(2, 5), (9000, 1000)] {
            assert_eq!(normalized(|c| c.sharing.mb = from).sharing.mb, to);
        }
        let loud = normalized(|c| {
            c.sound.voice.volume = 250;
            c.sound.music.volume = 101;
            c.sound.fourth.volume = 101;
        });
        assert_eq!(
            (loud.sound.voice.volume, loud.sound.music.volume, loud.sound.fourth.volume),
            (100, 100, 100)
        );
    }

    #[test]
    fn blank_texts_become_the_default() {
        let cfg = normalized(|c| {
            c.sound.music.app = "  ".into();
            c.sound.voice.app = " TeamSpeak.exe ".into();
            c.library.folder = "\t".into();
        });
        assert_eq!(cfg.sound.music.app, "Spotify.exe");
        assert_eq!(cfg.sound.voice.app, "TeamSpeak.exe");
        assert_eq!(cfg.library.folder, default_clips_folder());
    }

    #[test]
    fn only_the_former_discord_id_is_replaced() {
        for id in ["", "  ", " 1574498981218746409 "] {
            let cfg = normalized(|c| c.app.discord_id = id.into());
            assert_eq!(cfg.app.discord_id, DEFAULT_DISCORD_APP_ID);
        }
        assert_eq!(
            normalized(|c| c.app.discord_id = " 42 ".into()).app.discord_id,
            "42"
        );
    }

    #[test]
    fn excluded_apps_are_tidied() {
        let names = [" Chrome.exe ", "", "chrome.EXE", "obs64.exe"];
        let cfg = normalized(|c| c.sound.left_out = names.map(String::from).to_vec());
        assert_eq!(cfg.sound.left_out, ["Chrome.exe", "obs64.exe"]);
    }

    #[test]
    fn other_values_are_left_alone() {
        let odd = AppConfig {
            replay: crate::config::ReplaySettings {
                length: ClipLength::Custom(99_999),
                countdown_secs: 99,
                ..Default::default()
            },
            video: crate::config::VideoSettings { mbps: 5000, ..Default::default() },
            sound: crate::config::SoundSettings {
                mic: crate::config::MicSettings { volume: 300, ..Default::default() },
                output_volume: 300,
                ..Default::default()
            },
            app: crate::config::AppSettings { sound_volume: 300, ..Default::default() },
            library: crate::config::LibrarySettings { trash_days: 0, ..Default::default() },
            ..Default::default()
        };
        assert_eq!(normalize_loaded_config(odd.clone()), odd);
    }
}
