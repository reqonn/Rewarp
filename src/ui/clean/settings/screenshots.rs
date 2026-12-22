//! The Screenshots page: the keys, what happens with a new one, and how it is
//! taken.

use std::path::Path;

use egui::Ui;
use rewarp::config::{Hotkey, ScreenshotCard, ScreenshotSettings};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{icons, Button, Toggle};

use super::commit;
use super::kit::{self, card, divider, row};
use super::recording::hotkey_row;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const SECONDS: [(u32, &str); 3] = [(3, "3 s"), (5, "5 s"), (10, "10 s")];

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Keys", |ui| {
        hotkey_row(ui, state, Hotkey::Screenshot);
        divider(ui);
        hotkey_row(ui, state, Hotkey::QuickScreenshot);
        divider(ui);
        switch(ui, state, now, "Replace the Windows snipping tool", "Win + Shift + S and Print Screen open Rewarp.", |s| &mut s.win_shift_s);
    });
    card(ui, "After a screenshot", |ui| {
        switch(ui, state, now, "Copy it", "Ready to paste right away.", |s| &mut s.copy);
        divider(ui);
        switch(ui, state, now, "Save it", "When off, it is only kept once you open it.", |s| &mut s.save);
        divider(ui);
        switch(ui, state, now, "Open the editor", "Right away, instead of the preview.", |s| &mut s.edit);
        if state.snapshot.config.screenshots.edit {
            return;
        }
        divider(ui);
        row(ui, "Preview in the corner", tr_ui("Shows what you took."), |ui| {
            let options = ScreenshotCard::ALL.map(|c| (c, c.label()));
            let now_on = state.snapshot.config.screenshots.card;
            if let Some(chosen) = kit::segmented(ui, "screenshot_card", &options, now_on) {
                state.snapshot.config.screenshots.card = chosen;
                commit(state, now);
            }
        });
        if state.snapshot.config.screenshots.card != ScreenshotCard::Off {
            divider(ui);
            seconds(ui, state, now, "Preview stays", "Swipe it to the right to send it away.", |s| &mut s.card_secs);
        }
    });
    card(ui, "Taking one", |ui| {
        switch(ui, state, now, "Show the mouse pointer", "Also in the picture.", |s| &mut s.pointer);
        divider(ui);
        seconds(ui, state, now, "Delay", "How long the Delay button waits.", |s| &mut s.delay_secs);
    });
    card(ui, "Folder", |ui| {
        let folder = Path::new(&state.snapshot.config.library.folder).join("Screenshots");
        let shown = folder.to_string_lossy().into_owned();
        row(ui, "Where they are", &shown, |ui| {
            if ui.add(Button::secondary(tr_ui("Open folder")).icon(icons::FOLDER_OPEN)).clicked() {
                let folder = shown.clone();
                std::thread::spawn(move || rewarp::win_ffi::reveal_in_explorer(&folder));
            }
        });
    });
}

fn switch(ui: &mut Ui, state: &mut RewarpUiState, now: f64, name: &str, about: &'static str, of: fn(&mut ScreenshotSettings) -> &mut bool) {
    row(ui, name, tr_ui(about), |ui| {
        let on = of(&mut state.snapshot.config.screenshots);
        if ui.add(Toggle::new(on, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
}

fn seconds(ui: &mut Ui, state: &mut RewarpUiState, now: f64, name: &str, about: &'static str, of: fn(&mut ScreenshotSettings) -> &mut u32) {
    row(ui, name, tr_ui(about), |ui| {
        let secs = of(&mut state.snapshot.config.screenshots);
        if let Some(chosen) = kit::segmented(ui, name, &SECONDS, *secs) {
            *secs = chosen;
            commit(state, now);
        }
    });
}
