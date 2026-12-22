//! Sharp stills of clips for Home, made on background threads.

use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage, Context, Id, Pos2, Rect, TextureHandle, TextureOptions};
use rewarp::library::ClipRecord;

#[derive(Clone)]
enum Still {
    Loading(Arc<Mutex<Option<ColorImage>>>),
    Ready(TextureHandle),
    None,
}

/// A picture made once by `load` on a background thread. `Err(true)` while it
/// is being made, `Err(false)` when there is none.
fn still(ctx: &Context, id: Id, load: impl FnOnce() -> Option<ColorImage> + Send + 'static) -> Result<TextureHandle, bool> {
    match ctx.data(|d| d.get_temp::<Still>(id)) {
        Some(Still::Ready(t)) => Ok(t),
        Some(Still::None) => Err(false),
        Some(Still::Loading(slot)) => {
            let Some(img) = slot.lock().ok().and_then(|mut g| g.take()) else { return Err(true) };
            if img.size[0] == 0 {
                ctx.data_mut(|d| d.insert_temp(id, Still::None));
                return Err(false);
            }
            crate::dev::boot_mark("sharp picture");
            let tex = ctx.load_texture("home_still", img, TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, Still::Ready(tex.clone())));
            Ok(tex)
        }
        None => {
            let slot: Arc<Mutex<Option<ColorImage>>> = Arc::default();
            ctx.data_mut(|d| d.insert_temp(id, Still::Loading(slot.clone())));
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let img = load().unwrap_or_else(|| ColorImage::new([0, 0], Color32::BLACK));
                if let Ok(mut g) = slot.lock() {
                    *g = Some(img);
                }
                ctx.request_repaint();
            });
            Err(true)
        }
    }
}

/// A sharp still of a clip (the library's thumbnail is too small for a big
/// tile and looks blurry).
pub(super) fn of_clip(ctx: &Context, clip: &ClipRecord, want_w: u32) -> Option<TextureHandle> {
    let (path, at) = (clip.file.clone(), still_at(clip));
    let last = Id::new(("home_poster_last", clip.id));
    match still(ctx, Id::new(("home_poster", clip.id, want_w / 256)), move || rewarp::player::decode_poster(Path::new(&path), want_w, at)) {
        Ok(t) => {
            ctx.data_mut(|d| {
                d.insert_temp(last, t.clone());
                // Other sizes of it are not needed any more.
                for other in (0..12).filter(|n| *n != want_w / 256) {
                    d.remove::<Still>(Id::new(("home_poster", clip.id, other)));
                }
            });
            Some(t)
        }
        // The window changed size: the picture so far stays until the new one is there.
        Err(_) => ctx.data(|d| d.get_temp(last)),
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
