//! Choosing a colour: the ready ones, any other from a field, by its code or
//! out of the picture.

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, CursorIcon, Id, Pos2, Rect, Rounding, Sense, Shape, Stroke, TextEdit, Ui, Vec2};
use rewarp::photo::Colors;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::icons;

use super::side::label;
use super::{rgb, PhotoEditor};
use crate::ui::tr_ui;

pub(super) const READY: [[u8; 3]; 11] = [
    [255, 59, 48],
    [255, 149, 0],
    [255, 214, 10],
    [52, 199, 89],
    [48, 209, 209],
    [10, 132, 255],
    [191, 90, 242],
    [255, 100, 160],
    [255, 255, 255],
    [142, 142, 147],
    [20, 20, 22],
];

const COLUMNS: usize = 6;
pub(super) const CODE: &str = "photo_code";

/// Hue, strength and brightness, all 0 to 1.
pub(super) type Hsv = [f32; 3];

pub(super) fn from_hsv([h, s, v]: Hsv) -> [u8; 3] {
    let part = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    [part(5.0), part(3.0), part(1.0)]
}

/// Grey has no hue and black no strength either: those stay as they were.
pub(super) fn to_hsv(c: [u8; 3], before: Hsv) -> Hsv {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let by = most - least;
    if most <= 0.0 {
        return [before[0], before[1], 0.0];
    }
    if by <= 0.0 {
        return [before[0], 0.0, most];
    }
    let h = if most == r {
        ((g - b) / by).rem_euclid(6.0)
    } else if most == g {
        (b - r) / by + 2.0
    } else {
        (r - g) / by + 4.0
    };
    [h / 6.0, by / most, most]
}

/// "#FF3B30", with or without the sign.
fn read_code(code: &str) -> Option<[u8; 3]> {
    let code = code.trim().trim_start_matches('#');
    let number = u32::from_str_radix(code, 16).ok().filter(|_| code.len() == 6)?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}

/// Everything about the colour of the mark in hand, or of the next one.
pub(super) fn section(ui: &mut Ui, e: &mut PhotoEditor) {
    let now = e.selected().map_or(e.color, |m| m.color);
    if from_hsv(e.hsv) != now {
        e.hsv = to_hsv(now, e.hsv);
    }
    label(ui, "Color", "");
    let cell = Vec2::new(ui.available_width() / COLUMNS as f32, 34.0);
    let rows = (READY.len() + 1).div_ceil(COLUMNS);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell.y * rows as f32), Sense::hover());
    let place = |n: usize| Rect::from_min_size(all.min + Vec2::new((n % COLUMNS) as f32 * cell.x, (n / COLUMNS) as f32 * cell.y), cell);
    for (n, c) in READY.iter().enumerate() {
        if swatch(ui, n, place(n), Some(*c), *c == now) {
            e.take_color(*c);
        }
    }
    if swatch(ui, READY.len(), place(READY.len()), None, !READY.contains(&now)) {
        e.mixing = !e.mixing;
    }
    ui.add_space(space::SM);
    if e.mixing {
        field(ui, e);
        ui.add_space(space::MD);
        hues(ui, e);
        ui.add_space(space::MD);
    }
    code(ui, e, now);
    ui.add_space(space::LG);
}

/// `None`: the one that opens the field for any colour.
fn swatch(ui: &mut Ui, n: usize, r: Rect, c: Option<[u8; 3]>, on: bool) -> bool {
    let resp = ui.interact(r, Id::new(("photo_color", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let grown = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || on, 0.10);
    let size = 10.0 + 1.0 * grown;
    let p = ui.painter();
    // The ring keeps black visible on the dark panel.
    let ring = Stroke::new(1.0_f32, color::CARD_EDGE_HOVER);
    if let Some(c) = c {
        p.circle(r.center(), size, rgb(c), ring);
    } else {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(r.center(), Color32::WHITE);
        for i in 0..=48_u32 {
            let turn = i as f32 / 48.0;
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            mesh.colored_vertex(r.center() + Vec2::new(cos, sin) * size, rgb(from_hsv([turn, 1.0, 1.0])));
            if i > 0 {
                mesh.add_triangle(0, i, i + 1);
            }
        }
        p.add(Shape::mesh(mesh));
        p.circle_stroke(r.center(), size, ring);
    }
    if on {
        p.circle_stroke(r.center(), 14.0, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
    }
    let clicked = resp.clicked();
    if c.is_none() {
        resp.on_hover_text(tr_ui("Any color"));
    }
    clicked
}

/// Strength from left to right, brightness from bottom to top.
fn field(ui: &mut Ui, e: &mut PhotoEditor) {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 104.0), Sense::click_and_drag());
    if let Some(p) = resp.interact_pointer_pos().filter(|_| ui.input(|i| i.pointer.primary_down())) {
        e.hsv[1] = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0);
        e.hsv[2] = 1.0 - ((p.y - r.top()) / r.height()).clamp(0.0, 1.0);
        e.mix();
    }
    let [h, s, v] = e.hsv;
    const STEPS: u32 = 14;
    let mut mesh = Mesh::default();
    for y in 0..=STEPS {
        for x in 0..=STEPS {
            let (x, y) = (x as f32 / STEPS as f32, y as f32 / STEPS as f32);
            mesh.colored_vertex(r.lerp_inside(Vec2::new(x, y)), rgb(from_hsv([h, x, 1.0 - y])));
        }
    }
    let line = STEPS + 1;
    for n in (0..STEPS * line).filter(|n| n % line != STEPS) {
        mesh.add_triangle(n, n + 1, n + line);
        mesh.add_triangle(n + 1, n + line, n + line + 1);
    }
    ui.painter().add(Shape::mesh(mesh));
    round_off(ui, r, 6.0);
    knob(ui, r.lerp_inside(Vec2::new(s, 1.0 - v)).clamp(r.min + Vec2::splat(6.0), r.max - Vec2::splat(6.0)), from_hsv(e.hsv));
    resp.on_hover_cursor(CursorIcon::Crosshair);
}

fn hues(ui: &mut Ui, e: &mut PhotoEditor) {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 14.0), Sense::click_and_drag());
    if let Some(p) = resp.interact_pointer_pos().filter(|_| ui.input(|i| i.pointer.primary_down())) {
        // The right end would be red again, as the left one.
        e.hsv[0] = ((p.x - r.left()) / r.width()).clamp(0.0, 0.999);
        // Without these there would be nothing to see.
        (e.hsv[1], e.hsv[2]) = (e.hsv[1].max(0.05), e.hsv[2].max(0.05));
        e.mix();
    }
    let mut mesh = Mesh::default();
    for n in 0..=36_u32 {
        let k = n as f32 / 36.0;
        for y in [r.top(), r.bottom()] {
            mesh.colored_vertex(Pos2::new(r.left() + r.width() * k, y), rgb(from_hsv([k, 1.0, 1.0])));
        }
        if n > 0 {
            mesh.add_triangle(n * 2 - 2, n * 2 - 1, n * 2);
            mesh.add_triangle(n * 2 - 1, n * 2, n * 2 + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    round_off(ui, r, 7.0);
    let x = (r.left() + r.width() * e.hsv[0]).clamp(r.left() + 7.0, r.right() - 7.0);
    knob(ui, Pos2::new(x, r.center().y), from_hsv([e.hsv[0], 1.0, 1.0]));
    resp.on_hover_cursor(CursorIcon::PointingHand);
}

/// Covers the corners of something square with the colour of the panel.
fn round_off(ui: &Ui, r: Rect, by: f32) {
    ui.painter().rect_stroke(r.expand(by / 2.0 - 0.5), Rounding::same(by * 1.5), Stroke::new(by, color::SURFACE));
}

fn knob(ui: &Ui, at: Pos2, c: [u8; 3]) {
    ui.painter().circle(at, 7.0, rgb(c), Stroke::new(2.0_f32, Color32::WHITE));
    ui.painter().circle_stroke(at, 8.5, Stroke::new(1.0_f32, Color32::from_black_alpha(120)));
}

/// The code of the colour, and the dropper beside it.
fn code(ui: &mut Ui, e: &mut PhotoEditor, now: [u8; 3]) {
    const TALL: f32 = 34.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TALL), Sense::hover());
    let box_ = Rect::from_min_max(r.min, Pos2::new(r.right() - TALL - space::SM, r.bottom()));
    ui.painter().rect_filled(box_, Rounding::same(radius::MD), color::INSET);
    ui.painter().circle(Pos2::new(box_.left() + 17.0, r.center().y), 7.0, rgb(now), Stroke::new(1.0_f32, color::CARD_EDGE_HOVER));
    let id = Id::new(CODE);
    let mut typed = e.code.clone().unwrap_or_else(|| format!("#{:02X}{:02X}{:02X}", now[0], now[1], now[2]));
    let row = ui.fonts(|f| f.row_height(&text::body()));
    let place = Rect::from_center_size(Pos2::new(box_.center().x + 14.0, r.center().y), Vec2::new(box_.width() - 40.0, row));
    let edit = TextEdit::singleline(&mut typed).id(id).frame(false).margin(egui::Margin::ZERO).font(text::body()).text_color(color::TEXT).char_limit(7);
    let resp = ui.new_child(egui::UiBuilder::new().max_rect(place)).add(edit.desired_width(place.width()));
    if resp.changed() {
        if let Some(c) = read_code(&typed) {
            e.take_color(c);
        }
    }
    e.code = resp.has_focus().then_some(typed);

    let dropper = Rect::from_min_max(Pos2::new(r.right() - TALL, r.top()), r.max);
    let resp = ui.interact(dropper, Id::new("photo_dropper"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let fill = if e.picking || resp.hovered() { color::GREY_BUTTON_HOVER } else { color::HOVER };
    ui.painter().rect_filled(dropper, Rounding::same(radius::MD), fill);
    icons::paint(ui.painter(), dropper.center(), icons::PICK, 16.0, if e.picking { color::TEXT_BRIGHT } else { color::TEXT });
    if resp.on_hover_text(tr_ui("Pick from picture")).clicked() {
        e.picking = !e.picking;
    }
}

/// An area whose colour goes from one corner to the other.
pub(super) fn gradient(p: &egui::Painter, r: Rect, [from, to]: Colors, round: f32) {
    let tint = |at: Pos2| {
        let k = ((at.x - r.left()) / r.width().max(1.0) + (at.y - r.top()) / r.height().max(1.0)) / 2.0;
        let mix = |i: usize| (f32::from(from[i]) + (f32::from(to[i]) - f32::from(from[i])) * k).round() as u8;
        Color32::from_rgb(mix(0), mix(1), mix(2))
    };
    let mut mesh = Mesh::default();
    let mut add = |at: Pos2| mesh.vertices.push(Vertex { pos: at, uv: WHITE_UV, color: tint(at) });
    add(r.center());
    let inner = r.shrink(round);
    for (corner, start) in [(inner.right_top(), -90.0_f32), (inner.right_bottom(), 0.0), (inner.left_bottom(), 90.0), (inner.left_top(), 180.0)] {
        for i in 0..=8 {
            let (sin, cos) = (start + 90.0 * i as f32 / 8.0).to_radians().sin_cos();
            add(corner + Vec2::new(cos, sin) * round);
        }
    }
    let last = mesh.vertices.len() as u32 - 1;
    (1..last).for_each(|n| mesh.add_triangle(0, n, n + 1));
    mesh.add_triangle(0, last, 1);
    p.add(Shape::mesh(mesh));
}

impl PhotoEditor {
    /// The colour of the field is taken. All of one drag is one step.
    fn mix(&mut self) {
        let c = from_hsv(self.hsv);
        self.color = c;
        if let Some(id) = self.sel {
            self.tune(|p| {
                if let Some(mark) = p.mark(id) {
                    mark.color = c;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_there_and_back() {
        for c in READY.into_iter().chain([[1, 200, 3], [255, 0, 255], [0, 0, 0], [12, 34, 56]]) {
            assert_eq!(from_hsv(to_hsv(c, [0.3, 0.5, 0.5])), c);
        }
        assert_eq!(to_hsv([90, 90, 90], [0.7, 0.4, 1.0])[0], 0.7, "the hue is not forgotten");
        assert_eq!(read_code("#0a84FF"), Some([10, 132, 255]));
        assert_eq!(read_code("0A84FF "), Some([10, 132, 255]));
        assert!(read_code("#FFF").is_none() && read_code("#GG0000").is_none());
    }
}
