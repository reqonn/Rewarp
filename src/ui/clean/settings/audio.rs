//! Settings > Audio: the list of everything that can be recorded with its
//! volume, the microphone, and the sound effects.

use rewarp::audio::{DEFAULT_INPUT, DEFAULT_OUTPUT};
use rewarp::config::Hotkey;
use egui::{Align, Layout, Pos2, Rounding, Sense, Ui, UiBuilder, Vec2};
use rewarp::config::{OwnSound, UiSound};
use rewarp::ui_kit::theme::{color, radius, space};
use rewarp::ui_kit::{icon_button, icons, paint_tick, Button, Toggle};

use super::kit::{self, card, divider, row};
use super::recording::{hotkey_row, DD_W, DEVICE_DD_W, SLIDER_W};
use super::{commit, commit_soon};
use crate::state::{RewarpUiState};
use crate::ui::clean::widgets;
use crate::ui::tr_ui;

// --- sources ---------------------------------------------------------------

/// "discord.exe" as "Discord".
fn app_name(exe: &str) -> String {
    let name = exe.trim().trim_end_matches(".exe").trim_end_matches(".EXE");
    let mut c = name.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn same_app(a: &str, b: &str) -> bool {
    app_name(a).eq_ignore_ascii_case(&app_name(b))
}

fn is_rewarp(exe: &str) -> bool {
    let name = app_name(exe).to_ascii_lowercase();
    name.starts_with("rewarp") || name.starts_with("rewind")
}

fn no_app(app: &str) -> bool {
    app.trim().is_empty() || app.eq_ignore_ascii_case("None")
}

/// One source: a tick, its name and, if it has one, its volume.
/// Returns (tick clicked, volume moved).
fn source_row(ui: &mut Ui, icon: &str, name: &str, on: bool, vol: Option<&mut u32>) -> (bool, bool) {
    const H: f32 = 44.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::hover());
    let hit = r.with_max_x(if vol.is_some() { r.center().x } else { r.right() });
    let resp = ui.interact(hit, ui.id().with(("source", name)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    paint_tick(ui.painter(), Pos2::new(r.left() + 9.0, r.center().y), on);
    let (fg, quiet) = if on { (color::TEXT, color::TEXT_MUTED) } else { (color::TEXT_DIM, color::TEXT_DIM) };
    icons::paint(ui.painter(), Pos2::new(r.left() + 40.0, r.center().y), icon, 16.0, quiet);
    let shown = widgets::fit(ui, name, kit::label_font(), hit.width() - 70.0);
    ui.painter().text(Pos2::new(r.left() + 60.0, r.center().y), egui::Align2::LEFT_CENTER, shown, kit::label_font(), fg);
    let mut moved = false;
    if let Some(vol) = vol {
        let mut right = ui.new_child(UiBuilder::new().id_salt(("vol", name)).max_rect(r).layout(Layout::right_to_left(Align::Center)));
        if !on {
            right.disable();
        }
        let mut v = *vol as f32;
        kit::value_label(&mut right, &format!("{}%", v.round()), 48.0);
        if kit::slider(&mut right, &format!("source_{name}"), &mut v, 0.0..=100.0, SLIDER_W) {
            *vol = v.round() as u32;
            moved = true;
        }
    }
    (resp.clicked(), moved)
}

/// Puts an app into the recording or leaves it out.
fn flip_app(state: &mut RewarpUiState, exe: &str, now: f64) {
    let out = &mut state.snapshot.config.sound.left_out;
    let before = out.len();
    out.retain(|a| !same_app(a, exe));
    if out.len() == before {
        out.push(exe.to_owned());
    }
    commit(state, now);
}

pub(super) fn sources(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        let only = state.snapshot.config.sound.only_game;
        row(ui, "Sounds to record", tr_ui("Tick what should be in your clips."), |ui| {
            if let Some(v) = kit::segmented(ui, "only_game", &[(false, "Everything"), (true, "Only the game")], only) {
                state.snapshot.config.sound.only_game = v;
                commit(state, now);
            }
        });
        ui.add_space(space::XS);
        egui::Frame::none()
            .fill(color::INSET)
            .rounding(Rounding::same(radius::MD))
            .inner_margin(egui::Margin::symmetric(space::LG, space::XS))
            .show(ui, |ui| source_list(ui, state, now));
        ui.add_space(space::MD);
        if !only {
            kit::caption(ui, tr_ui("Apps show up here once they play a sound."));
            ui.add_space(space::MD);
        }
    });
    card(ui, "", |ui| {
        output_device_row(ui, state, now);
        divider(ui);
        tracks(ui, state, now);
    });
}

fn source_list(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let cfg = &mut state.snapshot.config;
    let only = cfg.sound.only_game;
    let heard = cfg.sound.output_volume > 0;
    let name = tr_ui(if only { "Game" } else { "Game and PC sound" });
    let (flip, moved) = source_row(ui, icons::GAMES, name, heard, Some(&mut cfg.sound.output_volume));
    if flip {
        cfg.sound.output_volume = if heard { 0 } else { 100 };
        commit(state, now);
    } else if moved {
        commit_soon(ui, state, now);
    }
    divider(ui);
    let cfg = &mut state.snapshot.config;
    let (flip, moved) = source_row(ui, icons::MIC, tr_ui("Microphone"), cfg.sound.mic.on, Some(&mut cfg.sound.mic.volume));
    if flip {
        cfg.sound.mic.on = !cfg.sound.mic.on;
        commit(state, now);
    } else if moved {
        commit_soon(ui, state, now);
    }

    // Chat and music have a volume of their own when they have a track.
    let cfg = &state.snapshot.config;
    let split = cfg.sound.separate_tracks;
    let own: Vec<(String, bool)> = [(cfg.sound.voice.on, &cfg.sound.voice.app, true), (cfg.sound.music.on, &cfg.sound.music.app, false)]
        .into_iter()
        .filter(|(on, app, _)| split && *on && !no_app(app))
        .map(|(_, app, voice)| (app.clone(), voice))
        .collect();
    let left_out = cfg.sound.left_out.clone();
    let recorded = |exe: &str| !left_out.iter().any(|a| same_app(a, exe));
    for (exe, voice) in &own {
        divider(ui);
        let cfg = &mut state.snapshot.config;
        let (icon, vol) = if *voice { (icons::CHAT, &mut cfg.sound.voice.volume) } else { (icons::MUSIC, &mut cfg.sound.music.volume) };
        let (flip, moved) = source_row(ui, icon, &app_name(exe), recorded(exe), Some(vol));
        if flip {
            flip_app(state, exe, now);
        } else if moved {
            commit_soon(ui, state, now);
        }
    }
    if only {
        return;
    }
    let mut others: Vec<String> = Vec::new();
    for exe in state.snapshot.sound.playing.iter().chain(&left_out) {
        let known = others.iter().any(|o| same_app(o, exe)) || own.iter().any(|(o, _)| same_app(o, exe));
        if !known && !is_rewarp(exe) {
            others.push(exe.clone());
        }
    }
    others.sort_by_key(|a| a.to_ascii_lowercase());
    for exe in &others {
        divider(ui);
        if source_row(ui, icons::AUDIO, &app_name(exe), recorded(exe), None).0 {
            flip_app(state, exe, now);
        }
    }
}

/// The one Windows uses goes by one name, for output and input.
fn device_name(name: &str) -> &str {
    if [DEFAULT_OUTPUT, DEFAULT_INPUT].contains(&name) { tr_ui("Windows default") } else { name }
}

pub(super) fn output_device_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let dev = state.snapshot.config.sound.output.clone();
    row(ui, "Output device", tr_ui("Rewarp records what plays here."), |ui| {
        kit::dropdown(ui, "game_audio", device_name(&dev), DEVICE_DD_W, 300.0, |ui| {
            let mut picked = false;
            for d in state.snapshot.sound.outputs.clone() {
                if kit::option(ui, device_name(&d), state.snapshot.config.sound.output == d) {
                    state.snapshot.config.sound.output = d;
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
}

/// Own tracks for chat and music, to change them later in the editor.
fn tracks(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let many = state.snapshot.config.sound.separate_tracks;
    let about = if many { "Change each sound on its own later, in games and on the desktop." } else { "All sounds together in one track." };
    row(ui, "Audio tracks", tr_ui(about), |ui| {
        if let Some(chosen) = kit::segmented(ui, "audio_tracks", &[(false, "Single"), (true, "Multiple")], many) {
            let sound = &mut state.snapshot.config.sound;
            sound.separate_tracks = chosen;
            if chosen {
                // Whoever asks for several gets all there are.
                (sound.voice.on, sound.music.on) = (true, true);
            }
            kit::close_dropdowns(ui.ctx());
            commit(state, now);
        }
    });
    if many {
        divider(ui);
        row(ui, "Chat app", tr_ui("Gets its own track, like Discord."), |ui| app_dropdown(ui, "voice_app", state, true, now));
        divider(ui);
        row(ui, "Music app", tr_ui("Gets its own track, like Spotify."), |ui| app_dropdown(ui, "music_app", state, false, now));
    }
}

/// Dropdown of apps currently playing audio, for the chat or music track.
/// "None" is no track.
fn app_dropdown(ui: &mut Ui, id: &str, state: &mut RewarpUiState, voice: bool, now: f64) {
    let cfg = &state.snapshot.config;
    let (on, current) = if voice { (cfg.sound.voice.on, cfg.sound.voice.app.clone()) } else { (cfg.sound.music.on, cfg.sound.music.app.clone()) };
    let none = !on || no_app(&current);
    let label = if none { tr_ui("None").to_owned() } else { app_name(&current) };
    let mut apps: Vec<String> = if no_app(&current) { Vec::new() } else { vec![current.clone()] };
    for app in &state.snapshot.sound.playing {
        if !is_rewarp(app) && !apps.iter().any(|a| same_app(a, app)) {
            apps.push(app.clone());
        }
    }
    let mut pick: Option<Option<String>> = None;
    kit::dropdown(ui, id, &label, DD_W, DEVICE_DD_W, |ui| {
        if kit::option(ui, "None", none) {
            pick = Some(None);
        }
        for app in apps {
            if kit::option(ui, &app_name(&app), !none && same_app(&app, &current)) {
                pick = Some(Some(app));
            }
        }
        pick.is_some()
    });
    if let Some(app) = pick {
        let cfg = &mut state.snapshot.config;
        let (on, name) =
            if voice { (&mut cfg.sound.voice.on, &mut cfg.sound.voice.app) } else { (&mut cfg.sound.music.on, &mut cfg.sound.music.app) };
        *on = app.is_some();
        if let Some(app) = app {
            *name = app;
        }
        commit(state, now);
    }
}

// --- microphone --------------------------------------------------------------

/// Record on/off, input device and a live level test.
pub(super) fn mic_rows(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(ui, "Record microphone", tr_ui("Adds your voice to your clips."), |ui| {
        if ui.add(Toggle::new(&mut state.snapshot.config.sound.mic.on, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
    divider(ui);
    let dev = state.snapshot.config.sound.mic.device.clone();
    row(ui, "Input device", tr_ui("The microphone you talk into."), |ui| {
        kit::dropdown(ui, "mic_device", device_name(&dev), DEVICE_DD_W, 300.0, |ui| {
            let mut picked = false;
            for d in state.snapshot.sound.inputs.clone() {
                if kit::option(ui, device_name(&d), state.snapshot.config.sound.mic.device == d) {
                    state.snapshot.config.sound.mic.device = d;
                    state.clean.mic_test = None;
                    commit(state, now);
                    picked = true;
                }
            }
            picked
        });
    });
    divider(ui);
    mic_test_row(ui, state);
}

/// "Test microphone": a live level bar, so people see they are heard before
/// the first clip. The stream closes when the page does.
fn mic_test_row(ui: &mut Ui, state: &mut RewarpUiState) {
    const METER: Vec2 = Vec2::new(180.0, 8.0);
    if state.clean.mic_test.as_ref().is_some_and(|m| m.stopped() && !m.failed()) {
        state.clean.mic_test = None;
    }
    let failed = state.clean.mic_test.as_ref().is_some_and(|m| m.failed());
    let desc = if failed { "This microphone could not be opened." } else { "The bar moves when you talk." };
    row(ui, "Test microphone", tr_ui(desc), |ui| {
        let running = state.clean.mic_test.is_some() && !failed;
        if ui.add(Button::secondary(tr_ui(if running { "Stop" } else { "Test" }))).clicked() {
            state.clean.mic_test = (!running).then(|| rewarp::mic_meter::MicMeter::start(&state.snapshot.config.sound.mic.device));
        }
        let level = match &state.clean.mic_test {
            Some(m) if running => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                m.level(state.snapshot.config.sound.mic.volume)
            }
            _ => 0.0,
        };
        kit::level_bar(ui, METER, level);
    });
}

pub(super) fn microphone(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| {
        mic_rows(ui, state, now);
        divider(ui);
        row(ui, "Reduce background noise", tr_ui("Takes out fans, keyboards and hum."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.sound.mic.noise_reduction, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Push to talk", tr_ui("Records you only while you hold a key."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.sound.mic.push_to_talk, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        if state.snapshot.config.sound.mic.push_to_talk {
            divider(ui);
            hotkey_row(ui, state, Hotkey::PushToTalk);
        }
    });
}

// --- sound effects -----------------------------------------------------------

pub(super) fn sounds_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(ui, "Play sounds", tr_ui("When you clip, record or mute your mic."), |ui| {
        if ui.add(Toggle::new(&mut state.snapshot.config.app.sounds, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
}

pub(super) fn sound_effects(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let on = state.snapshot.config.app.sounds;
    card(ui, "", |ui| {
        sounds_row(ui, state, now);
        divider(ui);
        let mut v = state.snapshot.config.app.sound_volume as f32;
        ui.add_enabled_ui(on, |ui| {
            row(ui, "Volume", "", |ui| {
                kit::value_label(ui, &format!("{}%", v.round()), 48.0);
                if kit::slider(ui, "sound_vol", &mut v, 0.0..=100.0, SLIDER_W) {
                    state.snapshot.config.app.sound_volume = v.round() as u32;
                    commit_soon(ui, state, now);
                }
            });
        });
    });
    take_chosen(state, now);
    card(ui, "Sounds", |ui| {
        ui.add_enabled_ui(on, |ui| {
            for (i, sound) in UiSound::NOW.into_iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                let own = own_sound(state, sound).map(|o| o.name.clone());
                let from = own.map_or_else(|| tr_ui("Rewarp's sound").to_owned(), |name| widgets::fit(ui, &name, kit::desc_font(), 220.0));
                row(ui, sound.label(), &from, |ui| one_sound(ui, state, sound, now));
            }
        });
    });
}

fn own_sound(state: &RewarpUiState, sound: UiSound) -> Option<&OwnSound> {
    state.snapshot.config.app.own_sounds.iter().find(|o| o.sound == sound)
}

/// A file that was chosen is read in the background; this is what became of it.
fn take_chosen(state: &mut RewarpUiState, now: f64) {
    let Some(done) = state.settings.own_sound.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
    state.settings.own_sound = None;
    match done {
        Ok(own) => {
            rewarp::audio::preview_sound(own.sound, Some(&own), state.snapshot.config.app.sound_volume);
            let all = &mut state.snapshot.config.app.own_sounds;
            all.retain(|o| o.sound != own.sound);
            state.snapshot.config.app.sounds_off.retain(|s| *s != own.sound);
            all.push(own);
            changed_own(state, now);
        }
        Err(why) => state.banner = Some((tr_ui(&why).to_owned(), now)),
    }
}

fn changed_own(state: &mut RewarpUiState, now: f64) {
    let used = state.snapshot.config.app.own_sounds.clone();
    std::thread::spawn(move || rewarp::audio::own_sounds::tidy(&used));
    commit(state, now);
}

fn choose_own(ctx: &egui::Context, state: &mut RewarpUiState, sound: UiSound) {
    let Some(file) = rewarp::win_ffi::pick_sound_file_dialog() else { return };
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let taken = rewarp::audio::own_sounds::take(sound, std::path::Path::new(&file));
        let _ = tx.send(taken.map_err(|e| {
            rewarp::log::warn("sounds", &format!("not taken: {e}"));
            "This file cannot be played".to_owned()
        }));
        ctx.request_repaint();
    });
    state.settings.own_sound = Some(rx);
}

/// On or off, a button to hear it, and whose sound it is.
fn one_sound(ui: &mut Ui, state: &mut RewarpUiState, sound: UiSound, now: f64) {
    let off = &mut state.snapshot.config.app.sounds_off;
    let mut heard = !off.contains(&sound);
    if ui.add(Toggle::new(&mut heard, color::ACCENT_DEFAULT)).changed() {
        off.retain(|s| *s != sound);
        if !heard {
            off.push(sound);
        }
        commit(state, now);
    }
    let own = own_sound(state, sound).cloned();
    if own.is_some() {
        let back = icon_button(ui, icons::RESTORE, 30.0, 14.0, color::TEXT_MUTED);
        if back.on_hover_text(tr_ui("Back to Rewarp's sound")).clicked() {
            state.snapshot.config.app.own_sounds.retain(|o| o.sound != sound);
            changed_own(state, now);
        }
    }
    if ui.add(Button::secondary(tr_ui("Change"))).on_hover_text(tr_ui("Use your own sound, up to 5 seconds")).clicked() {
        choose_own(ui.ctx(), state, sound);
    }
    let play = icon_button(ui, icons::PLAY, 30.0, 13.0, color::TEXT_MUTED);
    if play.on_hover_text(tr_ui("Listen")).clicked() {
        rewarp::audio::preview_sound(sound, own.as_ref(), state.snapshot.config.app.sound_volume);
    }
}
