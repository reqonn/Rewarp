//! Video playback for the clip viewer, editor and previews. This file only lists the parts and
//! re-exports the public API; it must not hold logic.
//!
//! Flow: `decoder` (UI handle) -> `worker` (thread) -> `video_reader` + `blitter` (video) and
//! `audio_decode` + `audio_mix` (sound). `scrub`, `stills` and `filmstrip` use the readers directly; `stretch` keeps the pitch at other speeds.

mod audio_decode;
mod audio_mix;
mod blitter;
mod decoder;
mod filmstrip;
mod frame_pool;
mod pixels;
mod reel;
mod scrub;
mod stills;
mod stretch;
mod video_reader;
mod worker;
#[cfg(test)]
mod dev_checks;
#[cfg(test)]
mod tests;

pub(crate) use audio_mix::soft_limit;
pub use audio_decode::{AudioTrackInfo, decode_audio_between, decode_audio_tracks_for_export};
pub use decoder::VideoDecoder;
pub use filmstrip::Filmstrip;
pub(crate) use reel::Reel;
pub use scrub::Scrubber;
pub(crate) use stretch::Stretch;
pub use stills::{decode_poster, extract_mp4_thumbnail_jpg, prewarm_device, prewarm_video};
