//! Putting right what a hand-edited or old settings file may contain.

use super::paths::default_clips_folder;
use super::settings::{DEFAULT_MUSIC_APP, DEFAULT_VOICE_APP};
use super::{AppConfig, DEFAULT_DISCORD_APP_ID};
use std::ops::RangeInclusive;

/// Qualities that can be chosen; lower numbers look better.
pub(super) const QP_RANGE: RangeInclusive<u32> = 12..=32;
const COMPRESS_MB_RANGE: RangeInclusive<u32> = 5..=1000;
/// With less, almost every new clip would push out an older one.
const SMALLEST_STORAGE_GB: u32 = 10;
/// The Discord application of the app's former name.
const FORMER_DISCORD_APP_ID: &str = "1574498981218746409";

/// Brings loaded settings into the ranges the app works with. Doing it twice
/// changes nothing more.
pub fn normalize_loaded_config(mut cfg: AppConfig) -> AppConfig {
    reset_old_track_choice(&mut cfg);
    cfg.discord_app_id = current_discord_id(&cfg.discord_app_id);
    trim_or(&mut cfg.clips_folder, default_clips_folder);
    trim_or(&mut cfg.voice_comms_app, || DEFAULT_VOICE_APP.to_owned());
    trim_or(&mut cfg.music_app, || DEFAULT_MUSIC_APP.to_owned());
    if cfg.max_storage_gb != 0 {
        cfg.max_storage_gb = cfg.max_storage_gb.max(SMALLEST_STORAGE_GB);
    }
    cfg.clip_post_buffer_secs = allowed_post_buffer(cfg.clip_post_buffer_secs);
    cfg.voice_audio_volume = cfg.voice_audio_volume.min(100);
    cfg.music_audio_volume = cfg.music_audio_volume.min(100);
    cfg.cqp_qp = limit(cfg.cqp_qp, &QP_RANGE);
    cfg.compress_mb = limit(cfg.compress_mb, &COMPRESS_MB_RANGE);
    cfg.excluded_apps = tidy_names(&cfg.excluded_apps);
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

/// Separate tracks meant something else before the marker existed, so the old
/// choice is dropped once.
fn reset_old_track_choice(cfg: &mut AppConfig) {
    if !cfg.audio_tracks_v2_migrated {
        cfg.separate_audio_tracks = false;
        cfg.audio_tracks_v2_migrated = true;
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
            assert_eq!(normalized(|c| c.max_storage_gb = from).max_storage_gb, to);
        }
        for (from, to) in [(5, 5), (7, 0), (10, 10), (15, 15), (20, 0)] {
            let cfg = normalized(|c| c.clip_post_buffer_secs = from);
            assert_eq!(cfg.clip_post_buffer_secs, to);
        }
        for (from, to) in [(5, 12), (20, 20), (40, 32)] {
            assert_eq!(normalized(|c| c.cqp_qp = from).cqp_qp, to);
        }
        for (from, to) in [(2, 5), (9000, 1000)] {
            assert_eq!(normalized(|c| c.compress_mb = from).compress_mb, to);
        }
        let loud = normalized(|c| {
            c.voice_audio_volume = 250;
            c.music_audio_volume = 101;
        });
        assert_eq!(
            (loud.voice_audio_volume, loud.music_audio_volume),
            (100, 100)
        );
    }

    #[test]
    fn blank_texts_become_the_default() {
        let cfg = normalized(|c| {
            c.music_app = "  ".into();
            c.voice_comms_app = " TeamSpeak.exe ".into();
            c.clips_folder = "\t".into();
        });
        assert_eq!(cfg.music_app, "Spotify.exe");
        assert_eq!(cfg.voice_comms_app, "TeamSpeak.exe");
        assert_eq!(cfg.clips_folder, default_clips_folder());
    }

    #[test]
    fn only_the_former_discord_id_is_replaced() {
        for id in ["", "  ", " 1574498981218746409 "] {
            let cfg = normalized(|c| c.discord_app_id = id.into());
            assert_eq!(cfg.discord_app_id, DEFAULT_DISCORD_APP_ID);
        }
        assert_eq!(
            normalized(|c| c.discord_app_id = " 42 ".into()).discord_app_id,
            "42"
        );
    }

    #[test]
    fn excluded_apps_are_tidied() {
        let names = [" Chrome.exe ", "", "chrome.EXE", "obs64.exe"];
        let cfg = normalized(|c| c.excluded_apps = names.map(String::from).to_vec());
        assert_eq!(cfg.excluded_apps, ["Chrome.exe", "obs64.exe"]);
    }

    #[test]
    fn the_track_choice_is_dropped_only_without_the_marker() {
        let tracks = |marker| {
            normalized(|c| {
                c.separate_audio_tracks = true;
                c.audio_tracks_v2_migrated = marker;
            })
            .separate_audio_tracks
        };
        assert!(tracks(true) && !tracks(false));
    }

    #[test]
    fn other_values_are_left_alone() {
        let odd = AppConfig {
            clip_length: ClipLength::Custom(99_999),
            bitrate_mbps: 5000,
            mic_volume: 300,
            game_audio_volume: 300,
            ui_sound_volume: 300,
            trash_retention_days: 0,
            record_countdown_secs: 99,
            ..Default::default()
        };
        assert_eq!(normalize_loaded_config(odd.clone()), odd);
    }
}
