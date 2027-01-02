//! Everything the user can set, how it is stored, and what follows from it.
//!
//! Callers only use `config::X`; how the topics are split below is private.

mod app_tracks;
mod one_list;
mod choices;
mod clip_length;
mod encoder_load;
mod former;
mod frame_rate;
mod labels;
mod load;
mod normalize;
mod parse;
mod paths;
mod save;
mod settings;
mod size_estimate;
mod video;
mod views;

pub use app_tracks::{app_name, same_app, AppNames, APP_TRACKS, SOUND_TRACKS};
pub use choices::{AutoKeep, EcoMode, Hotkey, ScreenshotCard, MotionBlur, SnipBar, Theme, UiSound, LIME};
pub use clip_length::ReplayLength;
pub use encoder_load::encoder_keeps_up;
pub use frame_rate::FrameRate;
pub use normalize::{put_right, QP_RANGE};
pub(crate) use paths::is_rewarp;
pub use paths::this_is_rewarp;
pub use settings::{
    AppConfig, AppSettings, AutoClipSettings, AutoMoments, CloudSettings, EncoderSpeed, GameProfile, GameSettings, OwnSound, Hotkeys, LibrarySettings,
    LimitSettings, MicSettings, ProgramSound, ReplaySettings, ScreenshotSettings, SharingSettings, SoundSettings, TrashedFolder, TrashedSubfolder,
    VideoSettings, WindowSettings, DISCORD_APP,
};
pub use video::{
    ContainerFormat, RateControl, Resolution, SharpenLevel, MBPS_RANGE, recommended_mbps,
    VideoCodec, QualityTile,
};
