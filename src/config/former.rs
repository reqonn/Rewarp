//! The settings file from before 2.2: one long list without groups. It is
//! read once, when there is no newer one, and never changed, so going back to
//! an older version finds it as it was.

use super::parse::{Parsed, Tree};
use super::AppConfig;
use serde_json::Value;

pub(super) const FORMER_FILE: &str = "config.toml";
pub(super) const FORMER_SPARE: &str = "config.json";

/// Which setting each of the old keys is today. What is not listed is no
/// longer needed.
#[rustfmt::skip]
const PLACES: &[(&str, &str)] = &[
    ("resolution", "video.resolution"), ("fps", "video.fps"), ("codec", "video.codec"),
    ("rate_control", "video.rate_control"),
    ("cqp_qp", "video.quality"), ("bitrate_mbps", "video.mbps"), ("container", "video.container"),
    ("capture_sharpen", "video.sharpen"), ("eco_mode", "video.eco"),
    ("stretch_clips_16_9", "video.fill_wide"), ("show_cursor", "video.pointer"),
    ("desktop_monitor", "video.screen"),

    ("replay_on", "replay.on"), ("clip_length", "replay.length"),
    ("clip_post_buffer_secs", "replay.after_secs"), ("auto_start_capture", "replay.desktop"),
    ("auto_switch_to_game", "replay.follow_games"), ("bookmark_lead_secs", "replay.bookmark_lead_secs"),
    // Not the even older `record_countdown_secs`: that one is to be forgotten.
    ("record_countdown", "replay.countdown_secs"),

    ("game_audio_device", "sound.output"), ("game_audio_volume", "sound.output_volume"),
    ("separate_audio_tracks", "sound.separate_tracks"), ("only_game_audio", "sound.only_game"),
    ("excluded_apps", "sound.left_out"),
    ("mic_device", "sound.mic.device"), ("mic_enabled", "sound.mic.on"), ("mic_volume", "sound.mic.volume"),
    ("mic_push_to_talk", "sound.mic.push_to_talk"), ("mic_noise_reduction", "sound.mic.noise_reduction"),
    ("voice_comms_app", "sound.voice.app"), ("voice_track_enabled", "sound.voice.on"),
    ("voice_audio_volume", "sound.voice.volume"),
    ("music_app", "sound.music.app"), ("music_track_enabled", "sound.music.on"),
    ("music_audio_volume", "sound.music.volume"),

    ("hotkey_save_clip", "keys.save_clip"), ("hotkey_add_bookmark", "keys.bookmark"),
    ("hotkey_toggle_recording", "keys.record"), ("hotkey_screenshot", "keys.screenshot"),
    ("hotkey_toggle_mic", "keys.mic"), ("hotkey_toggle_replay", "keys.replay"),
    ("hotkey_push_to_talk", "keys.talk"),

    ("clips_folder", "library.folder"), ("max_storage_gb", "library.limit_gb"),
    ("auto_delete_oldest", "library.delete_oldest"), ("trash_retention_days", "library.trash_days"),
    ("real_files", "library.real_files"), ("auto_backup", "library.backups"),
    ("library_folders", "library.folders"), ("trashed_folders", "library.trashed"),

    ("custom_games", "games.added"), ("ignored_games", "games.ignored"), ("game_profiles", "games.profiles"),
    ("auto_clips", "games.auto.on"), ("auto_clips_league", "games.auto.league"),
    ("auto_clips_cs2", "games.auto.cs2"), ("auto_clips_dota2", "games.auto.dota2"),
    ("auto_clip_deaths", "games.auto.moments.deaths"),

    ("compress_mb", "sharing.mb"), ("compress_height", "sharing.height"), ("compress_fps", "sharing.fps"),

    ("close_ui_on_game_launch", "app.close_for_games"), ("onboarding_completed", "app.welcomed"),
    ("suppress_recording_close_prompt", "app.close_without_notice"), ("autoplay_clips", "app.autoplay"),
    ("ui_sounds", "app.sounds"), ("ui_sound_volume", "app.sound_volume"), ("sounds_off", "app.sounds_off"),
    ("discord_rich_presence", "app.discord"), ("discord_app_id", "app.discord_id"),

    ("window_width", "window.width"), ("window_height", "window.height"),
    ("window_x", "window.x"), ("window_y", "window.y"), ("last_tab", "window.page"),

    ("encode_budget_pixels_per_sec", "speed.pixels_per_sec"), ("encode_budget_gpu", "speed.measured_on"),
    ("h264_120fps_ok", "speed.h264_at_120"),
];

pub(super) fn from_former_toml(text: &str) -> Result<Parsed, String> {
    super::parse::toml_tree(text).map(in_groups).and_then(super::parse::from_tree)
}

pub(super) fn from_former_json(text: &str) -> Result<Parsed, String> {
    super::parse::json_tree(text).map(in_groups).and_then(super::parse::from_tree)
}

/// Puts every old value where it belongs today.
fn in_groups(mut old: Tree) -> Tree {
    // Separate tracks meant something else before this mark existed, and had
    // another name for a while.
    let tracks_as_today = old.get("audio_tracks_v2_migrated") == Some(&Value::Bool(true));
    let earlier = old.remove("multi_track_audio");
    if let (Some(choice), false) = (earlier, old.contains_key("separate_audio_tracks")) {
        old.insert("separate_audio_tracks".to_owned(), choice);
    }
    if !tracks_as_today {
        old.remove("separate_audio_tracks");
    }
    let mut new = Tree::new();
    for (key, place) in PLACES {
        if let Some(value) = old.remove(*key) {
            put(&mut new, place, value);
        }
    }
    new
}

fn put(tree: &mut Tree, place: &str, value: Value) {
    match place.split_once('.') {
        None => {
            tree.insert(place.to_owned(), value);
        }
        Some((group, rest)) => {
            let inner = tree.entry(group).or_insert_with(|| Value::Object(Tree::new()));
            if let Value::Object(inner) = inner {
                put(inner, rest, value);
            }
        }
    }
}

impl AppConfig {
    /// Whether settings of any version are in this folder.
    pub fn exists_in(dir: &std::path::Path) -> bool {
        [super::save::MAIN_FILE, super::save::SPARE_FILE, FORMER_FILE, FORMER_SPARE]
            .iter()
            .any(|name| dir.join(name).exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FrameRate, ReplayLength, Resolution, UiSound};

    #[track_caller]
    fn former(text: &str) -> AppConfig {
        let parsed = from_former_toml(text).unwrap();
        assert!(parsed.reset_keys.is_empty(), "{:?}", parsed.reset_keys);
        parsed.config
    }

    /// Settings there never was an old key for.
    const NEW: [&str; 50] = [
        "replay.kept_off", "replay.no_overlap", "replay.remind", "replay.say_switched", "replay.say_saved", "sound.mic.say_switched",
        "cloud.address", "cloud.region", "cloud.bucket", "cloud.key_id", "cloud.folder", "cloud.public_address", "cloud.new_clips_from",
        "sound.game", "sound.rest_volume", "sound.third.app", "sound.third.on", "sound.third.volume", "sound.fourth.app", "sound.fourth.on", "sound.fourth.volume",
        "app.own_sounds", "app.motion_blur", "app.theme", "app.own_theme", "app.accent", "limits.cpu_percent", "limits.editing_mb", "limits.replay_mb",
        "library.by_game", "screenshots.bar", "screenshots.card", "screenshots.card_secs", "screenshots.copy", "screenshots.edit",
        "screenshots.pointer", "screenshots.save", "keys.quick_screenshot",
        "games.auto.keep", "games.auto.moments.aces", "games.auto.moments.kills", "games.auto.moments.multikills",
        "games.auto.moments.rounds", "games.auto.moments.wins", "games.auto.words", "video.own_choice", "video.max_mbps", "video.gpu",
        "window.fullscreen", "window.maximized",
    ];

    /// Every place exists, and every other setting is reached by some old key.
    #[test]
    fn old_keys_and_settings_match() {
        fn leaves(at: &str, value: &Value, found: &mut Vec<String>) {
            match value {
                Value::Object(tree) => tree.iter().for_each(|(key, value)| {
                    leaves(&if at.is_empty() { key.clone() } else { format!("{at}.{key}") }, value, found)
                }),
                _ => found.push(at.to_owned()),
            }
        }
        let mut settings = Vec::new();
        leaves("", &serde_json::to_value(AppConfig::default()).unwrap(), &mut settings);
        let mut places: Vec<String> = PLACES.iter().map(|(_, place)| (*place).to_owned()).collect();
        settings.retain(|setting| !NEW.contains(&setting.as_str()));
        settings.sort();
        places.sort();
        assert_eq!(places, settings);
    }

    #[test]
    fn a_file_from_2_1_keeps_everything() {
        let cfg = former(
            "audio_tracks_v2_migrated = true\nseparate_audio_tracks = true\nfps = \"Fps120\"\n\
             clips_folder = 'D:\\Clips'\nhotkey_save_clip = \"Ctrl+B\"\nmic_volume = 0\nrecord_countdown = 9\n\
             voice_track_enabled = false\nmusic_app = \"foobar2000.exe\"\nwindow_x = -5\nlast_tab = \"home\"\n\
             sounds_off = [\"Bookmark\"]\nauto_clips_cs2 = false\ngop_secs = 2\n\
             [clip_length]\nCustom = 90\n[accent_color]\nr = 1\n\
             [[game_profiles]]\ngame = \"Valorant\"\nresolution = \"K4\"\n\
             [[trashed_folders]]\nname = \"a\"\nclip_ids = [1]\ndeleted_at_unix = 5\nsubfolders = []",
        );
        assert!(cfg.sound.separate_tracks && !cfg.sound.voice.on && !cfg.games.auto.cs2);
        assert_eq!((cfg.video.fps, cfg.replay.length), (FrameRate::Fps120, ReplayLength::Custom(90)));
        assert_eq!((cfg.library.folder.as_str(), cfg.keys.save_clip.as_str()), (r"D:\Clips", "Ctrl+B"));
        assert_eq!((cfg.sound.mic.volume, cfg.replay.countdown_secs), (0, 9));
        assert_eq!((cfg.sound.music.app.as_str(), cfg.window.x), ("foobar2000.exe", Some(-5)));
        assert_eq!(cfg.app.sounds_off, [UiSound::Bookmark]);
        assert_eq!(cfg.games.profiles[0].resolution, Some(Resolution::K4));
        assert_eq!(cfg.library.trashed[0].clip_ids, [1]);
    }

    #[test]
    fn meanings_that_changed_are_respected() {
        assert!(!former("separate_audio_tracks = true").sound.separate_tracks);
        let marked = "audio_tracks_v2_migrated = true\nmulti_track_audio = true\n";
        assert!(former(marked).sound.separate_tracks);
        assert!(!former(&format!("{marked}separate_audio_tracks = false")).sound.separate_tracks);
        assert_eq!(former("record_countdown_secs = 9").replay.countdown_secs, 3);
    }

    #[test]
    fn a_bad_old_value_costs_only_that_setting() {
        let parsed = from_former_json(r#"{"fps":null,"codec":"VP9","mic_volume":40}"#).unwrap();
        assert_eq!(parsed.reset_keys, ["video.codec", "video.fps"]);
        assert_eq!(parsed.config.sound.mic.volume, 40);
    }
}
