//! Settings > Audio: the list of everything that can be recorded with its
//! volume, the microphone, and the sound effects.

use rewarp::audio::{DEFAULT_INPUT, DEFAULT_OUTPUT};
use rewarp::config::Hotkey;
use egui::{Ui, Vec2};
use rewarp::config::{OwnSound, UiSound};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{icon_button, icons, Button, Toggle};

use super::kit::{self, card, divider, row};
use super::recording::{hotkey_row, DEVICE_DD_W, SLIDER_W};
use super::{commit, commit_soon};
use crate::state::{RewarpUiState};
use crate::ui::pages::widgets;
use crate::ui::tr_ui;

// --- output ----------------------------------------------------------------

/// The one Windows uses goes by one name, for output and input.
fn device_name(name: &str) -> &str {
    if [DEFAULT_OUTPUT, DEFAULT_INPUT].contains(&name) { tr_ui("Windows default") } else { name }
}

pub(super) fn output_device_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let dev = state.snapshot.config.sound.output.clone();
    row(ui, "Output device", tr_ui("The device Rewarp records."), |ui| {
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
                    state.pages.mic_test = None;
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
    if state.pages.mic_test.as_ref().is_some_and(|m| m.stopped() && !m.failed()) {
        state.pages.mic_test = None;
    }
    let failed = state.pages.mic_test.as_ref().is_some_and(|m| m.failed());
    let desc = if failed { "This microphone could not be opened." } else { "The bar moves when you talk." };
    row(ui, "Test microphone", tr_ui(desc), |ui| {
        let running = state.pages.mic_test.is_some() && !failed;
        if ui.add(Button::secondary(tr_ui(if running { "Stop" } else { "Test" }))).clicked() {
            state.pages.mic_test = (!running).then(|| rewarp::audio::mic_meter::MicMeter::start(&state.snapshot.config.sound.mic.device));
        }
        let level = match &state.pages.mic_test {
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
        row(ui, "Reduce background noise", tr_ui("Removes fan, keyboard and other background noise."), |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.sound.mic.noise_reduction, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Push to talk", tr_ui("Only records while you hold the key."), |ui| {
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
