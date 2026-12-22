//! The settings themselves and their defaults.
//!
//! Field names are the keys in the settings file, and their order is the order
//! people see there. New fields need nothing but a default.

use super::paths::default_clips_folder;
use super::{
    AppLanguage, AutoClipMoments, ClipLength, ContainerFormat, EcoMode, EncoderPreference,
    FrameRate, RateControl, Resolution, SharpenLevel, UiSound, VideoCodec,
};
use serde::{Deserialize, Serialize};

/// Rewarp's own application at Discord, shown as "playing" there.
pub const DEFAULT_DISCORD_APP_ID: &str = "1584129210803298368";
pub(super) const DEFAULT_VOICE_APP: &str = "Discord.exe";
pub(super) const DEFAULT_MUSIC_APP: &str = "Spotify.exe";
/// How a hotkey that is not set is written.
const NO_HOTKEY: &str = "None";

/// All settings. Also the form in which the app hands them to the recorder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub clip_length: ClipLength,
    pub resolution: Resolution,
    pub fps: FrameRate,
    pub codec: VideoCodec,
    pub encoder_preference: EncoderPreference,
    pub rate_control: RateControl,
    /// Quality for [`RateControl::Cqp`]; lower looks better.
    pub cqp_qp: u32,
    /// Bitrate for [`RateControl::Cbr`].
    pub bitrate_mbps: u32,
    pub container: ContainerFormat,
    pub game_audio_device: String,
    pub game_audio_volume: u32,
    pub mic_device: String,
    pub mic_enabled: bool,
    pub mic_volume: u32,
    #[serde(alias = "multi_track_audio")]
    pub separate_audio_tracks: bool,
    /// Set once `separate_audio_tracks` has its present meaning. A file without
    /// this key is from before that, so here missing means false.
    #[serde(default)]
    pub audio_tracks_v2_migrated: bool,
    /// Programs whose sound is left out.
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
    /// 0 = no limit.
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
    /// Seconds kept after the key press.
    pub clip_post_buffer_secs: u32,
    pub suppress_recording_close_prompt: bool,
    pub capture_sharpen: SharpenLevel,
    pub auto_switch_to_game: bool,
    pub stretch_clips_16_9: bool,
    /// Measured speed of the encoder; 0 = not measured.
    pub encode_budget_pixels_per_sec: u64,
    /// The card it was measured on, to notice a new one.
    pub encode_budget_gpu: String,
    pub language: AppLanguage,
    pub window_width: Option<i32>,
    pub window_height: Option<i32>,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub last_tab: Option<String>,
    /// Target size when compressing a clip for sharing.
    pub compress_mb: u32,
    /// 0 = pick the best.
    pub compress_height: u32,
    /// 0 = pick the best.
    pub compress_fps: u32,
    pub eco_mode: EcoMode,
    /// The card has proven that it manages H.264 at 120 fps.
    pub h264_120fps_ok: bool,
    /// In the order the user gave them.
    pub library_folders: Vec<String>,
    pub trashed_folders: Vec<TrashedFolder>,
    pub trash_retention_days: u32,
    pub real_files: bool,
    pub auto_backup: bool,
    pub ui_sounds: bool,
    pub ui_sound_volume: u32,
    /// Saved under another name than before on purpose: values under the
    /// former key are to be forgotten in favour of the new default.
    #[serde(rename = "record_countdown")]
    pub record_countdown_secs: u32,
    pub bookmark_lead_secs: u32,
    pub mic_push_to_talk: bool,
    pub hotkey_push_to_talk: String,
    pub mic_noise_reduction: bool,
    pub game_profiles: Vec<GameProfile>,
    /// Empty = the main screen, otherwise a name like `\\.\DISPLAY1`.
    pub desktop_monitor: String,
    pub show_cursor: bool,
    pub only_game_audio: bool,
    /// Sounds the user has turned off one by one.
    pub sounds_off: Vec<UiSound>,
    pub autoplay_clips: bool,
    pub auto_clips: bool,
    pub auto_clips_league: bool,
    pub auto_clips_cs2: bool,
    pub auto_clips_dota2: bool,
    pub auto_clip_moments: AutoClipMoments,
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
            container: ContainerFormat::Mp4,
            game_audio_device: "Default System Output".to_owned(),
            game_audio_volume: 100,
            mic_device: "Default Input Device".to_owned(),
            mic_enabled: true,
            mic_volume: 85,
            separate_audio_tracks: false,
            audio_tracks_v2_migrated: true,
            excluded_apps: Vec::new(),
            voice_comms_app: DEFAULT_VOICE_APP.to_owned(),
            voice_track_enabled: true,
            voice_audio_volume: 100,
            music_app: DEFAULT_MUSIC_APP.to_owned(),
            music_track_enabled: false,
            music_audio_volume: 100,
            hotkey_save_clip: "F8".to_owned(),
            hotkey_toggle_mic: "Ctrl+M".to_owned(),
            hotkey_add_bookmark: "F9".to_owned(),
            hotkey_toggle_recording: "F10".to_owned(),
            hotkey_toggle_replay: NO_HOTKEY.to_owned(),
            hotkey_screenshot: "F7".to_owned(),
            clips_folder: default_clips_folder(),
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
            // What Discord takes without Nitro.
            compress_mb: 20,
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
            record_countdown_secs: 3,
            bookmark_lead_secs: 3,
            mic_push_to_talk: false,
            hotkey_push_to_talk: NO_HOTKEY.to_owned(),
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

/// Settings of the user for one game; `None` = as everywhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub game: String,
    pub clip_length: Option<ClipLength>,
    pub resolution: Option<Resolution>,
    pub fps: Option<FrameRate>,
    /// Seconds kept after the key press.
    pub post_buffer: Option<u32>,
}

/// A deleted library folder that can still be brought back. Library backups
/// hold this too, so its keys must not change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedFolder {
    pub name: String,
    pub clip_ids: Vec<i64>,
    pub deleted_at_unix: i64,
    pub subfolders: Vec<TrashedSubfolder>,
    /// The clips were deleted along with the folder and come back with it.
    #[serde(default)]
    pub with_clips: bool,
}

/// A folder inside a [`TrashedFolder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedSubfolder {
    /// Relative to the deleted folder.
    pub path: String,
    pub clip_ids: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key in file order. A change here is a change of the file format.
    const KEYS: &str = "clip_length resolution fps codec encoder_preference rate_control cqp_qp \
        bitrate_mbps container game_audio_device game_audio_volume mic_device mic_enabled \
        mic_volume separate_audio_tracks audio_tracks_v2_migrated excluded_apps voice_comms_app \
        voice_track_enabled voice_audio_volume music_app music_track_enabled music_audio_volume \
        hotkey_save_clip hotkey_toggle_mic hotkey_add_bookmark hotkey_toggle_recording \
        hotkey_toggle_replay hotkey_screenshot clips_folder max_storage_gb auto_delete_oldest \
        replay_on auto_start_capture start_with_windows close_ui_on_game_launch custom_games \
        ignored_games onboarding_completed discord_rich_presence discord_app_id \
        clip_post_buffer_secs suppress_recording_close_prompt capture_sharpen \
        auto_switch_to_game stretch_clips_16_9 encode_budget_pixels_per_sec encode_budget_gpu \
        language window_width window_height window_x window_y last_tab compress_mb \
        compress_height compress_fps eco_mode h264_120fps_ok library_folders trashed_folders \
        trash_retention_days real_files auto_backup ui_sounds ui_sound_volume record_countdown \
        bookmark_lead_secs mic_push_to_talk hotkey_push_to_talk mic_noise_reduction \
        game_profiles desktop_monitor show_cursor only_game_audio sounds_off autoplay_clips \
        auto_clips auto_clips_league auto_clips_cs2 auto_clips_dota2 auto_clip_moments \
        auto_clip_deaths";

    #[test]
    fn keys_and_their_order_are_fixed() {
        let json = serde_json::to_string_pretty(&AppConfig::default()).unwrap();
        let keys: Vec<&str> = json
            .lines()
            .filter_map(|line| line.strip_prefix("  \"")?.split_once("\":"))
            .map(|(key, _)| key)
            .collect();
        assert_eq!(keys, KEYS.split_whitespace().collect::<Vec<_>>());
    }

    #[test]
    fn values_are_saved_under_their_variant_names() {
        let value = serde_json::to_value(AppConfig {
            clip_length: ClipLength::Custom(90),
            resolution: Resolution::K4,
            language: AppLanguage::Greek,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(value["clip_length"], serde_json::json!({ "Custom": 90 }));
        assert_eq!(value["resolution"], "K4");
        assert_eq!(value["fps"], "Fps60");
        assert_eq!(value["language"], "Greek");
        assert!(value["last_tab"].is_null());
    }
}
