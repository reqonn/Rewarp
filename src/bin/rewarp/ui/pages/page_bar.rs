//! The bar over the editors, an open clip and an open screenshot. It is as high
//! as the one of the main window, with the logo, the way back and the window
//! buttons at the very same places, so nothing moves from one page to the next.

use egui::{Align, Id, Layout, PointerButton, Pos2, Rect, Response, Sense, Ui, UiBuilder, ViewportCommand};
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::space;

use super::topbar::{self, window_controls, WINDOW_CONTROLS_W};
use crate::state::RewarpUiState;
use crate::ui::tr;

pub(in crate::ui) const H: f32 = topbar::BAR_H;

/// The place of the bar, and what the window has below it.
pub(in crate::ui) fn split(ctx: &egui::Context) -> [Rect; 2] {
    let whole = ctx.screen_rect();
    let edge = (whole.top() + H).min(whole.bottom());
    [whole.with_max_y(edge), whole.with_min_y(edge)]
}

/// Free space that moves the window. A double click maximizes it.
pub(in crate::ui) fn drag(ui: &mut Ui, state: &mut RewarpUiState, r: Rect) {
    if r.width() < 4.0 {
        return;
    }
    moves_window(state, &ui.interact(r, Id::new("page_bar_drag"), Sense::click_and_drag()));
}

/// The window goes where `handle` is dragged. A double click maximizes it.
pub(super) fn moves_window(state: &mut RewarpUiState, handle: &Response) {
    let ctx = &handle.ctx;
    if handle.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if handle.double_clicked() {
        state.frame.want_maximized = Some(!place::is_maximized(ctx));
        ctx.request_repaint();
    }
}

/// Draws the left end: logo and the way back, which `tip` explains. What comes
/// next, like the title, goes into the returned `Ui`. True: the user goes back.
pub(in crate::ui) fn left(ui: &mut Ui, state: &RewarpUiState, r: Rect, tip: &str) -> (Ui, bool) {
    let mut left = ui.new_child(UiBuilder::new().id_salt("page_bar_left").max_rect(r).layout(Layout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = space::XS;
    let logo = topbar::logo(&mut left, state).clicked();
    let back = topbar::back_arrow(&mut left, true).on_hover_text(tr(tip)).clicked();
    left.add_space(space::SM);
    (left, logo || back)
}

/// Draws the window buttons. The page's own buttons go into the returned `Ui`,
/// from the right; `from` is where the left side ends.
pub(in crate::ui) fn right(ui: &mut Ui, state: &mut RewarpUiState, r: Rect, from: f32) -> Ui {
    let controls = Rect::from_min_max(Pos2::new(r.right() - WINDOW_CONTROLS_W, r.top()), r.max);
    let mut end = ui.new_child(UiBuilder::new().id_salt("page_bar_window").max_rect(controls).layout(place::from_right()));
    window_controls(&mut end, state);
    let own = Rect::from_min_max(Pos2::new(from, r.top()), Pos2::new(controls.left() - space::LG, r.bottom()));
    let mut own = ui.new_child(UiBuilder::new().id_salt("page_bar_right").max_rect(own).layout(place::from_right()));
    own.spacing_mut().item_spacing.x = space::SM;
    own
}
