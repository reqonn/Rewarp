//! Settings > Audio: whether sounds get tracks of their own, and which apps.

use egui::{Id, Ui, Vec2};
use rewarp::config::app_name;
use rewarp::ui_kit::theme::space;

use super::kit::{self, divider, row};
use super::open_apps::{OpenApp, OpenApps};
use super::{audio::is_rewarp, commit};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{menu_divider, menu_heading};
use crate::ui::tr_ui;

const MENU_W: f32 = 320.0;
const MOST_H: f32 = 340.0;

pub(super) fn tracks(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let many = state.snapshot.config.sound.separate_tracks;
    let about = if many { "Change each sound on its own later, in games and on the desktop." } else { "All sounds together in one track." };
    row(ui, "Audio tracks", tr_ui(about), |ui| {
        if let Some(chosen) = kit::segmented(ui, "audio_tracks", &[(false, "Single"), (true, "Multiple")], many) {
            let sound = &mut state.snapshot.config.sound;
            sound.separate_tracks = chosen;
            if chosen && !sound.apps().iter().skip(1).any(|app| app.is_used()) {
                // Something to start with: chat and music.
                (sound.voice.on, sound.music.on) = (true, true);
            }
            kit::close_dropdowns(ui.ctx());
            commit(state, now);
        }
    });
    if !many {
        return;
    }
    divider(ui);
    row(ui, "Apps with their own track", tr_ui("Up to four. All other sounds stay with the game."), |ui| {
        add_menu(ui, state, now);
    });
    let apps: Vec<String> = state.snapshot.config.sound.apps().iter().filter(|app| app.is_used()).map(|app| app.app.clone()).collect();
    if apps.is_empty() {
        return;
    }
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
        for app in &apps {
            if kit::chip(ui, &app_name(app)) {
                remove = Some(app);
            }
        }
    });
    ui.add_space(space::LG);
    if let Some(app) = remove {
        state.snapshot.config.sound.remove_app(app);
        commit(state, now);
    }
}

/// Those with sound first, then the others that are open.
fn add_menu(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let id = Id::new(("clean_settings_dd", "app_tracks"));
    let (resp, open) = kit::dropdown_button(ui, id, tr_ui("Add"), 96.0);
    if resp.clicked() && open {
        state.settings.open_apps = OpenApps::look(ui.ctx(), state.snapshot.sound.playing.clone());
    }
    if !open {
        return;
    }
    let mut picked = None;
    kit::dropdown_menu(ui, id, resp.rect, MENU_W, |ui| {
        let sound = &state.snapshot.config.sound;
        let full = sound.apps().iter().all(|app| app.is_used());
        let on = |app: &OpenApp| sound.has_app(&app.exe);
        // With all tracks taken, only taking one off is left to do.
        let offered = |app: &OpenApp| !is_rewarp(&app.exe) && (!full || on(app));
        let apps = &mut state.settings.open_apps;
        let (Some(loud), Some(quiet)) = (apps.has(|a| offered(a) && a.plays), apps.has(|a| offered(a) && !a.plays)) else {
            kit::option_disabled(ui, "Loading...", "");
            return false;
        };
        if !loud && !quiet {
            kit::option_disabled(ui, "No other apps are open", "");
            return false;
        }
        egui::ScrollArea::vertical().id_salt("app_tracks_scroll").max_height(MOST_H).min_scrolled_height(MOST_H).show(ui, |ui| {
            if loud {
                menu_heading(ui, "With sound");
                picked = apps.rows(ui, |a| offered(a) && a.plays, on);
            }
            if loud && quiet {
                menu_divider(ui);
            }
            if quiet {
                menu_heading(ui, "Open right now");
                picked = apps.rows(ui, |a| offered(a) && !a.plays, on).or(picked.take());
            }
        });
        picked.is_some()
    });
    if let Some(exe) = picked {
        let sound = &mut state.snapshot.config.sound;
        if sound.has_app(&exe) {
            sound.remove_app(&exe);
        } else {
            sound.add_app(&exe);
        }
        commit(state, now);
    }
}
