//! The Screenshots page: the keys, what happens with a new one, and how it is
//! taken.

use std::path::Path;

use egui::Ui;
use rewarp::config::{Hotkey, ScreenshotCard, ScreenshotSettings, SnipBar};
use rewarp::read_text::{self, Stand};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{icons, Button, Toggle};

use super::commit;
use super::kit::{self, card, divider, row};
use super::recording::hotkey_row;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const SECONDS: [(u32, &str); 3] = [(3, "3 s"), (5, "5 s"), (10, "10 s")];

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Hotkeys", |ui| {
        hotkey_row(ui, state, Hotkey::Screenshot);
        divider(ui);
        hotkey_row(ui, state, Hotkey::QuickScreenshot);
        divider(ui);
        switch(ui, state, now, "Replace the Windows snipping tool", "Win + Shift + S and Print Screen open Rewarp instead.", |s| &mut s.win_shift_s);
        if state.snapshot.config.screenshots.win_shift_s && !is_default(ui, now) {
            divider(ui);
            row(ui, "Set as default in Windows", tr_ui("Pick Rewarp for MS-SCREENCLIP, so Windows never opens its own tool."), |ui| {
                if ui.add(Button::secondary(tr_ui("Open Windows settings"))).clicked() {
                    rewarp::snip_default::open_page();
                }
            });
        }
    });
    card(ui, "Capture", |ui| {
        row(ui, "Toolbar", tr_ui("The bar at the top while you take a screenshot."), |ui| {
            let options = SnipBar::ALL.map(|b| (b, b.label()));
            if let Some(chosen) = kit::segmented(ui, "snip_bar", &options, state.snapshot.config.screenshots.bar) {
                state.snapshot.config.screenshots.bar = chosen;
                commit(state, now);
            }
        });
        divider(ui);
        switch(ui, state, now, "Include the mouse cursor", "Shows your cursor in the screenshot.", |s| &mut s.pointer);
    });
    card(ui, "Copy text", |ui| more_languages(ui, now));
    card(ui, "After a screenshot", |ui| {
        switch(ui, state, now, "Copy to clipboard", "Paste it anywhere with Ctrl + V.", |s| &mut s.copy);
        divider(ui);
        switch(ui, state, now, "Save to your PC", "Keeps every screenshot in the Screenshots folder.", |s| &mut s.save);
        divider(ui);
        switch(ui, state, now, "Open the editor", "Go straight to editing after each screenshot.", |s| &mut s.edit);
        if !state.snapshot.config.screenshots.edit {
            divider(ui);
            preview(ui, state, now);
        }
        divider(ui);
        let folder = Path::new(&state.snapshot.config.library.folder).join("Screenshots");
        let shown = folder.to_string_lossy().into_owned();
        row(ui, "Screenshots folder", &shown, |ui| {
            if ui.add(Button::secondary(tr_ui("Open folder")).icon(icons::FOLDER_OPEN)).clicked() {
                let folder = shown.clone();
                std::thread::spawn(move || rewarp::win_ffi::reveal_in_explorer(&folder));
            }
        });
    });
}

/// The larger text reader is only there for those who want it.
fn more_languages(ui: &mut Ui, now: f64) {
    let id = egui::Id::new("text_models");
    let known = ui.data(|d| d.get_temp::<(f64, Stand)>(id)).filter(|(at, _)| (0.0..0.5).contains(&(now - at)));
    let stand = known.map_or_else(read_text::stand, |k| k.1);
    if known.is_none() {
        ui.data_mut(|d| d.insert_temp(id, (now, stand)));
    }
    let failed = egui::Id::new("text_models_failed");
    let about = match stand {
        Stand::Missing if ui.data(|d| d.get_temp(failed)).unwrap_or(false) => "The download stopped. Try again.",
        Stand::There => "Installed. Reads most languages and symbols on your screen.",
        _ => "Optional. Reads most languages and symbols on your screen.",
    };
    row(ui, "More languages", tr_ui(about), |ui| {
        let ctx = ui.ctx().clone();
        let changed = match stand {
            Stand::Missing => ui.add(Button::secondary(tr_ui("Download (90 MB)"))).clicked().then(|| {
                ctx.data_mut(|d| d.remove::<bool>(failed));
                let shown = ctx.clone();
                read_text::get(move |ok| {
                    shown.data_mut(|d| d.insert_temp(failed, !ok));
                    shown.request_repaint();
                });
            }),
            Stand::Coming(part) => {
                ui.add(Button::secondary(&format!("{} {part}%", tr_ui("Downloading"))).enabled(false));
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
                None
            }
            Stand::There => ui.add(Button::secondary(tr_ui("Remove"))).clicked().then(read_text::remove),
        };
        if changed.is_some() {
            ctx.data_mut(|d| d.remove::<(f64, Stand)>(id));
        }
    });
}

/// Whether Rewarp was chosen in Windows. Looked up now and then.
fn is_default(ui: &Ui, now: f64) -> bool {
    let id = egui::Id::new("snip_default");
    let known = ui.data(|d| d.get_temp::<(f64, bool)>(id)).filter(|(at, _)| (0.0..2.0).contains(&(now - at)));
    known.map_or_else(
        || {
            let chosen = rewarp::snip_default::is_chosen();
            ui.data_mut(|d| d.insert_temp(id, (now, chosen)));
            chosen
        },
        |k| k.1,
    )
}

fn preview(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(ui, "Preview", tr_ui("A small card in the corner with your screenshot."), |ui| {
        let options = ScreenshotCard::ALL.map(|c| (c, c.label()));
        if let Some(chosen) = kit::segmented(ui, "screenshot_card", &options, state.snapshot.config.screenshots.card) {
            state.snapshot.config.screenshots.card = chosen;
            commit(state, now);
        }
    });
    if state.snapshot.config.screenshots.card != ScreenshotCard::Off {
        divider(ui);
        seconds(ui, state, now, "Hide the preview after", "How long it stays on your screen.", |s| &mut s.card_secs);
    }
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
