//! Favorite screenshots, on the page with the favorite clips.

use egui::{RichText, Ui};
use rewarp::ui_kit::theme::{color, space, text};

use super::{finish, grid, picked, tend, Place, Screenshots};
use crate::state::RewarpUiState;
use crate::state::SortOrder;
use crate::ui::tr_ui;

impl Screenshots {
    /// How many there are, with the filter and the search of the page.
    pub(in crate::ui::clean) fn starred(&self) -> usize {
        if self.place == Place::Favorites { self.shown().len() } else { 0 }
    }
}

/// Before the page is drawn.
pub(in crate::ui::clean) fn before(ui: &Ui, state: &mut RewarpUiState, now: f64) {
    tend(ui.ctx(), state, Place::Favorites, now);
    let query = state.browsing.search.trim().to_lowercase();
    let page = &mut state.clean.screenshots;
    page.starred = (state.clean.game_filter.clone(), state.browsing.sort == SortOrder::Oldest);
    page.look_for(page.only.clone(), query);
}

/// The pictures, `below` the clips or alone. True when one was clicked.
pub(in crate::ui::clean) fn section(ui: &mut Ui, state: &mut RewarpUiState, below: bool) -> bool {
    let shots = state.clean.screenshots.shown();
    if shots.is_empty() {
        return false;
    }
    let page = &mut state.clean.screenshots;
    if !page.picked.is_empty() && page.large.is_none() && page.menu.is_none() && !ui.ctx().wants_keyboard_input() {
        picked::keys(ui, page, &shots);
    }
    if below {
        ui.label(RichText::new(tr_ui("Screenshots")).font(text::title()).color(color::TEXT));
        ui.add_space(space::MD);
    }
    let hit = grid(ui, state, &shots);
    if hit {
        // Clips or screenshots are chosen, not both.
        state.marked.clear();
    }
    hit
}

/// After everything else.
pub(in crate::ui::clean) fn after(ui: &Ui, state: &mut RewarpUiState, hit: bool, now: f64) {
    finish(ui, state, hit, now);
}
