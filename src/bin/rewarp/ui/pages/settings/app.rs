//! Storage and General.

use std::collections::HashSet;
use std::path::Path;

use egui::{Ui, Vec2};
use rewarp::ipc::{LibraryState, Request};
use rewarp::library::{counted_bytes, ClipRecord, Layout as Order};
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::{Button, ButtonKind, ConfirmDialog, DialogOutcome, Toggle};

use super::kit::{self, card, divider, row};
use super::recording::DD_W;
use super::commit;
use crate::state::{NavTab, RewarpUiState};
use crate::ui::tr_ui;

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

pub(super) fn folder(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Clips folder", |ui| {
        clips_folder_row(ui, state, now);
        divider(ui);
        row(
            ui,
            "Import clips",
            tr_ui("From Medal, ShadowPlay, OBS, Outplayed and more."),
            |ui| {
                if ui.add(Button::secondary(tr_ui("Scan and import"))).clicked() {
                    state.import.open = true;
                    state.import.looked = false;
                    state.send_async(Request::FindOtherClips);
                }
            },
        );
        divider(ui);
        layout_row(ui, state, now);
    });
}

/// How the clips lie in folders on the PC. Changing it moves them, so that all
/// are sorted the same way.
fn layout_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let layout = state.snapshot.config.library.layout();
    let about = match layout {
        Order::Together => "All clips are together in the clips folder.",
        Order::ByGame => "Every game gets its own folder.",
        Order::AsInApp => "Folders and names you make in Rewarp are the same on your PC.",
    };
    row(ui, "Sort clips on your PC", tr_ui(about), |ui| {
        let all = [(Order::Together, "One folder"), (Order::ByGame, "By game"), (Order::AsInApp, "My folders")];
        if let Some(chosen) = kit::segmented(ui, "clip_layout", &all, layout).filter(|c| *c != layout) {
            state.pages.new_layout = Some(chosen);
        }
    });
    let Some(chosen) = state.pages.new_layout else { return };
    let ask = if state.snapshot.library.clips.is_empty() {
        DialogOutcome::Confirmed
    } else {
        ConfirmDialog::new("clip_layout_ask", tr_ui("Move your clips to match?"), tr_ui("The clips you have are moved into the new order on your PC. Nothing is deleted."))
            .confirm(tr_ui("Move clips"))
            .cancel(tr_ui("Cancel"))
            .show(ui.ctx())
    };
    if ask == DialogOutcome::Confirmed {
        state.snapshot.config.library.set_layout(chosen);
        commit(state, now);
    }
    if ask != DialogOutcome::Open {
        state.pages.new_layout = None;
    }
}

pub(super) fn space(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| drive(ui, state));
    card(ui, "Limits", |ui| {
        let days = state.snapshot.config.library.trash_days.clamp(1, 90);
        let label = |d: u32| if d == 1 { tr_ui("1 day").to_owned() } else { format!("{d} {}", tr_ui("days")) };
        row(ui, "Empty the Trash after", tr_ui("Deleted clips can be restored until then."), |ui| {
            kit::dropdown(ui, "trash_days", &label(days), DD_W, DD_W, |ui| {
                let mut picked = false;
                for d in [1_u32, 3, 5, 7, 14, 30] {
                    if kit::option(ui, &label(d), d == days) {
                        state.snapshot.config.library.trash_days = d;
                        commit(state, now);
                        picked = true;
                    }
                }
                picked
            });
        });
        divider(ui);
        limit_rows(ui, state, now);
    });
}

pub(super) fn clips_folder_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let dir = state.snapshot.config.library.folder.clone();
    row(ui, "Save clips to", &kit::path(&dir), |ui| {
        if ui.add(Button::secondary(tr_ui("Change folder"))).clicked() {
            state.pick_clips_folder(now);
        }
    });
}

/// A storage limit that was just chosen. It counts as soon as nothing has to be
/// asked about it.
pub struct NewLimit {
    gb: u32,
    delete_oldest: bool,
    asked: Option<Question>,
}

/// What the user is asked, and the clips it is about. That does not change under
/// the pointer when clips come in.
struct Question {
    about: String,
    clips: HashSet<i64>,
}

impl NewLimit {
    /// The clips that would be deleted at once: in the order of the recorder,
    /// until the others in the folder fit.
    fn deletes<'a>(&self, library: &'a LibraryState, folder: &Path) -> Vec<&'a ClipRecord> {
        if !self.delete_oldest || self.gb == 0 {
            return Vec::new();
        }
        // One that just came out of the Trash is not in its place yet.
        let mut clips: Vec<_> = library.clips.iter().collect();
        clips.sort_by_key(|clip| (clip.made_at, clip.id));
        let oldest_first = library.trash.iter().rev().chain(clips);
        let mut over = library.used_bytes.saturating_sub(u64::from(self.gb) << 30);
        let goes = |clip: &&ClipRecord| {
            let bytes = if over > 0 && !clip.favorite { counted_bytes(folder, std::iter::once(*clip)) } else { 0 };
            over = over.saturating_sub(bytes);
            bytes > 0
        };
        oldest_first.filter(goes).collect()
    }
}

pub(super) fn limit_rows(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let library = &state.snapshot.config.library;
    let set = (library.limit_gb, library.delete_oldest);
    let shown = state.pages.new_limit.as_ref().map_or(set, |new| (new.gb, new.delete_oldest));
    let (mut gb, mut delete_oldest) = shown;
    storage_limit_row(ui, state.used_storage_gb(), &mut gb);
    divider(ui);
    row(ui, "Delete oldest clips automatically", tr_ui("When the limit is reached. Favorites stay."), |ui| {
        ui.add(Toggle::new(&mut delete_oldest, color::ACCENT_DEFAULT));
    });
    if (gb, delete_oldest) != shown {
        state.pages.new_limit = Some(NewLimit { gb, delete_oldest, asked: None });
    }
    take_new_limit(ui, state, now);
}

/// Asks first when clips would be deleted at once.
fn take_new_limit(ui: &Ui, state: &mut RewarpUiState, now: f64) {
    let Some(mut new) = state.pages.new_limit.take() else { return };
    let answer = match &new.asked {
        // The slider is still being dragged.
        None if ui.input(|i| i.pointer.any_down()) => DialogOutcome::Open,
        None => DialogOutcome::Confirmed,
        Some(asked) => ConfirmDialog::new("storage_limit_ask", tr_ui("Delete your oldest clips now?"), &asked.about)
            .confirm(tr_ui("Delete clips"))
            .cancel(tr_ui("Cancel"))
            .destructive()
            .show(ui.ctx()),
    };
    if answer == DialogOutcome::Open {
        state.pages.new_limit = Some(new);
        return;
    }
    if answer != DialogOutcome::Confirmed {
        return;
    }
    let folder = Path::new(&state.link.counted_folder);
    let clips = new.deletes(&state.snapshot.library, folder);
    let agreed: Vec<i64> = clips.iter().map(|clip| clip.id).collect();
    let told = new.asked.take().map(|asked| asked.clips).unwrap_or_default();
    if agreed.iter().all(|id| told.contains(id)) {
        state.dispatch_ipc(Request::Limit { gb: new.gb, delete_oldest: new.delete_oldest, agreed }, now);
        return;
    }
    // The user knows nothing of some of them.
    let gb = counted_bytes(folder, clips.into_iter()) as f64 / f64::from(1 << 30);
    let used = state.used_storage_gb();
    let about = format!("Your clips take {used:.1} GB and the limit is {} GB. The oldest {gb:.1} GB are deleted now. Favorites stay.", new.gb);
    new.asked = Some(Question { about, clips: agreed.into_iter().collect() });
    state.pages.new_limit = Some(new);
    ui.ctx().request_repaint();
}

fn storage_limit_row(ui: &mut Ui, used: f32, limit: &mut u32) {
    let desc = if *limit == 0 {
        format!("{used:.1} GB {}", tr_ui("used. No limit."))
    } else {
        format!("{used:.1} GB {} {limit} GB", tr_ui("used of"))
    };
    let mut v = if *limit == 0 { 510.0 } else { (*limit as f32).clamp(10.0, 500.0) };
    let value = if *limit == 0 { tr_ui("No limit").to_owned() } else { format!("{limit} GB") };
    row(ui, "Storage limit", &desc, |ui| {
        kit::value_label(ui, &value, 72.0);
        if kit::slider(ui, "storage_limit", &mut v, 10.0..=510.0, 220.0) {
            let snapped = ((v / 10.0).round() as u32) * 10;
            *limit = if snapped >= 510 { 0 } else { snapped.clamp(10, 500) };
        }
    });
}

#[derive(Default)]
pub(crate) struct Startup {
    on: Option<bool>,
    checked: Option<f64>,
    changing: bool,
    pending: Option<std::sync::mpsc::Receiver<(bool, Option<&'static str>)>>,
    notice: Option<&'static str>,
}

impl Startup {
    fn ask(&mut self, ctx: &egui::Context, change: Option<bool>) {
        let (send, receive) = std::sync::mpsc::channel();
        self.pending = Some(receive);
        self.changing = change.is_some();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            use rewarp::win_ffi::{is_start_with_windows_enabled, open_windows_settings, set_start_with_windows};
            let recorder = std::env::current_exe().unwrap_or_default().with_file_name(rewarp::ipc::RECORDER_EXE);
            let result = change.map(|on| set_start_with_windows(on, &recorder));
            let actual = is_start_with_windows_enabled(&recorder);
            let notice = match result {
                Some(Err(e)) => {
                    rewarp::log::warn("startup", &e);
                    Some("Couldn’t change startup settings.")
                }
                Some(Ok(())) if needs_windows(change, actual) => {
                    open_windows_settings("ms-settings:startupapps");
                    Some("Turn on Rewarp in Windows startup apps.")
                }
                _ => None,
            };
            let _ = send.send((actual, notice));
            repaint.request_repaint();
        });
    }
}

fn needs_windows(change: Option<bool>, actual: bool) -> bool {
    change == Some(true) && !actual
}

pub(super) fn start_with_windows_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let startup = &mut state.settings.startup;
    if let Some((on, notice)) = startup.pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
        startup.pending = None;
        startup.changing = false;
        startup.checked = Some(now);
        startup.on = Some(on);
        if on || notice.is_some() {
            startup.notice = notice;
        }
    }
    let focused = ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
    if startup.pending.is_none() && (focused || startup.checked.is_none_or(|t| now - t >= 2.0)) {
        startup.ask(ui.ctx(), None);
    }
    let about = startup.notice.unwrap_or("Ready to clip as soon as you sign in.");
    row(ui, "Start with Windows", tr_ui(about), |ui| {
        let mut on = startup.on.unwrap_or_default();
        let ready = startup.on.is_some() && !startup.changing && !rewarp::scripted::alone();
        if ui.add_enabled(ready, Toggle::new(&mut on, color::ACCENT_DEFAULT)).changed() {
            startup.ask(ui.ctx(), Some(on));
        }
    });
}

#[test]
fn startup_settings_open_only_when_enabling_did_not_take_effect() {
    assert!(needs_windows(Some(true), false));
    assert!(!needs_windows(Some(true), true));
    assert!(!needs_windows(Some(false), false));
    assert!(!needs_windows(None, false));
}

pub(super) fn discord_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(ui, "Show activity on Discord", tr_ui("Shows the game you're playing."), |ui| {
        if ui.add(Toggle::new(&mut state.snapshot.config.app.discord, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
}

/// How full the drive with the clips is, and how much of that is Rewarp's.
fn drive(ui: &mut Ui, state: &mut RewarpUiState) {
    let folder = state.snapshot.config.library.folder.clone();
    let slot = state.pages.drive.get_or_insert_with(|| {
        let slot = std::sync::Arc::new(std::sync::OnceLock::new());
        let (out, ctx, path) = (slot.clone(), ui.ctx().clone(), folder.clone());
        std::thread::spawn(move || {
            let _ = out.set(rewarp::library::drive_space(std::path::Path::new(&path)));
            ctx.request_repaint();
        });
        slot
    });
    let found = slot.get().copied().flatten();
    let (free, total) = found.unwrap_or((0, 0));
    let mine = state.snapshot.library.used_bytes;
    let others = total.saturating_sub(free).saturating_sub(mine);
    let gb = |b: u64| {
        let g = b as f64 / 1_073_741_824.0;
        if g >= 100.0 { format!("{g:.0} GB") } else { format!("{g:.1} GB") }
    };
    ui.add_space(space::MD);
    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
    let name = format!("{} {}", tr_ui("Drive"), folder.chars().take(2).collect::<String>());
    ui.painter().text(head.left_center(), egui::Align2::LEFT_CENTER, name, kit::label_font(), color::TEXT);
    if found.is_some() {
        let line = format!("{} {} {}", gb(free), tr_ui("free of"), gb(total));
        ui.painter().text(head.right_center(), egui::Align2::RIGHT_CENTER, line, kit::desc_font(), color::TEXT_MUTED);
    }
    ui.add_space(space::SM);
    let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), egui::Sense::hover());
    let round = egui::Rounding::same(4.0);
    let part = |bytes: u64| if total > 0 { bar.width() * (bytes as f64 / total as f64) as f32 } else { 0.0 };
    // A few clips on a big drive stay visible.
    let a = if mine > 0 && total > 0 { part(mine).max(8.0) } else { 0.0 };
    ui.painter().rect_filled(bar, round, color::HOVER);
    ui.painter().rect_filled(bar.with_max_x((bar.left() + a + part(others)).min(bar.right())), round, color::TEXT_DIM);
    ui.painter().rect_filled(bar.with_max_x(bar.left() + a), round, color::ACCENT_DEFAULT);
    ui.add_space(space::MD);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XXL;
        for (label, bytes, c) in [("Rewarp", mine, color::ACCENT_DEFAULT), ("Other files", others, color::TEXT_DIM), ("Free", free, color::HOVER)] {
            let size = if found.is_some() || label == "Rewarp" { gb(bytes) } else { "–".to_owned() };
            let g = ui.painter().layout_no_wrap(format!("{}  {size}", tr_ui(label)), kit::desc_font(), color::TEXT_MUTED);
            let (r, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 16.0, 18.0), egui::Sense::hover());
            ui.painter().circle_filled(egui::Pos2::new(r.left() + 4.0, r.center().y), 4.0, c);
            ui.painter().galley(egui::Pos2::new(r.left() + 16.0, r.center().y - g.size().y / 2.0), g, color::TEXT_MUTED);
        }
    });
    ui.add_space(space::MD);
}

// ---------------------------------------------------------------------------
// General
// ---------------------------------------------------------------------------

pub(super) fn general(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "App", |ui| {
        start_with_windows_row(ui, state, now);
        divider(ui);
        row(
            ui,
            "Close window while gaming",
            tr_ui("It comes back when you quit the game."),
            |ui| {
                if ui.add(Toggle::new(&mut state.snapshot.config.app.close_for_games, color::ACCENT_DEFAULT)).changed() {
                    commit(state, now);
                }
            },
        );
        divider(ui);
        discord_row(ui, state, now);
    });
}

/// The small cards in the corner of the screen. That of a screenshot has its
/// settings on the page for screenshots.
pub(super) fn notifications(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Notifications", |ui| {
        let config = &mut state.snapshot.config;
        let mut changed = false;
        let mut switch = |ui: &mut Ui, name, about, on| {
            row(ui, name, tr_ui(about), |ui| changed |= ui.add(Toggle::new(on, color::ACCENT_DEFAULT)).changed());
        };
        switch(ui, "Reminder when capture is disabled", "Appears when you start a game.", &mut config.replay.remind);
        divider(ui);
        switch(ui, "Capture turned on or off", "Appears when you press the hotkey.", &mut config.replay.say_switched);
        divider(ui);
        switch(ui, "Microphone on or muted", "Appears when you press the hotkey.", &mut config.sound.mic.say_switched);
        divider(ui);
        switch(ui, "Clip saved", "Click it to open the clip.", &mut config.replay.say_saved);
        if changed {
            commit(state, now);
        }
    });
}

pub(super) fn setup(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Setup", |ui| {
        row(ui, "Run setup again", tr_ui("Opens the first-time setup again."), |ui| {
            if ui.add(Button::secondary(tr_ui("Start setup"))).clicked() {
                state.first_run.again = true;
                state.first_run.step = 0;
                state.browsing.page = NavTab::Home;
            }
        });
        divider(ui);
        row(ui, "Reset settings", tr_ui("Your clips and folders stay."), |ui| {
            if ui.add(Button::new(tr_ui("Reset"), ButtonKind::Danger)).clicked() {
                state.pages.confirm_reset = true;
            }
        });
    });
    if !state.pages.confirm_reset {
        return;
    }
    let ask = ConfirmDialog::new("reset_settings", tr_ui("Reset all settings?"), tr_ui("Everything goes back to how it was after installing, hotkeys too."))
        .confirm(tr_ui("Reset settings"))
        .cancel(tr_ui("Cancel"))
        .destructive()
        .show(ui.ctx());
    if ask == DialogOutcome::Confirmed {
        state.snapshot.config = state.snapshot.config.reset();
        commit(state, now);
        let library = &state.snapshot.config.library;
        let (gb, delete_oldest) = (library.limit_gb, library.delete_oldest);
        // Nobody was told that clips go.
        state.dispatch_ipc(Request::Limit { gb, delete_oldest, agreed: Vec::new() }, now);
    }
    state.pages.confirm_reset = ask == DialogOutcome::Open;
}
