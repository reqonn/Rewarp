//! The video editor's engine: the project (`model`), its sound (`mix`), its
//! titles (`titles`), colours (`look`), the live preview (`preview`, fed by
//! `player::Reel`) and the finished file (`render`, frame by frame in `canvas`,
//! out of `transcoder::film`). Preview and file use the same layout, sound and
//! titles, so what you see is what you get. No UI code in here.

mod canvas;
pub mod hide;
pub mod look;
pub mod media;
pub mod memory;
mod mix;
pub mod model;
mod preview;
pub mod render;
pub mod titles;
mod turn;

#[cfg(test)]
mod saved_tests;
#[cfg(test)]
mod tests;

pub use mix::Mixer;
pub use canvas::{soften, BLUR_CALM, BLUR_LIGHT, BLUR_MOST, BLUR_W};
pub use model::{Edges, Hides, History, Layer, Lettering, Look, Media, Music, Part, Project, Shape, Title, TitleStyle};
pub use preview::{Preview, Shot, MAIN};
