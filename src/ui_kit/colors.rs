//! Choosing a colour: round samples of the ready ones, and a field, a line of
//! hues and a code for any other.

use egui::epaint::Mesh;
use egui::{Color32, CursorIcon, Id, Margin, Pos2, Rect, Response, Rounding, Sense, Shape, Stroke, TextEdit, Ui, UiBuilder, Vec2};

use super::theme::{color, radius, space, text};

/// Red, green and blue.
pub type Rgb = [u8; 3];
/// Hue, strength and brightness, all 0 to 1.
type Hsv = [f32; 3];

pub fn solid([r, g, b]: Rgb) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn from_hsv([h, s, v]: Hsv) -> Rgb {
    let part = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    [part(5.0), part(3.0), part(1.0)]
}

/// Grey has no hue and black no strength either: those stay as they were.
fn to_hsv(c: Rgb, before: Hsv) -> Hsv {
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
fn read_code(code: &str) -> Option<Rgb> {
    let code = code.trim().trim_start_matches('#');
    let number = u32::from_str_radix(code, 16).ok().filter(|_| code.len() == 6)?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}

/// A round sample in the middle of `at`. `None` stands for any other colour.
pub fn swatch(ui: &Ui, id: Id, at: Rect, size: f32, c: Option<Rgb>, on: bool) -> Response {
    let resp = ui.interact(at, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let grown = size + ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || on, 0.10);
    let (p, middle) = (ui.painter(), at.center());
    // The ring keeps black visible on the dark panel.
    let ring = Stroke::new(1.0_f32, color::card_edge_hover());
    if let Some(c) = c {
        p.circle(middle, grown, solid(c), ring);
    } else {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(middle, Color32::WHITE);
        for i in 0..=48_u32 {
            let turn = i as f32 / 48.0;
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            mesh.colored_vertex(middle + Vec2::new(cos, sin) * grown, solid(from_hsv([turn, 1.0, 1.0])));
            if i > 0 {
                mesh.add_triangle(0, i, i + 1);
            }
        }
        p.add(Shape::mesh(mesh));
        p.circle_stroke(middle, grown, ring);
    }
    if on {
        p.circle_stroke(middle, size + 4.0, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
    }
    resp
}

/// What came of a [`Mixer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mixed {
    /// More may follow while the mouse button is down.
    Dragged(Rgb),
    Typed(Rgb),
}

/// The field for any colour.
pub struct Mixer {
    hsv: Hsv,
    /// The code while it is typed.
    code: Option<String>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { hsv: [0.0, 1.0, 1.0], code: None }
    }
}

impl Mixer {
    /// As wide as there is room. `now` is the colour there is, `back` what all
    /// of it lies on, and `code` the id of the line for the code.
    pub fn show(&mut self, ui: &mut Ui, code: Id, now: Rgb, back: Color32) -> Option<Mixed> {
        if from_hsv(self.hsv) != now {
            self.hsv = to_hsv(now, self.hsv);
        }
        let mut dragged = self.field(ui, back);
        ui.add_space(space::MD);
        dragged |= self.hues(ui, back);
        ui.add_space(space::MD);
        let typed = self.code(ui, code, now).map(Mixed::Typed);
        typed.or_else(|| dragged.then(|| Mixed::Dragged(from_hsv(self.hsv))))
    }

    /// Strength from left to right, brightness from bottom to top.
    fn field(&mut self, ui: &mut Ui, back: Color32) -> bool {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 104.0), Sense::click_and_drag());
        let held = held_at(ui, &resp);
        if let Some(p) = held {
            self.hsv[1] = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0);
            self.hsv[2] = 1.0 - ((p.y - r.top()) / r.height()).clamp(0.0, 1.0);
        }
        let [h, s, v] = self.hsv;
        const STEPS: u32 = 14;
        let mut mesh = Mesh::default();
        for y in 0..=STEPS {
            for x in 0..=STEPS {
                let (x, y) = (x as f32 / STEPS as f32, y as f32 / STEPS as f32);
                mesh.colored_vertex(r.lerp_inside(Vec2::new(x, y)), solid(from_hsv([h, x, 1.0 - y])));
            }
        }
        let line = STEPS + 1;
        for n in (0..STEPS * line).filter(|n| n % line != STEPS) {
            mesh.add_triangle(n, n + 1, n + line);
            mesh.add_triangle(n + 1, n + line, n + line + 1);
        }
        ui.painter().add(Shape::mesh(mesh));
        round_off(ui, r, 6.0, back);
        knob(ui, r.lerp_inside(Vec2::new(s, 1.0 - v)).clamp(r.min + Vec2::splat(6.0), r.max - Vec2::splat(6.0)), from_hsv(self.hsv));
        resp.on_hover_cursor(CursorIcon::Crosshair);
        held.is_some()
    }

    fn hues(&mut self, ui: &mut Ui, back: Color32) -> bool {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 14.0), Sense::click_and_drag());
        let held = held_at(ui, &resp);
        if let Some(p) = held {
            // The right end would be red again, as the left one.
            self.hsv[0] = ((p.x - r.left()) / r.width()).clamp(0.0, 0.999);
            // Without these there would be nothing to see.
            (self.hsv[1], self.hsv[2]) = (self.hsv[1].max(0.05), self.hsv[2].max(0.05));
        }
        let mut mesh = Mesh::default();
        for n in 0..=36_u32 {
            let k = n as f32 / 36.0;
            for y in [r.top(), r.bottom()] {
                mesh.colored_vertex(Pos2::new(r.left() + r.width() * k, y), solid(from_hsv([k, 1.0, 1.0])));
            }
            if n > 0 {
                mesh.add_triangle(n * 2 - 2, n * 2 - 1, n * 2);
                mesh.add_triangle(n * 2 - 1, n * 2, n * 2 + 1);
            }
        }
        ui.painter().add(Shape::mesh(mesh));
        round_off(ui, r, 7.0, back);
        let x = (r.left() + r.width() * self.hsv[0]).clamp(r.left() + 7.0, r.right() - 7.0);
        knob(ui, Pos2::new(x, r.center().y), from_hsv([self.hsv[0], 1.0, 1.0]));
        resp.on_hover_cursor(CursorIcon::PointingHand);
        held.is_some()
    }

    /// The code of the colour, for those who have one.
    fn code(&mut self, ui: &mut Ui, id: Id, now: Rgb) -> Option<Rgb> {
        const TALL: f32 = 34.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TALL), Sense::hover());
        ui.painter().rect_filled(r, Rounding::same(radius::MD), color::inset());
        ui.painter().circle(Pos2::new(r.left() + 17.0, r.center().y), 7.0, solid(now), Stroke::new(1.0_f32, color::card_edge_hover()));
        let mut typed = self.code.clone().unwrap_or_else(|| format!("#{:02X}{:02X}{:02X}", now[0], now[1], now[2]));
        let row = ui.fonts(|f| f.row_height(&text::body()));
        let place = Rect::from_center_size(Pos2::new(r.center().x + 14.0, r.center().y), Vec2::new(r.width() - 40.0, row));
        let edit = TextEdit::singleline(&mut typed).id(id).frame(false).margin(Margin::ZERO).font(text::body()).text_color(color::TEXT).char_limit(7);
        let resp = ui.new_child(UiBuilder::new().max_rect(place)).add(edit.desired_width(place.width()));
        let new = if resp.changed() { read_code(&typed) } else { None };
        self.code = resp.has_focus().then_some(typed);
        new
    }
}

/// Where the mouse holds it.
fn held_at(ui: &Ui, resp: &Response) -> Option<Pos2> {
    resp.interact_pointer_pos().filter(|_| ui.input(|i| i.pointer.primary_down()))
}

/// Covers the corners of something square with the colour it lies on.
fn round_off(ui: &Ui, r: Rect, by: f32, back: Color32) {
    ui.painter().rect_stroke(r.expand(by / 2.0 - 0.5), Rounding::same(by * 1.5), Stroke::new(by, back));
}

fn knob(ui: &Ui, at: Pos2, c: Rgb) {
    ui.painter().circle(at, 7.0, solid(c), Stroke::new(2.0_f32, Color32::WHITE));
    ui.painter().circle_stroke(at, 8.5, Stroke::new(1.0_f32, Color32::from_black_alpha(120)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_there_and_back() {
        for c in [[255, 255, 255], [255, 69, 58], [1, 200, 3], [255, 0, 255], [0, 0, 0], [12, 34, 56], crate::config::LIME] {
            assert_eq!(from_hsv(to_hsv(c, [0.3, 0.5, 0.5])), c);
        }
        assert_eq!(to_hsv([90, 90, 90], [0.7, 0.4, 1.0])[0], 0.7, "the hue is not forgotten");
        assert_eq!(read_code("#0a84FF"), Some([10, 132, 255]));
        assert_eq!(read_code("0A84FF "), Some([10, 132, 255]));
        assert!(read_code("#FFF").is_none() && read_code("#GG0000").is_none());
    }
}
