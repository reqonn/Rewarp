//! Areas that hide what is below them, as the preview shows them.

use std::sync::Arc;

use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::editor::{hide, Hides, Part};
use rewarp::ui_kit::place;

use super::stage::{Finder, Frame};
use super::{parts, Editor};

/// A picture that lies below, and which piece of it.
#[derive(Clone)]
pub(super) struct Below {
    pub(super) img: Arc<ColorImage>,
    pub(super) frame: Frame,
    pub(super) piece: Rect,
    pub(super) level: f32,
}

impl PartialEq for Below {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.img, &o.img) && (self.frame, self.piece, self.level) == (o.frame, o.piece, o.level)
    }
}

/// An area as it was drawn last, and what of.
pub(super) struct Drawn {
    of: (Hides, Frame, f32, Vec<Below>),
    texture: TextureHandle,
}

/// What one sees at a place: the topmost picture, and through it the others.
fn look(below: &[(&Below, Finder)], p: Pos2) -> [f32; 3] {
    let mut out = [0.0_f32; 3];
    for (n, (b, finder)) in below.iter().enumerate() {
        let Some(at) = finder.share(p) else { continue };
        let at = b.piece.min + at * b.piece.size();
        let [w, h] = b.img.size;
        let side = |v: f32, all: usize| ((v * all as f32).max(0.0) as usize).min(all.saturating_sub(1));
        let Some(c) = b.img.pixels.get(side(at.y, h) * w + side(at.x, w)) else { continue };
        // The lowest one goes to black; the others let it shine through.
        let clear = if n == 0 { 0.0 } else { 1.0 - f32::from(c.a()) / 255.0 * b.level };
        for (o, v) in out.iter_mut().zip([c.r(), c.g(), c.b()]) {
            *o = f32::from(v) * b.level + *o * clear;
        }
    }
    out
}

/// `tall`: the height of the video on screen.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint(ui: &Ui, e: &mut Editor, painter: &egui::Painter, part: &Part, how: &Hides, frame: &Frame, tall: f32, level: f32, below: &[Below]) {
    let same = |d: &Drawn| (d.of.0, d.of.1, d.of.2) == (*how, *frame, tall) && d.of.3 == below;
    if !e.hidden.get(&part.id).is_some_and(same) {
        let img = drawn(how, frame, tall, below);
        let options = if how.soft { TextureOptions::LINEAR } else { TextureOptions::NEAREST };
        let of = (*how, *frame, tall, below.to_vec());
        if let Some(d) = e.hidden.get_mut(&part.id) {
            rewarp::ui_kit::replace_picture(&mut d.texture, img, options);
            d.of = of;
        } else {
            e.hidden.insert(part.id, Drawn { of, texture: ui.ctx().load_texture("editor_hidden", img, options) });
        }
    }
    if let Some(d) = e.hidden.get(&part.id) {
        painter.add(frame.mesh(&d.texture, place::WHOLE, Color32::WHITE.gamma_multiply(level)));
    }
}

fn drawn(how: &Hides, frame: &Frame, tall: f32, below: &[Below]) -> ColorImage {
    let size = frame.sides.size();
    let below: Vec<(&Below, Finder)> = below.iter().map(|b| (b, b.frame.finder())).collect();
    // Straight lines stay straight: from one corner along two sides.
    let point = |u: f32, v: f32| frame.point(Vec2::new(u - 0.5, v - 0.5) * size);
    let from = point(0.0, 0.0);
    let (across, down) = (point(1.0, 0.0) - from, point(0.0, 1.0) - from);
    let cells = hide::cells((size.x, size.y), tall, how, |u, v| look(&below, from + across * u + down * v));
    let mut img = ColorImage::new([cells.cols, cells.rows], Color32::BLACK);
    for (o, c) in img.pixels.iter_mut().zip(&cells.colors) {
        let [r, g, b] = c.map(|v| v as u8);
        *o = Color32::from_rgb(r, g, b);
    }
    img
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
