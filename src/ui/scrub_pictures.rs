//! The picture shown while dragging or hovering along a clip, for the viewer
//! and the library cards alike: asks the lib's `Scrubber` for frames and keeps
//! the best one as a texture.

use egui::{Context, TextureFilter, TextureHandle, TextureOptions};
use rewarp::library::ClipRecord;
use rewarp::player::Scrubber;

/// Mipmaps keep the small hover card crisp: it shows the full-size picture.
const PICTURE: TextureOptions = TextureOptions { mipmap_mode: Some(TextureFilter::Linear), ..TextureOptions::LINEAR };

pub(crate) struct ScrubPictures {
    engine: Scrubber,
    frame_secs: f32,
    tex: Option<TextureHandle>,
    /// Time of the picture in `tex`, and the time last asked for.
    shown: f32,
    asked: f32,
    size: (u32, u32),
}

impl ScrubPictures {
    /// `size`: the box in pixels the picture is shown in.
    pub(crate) fn open(ctx: &Context, clip: &ClipRecord, size: (u32, u32)) -> Self {
        let path = std::path::Path::new(&clip.file);
        Self {
            engine: Scrubber::open(path, clip.fps, size, ctx.clone()),
            frame_secs: 1.0 / clip.fps.clamp(10, 240) as f32,
            tex: None,
            shown: f32::INFINITY,
            asked: f32::INFINITY,
            size,
        }
    }

    /// Asks for the frame at `t`. True when that is a new wish.
    pub(crate) fn ask(&mut self, ctx: &Context, t: f32) -> bool {
        let new = !((t - self.asked).abs() < self.frame_secs * 0.4);
        if new {
            self.asked = t;
            self.engine.want(t);
        }
        self.refresh(ctx);
        new
    }

    /// Takes a new picture if it is closer to the wanted time than the one
    /// shown, so the image only ever moves towards the pointer.
    pub(crate) fn refresh(&mut self, ctx: &Context) {
        let off = |t: f32| (t - self.asked).abs();
        let now = if self.shown.is_finite() { off(self.shown) } else { f32::INFINITY };
        let Some((t, img)) = self.engine.take().filter(|(t, _)| off(*t) <= now) else { return };
        self.shown = t;
        let data = egui::ImageData::Color(img);
        match &mut self.tex {
            Some(tex) => tex.set(data, PICTURE),
            None => self.tex = Some(ctx.load_texture("scrub_picture", data, PICTURE)),
        }
    }

    /// Shown at another size (window resized, fullscreen).
    pub(crate) fn set_size(&mut self, size: (u32, u32)) {
        if size != self.size {
            self.size = size;
            self.engine.resize(size);
        }
    }

    /// Frees the kept frames until the next wish.
    pub(crate) fn forget(&mut self) {
        self.engine.forget();
    }

    pub(crate) fn asked(&self) -> f32 {
        self.asked
    }

    /// The picture, if it is from within `secs` of the time asked for.
    pub(crate) fn near(&self, secs: f32) -> Option<&TextureHandle> {
        self.tex.as_ref().filter(|_| (self.shown - self.asked).abs() < secs)
    }
}
