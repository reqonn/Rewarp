//! How closely one looks: a small bar in the middle below the picture.

use egui::{Align2, CursorIcon, Id, Pos2, Rect, Rounding, Sense, Ui, Vec2};
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, text};
use rewarp::ui_kit::{self, icons};

use super::PhotoEditor;
use crate::ui::tr;

const TALL: f32 = 34.0;
const WIDE: f32 = 148.0;
const GAP: f32 = 10.0;
/// What the picture leaves free for it.
pub(super) const ROOM: f32 = TALL + GAP;

pub(super) fn place(stage: Rect) -> Rect {
    Rect::from_center_size(Pos2::new(stage.center().x, stage.bottom() - GAP - TALL / 2.0), Vec2::new(WIDE, TALL))
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, stage: Rect) {
    let r = place(stage);
    // Nothing is drawn through it.
    ui.interact(r, Id::new("photo_zoom"), Sense::click_and_drag());
    ui.painter().rect_filled(r, Rounding::same(TALL / 2.0), color::popover());
    let mut button = |icon: &str, x: f32, by: f32, tip: &str| {
        let at = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(28.0));
        let mut place = ui.new_child(egui::UiBuilder::new().id_salt(icon).max_rect(at));
        if ui_kit::icon_button(&mut place, icon, 28.0, 13.0, color::text_muted()).on_hover_text(tr(tip)).clicked() {
            e.view.zoom_by(by);
        }
    };
    button(icons::MINUS, r.left() + 18.0, 1.0 / 1.25, "Zoom out");
    button(icons::ADD, r.right() - 18.0, 1.25, "Zoom in");
    let middle = Rect::from_center_size(r.center(), Vec2::new(r.width() - 72.0, 28.0));
    let resp = place::clickable(ui, middle, "photo_fit").on_hover_cursor(CursorIcon::PointingHand);
    let ink = if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT };
    ui.painter().text(middle.center(), Align2::CENTER_CENTER, format!("{:.0}%", e.view.percent() * 100.0), text::body(), ink);
    let tip = if e.view.is_all() { "Actual size" } else { "Show all of it" };
    if resp.on_hover_text(tr(tip)).clicked() {
        if e.view.is_all() { e.view.show_pixels() } else { e.view = Default::default() }
    }
}
