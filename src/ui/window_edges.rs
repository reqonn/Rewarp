//! Grab areas along the window's edges and corners. The window has no
//! Windows frame, so resizing it with the mouse starts here.

use super::*;
use egui::viewport::ResizeDirection as Dir;

/// How far the edges and the corners reach into the window.
const EDGE: f32 = 5.0;
const CORNER: f32 = 14.0;

pub(in crate::ui) fn render(ctx: &egui::Context, state: &RewarpUiState) {
    if state.frame.fullscreen_applied || ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let s = ctx.screen_rect();
    let (l, t, r, b) = (s.left(), s.top(), s.right(), s.bottom());
    let area = |x0, y0, x1, y1| Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
    let spots = [
        (area(l + CORNER, t, r - CORNER, t + EDGE), Dir::North, CursorIcon::ResizeVertical),
        (area(l + CORNER, b - EDGE, r - CORNER, b), Dir::South, CursorIcon::ResizeVertical),
        (area(l, t + CORNER, l + EDGE, b - CORNER), Dir::West, CursorIcon::ResizeHorizontal),
        (area(r - EDGE, t + CORNER, r, b - CORNER), Dir::East, CursorIcon::ResizeHorizontal),
        (area(l, t, l + CORNER, t + EDGE), Dir::NorthWest, CursorIcon::ResizeNwSe),
        (area(r - CORNER, t, r, t + EDGE), Dir::NorthEast, CursorIcon::ResizeNeSw),
        (area(l, b - CORNER, l + CORNER, b), Dir::SouthWest, CursorIcon::ResizeNeSw),
        (area(r - CORNER, b - CORNER, r, b), Dir::SouthEast, CursorIcon::ResizeNwSe),
    ];
    let Some(at) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    // Only the spot under the pointer exists, so nothing else pays for it.
    let Some((rect, dir, cursor)) = spots.into_iter().find(|(rect, ..)| rect.contains(at)) else { return };
    let busy = ctx.input(|i| i.pointer.any_down()) && !ctx.input(|i| i.pointer.any_pressed());
    if busy {
        return;
    }
    egui::Area::new(Id::new("window_edge")).order(Order::Debug).constrain(false).fixed_pos(rect.min).show(ctx, |ui| {
        let (_, resp) = ui.allocate_exact_size(rect.size(), Sense::drag());
        ctx.set_cursor_icon(cursor);
        if resp.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    });
}
