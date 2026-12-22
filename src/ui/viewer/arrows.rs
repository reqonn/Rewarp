//! The arrows to the previous and next clip at the window's edges.

use super::*;
use rewarp::ui_kit::theme::radius;

const SIZE: Vec2 = Vec2::new(36.0, 52.0);
const FROM_EDGE: f32 = 14.0;

/// Where the arrows are, previous first. They are cut off at the window's edge.
pub(super) fn places(screen: Rect) -> [Rect; 2] {
    let y = screen.center().y;
    [screen.left() + FROM_EDGE, screen.right() - FROM_EDGE]
        .map(|x| Rect::from_center_size(Pos2::new(x, y), SIZE).intersect(screen))
}

/// Draws both and returns the clip whose arrow was clicked.
pub(super) fn show(ui: &mut Ui, f: &ViewerFrame, screen: Rect, alpha: f32) -> Option<i64> {
    if alpha <= 0.01 {
        return None;
    }
    let [left, right] = places(screen);
    let back = arrow(ui, f, left, f.prev_clip_id, false, alpha);
    let on = arrow(ui, f, right, f.next_clip_id, true, alpha);
    back.or(on)
}

fn arrow(ui: &mut Ui, f: &ViewerFrame, rect: Rect, to: Option<i64>, forward: bool, alpha: f32) -> Option<i64> {
    let id = Id::new(("viewer_arrow", forward));
    let sense = if to.is_some() { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let hot = to.is_some() && resp.hovered();
    let outwards = if forward { 1.0 } else { -1.0 };

    let push = 2.0 * ease_out_cubic(f.ctx.animate_bool_with_time(id, hot, 0.12)) + swap::arrow_nudge(f.ctx, forward);
    let edge_x = if forward { rect.right() - FROM_EDGE } else { rect.left() + FROM_EDGE };
    let middle = Pos2::new(edge_x, rect.center().y);
    let tip = middle + Vec2::new(outwards * (6.0 + push), 0.0);
    let strength = match (to, hot) {
        (None, _) => 0.3,
        (_, false) => 0.8,
        (_, true) => 1.0,
    };
    let stroke = Stroke::new(2.0_f32, color::TEXT.gamma_multiply(strength * alpha));
    let end = |y: f32| tip + Vec2::new(-outwards * 12.0, y);
    ui.painter().add(egui::Shape::line(vec![end(-11.0), tip, end(11.0)], stroke));

    if hot {
        f.ctx.set_cursor_icon(CursorIcon::PointingHand);
        paint_name(ui, tr_ui(if forward { "Next clip" } else { "Previous clip" }), middle, alpha);
    }
    to.filter(|_| resp.clicked())
}

fn paint_name(ui: &Ui, name: &str, middle: Pos2, alpha: f32) {
    let ctx = ui.ctx();
    let screen = ctx.screen_rect();
    let mut painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::new("viewer_arrow_name")));
    painter.multiply_opacity(alpha);
    let galley = painter.layout_no_wrap(name.to_owned(), FontId::proportional(12.5), Color32::WHITE);
    let size = galley.size() + Vec2::new(24.0, 12.0);
    let left = (middle.x - size.x / 2.0).min(screen.right() - 8.0 - size.x).max(screen.left() + 8.0);
    let rect = Rect::from_min_size(Pos2::new(left, middle.y - 23.0 - size.y), size);
    painter.rect_filled(rect, radius::MD, color::POPOVER);
    painter.galley(rect.min + Vec2::new(12.0, 6.0), galley, Color32::WHITE);
}
