//! Settings > Audio > Sources: the one list of what is recorded and how loud,
//! where it is heard, and whether the sounds can be told apart later.

use egui::{Align, Align2, CursorIcon, Id, Layout, Pos2, Rect, Rounding, Sense, TextureHandle, Ui, UiBuilder, Vec2};
use rewarp::config::{app_name, same_app};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{close_button_at, icons, paint_tick, Toggle};

use super::audio::output_device_row;
use super::kit::{self, card, divider, row};
use super::open_apps::{OpenApp, OpenApps, ICON};
use super::recording::SLIDER_W;
use super::{commit, commit_soon};
use crate::state::RewarpUiState;
use crate::ui::pages::widgets::{self, menu_divider, menu_heading};
use crate::ui::tr_ui;
use rewarp::ipc::Request;

const ROW_H: f32 = 44.0;
/// Room at the end of every line for its "x".
const END_W: f32 = 28.0;
const MENU_W: f32 = 320.0;
const MENU_H: f32 = 340.0;

fn is_rewarp(exe: &str) -> bool {
    let name = app_name(exe).to_ascii_lowercase();
    name.starts_with("rewarp") || name.starts_with("rewind")
}

/// One line of the list.
struct Source<'a> {
    icon: &'a str,
    picture: Option<TextureHandle>,
    name: &'a str,
    about: &'a str,
    on: bool,
    volume: Option<&'a mut u32>,
    removable: bool,
}

impl<'a> Source<'a> {
    fn new(icon: &'a str, name: &'a str, on: bool) -> Self {
        Self { icon, picture: None, name, about: "", on, volume: None, removable: false }
    }
}

enum Did {
    Nothing,
    Flip,
    Volume,
    Remove,
}

fn source_row(ui: &mut Ui, s: Source) -> Did {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    let mut did = Did::Nothing;
    let y = r.center().y;
    let right = r.right() - END_W;
    let hit = r.with_max_x(if s.volume.is_some() { r.center().x } else { right });
    if ui.interact(hit, ui.id().with(("source", s.name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        did = Did::Flip;
    }
    paint_tick(ui.painter(), Pos2::new(r.left() + 9.0, y), s.on);
    let (fg, quiet) = if s.on { (color::TEXT, color::TEXT_MUTED) } else { (color::TEXT_DIM, color::TEXT_DIM) };
    let icon_at = Pos2::new(r.left() + 40.0, y);
    match &s.picture {
        Some(picture) => crate::ui::editor::picture(ui, Rect::from_center_size(icon_at, Vec2::splat(ICON)), Some(picture), None),
        None => {
            icons::paint(ui.painter(), icon_at, s.icon, 16.0, quiet);
        }
    }
    let left = r.left() + 60.0;
    let name = widgets::fit(ui, s.name, kit::label_font(), hit.right() - left);
    let name_y = if s.about.is_empty() { y } else { y - 8.0 };
    ui.painter().text(Pos2::new(left, name_y), Align2::LEFT_CENTER, name, kit::label_font(), fg);
    if !s.about.is_empty() {
        let about = widgets::fit(ui, s.about, text::caption(), hit.right() - left);
        ui.painter().text(Pos2::new(left, y + 9.0), Align2::LEFT_CENTER, about, text::caption(), quiet);
    }
    if let Some(volume) = s.volume {
        let place = UiBuilder::new().id_salt(("vol", s.name)).max_rect(r.with_max_x(right));
        let mut end = ui.new_child(place.layout(Layout::right_to_left(Align::Center)));
        if !s.on {
            end.disable();
        }
        let mut v = *volume as f32;
        kit::value_label(&mut end, &format!("{}%", v.round()), 48.0);
        if kit::slider(&mut end, &format!("source_{}", s.name), &mut v, 0.0..=100.0, SLIDER_W) {
            *volume = v.round() as u32;
            did = Did::Volume;
        }
    }
    if s.removable {
        let x = close_button_at(ui, Pos2::new(r.right() - 10.0, y), 24.0);
        if x.on_hover_text(tr_ui("Remove from this list")).clicked() {
            crate::ui::second_click::once(ui.ctx());
            did = Did::Remove;
        }
    }
    did
}

pub(super) fn sources(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    if !state.settings.app_pictures.is_asked() {
        state.settings.app_pictures = OpenApps::look(ui.ctx(), state.snapshot.sound.playing.clone());
    }
    card(ui, "", |ui| {
        row(ui, "Audio sources", tr_ui("Choose what gets recorded."), |_| ());
        ui.add_space(space::XS);
        egui::Frame::none()
            .fill(color::inset())
            .rounding(Rounding::same(radius::MD))
            .inner_margin(egui::Margin::symmetric(space::LG, space::XS))
            .show(ui, |ui| source_list(ui, state, now));
        ui.add_space(space::XS);
        row(ui, "Separate tracks", tr_ui("Adjust or mute each app after recording."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.sound.separate_tracks)).changed() {
                commit(state, now);
            }
        });
    });
    card(ui, "", |ui| output_device_row(ui, state, now));
}

fn source_list(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let sound = &mut state.snapshot.config.sound;
    let game = Source { volume: Some(&mut sound.output_volume), ..Source::new(icons::GAMES, tr_ui("Game"), sound.game) };
    match source_row(ui, game) {
        Did::Flip => {
            sound.game = !sound.game;
            commit(state, now);
        }
        Did::Volume => commit_soon(ui, state, now),
        _ => {}
    }
    divider(ui);
    let mic = &mut state.snapshot.config.sound.mic;
    match source_row(ui, Source { volume: Some(&mut mic.volume), ..Source::new(icons::MIC, tr_ui("Microphone"), mic.on) }) {
        Did::Flip => {
            let on = !mic.on;
            state.dispatch_ipc(Request::Microphone(on), now);
        }
        Did::Volume => commit_soon(ui, state, now),
        _ => {}
    }
    apps(ui, state, now);
    divider(ui);
    let sound = &mut state.snapshot.config.sound;
    let about = tr_ui("Browser, other apps, Windows sounds.");
    let volume = Some(&mut sound.rest_volume);
    match source_row(ui, Source { about, volume, ..Source::new(icons::AUDIO, tr_ui("Everything else"), !sound.only_game) }) {
        Did::Flip => {
            sound.only_game = !sound.only_game;
            commit(state, now);
        }
        Did::Volume => commit_soon(ui, state, now),
        _ => {}
    }
    if sound_is_full(state) {
        return;
    }
    divider(ui);
    add_menu(ui, state, now);
}

fn sound_is_full(state: &RewarpUiState) -> bool {
    state.snapshot.config.sound.apps().iter().all(|app| app.is_used())
}

/// The apps the user added, then those an older version left out of clips.
fn apps(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let sound = &state.snapshot.config.sound;
    let slots = sound.apps().into_iter().enumerate().filter(|(_, app)| app.is_used());
    let mut listed: Vec<(Option<usize>, String)> = slots.map(|(slot, app)| (Some(slot), app.app.clone())).collect();
    listed.extend(sound.left_out.iter().filter(|exe| !sound.has_app(exe)).map(|exe| (None, exe.clone())));
    for (slot, exe) in listed {
        divider(ui);
        let name = app_name(&exe);
        let px = (ICON * ui.ctx().pixels_per_point()).round() as usize;
        let picture = state.settings.app_pictures.picture(ui.ctx(), &exe).or_else(|| state.get_or_fetch_game_icon(ui.ctx(), &name, px));
        let sound = &mut state.snapshot.config.sound;
        let on = !sound.left_out.iter().any(|out| same_app(out, &exe));
        let volume = slot.map(|slot| &mut sound.apps_mut()[slot].volume);
        match source_row(ui, Source { picture, volume, removable: true, ..Source::new(icons::AUDIO, &name, on) }) {
            Did::Nothing => continue,
            Did::Volume => {
                commit_soon(ui, state, now);
                continue;
            }
            Did::Flip if on => sound.left_out.push(exe),
            Did::Flip => {
                sound.left_out.retain(|out| !same_app(out, &exe));
                sound.add_app(&exe);
            }
            Did::Remove => {
                sound.left_out.retain(|out| !same_app(out, &exe));
                sound.remove_app(&exe);
            }
        }
        commit(state, now);
    }
}

/// Those with sound first, then the others that are open.
fn add_menu(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let id = Id::new(("page_settings_dd", "add_sound"));
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    let resp = ui.interact(r, id.with("row"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let open = kit::is_dropdown_open(ui, id) != resp.clicked();
    let fg = if open || resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
    icons::paint(ui.painter(), Pos2::new(r.left() + 9.0, r.center().y), icons::ADD, 14.0, fg);
    ui.painter().text(Pos2::new(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, tr_ui("Add an app"), kit::label_font(), fg);
    if resp.clicked() {
        kit::set_dropdown_open(ui, id, open);
        if open {
            state.settings.open_apps = OpenApps::look(ui.ctx(), state.snapshot.sound.playing.clone());
        }
    }
    if !open {
        return;
    }
    let mut picked = None;
    kit::dropdown_menu(ui, id, r.with_max_x(r.left() + MENU_W), MENU_W, |ui| {
        let sound = &state.snapshot.config.sound;
        let offered = |app: &OpenApp| !is_rewarp(&app.exe) && !sound.has_app(&app.exe);
        let apps = &mut state.settings.open_apps;
        let (Some(loud), Some(quiet)) = (apps.has(|a| offered(a) && a.plays), apps.has(|a| offered(a) && !a.plays)) else {
            kit::option_disabled(ui, "Loading...", "");
            return false;
        };
        if !loud && !quiet {
            kit::option_disabled(ui, "No other apps are open", "");
            return false;
        }
        egui::ScrollArea::vertical().id_salt("add_sound_scroll").max_height(MENU_H).min_scrolled_height(MENU_H).show(ui, |ui| {
            if loud {
                menu_heading(ui, "Playing audio");
                picked = apps.rows(ui, |a| offered(a) && a.plays, |_| false);
            }
            if loud && quiet {
                menu_divider(ui);
            }
            if quiet {
                menu_heading(ui, "Open apps");
                picked = apps.rows(ui, |a| offered(a) && !a.plays, |_| false).or(picked.take());
            }
        });
        picked.is_some()
    });
    if let Some(exe) = picked {
        let sound = &mut state.snapshot.config.sound;
        sound.left_out.retain(|out| !same_app(out, &exe));
        sound.add_app(&exe);
        // It holds the picture of the new one.
        state.settings.app_pictures = std::mem::take(&mut state.settings.open_apps);
        commit(state, now);
    }
}
