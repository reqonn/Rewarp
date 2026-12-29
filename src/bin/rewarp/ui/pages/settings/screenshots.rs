//! The Screenshots page: what happens with a new one, and how it is
//! taken.

use std::path::Path;

use egui::Ui;
use rewarp::config::{ScreenshotCard, ScreenshotSettings, SnipBar, DYNAMIC_DRAG_PX_RANGE, DYNAMIC_DOUBLE_MS_RANGE};
use rewarp::read_text::{self, Stand};
use rewarp::screenshot::app;
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{Button, Toggle};

use super::{commit, commit_soon};
use super::kit::{self, card, divider, row};
use super::recording::SLIDER_W;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const SECONDS: [(u32, &str); 3] = [(3, "3 s"), (5, "5 s"), (10, "10 s")];
const VALUE_W: f32 = 80.0;

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Capture", |ui| {
        default_app_row(ui, now);
        divider(ui);
        row(ui, "Toolbar", tr_ui("The bar at the top while you take a screenshot."), |ui| {
            let options = SnipBar::ALL.map(|b| (b, b.label()));
            if let Some(chosen) = kit::segmented(ui, "snip_bar", &options, state.snapshot.config.screenshots.bar) {
                state.snapshot.config.screenshots.bar = chosen;
                commit(state, now);
            }
        });
        divider(ui);
        switch(ui, state, now, "Show mouse cursor", "Shows your cursor in the screenshot.", |s| &mut s.pointer);
        divider(ui);
        row(ui, "Dynamic double-click", tr_ui("0 uses the Windows setting, or choose milliseconds."), |ui| {
            let mut value = state.snapshot.config.screenshots.dynamic_double_ms as f32;
            let label = if value == 0.0 { tr_ui("System").to_owned() } else { format!("{} ms", value as u32) };
            kit::value_label(ui, &label, VALUE_W);
            let range = *DYNAMIC_DOUBLE_MS_RANGE.start() as f32..=*DYNAMIC_DOUBLE_MS_RANGE.end() as f32;
            if kit::slider(ui, "dynamic_double_ms", &mut value, range, SLIDER_W) {
                state.snapshot.config.screenshots.dynamic_double_ms = value.round() as u32;
                commit_soon(ui, state, now);
            }
        });
        divider(ui);
        row(ui, "Dynamic drag threshold", tr_ui("Pixels moved before selecting an area."), |ui| {
            let mut value = state.snapshot.config.screenshots.dynamic_drag_px as f32;
            kit::value_label(ui, &format!("{} px", value as u32), VALUE_W);
            let range = *DYNAMIC_DRAG_PX_RANGE.start() as f32..=*DYNAMIC_DRAG_PX_RANGE.end() as f32;
            if kit::slider(ui, "dynamic_drag_px", &mut value, range, SLIDER_W) {
                state.snapshot.config.screenshots.dynamic_drag_px = value.round() as u32;
                commit_soon(ui, state, now);
            }
        });
    });
    card(ui, "After a screenshot", |ui| {
        copy_row(ui, state, now);
        divider(ui);
        save_row(ui, state, now);
        divider(ui);
        folder_row(ui, state);
        divider(ui);
        switch(ui, state, now, "Open the editor", "Go straight to editing after each screenshot.", |s| &mut s.edit);
        if !state.snapshot.config.screenshots.edit {
            divider(ui);
            preview(ui, state, now);
        }
    });
    card(ui, "Copy text", |ui| more_languages(ui, now));
}

fn folder_row(ui: &mut Ui, state: &RewarpUiState) {
    let folder = Path::new(&state.snapshot.config.library.folder).join("Screenshots");
    let folder = folder.to_string_lossy().into_owned();
    row(ui, "Screenshots folder", &kit::path(&folder), |ui| {
        if ui.add(Button::secondary(tr_ui("Open folder"))).clicked() {
            std::thread::spawn(move || rewarp::win_ffi::reveal_in_explorer(&folder));
        }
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

/// Who opens with Win+Shift+S is chosen in the Windows settings. Also in the
/// first setup and in what is new.
pub(in crate::ui::pages) fn default_app_row(ui: &mut Ui, now: f64) {
    let id = egui::Id::new("screenshot_app");
    let known = ui.data(|d| d.get_temp::<(f64, bool)>(id)).filter(|(at, _)| (0.0..1.0).contains(&(now - at)));
    let chosen = known.map_or_else(app::is_chosen, |k| k.1);
    if known.is_none() {
        ui.data_mut(|d| d.insert_temp(id, (now, chosen)));
    }
    let about = if chosen {
        "Win + Shift + S and Print Screen open Rewarp."
    } else {
        "Choose Rewarp for MS-SCREENCLIP to open it with Win + Shift + S."
    };
    row(ui, "Default app for screenshots", tr_ui(about), |ui| {
        if ui.add(Button::secondary(tr_ui("Open Windows settings"))).clicked() {
            app::open_choice();
        }
    });
}

fn copy_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    switch(ui, state, now, "Copy to clipboard", "Paste screenshots and screen recordings with Ctrl + V.", |s| &mut s.copy);
}

pub(super) fn save_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    switch(ui, state, now, "Save to your PC", "Keeps every screenshot in the Screenshots folder.", |s| &mut s.save);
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
