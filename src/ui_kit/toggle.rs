//! On/off switch. The "on" track uses the accent colour (live state).

use egui::{Color32, CursorIcon, Response, Rounding, Sense, Ui, Vec2, Widget, WidgetInfo, WidgetType};

use super::theme::{color, size};

#[must_use = "add the toggle with `ui.add(...)`"]
pub struct Toggle<'a> {
    on: &'a mut bool,
}

impl<'a> Toggle<'a> {
    pub fn new(on: &'a mut bool) -> Self {
        Self { on }
    }
}

impl Widget for Toggle<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let (rect, mut response) =
            ui.allocate_exact_size(Vec2::new(size::TOGGLE_W, size::TOGGLE_H), Sense::click());
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        let on = *self.on;
        response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, ""));

        if ui.is_rect_visible(rect) {
            let t = ui.ctx().animate_bool_with_time(response.id, on, 0.12);
            let track = lerp(color::hover(), color::accent(), t);
            let knob = lerp(Color32::from_rgb(138, 138, 146), color::on_accent(), t);
            let r = rect.height() / 2.0;
            let painter = ui.painter();
            painter.rect_filled(rect, Rounding::same(r), track);
            let knob_r = r - 3.0;
            let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
            painter.circle_filled(egui::pos2(x, rect.center().y), knob_r, knob);
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}
