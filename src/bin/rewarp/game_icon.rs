//! A game's icon, shrunk to the exact number of pixels it is drawn with.
//! The graphics card only looks at a few pixels of a picture it shrinks a
//! lot, so thin lines (the frame of Valorant's icon) came and went.

use egui::{Color32, ColorImage, TextureHandle, TextureOptions};

pub struct GameIcon {
    art: ColorImage,
    sizes: Vec<(usize, TextureHandle)>,
}

/// Sizes kept per icon: every place that shows one uses one or two.
const KEEP: usize = 12;

impl GameIcon {
    pub fn new(art: &ColorImage) -> Self {
        Self { art: without_margin(art), sizes: Vec::new() }
    }

    /// The icon for a square of `px` screen pixels.
    pub fn at(&mut self, ctx: &egui::Context, px: usize) -> TextureHandle {
        let px = px.clamp(1, self.art.size[0]);
        if let Some(known) = self.sizes.iter().find(|k| k.0 == px) {
            return known.1.clone();
        }
        if self.sizes.len() >= KEEP {
            drop(self.sizes.remove(0));
        }
        let tex = ctx.load_texture("game_icon", shrink(&self.art, px), TextureOptions::LINEAR);
        self.sizes.push((px, tex.clone()));
        tex
    }
}

/// The smallest centred square that holds everything visible.
fn without_margin(img: &ColorImage) -> ColorImage {
    let [w, h] = img.size;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (i, _) in img.pixels.iter().enumerate().filter(|(_, p)| p.a() > 24) {
        let (x, y) = (i % w, i / w);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    if x1 <= x0 || y1 <= y0 {
        (x0, y0, x1, y1) = (0, 0, w, h);
    }
    let side = (x1 - x0).max(y1 - y0).max(1);
    let (dx, dy) = ((side - (x1 - x0)) / 2, (side - (y1 - y0)) / 2);
    let mut out = ColorImage::new([side, side], Color32::TRANSPARENT);
    for y in y0..y1 {
        for x in x0..x1 {
            out.pixels[(y - y0 + dy) * side + x - x0 + dx] = img.pixels[y * w + x];
        }
    }
    out
}

/// Shrinks a square picture. Every source pixel counts for exactly the area
/// it covers, so nothing thin gets lost.
fn shrink(img: &ColorImage, px: usize) -> ColorImage {
    let side = img.size[0];
    let step = side as f32 / px as f32;
    // Source pixels under one target pixel, with the share each has in it.
    let under = |i: usize| {
        let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
        (a as usize..(b.ceil() as usize).min(side)).map(move |s| (s, (b.min(s as f32 + 1.0) - a.max(s as f32)).max(0.0) / step))
    };
    let mut out = ColorImage::new([px, px], Color32::TRANSPARENT);
    for y in 0..px {
        for x in 0..px {
            let mut sum = [0.0_f32; 4];
            for (sy, ky) in under(y) {
                for (sx, kx) in under(x) {
                    for (s, v) in sum.iter_mut().zip(img.pixels[sy * side + sx].to_array()) {
                        *s += f32::from(v) * kx * ky;
                    }
                }
            }
            let [r, g, b, a] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
            out.pixels[y * px + x] = Color32::from_rgba_premultiplied(r, g, b, a);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thin red frame on a dark tile, with an empty margin around it.
    fn framed() -> ColorImage {
        let mut img = ColorImage::new([128, 128], Color32::TRANSPARENT);
        for y in 4..124 {
            for x in 4..124 {
                let edge = !(8..120).contains(&x) || !(8..120).contains(&y);
                img.pixels[y * 128 + x] = if edge { Color32::RED } else { Color32::BLACK };
            }
        }
        img
    }

    #[test]
    fn a_thin_frame_shows_equally_on_all_sides_at_every_size() {
        let art = without_margin(&framed());
        assert_eq!(art.size, [120, 120]);
        for px in 10..=60 {
            let s = shrink(&art, px);
            let (m, e) = (px / 2, px - 1);
            let sides = [s.pixels[m].r(), s.pixels[e * px + m].r(), s.pixels[m * px].r(), s.pixels[m * px + e].r()];
            assert!(sides.iter().all(|v| v.abs_diff(sides[0]) <= 1 && *v > 70), "{px}: {sides:?}");
        }
    }
}
