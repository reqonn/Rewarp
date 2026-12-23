//! Bodies of the first-run setup steps. They are built from the same rows as
//! Settings, so both always look and behave alike; `clean::setup` draws the
//! frame around them. Every page must fit without scrolling in the smallest
//! window (960 × 600): at most four rows, or one row of tiles plus three.

use rewarp::config::Hotkey;
use egui::{Align2, Margin, Pos2, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::config::ClipLength;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::Button;

use super::kit::{self, divider, row};
use super::{app, audio, commit, recording, screenshots};
use crate::state::{RewarpUiState};
use crate::ui::clean::screens::recorded_size;
use crate::ui::clean::widgets;
use crate::ui::tr_ui;

/// Untitled group of rows.
fn panel(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(color::SURFACE)
        .rounding(Rounding::same(radius::LG))
        .inner_margin(Margin::symmetric(space::XL, space::XS))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui);
        });
}

pub(in crate::ui::clean) fn quality(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    recording::quality_tiles(ui, state, now);
    ui.add_space(space::MD);
    panel(ui, |ui| {
        recording::resolution_row(ui, state, now);
        divider(ui);
        recording::fps_row(ui, state, now);
    });
    ui.add_space(space::MD);
    let cfg = &state.snapshot.config;
    note(
        ui,
        &format!(
            "{} {} {} {} MB",
            tr_ui("A clip of"),
            tr_ui(cfg.replay.length.settings_label()),
            tr_ui("is about"),
            cfg.estimated_clip_mb(recorded_size(ui, state, now))
        ),
    );
}

pub(in crate::ui::clean) fn clips(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    length_tiles(ui, state, now);
    ui.add_space(space::MD);
    panel(ui, |ui| {
        if state.snapshot.config.replay.length.is_custom() {
            recording::custom_length_row(ui, state, now);
            divider(ui);
        }
        recording::hotkey_row(ui, state, Hotkey::SaveClip);
        divider(ui);
        recording::hotkey_row(ui, state, Hotkey::Record);
        divider(ui);
        recording::hotkey_row(ui, state, Hotkey::Microphone);
    });
    ui.add_space(space::MD);
    note(ui, &format!("{} {} {}", tr_ui("The replay buffer uses"), recording::ram_label(ui, state, now), tr_ui("of RAM.")));
}

pub(in crate::ui::clean) fn audio(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    panel(ui, |ui| {
        audio::output_device_row(ui, state, now);
        divider(ui);
        audio::mic_rows(ui, state, now);
    });
}

pub(in crate::ui::clean) fn screenshots(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    panel(ui, |ui| {
        screenshots::replace_row(ui, state, now);
        divider(ui);
        recording::hotkey_row(ui, state, Hotkey::Screenshot);
        divider(ui);
        recording::hotkey_row(ui, state, Hotkey::QuickScreenshot);
        divider(ui);
        screenshots::save_row(ui, state, now);
    });
}

pub(in crate::ui::clean) fn storage(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    panel(ui, |ui| {
        app::clips_folder_row(ui, state, now);
        divider(ui);
        app::storage_limit_row(ui, state, now);
        divider(ui);
        app::auto_delete_row(ui, state, now);
    });
    ui.add_space(space::MD);
    restore_offer(ui, state, now);
}

pub(in crate::ui::clean) fn finish(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let cfg = &state.snapshot.config;
    let key = rewarp::win_ffi::hotkey_display_label(&cfg.keys.save_clip);
    let len = tr_ui(cfg.replay.length.settings_label()).to_owned();
    // The one thing to remember: press this key.
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 92.0), Sense::hover());
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::SURFACE);
    let w = widgets::keycap_width(ui, &key);
    widgets::keycap(ui, Pos2::new(r.center().x - w * 0.5, r.top() + 34.0), &key);
    ui.painter().text(
        Pos2::new(r.center().x, r.bottom() - 24.0),
        Align2::CENTER_CENTER,
        format!("{} {len}", tr_ui("Press this in a game to save the last")),
        text::body(),
        color::TEXT_MUTED,
    );
    ui.add_space(space::MD);
    panel(ui, |ui| {
        app::start_with_windows_row(ui, state, now);
        divider(ui);
        audio::sounds_row(ui, state, now);
        divider(ui);
        app::discord_row(ui, state, now);
    });
    ui.add_space(space::MD);
    let cfg = &state.snapshot.config;
    let mic = if cfg.sound.mic.on { tr_ui("Microphone on") } else { tr_ui("Microphone off") };
    let folder = widgets::fit(ui, &cfg.library.folder, text::body(), 320.0);
    let summary = [tr_ui(cfg.video.resolution.label()), tr_ui(cfg.video.fps.label()), mic, folder.as_str()].join("  \u{b7}  ");
    note(ui, &summary);
}

/// Small centred line under a panel.
fn note(ui: &mut Ui, s: &str) {
    ui.vertical_centered(|ui| ui.label(RichText::new(s).font(text::body()).color(color::TEXT_DIM)));
}

/// One tile per clip length, plus "Custom".
fn length_tiles(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let len = state.snapshot.config.replay.length;
    let n = ClipLength::ALL.len() as f32 + 1.0;
    let gap = space::SM;
    let size = Vec2::new((ui.available_width() - gap * (n - 1.0)) / n, 52.0);
    let mut pick = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for l in ClipLength::ALL {
            if kit::small_tile(ui, size, tr_ui(l.settings_label()), len == l).clicked() {
                pick = Some(l);
            }
        }
        if kit::small_tile(ui, size, tr_ui("Custom"), len.is_custom()).clicked() && !len.is_custom() {
            pick = Some(ClipLength::Custom(len.seconds()));
        }
    });
    if let Some(l) = pick.filter(|l| *l != len) {
        state.snapshot.config.replay.length = l;
        commit(state, now);
    }
}

/// What a backup would bring back, once looked up (`None`: nothing to do).
type BackupSlot = std::sync::Arc<std::sync::OnceLock<Option<rewarp::backup::Preview>>>;

/// After a reinstall the clips folder may hold a library backup. Offered here,
/// under the folder it was found in, and only when it would change something.
fn restore_offer(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let folder = state.snapshot.config.library.folder.clone();
    let key = egui::Id::new(("clean_setup_backup", folder.as_str()));
    let done_key = key.with("done");
    if ui.ctx().data(|d| d.get_temp::<bool>(done_key)).unwrap_or(false) {
        panel(ui, |ui| {
            row(ui, "Your library is back", tr_ui("Names, folders and favorites are as they were."), |ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(rewarp::ui_kit::theme::size::ICON), Sense::hover());
                rewarp::ui_kit::paint_tick(ui.painter(), r.center(), true);
            });
        });
        return;
    }
    // Looked up on a background thread: the folder may be on a sleeping or
    // network drive.
    let slot = match ui.ctx().data(|d| d.get_temp::<BackupSlot>(key)) {
        Some(s) => s,
        None => {
            let slot = BackupSlot::default();
            ui.ctx().data_mut(|d| d.insert_temp(key, slot.clone()));
            let (out, ctx, clips) = (slot.clone(), ui.ctx().clone(), state.snapshot.library.clips.clone());
            std::thread::spawn(move || {
                let _ = out.set(rewarp::backup::preview_newest(std::path::Path::new(&folder), &clips));
                ctx.request_repaint();
            });
            slot
        }
    };
    let Some(b) = slot.get().and_then(Option::as_ref) else { return };
    let count = |n: usize, one: &str, many: &str| format!("{n} {}", tr_ui(if n == 1 { one } else { many }));
    let desc = format!(
        "{}, {}, {}. {} {}. {}",
        count(b.clips, "clip", "clips"),
        count(b.folders, "folder", "folders"),
        count(b.favorites, "favorite", "favorites"),
        tr_ui("Saved"),
        rewarp::win_ffi::format_local_datetime(b.created_unix),
        tr_ui("Gives these clips their old names, folders and stars. Nothing is deleted.")
    );
    panel(ui, |ui| {
        row(ui, "Rewarp was used here before", &desc, |ui| {
            if ui.add(Button::secondary(tr_ui("Bring it back"))).clicked() {
                let req = rewarp::ipc::Request::Restore {
                    path: b.path.to_string_lossy().into_owned(),
                    real_folders: b.real_files,
                };
                state.dispatch_ipc(req, now);
                ui.ctx().data_mut(|d| d.insert_temp(done_key, true));
            }
        });
    });
}
