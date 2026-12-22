//! Settings seen from one angle: for one game, after a reset, or as text.

use super::{AppConfig, GameProfile};

const SECS_PER_DAY: i64 = 86_400;

impl AppConfig {
    /// The user's own settings for a game, if there are any.
    pub fn profile(&self, game: &str) -> Option<&GameProfile> {
        self.game_profiles
            .iter()
            .find(|profile| profile.game.eq_ignore_ascii_case(game))
    }

    /// The settings to use while this game runs.
    pub fn for_game(&self, game: Option<&str>) -> Self {
        let mut cfg = self.clone();
        if let Some(own) = game.and_then(|name| self.profile(name)) {
            cfg.clip_length = own.clip_length.unwrap_or(cfg.clip_length);
            cfg.resolution = own.resolution.unwrap_or(cfg.resolution);
            cfg.fps = own.fps.unwrap_or(cfg.fps);
            cfg.clip_post_buffer_secs = own.post_buffer.unwrap_or(cfg.clip_post_buffer_secs);
        }
        cfg
    }

    /// Back to the defaults, except for what is not a matter of taste: where
    /// the clips are, how the library is arranged, what was measured on this
    /// PC, the window, and what Windows itself has been told.
    pub fn reset(&self) -> Self {
        let kept = self.clone();
        Self {
            clips_folder: kept.clips_folder,
            library_folders: kept.library_folders,
            trashed_folders: kept.trashed_folders,
            real_files: kept.real_files,
            onboarding_completed: kept.onboarding_completed,
            language: kept.language,
            window_width: kept.window_width,
            window_height: kept.window_height,
            window_x: kept.window_x,
            window_y: kept.window_y,
            last_tab: kept.last_tab,
            encode_budget_pixels_per_sec: kept.encode_budget_pixels_per_sec,
            encode_budget_gpu: kept.encode_budget_gpu,
            h264_120fps_ok: kept.h264_120fps_ok,
            start_with_windows: kept.start_with_windows,
            audio_tracks_v2_migrated: kept.audio_tracks_v2_migrated,
            replay_on: kept.replay_on,
            ..Self::default()
        }
    }

    /// How long deleted clips stay in the trash. At least a day, so a typo in
    /// the file cannot empty it at once.
    pub fn trash_retention_secs(&self) -> i64 {
        i64::from(self.trash_retention_days.clamp(1, 90)) * SECS_PER_DAY
    }

    pub fn top_bar_quality_label(&self) -> String {
        format!("{} {}", self.resolution.label(), self.fps.compact_label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppLanguage, ClipLength, FrameRate, Resolution};

    #[test]
    fn a_profile_replaces_only_what_it_sets() {
        let cfg = AppConfig {
            game_profiles: vec![GameProfile {
                game: "Valorant".into(),
                clip_length: Some(ClipLength::Min2),
                post_buffer: Some(10),
                ..Default::default()
            }],
            ..Default::default()
        };
        let own = cfg.for_game(Some("valorant"));
        assert_eq!(own.clip_length, ClipLength::Min2);
        assert_eq!(own.clip_post_buffer_secs, 10);
        assert_eq!((own.resolution, own.fps), (cfg.resolution, cfg.fps));
        assert_eq!(cfg.for_game(None), cfg);
        assert_eq!(cfg.for_game(Some("Dota 2")), cfg);
    }

    #[test]
    fn reset_keeps_the_library_and_the_pc() {
        let kept = AppConfig {
            clips_folder: r"D:\Clips".into(),
            library_folders: vec!["Best".into()],
            real_files: true,
            onboarding_completed: true,
            language: AppLanguage::Greek,
            window_width: Some(900),
            window_height: Some(600),
            window_x: Some(-5),
            window_y: Some(7),
            last_tab: Some("Library".into()),
            encode_budget_pixels_per_sec: 5,
            encode_budget_gpu: "GPU".into(),
            h264_120fps_ok: true,
            start_with_windows: true,
            audio_tracks_v2_migrated: false,
            replay_on: false,
            ..Default::default()
        };
        let changed = AppConfig {
            game_profiles: vec![GameProfile::default()],
            custom_games: vec!["x.exe".into()],
            hotkey_save_clip: "F1".into(),
            max_storage_gb: 0,
            ..kept.clone()
        };
        assert_eq!(changed.reset(), kept);
    }

    #[test]
    fn trash_is_kept_between_one_and_ninety_days() {
        for (days, secs) in [(5, 432_000), (0, 86_400), (400, 7_776_000)] {
            let cfg = AppConfig {
                trash_retention_days: days,
                ..Default::default()
            };
            assert_eq!(cfg.trash_retention_secs(), secs);
        }
    }

    #[test]
    fn the_top_bar_names_size_and_frame_rate() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.top_bar_quality_label(), "1080p 60fps");
        cfg.resolution = Resolution::Native;
        cfg.fps = FrameRate::Fps120;
        assert_eq!(cfg.top_bar_quality_label(), "Native 120fps");
    }
}
