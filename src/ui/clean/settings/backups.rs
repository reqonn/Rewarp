//! Settings > Storage > Backups: the automatic backups, making one by
//! hand, and going back to one of them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{Align, Id, Layout, RichText, ScrollArea, Ui};
use rewarp::backup::{self, BackupFile, Kind};
use rewarp::ipc::Request;
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{icon_button, icons, modal, Button, ConfirmDialog, DialogOutcome, Toggle};
use rewarp::win_ffi::{format_local_datetime, local_datetime_parts, local_day, unix_now_secs};

use super::commit;
use super::kit::{self, card, divider, row};
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// The list of dates scrolls when it is longer.
const LIST_H: f32 = 288.0;

/// What this page remembers while the app runs.
#[derive(Default)]
pub(crate) struct Backups {
    /// The files found, read again when the folder or the count changes.
    found: Option<(String, u32, Arc<OnceLock<Vec<BackupFile>>>)>,
    /// The last list read, shown until a newer one is there.
    shown: Option<Vec<BackupFile>>,
    /// The one chosen in the list. The newest when none is.
    chosen: Option<PathBuf>,
    /// A file picker that is open; holds the answer once there is one.
    picking: Option<Arc<Mutex<Option<Option<String>>>>>,
    /// Waiting for a yes: restore this one (and make real folders).
    restore: Option<(String, bool)>,
    delete: Option<PathBuf>,
}

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Backup", |ui| {
        let last = state.snapshot.library.backed_up_at;
        let desc = if last > 0 {
            format!("{} {}", tr_ui("After every change. Last one:"), format_local_datetime(last))
        } else {
            tr_ui("After every change.").to_owned()
        };
        row(ui, "Automatic backups", &desc, |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.library.backups, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        });
        divider(ui);
        row(ui, "Manual backup", tr_ui("Stays until you delete it."), |ui| {
            if ui.add(Button::secondary(tr_ui("Back up now"))).clicked() {
                state.dispatch_ipc(Request::BackUp, now);
            }
        });
    });
    let files = files(ui.ctx(), state);
    card(ui, "Restore", |ui| {
        match files.as_deref() {
            Some([]) => kit::block(ui, |ui| kit::caption(ui, tr_ui("No backups yet."))),
            Some(files) => choose_row(ui, state, files),
            None => {}
        }
        divider(ui);
        row(ui, "Restore from a file", tr_ui("If your backup is somewhere else."), |ui| {
            if ui.add(Button::secondary(tr_ui("Choose file…"))).clicked() {
                pick(ui.ctx(), state);
            }
        });
    });
    dialogs(ui.ctx(), state, now);
}

/// The backups in the clips folder, looked up on a background thread.
fn files(ctx: &egui::Context, state: &mut RewarpUiState) -> Option<Vec<BackupFile>> {
    let (folder, rev) = (state.snapshot.config.library.folder.clone(), state.snapshot.library.backups_rev);
    let b = &mut state.clean.backups;
    if !b.found.as_ref().is_some_and(|(f, r, _)| *f == folder && *r == rev) {
        let slot = Arc::new(OnceLock::new());
        let (out, ctx, root) = (slot.clone(), ctx.clone(), folder.clone());
        std::thread::spawn(move || {
            let _ = out.set(backup::list_backups(Path::new(&root)));
            ctx.request_repaint();
        });
        b.found = Some((folder, rev, slot));
    }
    if let Some(list) = b.found.as_ref().and_then(|(_, _, s)| s.get()) {
        b.shown = Some(list.clone());
    }
    b.shown.clone()
}

/// When it was made, in words for the last two days.
fn when(f: &BackupFile, now_unix: i64) -> String {
    let day = match local_day(now_unix) - local_day(f.created_unix) {
        0 => tr_ui("Today"),
        1 => tr_ui("Yesterday"),
        _ => "",
    };
    let mut words = match local_datetime_parts(f.created_unix) {
        Some((_, _, _, h, m, _)) if !day.is_empty() => format!("{day}, {h:02}:{m:02}"),
        _ => format_local_datetime(f.created_unix),
    };
    if f.kind == Kind::Manual {
        words = format!("{words}  ·  {}", tr_ui("Manual"));
    }
    words
}

/// The dates to choose from, and what to do with the chosen one.
fn choose_row(ui: &mut Ui, state: &mut RewarpUiState, files: &[BackupFile]) {
    let now = unix_now_secs();
    let chosen = state.clean.backups.chosen.as_ref();
    let Some(f) = files.iter().find(|f| Some(&f.path) == chosen).or(files.first()) else { return };
    row(ui, "Restore a backup", tr_ui("Choose a day and time."), |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        if ui.add(Button::secondary(tr_ui("Restore"))).clicked() {
            state.clean.backups.restore = Some((f.path.to_string_lossy().into_owned(), state.snapshot.config.library.real_files));
        }
        kit::dropdown(ui, "backup", &when(f, now), 240.0, 240.0, |ui| {
            let mut picked = false;
            ScrollArea::vertical().max_height(LIST_H).show(ui, |ui| {
                for one in files {
                    if kit::option(ui, &when(one, now), one.path == f.path) {
                        state.clean.backups.chosen = Some(one.path.clone());
                        picked = true;
                    }
                }
            });
            picked
        });
        // Automatic ones go by themselves.
        if f.kind == Kind::Manual {
            let bin = icon_button(ui, icons::TRASH, 32.0, 15.0, color::TEXT_MUTED);
            if bin.on_hover_text(tr_ui("Delete")).clicked() {
                state.clean.backups.delete = Some(f.path.clone());
            }
        }
    });
}

fn pick(ctx: &egui::Context, state: &mut RewarpUiState) {
    let start = backup::backup_dir(Path::new(&state.snapshot.config.library.folder));
    let slot: Arc<Mutex<Option<Option<String>>>> = Arc::default();
    state.clean.backups.picking = Some(slot.clone());
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let p = rewarp::win_ffi::pick_backup_file_dialog(&start.to_string_lossy());
        if let Ok(mut g) = slot.lock() {
            *g = Some(p);
        }
        ctx.request_repaint();
    });
}

fn dialogs(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let answer = state.clean.backups.picking.as_ref().and_then(|s| s.lock().ok()?.take());
    if let Some(choice) = answer {
        state.clean.backups.picking = None;
        state.clean.backups.restore = choice.map(|p| (p, state.snapshot.config.library.real_files));
    }
    if let Some(path) = state.clean.backups.delete.clone() {
        let ask = ConfirmDialog::new("delete_backup", tr_ui("Delete this backup?"), tr_ui("Your clips are not touched."))
            .confirm(tr_ui("Delete backup"))
            .cancel(tr_ui("Cancel"))
            .destructive()
            .show(ctx);
        if ask != DialogOutcome::Open {
            state.clean.backups.delete = None;
        }
        if ask == DialogOutcome::Confirmed {
            // Off the list at once; the file itself on another thread.
            if let Some((_, _, slot)) = &mut state.clean.backups.found {
                let left: Vec<BackupFile> = slot.get().into_iter().flatten().filter(|f| f.path != path).cloned().collect();
                *slot = Arc::new(OnceLock::from(left));
            }
            std::thread::spawn(move || std::fs::remove_file(path));
        }
    }
    restore_dialog(ctx, state, now);
}

fn restore_dialog(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let Some((path, mut real)) = state.clean.backups.restore.take() else { return };
    let (mut go, mut close) = (false, false);
    let ((), dismissed) = modal(ctx, Id::new("clean_restore_dialog"), 440.0 + space::XL * 2.0, |ui| {
        ui.label(RichText::new(tr_ui("Restore this backup?")).font(text::heading()).color(color::TEXT));
        ui.add_space(space::SM);
        ui.label(RichText::new(tr_ui("Brings back names, folders and favorites. Nothing is deleted.")).font(text::body()).color(color::TEXT_MUTED));
        ui.add_space(space::SM);
        row(ui, "Create folders on your PC", tr_ui("Moves your clips into matching folders."), |ui| {
            ui.add(Toggle::new(&mut real, color::ACCENT_DEFAULT));
        });
        ui.add_space(space::MD);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = ui.add(Button::primary(tr_ui("Restore"))).clicked();
                close = ui.add(Button::secondary(tr_ui("Cancel"))).clicked();
            });
        });
    });
    if go {
        state.dispatch_ipc(Request::Restore { path, real_folders: real }, now);
    } else if !close && !dismissed {
        state.clean.backups.restore = Some((path, real));
    }
}
