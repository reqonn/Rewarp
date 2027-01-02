//! The colour of a mark: one of the ready ones, any other, or one out of the
//! picture.

use egui::{CursorIcon, Id, Rect, Sense, Stroke, Ui, Vec2};
use rewarp::ui_kit::colors::{swatch, Mixed, Rgb};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, space};

use super::side::label;
use super::PhotoEditor;
use crate::ui::tr_ui;

pub(super) const YELLOW: Rgb = [255, 214, 10];
pub(super) const READY: [Rgb; 10] = [
    [255, 255, 255],
    [20, 20, 22],
    [255, 69, 58],
    [255, 149, 0],
    YELLOW,
    [48, 209, 88],
    [50, 200, 230],
    [10, 132, 255],
    [175, 90, 242],
    [255, 95, 150],
];

const COLUMNS: usize = 6;
const SWATCH: f32 = 10.0;
pub(super) const CODE: &str = "photo_code";

/// Everything about the colour of the mark in hand, or of the next one.
pub(super) fn section(ui: &mut Ui, e: &mut PhotoEditor) {
    let now = e.selected().map(|m| m.color).or_else(|| e.kind_in_hand().map(|k| e.color_for(k))).unwrap_or(e.color);
    label(ui, "Color", "");
    let cell = Vec2::new(ui.available_width() / COLUMNS as f32, 34.0);
    // Behind the ready ones: the dropper and any other.
    let rows = (READY.len() + 2).div_ceil(COLUMNS);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell.y * rows as f32), Sense::hover());
    let place = |n: usize| Rect::from_min_size(all.min + Vec2::new((n % COLUMNS) as f32 * cell.x, (n / COLUMNS) as f32 * cell.y), cell);
    let id = |n: usize| Id::new(("photo_color", n));
    for (n, c) in READY.into_iter().enumerate() {
        if swatch(ui, id(n), place(n), SWATCH, Some(c), !e.mixing && c == now).clicked() {
            e.mixing = false;
            e.take_color(c);
        }
    }
    dropper(ui, e, place(READY.len()));
    let own = e.mixing || !READY.contains(&now);
    let any = swatch(ui, id(READY.len()), place(READY.len() + 1), SWATCH, None, own);
    if any.on_hover_text(tr_ui("Any color")).clicked() {
        // Stays open and lit until one of the ready ones is taken.
        e.mixing = true;
    }
    ui.add_space(space::SM);
    if own {
        match e.mixer.show(ui, Id::new(CODE), now, color::surface()) {
            Some(Mixed::Dragged(c)) => e.mix(c),
            Some(Mixed::Typed(c)) => e.take_color(c),
            None => {}
        }
    }
    ui.add_space(space::LG);
}

/// Takes a colour out of the picture.
fn dropper(ui: &mut Ui, e: &mut PhotoEditor, r: Rect) {
    let resp = ui.interact(r, Id::new("photo_dropper"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let fill = if e.picking || resp.hovered() { color::grey_button_hover() } else { color::grey_button() };
    ui.painter().circle_filled(r.center(), 11.0, fill);
    icons::paint(ui.painter(), r.center(), icons::PICK, 13.0, if e.picking { color::TEXT_BRIGHT } else { color::TEXT });
    if e.picking {
        ui.painter().circle_stroke(r.center(), 14.0, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
    }
    if resp.on_hover_text(tr_ui("Pick from picture")).clicked() {
        e.picking = !e.picking;
    }
}

impl PhotoEditor {
    /// The colour of the field is taken. All of one drag is one step.
    fn mix(&mut self, c: Rgb) {
        self.set_color(c);
        self.tune_mark(|mark| mark.color = c);
    }
}
