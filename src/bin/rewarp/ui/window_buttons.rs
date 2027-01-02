//! Minimize, maximize, restore and close, drawn on whole pixels so that they
//! are sharp and equally heavy at every display scale.

use super::tr_ui;
use eframe::egui::{
    pos2, vec2, Color32, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, WidgetInfo, WidgetType,
};
use rewarp::ui_kit::theme::{color, radius};

const CLOSE_RED: Color32 = Color32::from_rgb(196, 43, 28);

#[derive(Clone, Copy, PartialEq)]
pub enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

pub fn window_ctrl_button(ui: &mut Ui, kind: WindowButton) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
    response.widget_info(|| {
        let label = match kind {
            WindowButton::Minimize => "Minimize",
            WindowButton::Maximize => "Maximize",
            WindowButton::Restore => "Restore",
            WindowButton::Close => "Close",
        };
        WidgetInfo::labeled(WidgetType::Button, true, tr_ui(label))
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hovered = response.hovered();
    if hovered {
        let back = if kind == WindowButton::Close { CLOSE_RED } else { color::hover() };
        ui.painter().rect_filled(rect, radius::MD, back);
    }
    let ink = if hovered { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
    let sign = Sign::new(rect.center(), ui.ctx().pixels_per_point());
    paint_sign(ui, kind, sign, ink);
    response
}

/// The square every sign fills, in whole physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sign {
    left: f32,
    top: f32,
    size: f32,
    line: f32,
    scale: f32,
}

impl Sign {
    fn new(center: Pos2, scale: f32) -> Self {
        let line = scale.round().max(1.0);
        let mut size = (10.0 * scale).round();
        // Both odd or both even, so that a line fits exactly in the middle.
        if (size - line) % 2.0 != 0.0 {
            size += 1.0;
        }
        let corner = center.to_vec2() * scale - vec2(size, size) / 2.0;
        Self { left: corner.x.round(), top: corner.y.round(), size, line, scale }
    }

    /// From pixels counted from the top left of the sign to points.
    fn at(self, x: f32, y: f32) -> Pos2 {
        pos2(self.left + x, self.top + y) / self.scale
    }

    fn rect(self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(self.at(x0, y0), self.at(x1, y1))
    }
}

fn paint_sign(ui: &Ui, kind: WindowButton, sign: Sign, ink: Color32) {
    let painter = ui.painter();
    let Sign { size, line, scale, .. } = sign;
    let half = line / 2.0;
    let stroke = Stroke::new(line / scale, ink);
    // A line is drawn around its middle, so it starts half its width inside.
    let square = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let rect = sign.rect(x0 + half, y0 + half, x1 - half, y1 - half);
        painter.rect_stroke(rect, Rounding::same(1.5), stroke);
    };
    match kind {
        WindowButton::Minimize => {
            let y = (size - line) / 2.0;
            painter.rect_filled(sign.rect(0.0, y, size, y + line), 0.0, ink);
        }
        WindowButton::Maximize => square(0.0, 0.0, size, size),
        WindowButton::Restore => {
            let shift = (2.0 * scale).round();
            square(0.0, shift, size - shift, size);
            painter.rect_filled(sign.rect(shift, 0.0, size, line), 0.0, ink);
            painter.rect_filled(sign.rect(size - line, line, size, size - shift), 0.0, ink);
        }
        WindowButton::Close => {
            let stroke = Stroke::new(stroke.width * 1.15, ink);
            let (near, far) = (half, size - half);
            painter.line_segment([sign.at(near, near), sign.at(far, far)], stroke);
            painter.line_segment([sign.at(far, near), sign.at(near, far)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_sit_on_whole_pixels() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for x in [18.0, 54.3, 1201.77] {
                let center = pos2(x, 16.0);
                let sign = Sign::new(center, scale);
                for value in
                    [sign.left, sign.top, sign.size, sign.line, (sign.size - sign.line) / 2.0]
                {
                    assert_eq!(value, value.round(), "{sign:?}");
                }
                let middle = sign.rect(0.0, 0.0, sign.size, sign.size).center();
                assert!(middle.distance(center) * scale <= 1.0);
            }
        }
        assert_eq!(Sign::new(pos2(18.0, 16.0), 1.0).size, 11.0);
        assert_eq!(Sign::new(pos2(18.0, 16.0), 1.5).line, 2.0);
    }
}
