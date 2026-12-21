//! The settings: what there is, and what is in use when nothing was chosen.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

mod budget;
mod file;
mod options;

pub use file::write_atomic;
pub use options::*;

/// What a game records with instead of the normal settings. `None` keeps the
/// normal setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub game: String,
    pub clip_length: Option<ClipLength>,
    pub resolution: Option<Resolution>,
    pub fps: Option<FrameRate>,
    /// Seconds kept after the key press.
    pub post_buffer: Option<u32>,
}

/// A folder in the Trash: its name, the clips that were in it, and when it
/// was deleted. Restoring files those clips back into it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedFolder {
    pub name: String,
    pub clip_ids: Vec<i64>,
    pub deleted_at_unix: i64,
    /// Folders that were inside it (paths relative to it) and their clips.
    pub subfolders: Vec<TrashedSubfolder>,
    /// The clips were deleted along with it and come back with it.
    #[serde(default)]
    pub with_clips: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedSubfolder {
    pub path: String,
    pub clip_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub clip_length: ClipLength,
    pub resolution: Resolution,
    pub fps: FrameRate,
    pub codec: VideoCodec,
    pub encoder_preference: EncoderPreference,
    pub rate_control: RateControl,
    pub cqp_qp: u32,
    pub bitrate_mbps: u32,
    pub gop_secs: u32,
    pub container: ContainerFormat,

    pub game_audio_device: String,
    pub game_audio_volume: u32,
    pub mic_device: String,
    pub mic_enabled: bool,
    pub mic_volume: u32,
    #[serde(alias = "multi_track_audio")]
    pub separate_audio_tracks: bool,
    // Old files do not have it, and that is what it is for.
    #[serde(default)]
    pub audio_tracks_v2_migrated: bool,
    pub excluded_apps: Vec<String>,
    pub voice_comms_app: String,
    pub voice_track_enabled: bool,
    pub voice_audio_volume: u32,
    pub music_app: String,
    pub music_track_enabled: bool,
    pub music_audio_volume: u32,

    pub hotkey_save_clip: String,
    pub hotkey_toggle_mic: String,
    pub hotkey_add_bookmark: String,
    pub hotkey_toggle_recording: String,
    pub hotkey_toggle_replay: String,
    pub hotkey_screenshot: String,

    pub clips_folder: String,
    pub max_storage_gb: u32,
    pub auto_delete_oldest: bool,
    pub replay_on: bool,
    pub auto_start_capture: bool,
    pub start_with_windows: bool,
    pub close_ui_on_game_launch: bool,

    pub custom_games: Vec<String>,
    pub ignored_games: Vec<String>,
    pub onboarding_completed: bool,
    pub discord_rich_presence: bool,
    pub discord_app_id: String,
    pub clip_post_buffer_secs: u32,
    pub suppress_recording_close_prompt: bool,
    pub capture_sharpen: SharpenLevel,
    pub auto_switch_to_game: bool,
    pub stretch_clips_16_9: bool,
    pub encode_budget_pixels_per_sec: u64,
    pub encode_budget_gpu: String,
    pub language: AppLanguage,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub last_tab: Option<String>,
    /// Size "Compress" aims for in MB, 5 to 1000.
    pub compress_mb: u32,
    /// Picture height and frame rate for "Compress"; 0 picks the best fit.
    pub compress_height: u32,
    pub compress_fps: u32,
    pub eco_mode: EcoMode,
    pub h264_120fps_ok: bool,
    /// User-created library folders, in the order the user made them. A clip
    /// is in a folder when its `collection` matches the name. Kept here so
    /// empty folders survive.
    pub library_folders: Vec<String>,
    /// Deleted folders, kept so they can be restored from the Trash.
    pub trashed_folders: Vec<TrashedFolder>,
    /// Days a clip or folder stays in the Trash before it is deleted for good.
    pub trash_retention_days: u32,
    /// Keep files in sync with Rewarp: renaming a clip renames its file and
    /// folders are real folders in the clips folder. Off by default (names
    /// and folders then live only in Rewarp).
    pub real_files: bool,
    /// Back up names, folders and favorites after changes.
    pub auto_backup: bool,
    /// Short sounds when a clip is saved, recording starts or stops, or the
    /// microphone is muted.
    pub ui_sounds: bool,
    /// Loudness of those sounds, 0 to 100.
    pub ui_sound_volume: u32,
    /// Seconds counted down (with a beep each) before a recording starts.
    /// Saved under a new name, so that installs from when this was off by
    /// default get the countdown too.
    #[serde(rename = "record_countdown")]
    pub record_countdown_secs: u32,
    /// A bookmark marks the moment this many seconds before the key press.
    pub bookmark_lead_secs: u32,
    /// The microphone is only recorded while `hotkey_push_to_talk` is held.
    pub mic_push_to_talk: bool,
    pub hotkey_push_to_talk: String,
    /// Removes steady background noise from the microphone.
    pub mic_noise_reduction: bool,
    /// Settings that replace the normal ones while a certain game runs.
    pub game_profiles: Vec<GameProfile>,
    /// Which screen is recorded without a game ("\\.\DISPLAY1"). Empty or
    /// unplugged: the main one.
    pub desktop_monitor: String,
    /// The mouse pointer is in recordings of the screen and of windows.
    pub show_cursor: bool,
    /// While a game runs only its sound is recorded, not everything playing.
    pub only_game_audio: bool,
    /// Sound effects that are switched off one by one.
    pub sounds_off: Vec<UiSound>,
    /// Clips start playing when opened in the app.
    pub autoplay_clips: bool,
    /// Saves a clip by itself after a kill, in the games below. Off until
    /// the user turns it on.
    pub auto_clips: bool,
    pub auto_clips_league: bool,
    /// Writes a small cfg file into the game, only while on.
    pub auto_clips_cs2: bool,
    pub auto_clips_dota2: bool,
    pub auto_clip_moments: AutoClipMoments,
    /// Also when the player dies.
    pub auto_clip_deaths: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            clip_length: ClipLength::Sec30,
            resolution: Resolution::P1080,
            fps: FrameRate::Fps60,
            codec: VideoCodec::Hevc,
            encoder_preference: EncoderPreference::Auto,
            rate_control: RateControl::Cqp,
            cqp_qp: 19,
            bitrate_mbps: 30,
            gop_secs: 2,
            container: ContainerFormat::Mp4,
            game_audio_device: "Default System Output".to_owned(),
            game_audio_volume: 100,
            mic_device: "Default Input Device".to_owned(),
            mic_enabled: true,
            mic_volume: 85,
            separate_audio_tracks: false,
            audio_tracks_v2_migrated: true,
            excluded_apps: Vec::new(),
            voice_comms_app: "Discord.exe".to_owned(),
            voice_track_enabled: true,
            voice_audio_volume: 100,
            music_app: "Spotify.exe".to_owned(),
            music_track_enabled: false,
            music_audio_volume: 100,
            hotkey_save_clip: "F8".to_owned(),
            hotkey_toggle_mic: "Ctrl+M".to_owned(),
            hotkey_add_bookmark: "F9".to_owned(),
            hotkey_toggle_recording: "F10".to_owned(),
            hotkey_toggle_replay: "None".to_owned(),
            hotkey_screenshot: "F7".to_owned(),
            clips_folder: default_clips_folder().to_string_lossy().into_owned(),
            max_storage_gb: 50,
            auto_delete_oldest: false,
            replay_on: true,
            auto_start_capture: false,
            start_with_windows: false,
            close_ui_on_game_launch: false,
            custom_games: Vec::new(),
            ignored_games: Vec::new(),
            onboarding_completed: false,
            discord_rich_presence: true,
            discord_app_id: DEFAULT_DISCORD_APP_ID.to_owned(),
            clip_post_buffer_secs: 0,
            suppress_recording_close_prompt: false,
            capture_sharpen: SharpenLevel::Off,
            auto_switch_to_game: false,
            stretch_clips_16_9: false,
            encode_budget_pixels_per_sec: 0,
            encode_budget_gpu: String::new(),
            language: AppLanguage::English,
            window_width: None,
            window_height: None,
            window_x: None,
            window_y: None,
            last_tab: None,
            compress_mb: DEFAULT_COMPRESS_MB,
            compress_height: 0,
            compress_fps: 0,
            eco_mode: EcoMode::Auto,
            h264_120fps_ok: false,
            library_folders: Vec::new(),
            trashed_folders: Vec::new(),
            trash_retention_days: 5,
            real_files: false,
            auto_backup: true,
            ui_sounds: true,
            ui_sound_volume: 100,
            // Long enough to notice and stop a start by mistake.
            record_countdown_secs: 3,
            bookmark_lead_secs: 3,
            mic_push_to_talk: false,
            hotkey_push_to_talk: "None".to_owned(),
            mic_noise_reduction: false,
            game_profiles: Vec::new(),
            desktop_monitor: String::new(),
            show_cursor: true,
            only_game_audio: false,
            sounds_off: Vec::new(),
            autoplay_clips: true,
            auto_clips: false,
            auto_clips_league: true,
            auto_clips_cs2: true,
            auto_clips_dota2: true,
            auto_clip_moments: AutoClipMoments::Everything,
            auto_clip_deaths: false,
        }
    }
}

/// What Discord takes without Nitro.
pub const DEFAULT_COMPRESS_MB: u32 = 20;

pub const DEFAULT_DISCORD_APP_ID: &str = "1584129210803298368";
/// The original Rewind's own, which older versions saved.
const OLD_DISCORD_APP_ID: &str = "1574498981218746409";

/// Puts right what is missing in old files or was typed in by hand.
pub fn normalize_loaded_config(mut cfg: AppConfig) -> AppConfig {
    let usual = AppConfig::default();
    if !cfg.audio_tracks_v2_migrated {
        cfg.separate_audio_tracks = false;
        cfg.audio_tracks_v2_migrated = true;
    }
    if cfg.discord_app_id.trim() == OLD_DISCORD_APP_ID {
        cfg.discord_app_id.clear();
    }
    let names = [
        (&mut cfg.discord_app_id, usual.discord_app_id),
        (&mut cfg.clips_folder, usual.clips_folder),
        (&mut cfg.voice_comms_app, usual.voice_comms_app),
        (&mut cfg.music_app, usual.music_app),
    ];
    for (name, usual) in names {
        *name = if name.trim().is_empty() { usual } else { name.trim().to_owned() };
    }
    // 0 means no limit.
    if cfg.max_storage_gb != 0 {
        cfg.max_storage_gb = cfg.max_storage_gb.max(10);
    }
    if ![5, 10, 15].contains(&cfg.clip_post_buffer_secs) {
        cfg.clip_post_buffer_secs = 0;
    }
    cfg.voice_audio_volume = cfg.voice_audio_volume.min(100);
    cfg.music_audio_volume = cfg.music_audio_volume.min(100);
    cfg.cqp_qp = cfg.cqp_qp.clamp(12, 32);
    cfg.compress_mb = cfg.compress_mb.clamp(5, 1000);
    let mut apps: Vec<String> = Vec::new();
    for app in cfg.excluded_apps.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
        if !apps.iter().any(|known| known.eq_ignore_ascii_case(app)) {
            apps.push(app.to_owned());
        }
    }
    cfg.excluded_apps = apps;
    cfg
}

impl AppConfig {
    pub fn profile(&self, game: &str) -> Option<&GameProfile> {
        self.game_profiles.iter().find(|p| p.game.eq_ignore_ascii_case(game))
    }

    /// Everything back to how it was after installing, except what is about
    /// this library and this PC: folders, the Trash, the window, the language
    /// and what the graphics card can do.
    pub fn reset(&self) -> Self {
        let old = self.clone();
        Self {
            clips_folder: old.clips_folder,
            library_folders: old.library_folders,
            trashed_folders: old.trashed_folders,
            real_files: old.real_files,
            onboarding_completed: old.onboarding_completed,
            language: old.language,
            window_width: old.window_width,
            window_height: old.window_height,
            window_x: old.window_x,
            window_y: old.window_y,
            last_tab: old.last_tab,
            encode_budget_pixels_per_sec: old.encode_budget_pixels_per_sec,
            encode_budget_gpu: old.encode_budget_gpu,
            h264_120fps_ok: old.h264_120fps_ok,
            start_with_windows: old.start_with_windows,
            audio_tracks_v2_migrated: old.audio_tracks_v2_migrated,
            replay_on: old.replay_on,
            ..Self::default()
        }
    }

    /// These settings with the profile of `game` applied, if it has one.
    pub fn for_game(&self, game: Option<&str>) -> Self {
        let mut cfg = self.clone();
        if let Some(p) = game.and_then(|g| self.profile(g)) {
            cfg.clip_length = p.clip_length.unwrap_or(cfg.clip_length);
            cfg.resolution = p.resolution.unwrap_or(cfg.resolution);
            cfg.fps = p.fps.unwrap_or(cfg.fps);
            cfg.clip_post_buffer_secs = p.post_buffer.unwrap_or(cfg.clip_post_buffer_secs);
        }
        cfg
    }

    /// How long the Trash keeps things, in seconds (1 to 90 days).
    pub fn trash_retention_secs(&self) -> i64 {
        self.trash_retention_days.clamp(1, 90) as i64 * 24 * 60 * 60
    }

    pub fn top_bar_quality_label(&self) -> String {
        format!("{} {}", self.resolution.label(), self.fps.compact_label())
    }
}

/// "Videos\Rewarp" of the user.
pub fn default_clips_folder() -> PathBuf {
    match std::env::var_os("USERPROFILE") {
        Some(profile) => PathBuf::from(profile).join("Videos").join("Rewarp"),
        None => PathBuf::from("RewarpClips"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_profile_replaces_only_what_it_sets() {
        let mut cfg = AppConfig::default();
        cfg.game_profiles.push(GameProfile { game: "Valorant".into(), clip_length: Some(ClipLength::Min2), post_buffer: Some(10), ..Default::default() });
        assert_eq!(cfg.for_game(Some("Valorant")).clip_post_buffer_secs, 10);
        let mut fresh = cfg.clone();
        fresh.clips_folder = "X:/Mine".into();
        let fresh = fresh.reset();
        assert!(fresh.game_profiles.is_empty() && fresh.clips_folder == "X:/Mine");
        let live = cfg.for_game(Some("valorant"));
        assert_eq!((live.clip_length, live.resolution), (ClipLength::Min2, cfg.resolution));
        assert_eq!(cfg.for_game(Some("Other")), cfg);
        // Survives the settings file.
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(toml::from_str::<AppConfig>(&text).unwrap(), cfg);
    }

    #[test]
    fn typed_clip_lengths_parse() {
        let p = ClipLength::parse_custom;
        assert_eq!(p("90"), Some(90));
        assert_eq!(p("90s"), Some(90));
        assert_eq!(p("1:30"), Some(90));
        assert_eq!(p("2m"), Some(120));
        assert_eq!(p("2.5 min"), Some(150));
        assert_eq!(p("1m30s"), Some(90));
        assert_eq!(p(" 45 sec "), Some(45));
        assert_eq!(p("1"), Some(ClipLength::CUSTOM_MIN));
        assert_eq!(p("999m"), Some(ClipLength::CUSTOM_MAX));
        assert_eq!(p(""), None);
        assert_eq!(p("abc"), None);
        assert_eq!(p("0"), None);
    }

    #[test]
    fn custom_clip_length_steps_and_labels() {
        assert_eq!(ClipLength::custom_step(55, true), 60);
        assert_eq!(ClipLength::custom_step(60, true), 75);
        assert_eq!(ClipLength::custom_step(300, true), 360);
        assert_eq!(ClipLength::custom_step(60, false), 55);
        assert_eq!(ClipLength::custom_step(75, false), 60);
        assert_eq!(ClipLength::custom_step(360, false), 300);
        assert_eq!(ClipLength::custom_step(5, false), ClipLength::CUSTOM_MIN);
        assert_eq!(ClipLength::custom_step(ClipLength::CUSTOM_MAX, true), ClipLength::CUSTOM_MAX);
        assert_eq!(ClipLength::Custom(90).settings_label(), "1 min 30 s");
        assert_eq!(ClipLength::Custom(90).short_label(), "Clip 1m 30s");
        assert_eq!(ClipLength::Custom(45).settings_label(), "45 seconds");
        assert_eq!(ClipLength::Custom(99_999).seconds(), ClipLength::CUSTOM_MAX);
        // Old configs (unit variants) and the new one both round-trip.
        let j = serde_json::to_string(&ClipLength::Custom(90)).unwrap();
        assert_eq!(serde_json::from_str::<ClipLength>(&j).unwrap(), ClipLength::Custom(90));
        assert_eq!(serde_json::from_str::<ClipLength>("\"Sec30\"").unwrap(), ClipLength::Sec30);
        let mut c = AppConfig::default();
        c.clip_length = ClipLength::Custom(90);
        let t = toml::to_string(&c).unwrap();
        assert_eq!(toml::from_str::<AppConfig>(&t).unwrap().clip_length, ClipLength::Custom(90));
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<AppConfig>(&j).unwrap().clip_length, ClipLength::Custom(90));
    }

    #[test]
    fn downgrade_4k60_at_250_mpix_budget() {
        let mut cfg = AppConfig {
            codec: VideoCodec::Hevc,
            resolution: Resolution::K4,
            fps: FrameRate::Fps60,
            ..AppConfig::default()
        };
        assert!(cfg.downgrade_to_encode_budget(250_000_000));
        assert_eq!(cfg.resolution, Resolution::P1440);
        assert_eq!(cfg.fps, FrameRate::Fps60);
    }

    #[test]
    fn downgrade_keeps_modes_that_fit() {
        let mut cfg = AppConfig {
            codec: VideoCodec::Hevc,
            resolution: Resolution::P1080,
            fps: FrameRate::Fps60,
            ..AppConfig::default()
        };
        assert!(!cfg.downgrade_to_encode_budget(250_000_000));
        assert_eq!(cfg.resolution, Resolution::P1080);
        assert_eq!(cfg.fps, FrameRate::Fps60);
    }

    #[test]
    fn h264_120fps_unlocked_when_probed_and_falls_back_when_unsupported() {
        let mut cfg_ok = AppConfig {
            codec: VideoCodec::H264,
            resolution: Resolution::P1080,
            fps: FrameRate::Fps120,
            h264_120fps_ok: true,
            ..AppConfig::default()
        };
        assert!(!cfg_ok.downgrade_to_encode_budget(280_000_000));
        assert_eq!(cfg_ok.fps, FrameRate::Fps120);

        let mut cfg_no = AppConfig {
            codec: VideoCodec::H264,
            resolution: Resolution::P1080,
            fps: FrameRate::Fps120,
            h264_120fps_ok: false,
            ..AppConfig::default()
        };
        assert!(cfg_no.downgrade_to_encode_budget(280_000_000));
        assert_eq!(cfg_no.fps, FrameRate::Fps60);

        let loaded = normalize_loaded_config(AppConfig {
            codec: VideoCodec::H264,
            fps: FrameRate::Fps120,
            ..AppConfig::default()
        });
        assert_eq!(loaded.fps, FrameRate::Fps120);
    }

    #[test]
    fn native_budget_scales_with_source_dims() {
        let cfg = AppConfig {
            resolution: Resolution::Native,
            fps: FrameRate::Fps60,
            ..AppConfig::default()
        };
        assert_eq!(Resolution::Native.resolved_pixel_count((1920, 1080)), 1920 * 1080);
        assert!(cfg.estimated_clip_mb_for((1280, 720)) < cfg.estimated_clip_mb_for((3840, 2160)));
    }

    #[test]
    fn compress_size_is_clamped() {
        let low = normalize_loaded_config(AppConfig {
            compress_mb: 2,
            ..AppConfig::default()
        });
        assert_eq!(low.compress_mb, 5);

        let high = normalize_loaded_config(AppConfig {
            compress_mb: 9000,
            ..AppConfig::default()
        });
        assert_eq!(high.compress_mb, 1000);
    }

    #[test]
    fn old_and_empty_files_are_understood() {
        let cfg: AppConfig = toml::from_str("").expect("empty toml is a valid config");
        assert_eq!(normalize_loaded_config(cfg), AppConfig::default());
        // Settings there are no more, and one under its old name.
        let old = "ui_style = \"Classic\"\nbuffer_mode = \"LocalDisk\"\naccent_color = \"Coral\"\nmulti_track_audio = true\n";
        let cfg: AppConfig = toml::from_str(old).expect("old settings");
        assert!(cfg.separate_audio_tracks && !normalize_loaded_config(cfg).separate_audio_tracks);
    }
}
