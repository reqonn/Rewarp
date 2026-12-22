//! Settings > Games > Game list: what else counts as a game, and what never
//! does. Both are chosen from the apps that are open, as a file, or by name.

use std::sync::{Arc, OnceLock};

use egui::{Align, ColorImage, Id, Layout, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::game_detector::{enumerate_running_window_apps, normalize_game_entry};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::Button;

use super::commit;
use super::kit::{self, card, row};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{menu_divider, menu_heading, menu_item, ItemKind};
use crate::ui::tr_ui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GameList {
    /// `config.games.added`: always treated as games.
    Added,
    /// `config.games.ignored`: never treated as games.
    Ignored,
}

/// An app with a window, as the menu shows it.
struct OpenApp {
    name: String,
    exe: String,
    icon: Option<ColorImage>,
}

/// The apps that were open when the menu was. Looked up in the background:
/// names and icons are read from their files.
#[derive(Default)]
pub struct OpenApps {
    found: Arc<OnceLock<Vec<OpenApp>>>,
    icons: Vec<Option<TextureHandle>>,
}

const ICON: f32 = 18.0;

impl OpenApps {
    fn look(ctx: &egui::Context) -> Self {
        let me = Self::default();
        let (out, ctx) = (me.found.clone(), ctx.clone());
        let side = (ICON * ctx.pixels_per_point() * 2.0).round() as i32;
        std::thread::spawn(move || {
            let one = |app: rewarp::game_detector::RunningWindowApp| OpenApp {
                name: app.name(),
                icon: app.file.as_deref().and_then(|f| rewarp::local_game_icons::program_icon(f, side)).map(|p| {
                    ColorImage::from_rgba_unmultiplied([p.width() as usize, p.height() as usize], p.as_raw())
                }),
                exe: app.exe_name,
            };
            let mut apps: Vec<OpenApp> = enumerate_running_window_apps().into_iter().map(one).collect();
            apps.sort_by_cached_key(|a| a.name.to_lowercase());
            let _ = out.set(apps);
            ctx.request_repaint();
        });
        me
    }
}

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| list(ui, state, now, GameList::Added, "Added games", "For games Rewarp doesn't find by itself."));
    card(ui, "", |ui| list(ui, state, now, GameList::Ignored, "Ignored apps", "These are never recorded as a game."));
    kit::caption(ui, tr_ui("Rewarp only looks at window names. It never touches the game itself."));
}

fn list(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList, title: &str, desc: &str) {
    row(ui, title, tr_ui(desc), |ui| add_menu(ui, state, now, which));
    if state.settings.typing_in == Some(which) {
        by_name(ui, state, now, which);
    }
    let entries = lists(state, which).0.clone();
    if entries.is_empty() {
        return;
    }
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(space::SM);
        for (i, e) in entries.iter().enumerate() {
            if kit::chip(ui, e) {
                remove = Some(i);
            }
        }
    });
    ui.add_space(space::LG);
    if let Some(i) = remove {
        lists(state, which).0.remove(i);
        commit(state, now);
    }
}

fn add_menu(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList) {
    let id = Id::new(("clean_settings_dd", "open_apps", which == GameList::Added));
    let (resp, open) = kit::dropdown_button(ui, id, tr_ui("Add"), 96.0);
    if resp.clicked() && open {
        state.settings.open_apps = OpenApps::look(ui.ctx());
    }
    if !open {
        return;
    }
    kit::dropdown_menu(ui, id, resp.rect, 320.0, |ui| {
        menu_heading(ui, "Open right now");
        let mut done = open_apps(ui, state, now, which);
        menu_divider(ui);
        if menu_item(ui, "Choose a file…", ItemKind::Normal, None) {
            if let Some(chosen) = rewarp::win_ffi::pick_exe_file_dialog() {
                add(state, which, &chosen, now);
            }
            done = true;
        }
        if menu_item(ui, "Type a name…", ItemKind::Normal, None) {
            state.settings.typing_in = Some(which);
            state.settings.typed_game.clear();
            done = true;
        }
        done
    });
}

/// Returns true when one was picked. One that is on the list is taken off it.
fn open_apps(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList) -> bool {
    let mut pictures = std::mem::take(&mut state.settings.open_apps.icons);
    let found = state.settings.open_apps.found.clone();
    let Some(apps) = found.get() else {
        kit::option_disabled(ui, "Loading...", "");
        return false;
    };
    if apps.is_empty() {
        kit::option_disabled(ui, "No other apps are open", "");
        return false;
    }
    if pictures.is_empty() {
        let load = |i: &ColorImage| ui.ctx().load_texture("open_app", i.clone(), TextureOptions::LINEAR);
        pictures = apps.iter().map(|a| a.icon.as_ref().map(load)).collect();
    }
    let mut picked = None;
    egui::ScrollArea::vertical().id_salt("open_apps_scroll").max_height(300.0).show(ui, |ui| {
        for (app, icon) in apps.iter().zip(&pictures) {
            let entry = normalize_game_entry(&app.exe);
            let on = lists(state, which).0.iter().any(|x| x.eq_ignore_ascii_case(&entry));
            let paint = |ui: &mut Ui, r: egui::Rect| match icon {
                Some(icon) => crate::ui::editor::picture(ui, r, Some(icon), None),
                None => {
                    icons::paint(ui.painter(), r.center(), icons::WINDOW, ICON, color::TEXT_DIM);
                }
            };
            if kit::app_option(ui, ICON, &app.name, &app.exe, on, paint) {
                picked = Some((entry, on));
            }
        }
    });
    state.settings.open_apps.icons = pictures;
    match picked {
        Some((entry, true)) => {
            lists(state, which).0.retain(|x| !x.eq_ignore_ascii_case(&entry));
            commit(state, now);
            true
        }
        Some((entry, false)) => {
            add(state, which, &entry, now);
            true
        }
        None => false,
    }
}

/// For a game that is not open, or one that is only told by its title.
fn by_name(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList) {
    let mut typed = std::mem::take(&mut state.settings.typed_game);
    let (mut take, mut close) = (false, false);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let resp = kit::text_field(ui, &mut typed, "Game.exe or title", 260.0, false);
        if typed.is_empty() && !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        take = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        take |= ui.add(Button::secondary(tr_ui("Add"))).clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = ui.add(Button::ghost(tr_ui("Cancel"))).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    });
    ui.add_space(space::LG);
    if take && !typed.trim().is_empty() {
        add(state, which, typed.trim(), now);
        close = true;
    }
    if close {
        state.settings.typing_in = None;
    } else {
        state.settings.typed_game = typed;
    }
}

/// The list itself and the other one.
fn lists(state: &mut RewarpUiState, which: GameList) -> (&mut Vec<String>, &mut Vec<String>) {
    let games = &mut state.snapshot.config.games;
    match which {
        GameList::Added => (&mut games.added, &mut games.ignored),
        GameList::Ignored => (&mut games.ignored, &mut games.added),
    }
}

/// An app is only ever on one of them.
fn add(state: &mut RewarpUiState, which: GameList, raw: &str, now: f64) {
    let entry = normalize_game_entry(raw);
    if entry.is_empty() {
        return;
    }
    let (mine, other) = lists(state, which);
    other.retain(|x| !x.eq_ignore_ascii_case(&entry));
    if !mine.iter().any(|x| x.eq_ignore_ascii_case(&entry)) {
        mine.push(entry);
    }
    commit(state, now);
}
