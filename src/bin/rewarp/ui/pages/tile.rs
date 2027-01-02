//! What the cards of clips, screenshots and projects share, so that they look
//! alike on every page: measures, corners, hovering and how deleted ones look.

use std::ops::Range;

use egui::{Align2, Color32, Id, Painter, Pos2, Rangef, Rect, Rounding, Stroke, TextureHandle, Ui, Vec2};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius, text};

use super::widgets;
use crate::state::CloudMark;

pub(super) const GAP: f32 = 16.0;
/// Height of the panel under the picture: a name and one line.
pub(super) const INFO_H: f32 = 68.0;
/// From the picture down to the middle of the name, and of the line.
pub(super) const NAME_Y: f32 = 22.0;
pub(super) const LINE_Y: f32 = 47.0;
/// From the sides to the text.
pub(super) const PAD: f32 = 12.0;
/// The picture is rounded on top only, where it meets the edge of the card.
pub(super) const TOP: Rounding = Rounding { nw: radius::MD, ne: radius::MD, sw: 0.0, se: 0.0 };

/// How many beside each other, and how wide. Fewer in a narrow window.
pub(super) fn columns(width: f32, compact: bool) -> (usize, f32) {
    let (most, least) = if compact { (8.0, 120.0) } else { (4.0, 200.0) };
    let cols = ((width + GAP) / (least + GAP)).floor().clamp(2.0, most);
    (cols as usize, (width - GAP * (cols - 1.0)) / cols)
}

pub(super) fn picture_height(width: f32) -> f32 {
    (width * 9.0 / 16.0).round()
}

/// Which of these rows can be seen, when the first one begins at `top`.
pub(super) fn rows_in_sight(ui: &Ui, top: f32, height: f32, rows: usize) -> Range<usize> {
    rows_between(ui.clip_rect().y_range(), top, height, rows)
}

fn rows_between(seen: Rangef, top: f32, height: f32, rows: usize) -> Range<usize> {
    let down_to = |y: f32| (y - top) / height;
    // Numbers below 0, for what is above the first row, become 0.
    let (first, end) = (down_to(seen.min).floor() as usize, down_to(seen.max).ceil() as usize);
    first.min(rows)..end.min(rows)
}

/// Pictures of deleted ones are darker.
pub(super) fn tint(deleted: bool) -> Color32 {
    if deleted { Color32::from_gray(150) } else { Color32::WHITE }
}

/// So are their names.
pub(super) fn name_color(deleted: bool) -> Color32 {
    if deleted { color::text_muted() } else { color::TEXT }
}

pub(super) fn back(p: &Painter, card: Rect) {
    p.rect_filled(card, Rounding::same(radius::MD), color::surface());
}

/// A thin edge while the pointer is on it.
pub(super) fn edge(ui: &Ui, id: Id, card: Rect, over: bool) {
    let t = ui.ctx().animate_bool_with_time(id.with("edge"), over, 0.12);
    if t > 0.0 {
        let line = Stroke::new(1.0_f32, widgets::lerp(color::surface(), color::card_edge_hover(), t));
        ui.painter().rect_stroke(card.shrink(0.5), Rounding::same(radius::MD), line);
    }
}

/// Fills its place, what is too much is cut off. An icon until it is loaded.
pub(super) fn picture(p: &Painter, place: Rect, texture: Option<&TextureHandle>, icon: &str, deleted: bool) {
    let Some(t) = texture else {
        icons::paint(p, place.center(), icon, 24.0, color::text_dim());
        return;
    };
    let (own, want) = (t.aspect_ratio(), place.width() / place.height());
    let cut = if own > want { Vec2::new((1.0 - want / own) / 2.0, 0.0) } else { Vec2::new(0.0, (1.0 - own / want) / 2.0) };
    let part = Rect::from_min_max(place::WHOLE.min + cut, place::WHOLE.max - cut);
    crate::drawing::paint_rounded(p, t.id(), place, TOP, part, tint(deleted));
}

/// How long it is, in the corner of the picture. Says where that is.
pub(super) fn duration(p: &Painter, place: Rect, words: String) -> Rect {
    let g = p.layout_no_wrap(words, text::caption(), color::TEXT);
    let chip = chip(p, Pos2::new(place.right() - 6.0, place.bottom() - 26.0), g.size().x);
    p.galley(chip.center() - g.size() / 2.0, g, color::TEXT);
    chip
}

/// A dark box for so much, that ends here.
fn chip(p: &Painter, top_right: Pos2, wide: f32) -> Rect {
    let chip = Rect::from_min_size(top_right - Vec2::new(wide + 8.0, 0.0), Vec2::new(wide + 8.0, 18.0));
    p.rect_filled(chip, Rounding::same(4.0), Color32::from_black_alpha(180));
    chip
}

/// Left of the length: the clip is in the cloud storage, or on its way.
pub(super) fn cloud(p: &Painter, length: Rect, mark: CloudMark) {
    const ICON: f32 = 13.0;
    let (icon, words, ink) = match mark {
        CloudMark::There => (icons::CLOUD_DONE, String::new(), color::TEXT),
        CloudMark::Going(percent) => (icons::CLOUD_UP, format!("{percent}%"), color::TEXT),
        CloudMark::Waiting => (icons::CLOUD_UP, String::new(), color::text_muted()),
    };
    let g = p.layout_no_wrap(words, text::caption(), ink);
    let words_w = if g.is_empty() { 0.0 } else { g.size().x + 4.0 };
    let chip = chip(p, Pos2::new(length.left() - 4.0, length.top()), ICON + words_w);
    icons::paint(p, Pos2::new(chip.left() + 4.0 + ICON / 2.0, chip.center().y), icon, ICON, ink);
    p.galley(Pos2::new(chip.right() - 4.0 - g.size().x, chip.center().y - g.size().y / 2.0), g, ink);
}

/// Name and line under the picture, the line from `line_x`.
pub(super) fn words(ui: &Ui, card: Rect, name: &str, line_x: f32, line: &str, deleted: bool) {
    let top = card.bottom() - INFO_H;
    let left = card.left() + PAD;
    let name = widgets::fit(ui, name, text::title(), card.width() - PAD * 2.0);
    ui.painter().text(Pos2::new(left, top + NAME_Y), Align2::LEFT_CENTER, name, text::title(), name_color(deleted));
    let line = widgets::fit(ui, line, text::body(), card.right() - PAD - line_x);
    ui.painter().text(Pos2::new(line_x, top + LINE_Y), Align2::LEFT_CENTER, line, text::body(), color::text_dim());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_ones_are_darker() {
        assert!(tint(true).r() < tint(false).r());
        assert!(name_color(true).r() < name_color(false).r());
    }

    #[test]
    fn only_rows_in_sight_are_drawn() {
        let rows = |from, to, top| rows_between(Rangef::new(from, to), top, 100.0, 10);
        assert_eq!(rows(0.0, 250.0, 0.0), 0..3);
        // Scrolled down, and the list begins below the edge.
        assert_eq!(rows(50.0, 350.0, -400.0), 4..8);
        assert_eq!(rows(0.0, 250.0, 180.0), 0..1);
        assert_eq!(rows(0.0, 250.0, 480.0), 0..0);
        // Far past the end.
        assert_eq!(rows(0.0, 900.0, -5000.0), 10..10);
    }

    #[test]
    fn a_row_is_filled() {
        for (width, compact) in [(300.0, false), (900.0, false), (1000.0, true), (3000.0, false)] {
            let (cols, w) = columns(width, compact);
            assert!(cols >= 2);
            assert!((cols as f32 * w + (cols - 1) as f32 * GAP - width).abs() < 0.01);
        }
        assert_eq!(columns(3000.0, false).0, 4);
        assert_eq!(columns(3000.0, true).0, 8);
    }
}
