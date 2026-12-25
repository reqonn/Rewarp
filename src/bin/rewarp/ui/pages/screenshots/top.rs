//! The line above the screenshots, and what is said when there are none.

use std::path::Path;

use egui::{Align, Align2, Layout, Pos2, RichText, Sense, Ui, Vec2};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{icons, Button};
use rewarp::win_ffi::reveal_in_explorer;

use super::{Only, Order, Screenshots};
use crate::state::RewarpUiState;
use crate::ui::pages::library::{dropdown, filter_button, open_dropdown, style_toggle};
use crate::ui::pages::{game_label, widgets};
use crate::ui::tr_ui;

pub(super) fn header(ui: &mut Ui, state: &mut RewarpUiState, folder: &Path) {
    widgets::above_scroll(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(r.left_top(), Align2::LEFT_TOP, tr_ui("Screenshots"), text::heading(), color::TEXT);
        let any = state.pages.screenshots.list.as_ref().map(|l| !l.is_empty());
        if any.is_some() {
            let count = state.pages.screenshots.shown().len();
            let line = format!("{count} {}", tr_ui(if count == 1 { "picture" } else { "pictures" }));
            ui.painter().text(Pos2::new(r.left(), r.bottom() + 1.5), Align2::LEFT_BOTTOM, line, text::body(), color::TEXT_MUTED);
        }
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        right.spacing_mut().item_spacing.x = space::SM;
        if any == Some(true) {
            style_toggle(&mut right, state);
            order(&mut right, &mut state.pages.screenshots);
            filter(&mut right, &mut state.pages.screenshots);
        }
        if right.add(Button::secondary(tr_ui("Open folder")).icon(icons::FOLDER_OPEN)).clicked() {
            let folder = folder.to_string_lossy().into_owned();
            std::thread::spawn(move || reveal_in_explorer(&folder));
        }
    });
}

fn order(ui: &mut Ui, page: &mut Screenshots) {
    let all = [(Order::Newest, "Newest"), (Order::Oldest, "Oldest"), (Order::Largest, "Largest")];
    let items: Vec<(Order, String, bool)> = all.iter().map(|(o, name)| (*o, tr_ui(name).to_owned(), page.order == *o)).collect();
    let now = items.iter().find(|i| i.2).map_or("", |i| i.1.as_str());
    let button = filter_button(ui, now, false);
    if button.clicked() {
        open_dropdown(ui, "screenshot_order");
    }
    if let Some(pick) = dropdown(ui, "screenshot_order", button.rect, 160.0, &items) {
        page.order = pick;
    }
}

fn filter(ui: &mut Ui, page: &mut Screenshots) {
    let mut games: Vec<&String> = page.list.iter().flatten().map(|s| &s.game).filter(|g| !g.is_empty()).collect();
    games.sort_unstable();
    games.dedup();
    let label = |only: &Only| match only {
        Only::All => tr_ui("All screenshots").to_owned(),
        Only::Favorites => tr_ui("Favorites").to_owned(),
        Only::Game(game) => tr_ui(game_label(game)).to_owned(),
    };
    let choices = [Only::All, Only::Favorites].into_iter().chain(games.into_iter().cloned().map(Only::Game));
    let items: Vec<(Only, String, bool)> = choices.map(|o| (o.clone(), label(&o), page.only == o)).collect();
    let button = filter_button(ui, &label(&page.only), page.only != Only::All);
    if button.clicked() {
        open_dropdown(ui, "screenshot_filter");
    }
    if let Some(pick) = dropdown(ui, "screenshot_filter", button.rect, 220.0, &items) {
        let query = page.query.clone();
        page.look_for(pick, query);
    }
}

/// Instead of the pictures: why there are none.
pub(super) fn nothing(ui: &mut Ui, state: &RewarpUiState) {
    let page = &state.pages.screenshots;
    let none_at_all = page.list.as_ref().is_some_and(Vec::is_empty);
    let words = if none_at_all {
        "No screenshots yet"
    } else if !page.query.is_empty() {
        "No screenshots match your search"
    } else {
        "No favorites yet"
    };
    ui.add_space(space::XXL * 4.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(tr_ui(words)).font(text::title()).color(color::TEXT));
        if !none_at_all {
            return;
        }
        let key = &state.snapshot.config.keys.screenshot;
        ui.add_space(space::XS);
        ui.label(RichText::new(tr_ui("Press this key anywhere to take one")).font(text::body()).color(color::TEXT_MUTED));
        ui.add_space(space::MD);
        let (r, _) = ui.allocate_exact_size(Vec2::new(widgets::keycap_width(ui, key), 28.0), Sense::hover());
        widgets::keycap(ui, r.left_center(), key);
    });
}
