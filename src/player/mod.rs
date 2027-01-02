//! Video playback for the clip viewer, editor and previews. This file only lists the parts and
//! re-exports the public API; it must not hold logic.
//!
//! Flow: `decoder` (UI handle) -> `worker` (thread) -> `video_reader` + `blitter` (video) and
//! `audio_decode` + `audio_mix` (sound). `scrub`, `stills` and `filmstrip` use the readers directly; `stretch` keeps the pitch at other speeds.

mod audio_decode;
mod audio_mix;
mod blitter;
mod card;
mod decoder;
mod effort;
mod fault;
mod filmstrip;
mod frame_pool;
mod pixels;
mod processor;
mod reel;
mod room;
mod scrub;
mod stills;
mod stretch;
mod video_reader;
mod worker;
#[cfg(test)]
mod dev_checks;
#[cfg(test)]
mod odd_files_test;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turned_test;

pub use audio_decode::{TrackName, TrackSound, whole_sound};
pub use decoder::ClipPlayer;
pub use fault::{find_fault, Fault};
pub use filmstrip::Filmstrip;
pub use frame_pool::{free_frames, kept_frames_mb, recycle};
pub use effort::BlurTurnedOn;
pub(crate) use effort::Effort;
pub(crate) use reel::{Job, Reel};
pub use room::open_videos;
pub use scrub::{Scrubber, frame_secs};
pub(crate) use stretch::Stretch;
pub use stills::{decode_poster, prewarm_device, prewarm_video, save_clip_picture};
pub use worker::BlurState;
