//! Settings seen from one angle: for one game, after a reset, or as text.

use crate::library::Layout;

use super::{AppConfig, GameProfile, LibrarySettings, ReplaySettings};

const SECS_PER_DAY: i64 = 86_400;

impl LibrarySettings {
    pub fn layout(&self) -> Layout {
        match (self.real_files, self.by_game) {
            (true, _) => Layout::AsInApp,
            (_, true) => Layout::ByGame,
            _ => Layout::Together,
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.real_files = layout == Layout::AsInApp;
        self.by_game = layout == Layout::ByGame;
    }
}

impl ReplaySettings {
    pub fn switch(&mut self, on: bool) {
        (self.on, self.kept_off) = (on, !on);
    }

    pub fn switch_like(&mut self, other: &Self) {
        (self.on, self.kept_off) = (other.on, other.kept_off);
    }

    /// When the recorder starts. The desktop is recorded from then on, unless
    /// that was switched off.
    pub fn begin(&mut self) {
        self.on |= self.desktop && !self.kept_off;
    }
}

impl AppConfig {
    /// The user's own settings for a game, if there are any.
    pub fn profile(&self, game: &str) -> Option<&GameProfile> {
        self.games.profiles
            .iter()
            .find(|profile| profile.game.eq_ignore_ascii_case(game))
    }

    /// The settings to use while this game runs.
    pub fn for_game(&self, game: Option<&str>) -> Self {
        let mut cfg = self.clone();
        if let Some(own) = game.and_then(|name| self.profile(name)) {
            cfg.replay.length = own.clip_length.unwrap_or(cfg.replay.length);
            cfg.video.set_size(own.resolution.unwrap_or(cfg.video.resolution), own.fps.unwrap_or(cfg.video.fps));
            cfg.video.own_choice |= own.resolution.is_some() || own.fps.is_some();
            cfg.replay.after_secs = own.post_buffer.unwrap_or(cfg.replay.after_secs);
        }
        cfg
    }

    /// Back to the defaults, except for what is not a matter of taste: where
    /// the clips are, how the library is arranged, the cloud storage, what was
    /// measured on this PC, the window, and what Windows itself has been told.
    pub fn reset(&self) -> Self {
        let kept = self.clone();
        let mut fresh = Self { window: kept.window, speed: kept.speed, ..Self::default() };
        fresh.library.folder = kept.library.folder;
        fresh.library.folders = kept.library.folders;
        fresh.library.trashed = kept.library.trashed;
        fresh.library.real_files = kept.library.real_files;
        fresh.library.by_game = kept.library.by_game;
        // Fewer days would delete clips at once that are in the Trash now.
        fresh.library.trash_days = fresh.library.trash_days.max(kept.library.trash_days);
        fresh.app.welcomed = kept.app.welcomed;
        fresh.replay.switch_like(&kept.replay);
        fresh.cloud = super::CloudSettings { new_clips_from: 0, ..kept.cloud };
        fresh
    }

    /// How long deleted clips stay in the trash. At least a day, so a typo in
    /// the file cannot empty it at once.
    pub fn trash_retention_secs(&self) -> i64 {
        i64::from(self.library.trash_days.clamp(1, 90)) * SECS_PER_DAY
    }

    pub fn quality_in_top_bar(&self) -> String {
        format!("{} {}", self.video.resolution.label(), self.video.fps.tight_label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ReplayLength, FrameRate, Resolution};

    #[test]
    fn a_replay_switched_off_stays_off() {
        let started = |replay: &ReplaySettings| {
            let mut replay = replay.clone();
            replay.begin();
            replay.on
        };
        for desktop in [false, true] {
            let mut replay = ReplaySettings { desktop, ..Default::default() };
            assert!(started(&replay));
            replay.switch(false);
            assert!(!started(&replay));
            replay.switch(true);
            assert!(started(&replay));
            // As versions before 2.6.0 left it.
            let former = ReplaySettings { desktop, on: false, ..Default::default() };
            assert_eq!(started(&former), desktop);
        }
    }

    #[test]
    fn a_profile_replaces_only_what_it_sets() {
        let cfg = AppConfig { games: crate::config::GameSettings { profiles: vec![GameProfile {
                game: "Valorant".into(),
                clip_length: Some(ReplayLength::Min2),
                post_buffer: Some(10),
                ..Default::default()
            }], ..Default::default() }, ..Default::default() };
        let own = cfg.for_game(Some("valorant"));
        assert_eq!(own.replay.length, ReplayLength::Min2);
        assert_eq!(own.replay.after_secs, 10);
        assert_eq!((own.video.resolution, own.video.fps), (cfg.video.resolution, cfg.video.fps));
        assert_eq!(cfg.for_game(None), cfg);
        assert_eq!(cfg.for_game(Some("Dota 2")), cfg);
    }

    #[test]
    fn reset_keeps_the_library_and_the_pc() {
        let kept = AppConfig {
            library: crate::config::LibrarySettings {
                folder: r"D:\Clips".into(),
                folders: vec!["Best".into()],
                real_files: true,
                ..Default::default()
            },
            app: crate::config::AppSettings {
                welcomed: true,
                ..Default::default()
            },
            window: crate::config::WindowSettings {
                width: Some(900),
                height: Some(600),
                x: Some(-5),
                y: Some(7),
                maximized: Some(true),
                fullscreen: true,
                page: Some("Library".into()),
            },
            speed: crate::config::EncoderSpeed { pixels_per_sec: 5, measured_on: "GPU".into(), h264_at_120: true },
            replay: crate::config::ReplaySettings { on: false, ..Default::default() },
            cloud: crate::config::CloudSettings { bucket: "clips".into(), key_id: "AK".into(), ..Default::default() },
            ..Default::default()
        };
        let changed = AppConfig {
            games: crate::config::GameSettings {
                profiles: vec![GameProfile::default()],
                added: vec!["x.exe".into()],
                ..kept.games.clone()
            },
            keys: crate::config::Hotkeys { save_clip: "F1".into(), ..kept.keys.clone() },
            library: crate::config::LibrarySettings { limit_gb: 0, ..kept.library.clone() },
            cloud: crate::config::CloudSettings { new_clips_from: 5, ..kept.cloud.clone() },
            ..kept.clone()
        };
        assert_eq!(changed.reset(), kept);
    }

    #[test]
    fn a_reset_deletes_nothing_from_the_trash() {
        for (days, after) in [(1, 5), (5, 5), (30, 30)] {
            let library = crate::config::LibrarySettings { trash_days: days, ..Default::default() };
            let cfg = AppConfig { library, ..Default::default() };
            assert_eq!(cfg.reset().library.trash_days, after);
        }
    }

    #[test]
    fn trash_is_kept_between_one_and_ninety_days() {
        for (days, secs) in [(5, 432_000), (0, 86_400), (400, 7_776_000)] {
            let cfg = AppConfig {
                library: crate::config::LibrarySettings { trash_days: days, ..Default::default() },
                ..Default::default()
            };
            assert_eq!(cfg.trash_retention_secs(), secs);
        }
    }

    #[test]
    fn the_top_bar_names_size_and_frame_rate() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.quality_in_top_bar(), "1080p 60fps");
        cfg.video.resolution = Resolution::Native;
        cfg.video.fps = FrameRate::Fps120;
        assert_eq!(cfg.quality_in_top_bar(), "Native 120fps");
    }
}
