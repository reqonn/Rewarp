//! Everything the user can set, how it is stored, and what follows from it.
//!
//! Callers only use `config::X`; how the topics are split below is private.

mod app_tracks;
mod one_list;
mod choices;
mod clip_length;
mod encoder_load;
mod former;
mod load;
mod normalize;
mod parse;
mod paths;
mod save;
mod settings;
mod size_estimate;
mod video;
mod views;

pub use app_tracks::{app_name, same_app, AppNames, APP_TRACKS};
pub use choices::{AppLanguage, AutoKeep, EcoMode, Hotkey, ScreenshotCard, SnipBar, UiSound};
pub use clip_length::ClipLength;
pub use encoder_load::fits_encode_budget;
pub use normalize::{normalize_loaded_config, DYNAMIC_DRAG_PX_RANGE, DYNAMIC_DOUBLE_MS_RANGE, QP_RANGE};
pub use settings::{
    AppConfig, AppSettings, AutoClipSettings, AutoMoments, EncoderSpeed, GameProfile, GameSettings, OwnSound, Hotkeys, LibrarySettings,
    LimitSettings, MicSettings, ProgramSound, ReplaySettings, ScreenshotSettings, SharingSettings, SoundSettings, TrashedFolder, TrashedSubfolder,
    VideoSettings, WindowSettings, DEFAULT_DISCORD_APP_ID,
};
pub use video::{
    ContainerFormat, FrameRate, RateControl, Resolution, SharpenLevel, MBPS_RANGE, recommended_mbps,
    VideoCodec, VideoQuality,
};
