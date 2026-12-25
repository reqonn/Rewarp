//! The bar over the editors. As high as the one of the main window, with the
//! logo, the way back and the window buttons at the very same places, so that
//! nothing moves from one page to the next.

use egui::{Align, Layout, Pos2, Rect, Ui, UiBuilder};
use rewarp::ui_kit::theme::space;

use super::topbar::{self, window_controls, WINDOW_CONTROLS_W};
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

pub(in crate::ui) const H: f32 = topbar::BAR_H;

/// Draws the left end: logo and the way back, which `tip` explains. What comes
/// next, like the title, goes into the returned `Ui`. True: the user goes back.
pub(in crate::ui) fn left(ui: &mut Ui, state: &RewarpUiState, r: Rect, tip: &str) -> (Ui, bool) {
    let mut left = ui.new_child(UiBuilder::new().id_salt("page_bar_left").max_rect(r).layout(Layout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = space::XS;
    let logo = topbar::logo(&mut left, state).clicked();
    let back = topbar::back_arrow(&mut left, true).on_hover_text(tr_ui(tip)).clicked();
    left.add_space(space::SM);
    (left, logo || back)
}

/// Draws the window buttons. The page's own buttons go into the returned `Ui`,
/// from the right; `from` is where the left side ends.
pub(in crate::ui) fn right(ui: &mut Ui, state: &mut RewarpUiState, r: Rect, from: f32) -> Ui {
    let controls = Rect::from_min_max(Pos2::new(r.right() - WINDOW_CONTROLS_W, r.top()), r.max);
    let mut end = ui.new_child(UiBuilder::new().id_salt("page_bar_window").max_rect(controls).layout(Layout::right_to_left(Align::Center)));
    let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
    window_controls(&mut end, &ui.ctx().clone(), state, max);
    let own = Rect::from_min_max(Pos2::new(from, r.top()), Pos2::new(controls.left() - space::LG, r.bottom()));
    let mut own = ui.new_child(UiBuilder::new().id_salt("page_bar_right").max_rect(own).layout(Layout::right_to_left(Align::Center)));
    own.spacing_mut().item_spacing.x = space::SM;
    own
}
