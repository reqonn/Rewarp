//! The pictures behind the trim strip: loaded once per clip, painted edge to
//! edge over the clip's full length.

use super::*;
use rewarp::player::Filmstrip;

/// Pictures per clip, and how wide each is decoded.
const COUNT: usize = 18;
const PICTURE_W: u32 = 192;

#[derive(Default)]
pub(crate) struct FilmCache {
    clip_id: Option<i64>,
    loader: Option<Filmstrip>,
    /// Each picture and when it arrived (they fade in).
    pictures: Vec<Option<(egui::TextureHandle, f64)>>,
}

impl FilmCache {
    /// Starts loading for a newly opened clip and takes in finished pictures.
    pub(super) fn update(&mut self, f: &ViewerFrame) {
        let ViewerFrame { ctx, clip, dur, .. } = *f;
        if self.clip_id != Some(clip.id) {
            self.clip_id = Some(clip.id);
            self.pictures = vec![None; COUNT];
            self.loader = Some(Filmstrip::open(std::path::Path::new(&clip.file), dur, COUNT, PICTURE_W, ctx.clone()));
        }
        while let Some((i, img)) = self.loader.as_ref().and_then(Filmstrip::take) {
            self.pictures[i] = Some((ctx.load_texture(format!("film_{i}"), img, TextureOptions::LINEAR), f.now_secs));
        }
        if self.pictures.iter().all(Option::is_some) {
            self.loader = None;
        }
    }

    /// Frees everything (the viewer closed or the clip's file is changing).
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Paints the strip into `rect`. Pictures that are still loading show the
    /// clip's thumbnail (`base`), dimmed, so the strip is never empty.
    pub(super) fn paint(&self, p: &egui::Painter, rect: Rect, base: Option<&egui::TextureHandle>, now: f64) {
        const FADE_SECS: f64 = 0.15;
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        let first = self.pictures.iter().flatten().next().map(|(t, _)| t).or(base);
        let Some(size) = first.map(|t| t.size_vec2()) else { return };
        let want_w = rect.height() * size.x / size.y.max(1.0);
        let tiles = (rect.width() / want_w.max(8.0)).ceil().max(1.0);
        let w = rect.width() / tiles;
        // A little is cropped at the sides so the tiles meet exactly.
        let crop = (1.0 - w / want_w).max(0.0) / 2.0;
        let uv = Rect::from_min_max(Pos2::new(crop, 0.0), Pos2::new(1.0 - crop, 1.0));
        for k in 0..tiles as usize {
            let r = Rect::from_min_size(Pos2::new(rect.left() + k as f32 * w, rect.top()), Vec2::new(w + 0.5, rect.height()));
            let i = ((k as f32 + 0.5) / tiles * COUNT as f32) as usize;
            let picture = self.pictures.get(i).and_then(Option::as_ref);
            let shown = picture.map_or(0.0, |(_, at)| ((now - at) / FADE_SECS).clamp(0.0, 1.0)) as f32;
            if shown < 1.0 {
                if let Some(t) = base {
                    p.image(t.id(), r, uv, Color32::from_gray(90));
                }
                if picture.is_some() {
                    p.ctx().request_repaint();
                }
            }
            if let Some((t, _)) = picture {
                p.image(t.id(), r, uv, Color32::WHITE.gamma_multiply(shown));
            }
        }
    }
}
