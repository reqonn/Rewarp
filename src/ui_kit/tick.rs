//! The tick box: the accent with a check when on, an empty outline when off.
//! Painted only; the row it sits in handles the click.

use egui::{Painter, Pos2, Rect, Rounding, Stroke, Vec2};

use super::icons;
use super::theme::color;

const TICK: f32 = 16.0;

pub fn paint_tick(p: &Painter, center: Pos2, on: bool) -> Rect {
    let r = Rect::from_center_size(center, Vec2::splat(TICK));
    if on {
        p.rect_filled(r, Rounding::same(4.0), color::accent());
        icons::paint(p, center, icons::CHECK, 12.0, color::on_accent());
    } else {
        p.rect_stroke(r.shrink(0.5), Rounding::same(4.0), Stroke::new(1.3_f32, color::text_dim()));
    }
    r
}
