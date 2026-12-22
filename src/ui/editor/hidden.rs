//! Areas that hide what is below them, as the preview shows them.

use std::sync::Arc;

use egui::{Color32, ColorImage, Pos2, Rect, TextureOptions, Ui, Vec2};
use rewarp::editor::{hide, Hides, Part};

use super::stage::Frame;
use super::{parts, Editor};

/// A picture that lies below, and which piece of it.
pub(super) struct Below {
    pub(super) img: Arc<ColorImage>,
    pub(super) frame: Frame,
    pub(super) piece: Rect,
    pub(super) level: f32,
}

impl Below {
    /// The colour at a place on screen, if it is there.
    fn at(&self, p: Pos2) -> Option<Color32> {
        let at = self.frame.share(p)?;
        let at = self.piece.min + at * self.piece.size();
        let [w, h] = self.img.size;
        let side = |v: f32, all: usize| ((v * all as f32).max(0.0) as usize).min(all.saturating_sub(1));
        self.img.pixels.get(side(at.y, h) * w + side(at.x, w)).copied()
    }
}

/// What one sees at a place: the topmost picture, and through it the others.
fn look(below: &[Below], p: Pos2) -> [f32; 3] {
    let mut out = [0.0_f32; 3];
    for (n, b) in below.iter().enumerate() {
        let Some(c) = b.at(p) else { continue };
        // The lowest one goes to black; the others let it shine through.
        let clear = if n == 0 { 0.0 } else { 1.0 - f32::from(c.a()) / 255.0 * b.level };
        for (o, v) in out.iter_mut().zip([c.r(), c.g(), c.b()]) {
            *o = f32::from(v) * b.level + *o * clear;
        }
    }
    out
}

/// `tall`: the height of the video on screen.
pub(super) fn paint(ui: &Ui, e: &mut Editor, painter: &egui::Painter, part: &Part, how: &Hides, frame: &Frame, tall: f32, level: f32, below: &[Below]) {
    let size = frame.sides.size();
    let cells = hide::cells((size.x, size.y), tall, how, |u, v| look(below, frame.point(Vec2::new(u - 0.5, v - 0.5) * size)));
    let mut img = ColorImage::new([cells.cols, cells.rows], Color32::BLACK);
    for (o, c) in img.pixels.iter_mut().zip(&cells.colors) {
        let [r, g, b] = c.map(|v| v as u8);
        *o = Color32::from_rgb(r, g, b);
    }
    let options = if how.soft { TextureOptions::LINEAR } else { TextureOptions::NEAREST };
    let texture = match e.hidden.get_mut(&part.id) {
        Some(texture) => {
            texture.set(img, options);
            texture.clone()
        }
        None => {
            let texture = ui.ctx().load_texture("editor_hidden", img, options);
            e.hidden.insert(part.id, texture.clone());
            texture
        }
    };
    painter.add(frame.mesh(&texture, super::stage::WHOLE, Color32::WHITE.gamma_multiply(level)));
}

/// Its settings.
pub(super) fn settings(ui: &mut Ui, e: &mut Editor, part: &Part, how: Hides) {
    const MOST: f32 = 0.09;
    let mut new = how;
    parts::group(ui, "Blur", |ui| {
        if let Some(soft) = parts::pills(ui, "hides", &[(false, "Pixels"), (true, "Soft")], Some(how.soft), 2) {
            new.soft = soft;
        }
        let mut level = (how.much / MOST).sqrt();
        if parts::slider(ui, "Strength", &format!("{:.0}%", level * 100.0), &mut level, 0.25..=1.0) {
            new.much = level * level * MOST;
        }
    });
    if new != how {
        e.h.edit("blur", |p| {
            if let Some(p) = p.any_mut(part.id) {
                p.hides = Some(new);
            }
        });
        if new.soft != how.soft {
            e.h.settle();
        }
    }
}
