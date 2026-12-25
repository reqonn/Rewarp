//! The sharp still of the latest clip for Home, made on a background thread.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use egui::{ColorImage, Context, Pos2, Rect, TextureHandle, TextureOptions};
use rewarp::library::ClipRecord;

/// The clip, how large its file is (another one after a cut), and the size of
/// the picture in steps.
type Key = (i64, u64, u32);

/// One picture, and only one: that of the clip before goes when another clip
/// is the latest.
#[derive(Default)]
pub(super) struct Poster {
    key: Option<Key>,
    loading: Option<Receiver<Option<ColorImage>>>,
    picture: Option<TextureHandle>,
}

impl Poster {
    /// A sharp still of a clip (the library's thumbnail is too small for a big
    /// tile and looks blurry). `None` until there is one.
    pub(super) fn of_clip(&mut self, ctx: &Context, clip: &ClipRecord, want_w: u32) -> Option<TextureHandle> {
        let key = (clip.id, clip.bytes, want_w / 256);
        if self.key != Some(key) {
            let (path, at) = (clip.file.clone(), still_at(clip));
            self.load(ctx, key, move || rewarp::player::decode_poster(Path::new(&path), want_w, at));
        }
        self.take(ctx)
    }

    fn load(&mut self, ctx: &Context, key: Key, make: impl FnOnce() -> Option<ColorImage> + Send + 'static) {
        // The window changed size: the picture so far stays until the new one is there.
        if self.key.is_some_and(|before| before.0 != key.0) {
            self.picture = None;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Nobody listens any more when another one is wanted.
            let _ = tx.send(make());
            ctx.request_repaint();
        });
        (self.key, self.loading) = (Some(key), Some(rx));
    }

    fn take(&mut self, ctx: &Context) -> Option<TextureHandle> {
        match self.loading.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(made) => {
                self.loading = None;
                if let Ok(Some(picture)) = made {
                    crate::dev::boot_mark("sharp picture");
                    self.picture = Some(ctx.load_texture("home_still", picture, TextureOptions::LINEAR));
                }
            }
        }
        self.picture.clone()
    }
}

fn still_at(clip: &ClipRecord) -> f32 {
    (clip.secs * 0.25).clamp(0.0, 3.0)
}

/// The part of a picture that fills `rect` without squeezing it.
pub(super) fn fill_uv(size: egui::Vec2, rect: Rect) -> Rect {
    let (own, want) = (size.x.max(1.0) / size.y.max(1.0), rect.width() / rect.height().max(1.0));
    let (w, h) = if want >= own { (1.0, own / want) } else { (want / own, 1.0) };
    Rect::from_center_size(Pos2::new(0.5, 0.5), egui::Vec2::new(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_picture_is_kept() {
        let ctx = Context::default();
        let mut poster = Poster::default();
        let mut show = |key: Key| {
            poster.load(&ctx, key, || Some(ColorImage::new([4, 2], egui::Color32::WHITE)));
            while poster.loading.is_some() {
                std::thread::yield_now();
                poster.take(&ctx);
            }
            assert!(poster.picture.is_some());
        };
        show((1, 10, 4));
        show((1, 10, 7));
        for id in 2..20 {
            show((id, 10, 7));
        }
        let textures = ctx.tex_manager().read().num_allocated();
        assert!(textures <= 2, "{textures} pictures");

        // One that cannot be made is asked for once, and shows nothing.
        poster.load(&ctx, (30, 10, 7), || None);
        while poster.loading.is_some() {
            poster.take(&ctx);
        }
        assert!(poster.picture.is_none() && poster.key == Some((30, 10, 7)));
    }
}
