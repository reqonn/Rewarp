//! The settings themselves and their defaults, in groups by topic.
//!
//! The groups are the tables of the settings file, and their order is the
//! order people see there. New fields need nothing but a default. How the
//! file looked before there were groups is in `former`.

use super::paths::usual_clips_folder;
use super::{
    ScreenshotCard, SnipBar, AutoKeep, ReplayLength, ContainerFormat, EcoMode,
    FrameRate, Hotkey, RateControl, Resolution, SharpenLevel, MotionBlur, Theme, UiSound, VideoCodec, LIME,
};
use serde::{Deserialize, Serialize};

/// Rewarp's own application at Discord, shown as "playing" there.
pub const DISCORD_APP: &str = "1584129210803298368";
pub(super) const DEFAULT_VOICE_APP: &str = "Discord.exe";
pub(super) const DEFAULT_MUSIC_APP: &str = "Spotify.exe";
/// How a hotkey that is not set is written.
const NO_HOTKEY: &str = "None";

/// Declares a group: every field with its type and what it starts as.
macro_rules! group {
    (
        $(#[$about:meta])*
        $name:ident { $( $(#[$note:meta])* $field:ident: $kind:ty = $start:expr, )* }
    ) => {
        $(#[$about])*
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name { $( $(#[$note])* pub $field: $kind, )* }

        impl Default for $name {
            fn default() -> Self {
                Self { $( $field: $start, )* }
            }
        }
    };
}

group! {
    /// All settings. Also the form in which the app hands them to the recorder.
    AppConfig {
        video: VideoSettings = VideoSettings::default(),
        replay: ReplaySettings = ReplaySettings::default(),
        sound: SoundSettings = SoundSettings::default(),
        keys: Hotkeys = Hotkeys::default(),
        library: LibrarySettings = LibrarySettings::default(),
        games: GameSettings = GameSettings::default(),
        sharing: SharingSettings = SharingSettings::default(),
        screenshots: ScreenshotSettings = ScreenshotSettings::default(),
        cloud: CloudSettings = CloudSettings::default(),
        app: AppSettings = AppSettings::default(),
        limits: LimitSettings = LimitSettings::default(),
        window: WindowSettings = WindowSettings::default(),
        speed: EncoderSpeed = EncoderSpeed::default(),
    }
}

group! {
    /// What the picture of a recording is like.
    VideoSettings {
        resolution: Resolution = Resolution::P1080,
        fps: FrameRate = FrameRate::Fps60,
        /// The user picked size and frame rate, so they are never lowered.
        own_choice: bool = false,
        codec: VideoCodec = VideoCodec::Hevc,
        /// The name of the graphics card that records. Empty = automatic.
        gpu: String = String::new(),
        rate_control: RateControl = RateControl::Cqp,
        /// For [`RateControl::Cqp`]; lower looks better.
        quality: u32 = 19,
        /// For [`RateControl::Vbr`] and `Cbr`.
        mbps: u32 = 30,
        /// For [`RateControl::Vbr`].
        max_mbps: u32 = 60,
        container: ContainerFormat = ContainerFormat::Mp4,
        sharpen: SharpenLevel = SharpenLevel::Off,
        eco: EcoMode = EcoMode::Auto,
        /// Stretches other shapes to 16:9.
        fill_wide: bool = false,
        pointer: bool = true,
        /// Empty = the main screen, otherwise a name like `\\.\DISPLAY1`.
        screen: String = String::new(),
    }
}

group! {
    /// When something is recorded, and how much of it is kept.
    ReplaySettings {
        on: bool = true,
        /// Switched off by hand, so it stays off after the next start, too.
        /// Before 2.6.0 this was not noted and the desktop switched it on.
        kept_off: bool = false,
        /// Says so when a game starts while the replay is off.
        remind: bool = true,
        /// Says so when the hotkey turns the replay on or off.
        say_switched: bool = true,
        /// Shows a clip or recording that was saved.
        say_saved: bool = true,
        length: ReplayLength = ReplayLength::Sec30,
        /// Seconds kept after the key press.
        after_secs: u32 = 0,
        /// A clip begins where the last one ends, if that is still in the replay.
        no_overlap: bool = false,
        /// The desktop too, while no game runs.
        desktop: bool = false,
        follow_games: bool = false,
        bookmark_lead_secs: u32 = 3,
        /// Before a full recording starts.
        countdown_secs: u32 = 3,
    }
}

group! {
    SoundSettings {
        output: String = "Default System Output".to_owned(),
        output_volume: u32 = 100,
        separate_tracks: bool = false,
        /// The program that is being played.
        game: bool = true,
        /// Nothing but the game, the microphone and the programs below.
        only_game: bool = false,
        /// How loud all else is, while it is recorded.
        rest_volume: u32 = 100,
        /// Programs whose sound is left out.
        left_out: Vec<String> = Vec::new(),
        mic: MicSettings = MicSettings::default(),
        // The programs with a volume and a track of their own, see `app_tracks`. The first two
        // were for chat and music only and keep the names they had then.
        voice: ProgramSound = ProgramSound { app: DEFAULT_VOICE_APP.to_owned(), on: true, volume: 100 },
        music: ProgramSound = ProgramSound { app: DEFAULT_MUSIC_APP.to_owned(), on: false, volume: 100 },
        third: ProgramSound = ProgramSound::default(),
        fourth: ProgramSound = ProgramSound::default(),
    }
}

group! {
    MicSettings {
        device: String = "Default Input Device".to_owned(),
        on: bool = true,
        /// Says so when the hotkey turns it on or off.
        say_switched: bool = true,
        volume: u32 = 85,
        push_to_talk: bool = false,
        noise_reduction: bool = false,
    }
}

group! {
    /// A program whose sound gets a track of its own.
    ProgramSound {
        app: String = String::new(),
        on: bool = false,
        volume: u32 = 100,
    }
}

group! {
    Hotkeys {
        save_clip: String = "F8".to_owned(),
        bookmark: String = "F9".to_owned(),
        record: String = "F10".to_owned(),
        screenshot: String = "F7".to_owned(),
        quick_screenshot: String = "Ctrl+F7".to_owned(),
        mic: String = "Ctrl+M".to_owned(),
        replay: String = NO_HOTKEY.to_owned(),
        talk: String = NO_HOTKEY.to_owned(),
    }
}

impl std::ops::Index<Hotkey> for Hotkeys {
    type Output = String;

    fn index(&self, what: Hotkey) -> &String {
        match what {
            Hotkey::SaveClip => &self.save_clip,
            Hotkey::Replay => &self.replay,
            Hotkey::Record => &self.record,
            Hotkey::Bookmark => &self.bookmark,
            Hotkey::Microphone => &self.mic,
            Hotkey::Screenshot => &self.screenshot,
            Hotkey::QuickScreenshot => &self.quick_screenshot,
            Hotkey::PushToTalk => &self.talk,
        }
    }
}

impl Hotkeys {
    pub fn set(&mut self, what: Hotkey, keys: String) {
        let place = match what {
            Hotkey::SaveClip => &mut self.save_clip,
            Hotkey::Replay => &mut self.replay,
            Hotkey::Record => &mut self.record,
            Hotkey::Bookmark => &mut self.bookmark,
            Hotkey::Microphone => &mut self.mic,
            Hotkey::Screenshot => &mut self.screenshot,
            Hotkey::QuickScreenshot => &mut self.quick_screenshot,
            Hotkey::PushToTalk => &mut self.talk,
        };
        *place = keys;
    }
}

group! {
    /// Where clips are and how long they stay.
    LibrarySettings {
        folder: String = usual_clips_folder(),
        /// 0 = no limit.
        limit_gb: u32 = 50,
        delete_oldest: bool = false,
        trash_days: u32 = 5,
        /// Every game has a folder on the disk; else all clips are in one.
        by_game: bool = true,
        /// Folders of the library are folders on the drive too. Then those of
        /// the games are not used.
        real_files: bool = false,
        backups: bool = true,
        /// In the order the user gave them.
        folders: Vec<String> = Vec::new(),
        trashed: Vec<TrashedFolder> = Vec::new(),
    }
}

group! {
    GameSettings {
        added: Vec<String> = Vec::new(),
        ignored: Vec<String> = Vec::new(),
        auto: AutoClipSettings = AutoClipSettings::default(),
        profiles: Vec<GameProfile> = Vec::new(),
    }
}

group! {
    /// Clips that make themselves.
    AutoClipSettings {
        on: bool = false,
        league: bool = true,
        cs2: bool = true,
        dota2: bool = true,
        /// Other games: goes by the words in the recorded picture.
        words: bool = true,
        keep: AutoKeep = AutoKeep::Clips,
        moments: AutoMoments = AutoMoments::default(),
    }
}

group! {
    /// What is worth a clip, or a mark in the recording of a match.
    AutoMoments {
        kills: bool = true,
        /// Two to four in a row.
        multikills: bool = true,
        /// The whole team, or five in a row.
        aces: bool = true,
        rounds: bool = false,
        /// Matches won, and goals.
        wins: bool = true,
        deaths: bool = false,
    }
}

group! {
    /// Making a clip smaller for others. 0 = pick the best.
    SharingSettings {
        // What Discord takes without Nitro.
        mb: u32 = 20,
        height: u32 = 0,
        fps: u32 = 0,
    }
}

group! {
    /// The user's own cloud storage. Its secret key is not here, see
    /// `cloud::secret`.
    CloudSettings {
        address: String = String::new(),
        /// The storage said so. Empty = goes by the address.
        region: String = String::new(),
        /// Empty = no storage is connected.
        bucket: String = String::new(),
        key_id: String = String::new(),
        /// In the bucket.
        folder: String = "Rewarp".to_owned(),
        /// Where everybody can open its files, if anywhere.
        public_address: String = String::new(),
        /// Clips from this moment on go there by themselves. 0 = none.
        new_clips_from: i64 = 0,
    }
}

impl CloudSettings {
    pub fn is_connected(&self) -> bool {
        !self.bucket.is_empty()
    }
}

group! {
    AppSettings {
        close_for_games: bool = false,
        /// The first run is over.
        welcomed: bool = false,
        /// Closing the window during a recording needs no explanation any more.
        close_without_notice: bool = false,
        autoplay: bool = true,
        /// How clips look in the player, and what is made of them there. The
        /// clips themselves stay as they were recorded.
        motion_blur: MotionBlur = MotionBlur::Off,
        theme: Theme = Theme::Black,
        /// The color of `Theme::Custom`.
        own_theme: [u8; 3] = [250, 150, 70],
        /// Of switches that are on, ticks and the main button: red, green, blue.
        accent: [u8; 3] = LIME,
        sounds: bool = true,
        sound_volume: u32 = 100,
        /// Sounds the user has turned off one by one.
        sounds_off: Vec<UiSound> = Vec::new(),
        /// Sounds of the user in place of ours.
        own_sounds: Vec<OwnSound> = Vec::new(),
        discord: bool = true,
        discord_id: String = DISCORD_APP.to_owned(),
    }
}

impl AppSettings {
    pub fn theme_color(&self) -> [u8; 3] {
        self.theme.color().unwrap_or(self.own_theme)
    }
}

group! {
    /// How much of the PC Rewarp may use.
    LimitSettings {
        /// Megabytes of memory for the replay; the rest is on the drive.
        /// 0 = goes by the PC.
        replay_mb: u32 = 0,
        /// Megabytes for the pictures the editors keep ready. 0 = goes by the PC.
        editing_mb: u32 = 0,
        /// Of the processor, for the window: editing, exports and previews.
        cpu_percent: u32 = 100,
    }
}

group! {
    ScreenshotSettings {
        bar: SnipBar = SnipBar::Full,
        card: ScreenshotCard = ScreenshotCard::Picture,
        card_secs: u32 = 5,
        copy: bool = true,
        /// When off, the picture is only kept once it is opened.
        save: bool = true,
        /// Opens the editor right away instead of the card.
        edit: bool = false,
        pointer: bool = false,
    }
}

group! {
    /// How the window was left. Size and corner are those of the normal
    /// window, which a maximized one goes back to.
    WindowSettings {
        width: Option<i32> = None,
        height: Option<i32> = None,
        x: Option<i32> = None,
        y: Option<i32> = None,
        /// Not in files from before 2.5.6.
        maximized: Option<bool> = None,
        fullscreen: bool = false,
        page: Option<String> = None,
    }
}

group! {
    /// What a test found out about the encoder.
    EncoderSpeed {
        /// 0 = not measured.
        pixels_per_sec: u64 = 0,
        /// The card it was measured on, to notice a new one.
        measured_on: String = String::new(),
        /// It has proven that it manages H.264 at 120 fps.
        h264_at_120: bool = false,
    }
}

/// A sound the user chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSound {
    pub sound: UiSound,
    /// What its file was called.
    pub name: String,
    /// Our copy, in the folder `sounds` beside the settings.
    pub file: String,
}

/// Settings of the user for one game; `None` = as everywhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub game: String,
    pub clip_length: Option<ReplayLength>,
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

    #[test]
    fn values_are_saved_under_their_variant_names() {
        let mut cfg = AppConfig::default();
        cfg.replay.length = ReplayLength::Custom(90);
        cfg.video.resolution = Resolution::K4;
        cfg.screenshots.card = ScreenshotCard::Minimal;
        let value = serde_json::to_value(cfg).unwrap();
        assert_eq!(value["replay"]["length"], serde_json::json!({ "Custom": 90 }));
        assert_eq!(value["video"]["resolution"], "K4");
        assert_eq!(value["video"]["fps"], "Fps60");
        assert_eq!(value["screenshots"]["card"], "Minimal");
        assert!(value["window"]["page"].is_null());
    }
}
