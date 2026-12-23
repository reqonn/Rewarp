//! Settings > Games > Game list: what else counts as a game, and what never
//! does. Both are chosen from the apps that are open, as a file, or by name.

use std::sync::{Arc, OnceLock};

use egui::{Align, ColorImage, Id, Key, Layout, Rect, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::game_detector::{enumerate_running_window_apps, normalize_game_entry};
use rewarp::local_game_icons::{installed_names, suggest, InstalledName};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::Button;

use super::commit;
use super::kit::{self, card, row};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{forget_menu, menu_divider, menu_heading, menu_item, popup_menu, ItemKind};
use crate::ui::game_badge::paint_game_badge;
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
const FIELD_W: f32 = 260.0;
const MENU_W: f32 = 320.0;
/// The most names suggested at once.
const MOST_SUGGESTED: usize = 6;
const SUGGESTIONS: &str = "game_suggestions";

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

/// The name of a game while it is typed, with what is installed to go with it.
pub struct TypedGame {
    list: GameList,
    text: String,
    installed: Arc<OnceLock<Vec<InstalledName>>>,
    /// What fits the text, and the text and list it was looked up for.
    shown: Vec<InstalledName>,
    shown_for: Option<(String, Vec<String>)>,
    /// The one the arrow keys are on.
    mark: Option<usize>,
    open: bool,
}

impl TypedGame {
    fn new(list: GameList, ctx: &egui::Context) -> Self {
        let installed = Arc::new(OnceLock::new());
        let (out, ctx) = (Arc::clone(&installed), ctx.clone());
        std::thread::spawn(move || {
            let _ = out.set(installed_names());
            ctx.request_repaint();
        });
        Self { list, text: String::new(), installed, shown: Vec::new(), shown_for: None, mark: None, open: true }
    }

    /// Only when the text or the list is another one. What is `listed` is left out.
    fn look_up(&mut self, listed: &[String]) {
        if self.shown_for.as_ref().is_some_and(|(text, list)| *text == self.text && list == listed) {
            return;
        }
        let Some(installed) = self.installed.get() else { return };
        let mut fitting = suggest(installed, &self.text, MOST_SUGGESTED + listed.len());
        fitting.retain(|found| !listed.iter().any(|entry| entry.eq_ignore_ascii_case(&found.name)));
        fitting.truncate(MOST_SUGGESTED);
        self.shown = fitting;
        self.shown_for = Some((self.text.clone(), listed.to_vec()));
        self.mark = None;
    }

    fn move_mark(&mut self, ui: &Ui) {
        let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
        if (!up && !down) || self.shown.is_empty() {
            return;
        }
        self.open = true;
        self.mark = if down {
            Some(self.mark.map_or(0, |at| (at + 1).min(self.shown.len() - 1)))
        } else {
            self.mark.and_then(|at| at.checked_sub(1))
        };
    }

    fn marked(&self) -> Option<String> {
        self.mark.filter(|_| self.open).and_then(|at| self.shown.get(at)).map(|found| found.name.clone())
    }
}

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| list(ui, state, now, GameList::Added, "Added games", "For games Rewarp doesn't find by itself."));
    card(ui, "", |ui| list(ui, state, now, GameList::Ignored, "Ignored apps", "These are never recorded as a game."));
    kit::caption(ui, tr_ui("Rewarp only looks at window names. It never touches the game itself."));
}

fn list(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList, title: &str, desc: &str) {
    row(ui, title, tr_ui(desc), |ui| add_menu(ui, state, now, which));
    if state.settings.typing.as_ref().is_some_and(|typing| typing.list == which) {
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
    kit::dropdown_menu(ui, id, resp.rect, MENU_W, |ui| {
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
            state.settings.typing = Some(TypedGame::new(which, ui.ctx()));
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
            if kit::app_option(ui, ICON, &app.name, &app.exe, on, false, paint) {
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

/// For a game that is not open: what is installed is suggested meanwhile.
fn by_name(ui: &mut Ui, state: &mut RewarpUiState, now: f64, which: GameList) {
    let Some(mut typing) = state.settings.typing.take() else { return };
    let (mut take, mut close) = (None, false);
    let mut field = Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let resp = kit::text_field(ui, &mut typing.text, "Game.exe or title", FIELD_W, false);
        field = resp.rect.expand2(Vec2::new(space::LG, space::MD));
        if typing.text.is_empty() && !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        if resp.changed() || resp.clicked() {
            typing.open = true;
        }
        typing.look_up(lists(state, which).0);
        if resp.has_focus() {
            typing.move_mark(ui);
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            take = Some(typing.marked().unwrap_or_else(|| typing.text.clone()));
        }
        if ui.add(Button::secondary(tr_ui("Add"))).clicked() {
            take = Some(typing.text.clone());
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = ui.add(Button::ghost(tr_ui("Cancel"))).clicked() || ui.input(|i| i.key_pressed(Key::Escape));
        });
    });
    ui.add_space(space::LG);
    take = suggestions(ui, state, &mut typing, field).or(take);
    if let Some(name) = take.filter(|name| !name.trim().is_empty()) {
        add(state, which, name.trim(), now);
        close = true;
    }
    if close {
        forget_menu(ui.ctx(), Id::new(SUGGESTIONS));
    } else {
        state.settings.typing = Some(typing);
    }
}

/// The menu under the field. Returns the name that was clicked.
fn suggestions(ui: &Ui, state: &mut RewarpUiState, typing: &mut TypedGame, field: Rect) -> Option<String> {
    if !typing.open || typing.shown.is_empty() {
        return None;
    }
    let mut picked = None;
    let below = field.left_bottom() + Vec2::new(0.0, space::XS);
    let left = popup_menu(ui.ctx(), Id::new(SUGGESTIONS), below, MENU_W, |ui| {
        for (i, found) in typing.shown.iter().enumerate() {
            let badge = |ui: &mut Ui, r: Rect| paint_game_badge(ui, state, r, &found.name, color::TEXT_DIM);
            if kit::app_option(ui, ICON, &found.name, "", false, typing.mark == Some(i), badge) {
                picked = Some(found.name.clone());
            }
        }
    });
    // A click into the field is no reason to close it.
    let in_field = ui.input(|i| i.pointer.interact_pos().is_some_and(|p| field.contains(p)));
    if left && !in_field {
        typing.open = false;
    }
    picked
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
