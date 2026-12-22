//! Storage, General and the Detection tab of Games.

use egui::{Align, Layout, Ui, Vec2};
use rewarp::config::AppLanguage;
use rewarp::game_detector::normalize_game_entry;
use rewarp::ipc::Request;
use rewarp::library::Layout as Order;
use rewarp::ui_kit::theme::{color, space};
use rewarp::ui_kit::{Button, ButtonKind, ConfirmDialog, DialogOutcome, Toggle};

use super::kit::{self, card, divider, row};
use super::recording::DD_W;
use super::{commit, commit_soon};
use crate::state::{NavTab, RewarpUiState};
use crate::ui::tr_ui;

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

pub(super) fn folder(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Clips folder", |ui| {
        clips_folder_row(ui, state, now);
        divider(ui);
        layout_row(ui, state, now);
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
            state.clean.new_layout = Some(chosen);
        }
    });
    let Some(chosen) = state.clean.new_layout else { return };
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
        state.clean.new_layout = None;
    }
}

pub(super) fn space(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "", |ui| drive(ui, state));
    card(ui, "Limits", |ui| {
        storage_limit_row(ui, state, now);
        divider(ui);
        auto_delete_row(ui, state, now);
        divider(ui);
        let days = state.snapshot.config.library.trash_days.clamp(1, 90);
        let label = |d: u32| if d == 1 { tr_ui("1 day").to_owned() } else { format!("{d} {}", tr_ui("days")) };
        row(ui, "Empty the Trash after", tr_ui("Deleted clips are kept until then."), |ui| {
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

pub(super) fn storage_limit_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    let limit = state.snapshot.config.library.limit_gb;
    let used = state.used_storage_gb();
    let desc = if limit == 0 {
        format!("{used:.1} GB {}", tr_ui("used. No limit."))
    } else {
        format!("{used:.1} GB {} {limit} GB", tr_ui("used of"))
    };
    let mut v = if limit == 0 { 510.0 } else { (limit as f32).clamp(10.0, 500.0) };
    let value = if limit == 0 { tr_ui("No limit").to_owned() } else { format!("{limit} GB") };
    row(ui, "Storage limit", &desc, |ui| {
        kit::value_label(ui, &value, 72.0);
        if kit::slider(ui, "storage_limit", &mut v, 10.0..=510.0, 220.0) {
            let snapped = ((v / 10.0).round() as u32) * 10;
            state.snapshot.config.library.limit_gb = if snapped >= 510 { 0 } else { snapped.clamp(10, 500) };
            commit_soon(ui, state, now);
        }
    });
}

pub(super) fn auto_delete_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(
        ui,
        "Delete oldest clips automatically",
        tr_ui("When the limit is reached. Favorites stay."),
        |ui| {
            if ui.add(Toggle::new(&mut state.snapshot.config.library.delete_oldest, color::ACCENT_DEFAULT)).changed() {
                commit(state, now);
            }
        },
    );
}

pub(super) fn start_with_windows_row(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    row(ui, "Start with Windows", tr_ui("Ready to clip as soon as you sign in."), |ui| {
        if ui.add(Toggle::new(&mut state.snapshot.config.app.start_with_windows, color::ACCENT_DEFAULT)).changed() {
            commit(state, now);
        }
    });
}

/// Language picker, used in Settings and in setup.
pub(in crate::ui::clean) fn language_dropdown(ui: &mut Ui, id: &str, width: f32, state: &mut RewarpUiState, now: f64) {
    let lang = rewarp::i18n::spoken(state.snapshot.config.app.language);
    kit::dropdown(ui, id, lang.label(), width, width, |ui| {
        let mut picked = false;
        for l in AppLanguage::ALL.into_iter().filter(|l| *l != AppLanguage::Windows) {
            if kit::option(ui, l.label(), lang == l) {
                state.snapshot.config.app.language = l;
                commit(state, now);
                picked = true;
            }
        }
        picked
    });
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
    let slot = state.clean.drive.get_or_insert_with(|| {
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
// Game detection
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum GameList {
    /// `config.custom_games`: always treated as games.
    Recognized,
    /// `config.ignored_games`: never treated as games.
    Ignored,
}

pub(super) fn detection(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Added games", |ui| {
        game_list(ui, state, now, GameList::Recognized);
    });
    card(ui, "Ignored apps", |ui| {
        game_list(ui, state, now, GameList::Ignored);
    });
    kit::caption(ui, tr_ui("Rewarp only looks at window names. It never touches the game itself."));
}

fn game_list(ui: &mut Ui, state: &mut RewarpUiState, now: f64, list: GameList) {
    let (desc, hint, add_label, salt) = match list {
        GameList::Recognized => (
            "Add a game Rewarp doesn't find by itself.",
            "Game.exe or title",
            "Add",
            "recognized",
        ),
        GameList::Ignored => (
            "Add an app that gets recorded by mistake.",
            "App.exe",
            "Ignore",
            "ignored",
        ),
    };
    kit::block(ui, |ui| {
        ui.label(egui::RichText::new(tr_ui(desc)).font(kit::desc_font()).color(color::TEXT_MUTED));
        ui.add_space(space::MD);

        let mut input = std::mem::take(match list {
            GameList::Recognized => &mut state.settings.game_to_add,
            GameList::Ignored => &mut state.settings.game_to_ignore,
        });
        let mut to_add: Option<String> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            let resp = kit::text_field(ui, &mut input, hint, 220.0, false);
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add(Button::secondary(tr_ui(add_label))).clicked() || enter) && !input.trim().is_empty() {
                to_add = Some(input.trim().to_owned());
                input.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = space::SM;
                if ui.add(Button::ghost(tr_ui("Browse…"))).clicked() {
                    if let Some(chosen) = rewarp::win_ffi::pick_exe_file_dialog() {
                        to_add = Some(chosen);
                    }
                }
                running_apps_dropdown(ui, state, now, list, salt);
            });
        });
        match list {
            GameList::Recognized => state.settings.game_to_add = input,
            GameList::Ignored => state.settings.game_to_ignore = input,
        }
        if let Some(raw) = to_add {
            add_entry(state, list, &raw, now);
        }

        ui.add_space(space::MD);
        let entries = match list {
            GameList::Recognized => state.snapshot.config.games.added.clone(),
            GameList::Ignored => state.snapshot.config.games.ignored.clone(),
        };
        if entries.is_empty() {
            kit::caption(ui, tr_ui("Nothing added yet."));
        } else {
            let mut remove: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(space::SM, space::SM);
                for (i, e) in entries.iter().enumerate() {
                    if kit::chip(ui, e) {
                        remove = Some(i);
                    }
                }
            });
            if let Some(i) = remove {
                let v = match list {
                    GameList::Recognized => &mut state.snapshot.config.games.added,
                    GameList::Ignored => &mut state.snapshot.config.games.ignored,
                };
                if i < v.len() {
                    v.remove(i);
                    commit(state, now);
                }
            }
        }
    });
}

/// The two game lists for `list`: (the list itself, the other list).
fn lists(state: &mut RewarpUiState, list: GameList) -> (&mut Vec<String>, &mut Vec<String>) {
    let c = &mut state.snapshot.config;
    match list {
        GameList::Recognized => (&mut c.games.added, &mut c.games.ignored),
        GameList::Ignored => (&mut c.games.ignored, &mut c.games.added),
    }
}

/// Adds an entry to `list`, removing it from the other list.
fn add_entry(state: &mut RewarpUiState, list: GameList, raw: &str, now: f64) {
    let entry = normalize_game_entry(raw);
    if entry.is_empty() {
        return;
    }
    let (mine, other) = lists(state, list);
    other.retain(|x| !x.eq_ignore_ascii_case(&entry));
    if !mine.iter().any(|x| x.eq_ignore_ascii_case(&entry)) {
        mine.push(entry);
    }
    commit(state, now);
}

/// "Running apps" picker: lists open windows; picking one adds it to (or
/// removes it from) `list`.
fn running_apps_dropdown(ui: &mut Ui, state: &mut RewarpUiState, now: f64, list: GameList, salt: &str) {
    let id = egui::Id::new(("clean_settings_dd", "running_apps", salt));
    let (resp, open) = kit::dropdown_button(ui, id, tr_ui("Running apps"), 150.0);
    if resp.clicked() && open {
        state.settings.running_apps = rewarp::game_detector::enumerate_running_window_apps();
    }
    if !open {
        return;
    }
    kit::dropdown_menu(ui, id, resp.rect, 320.0, |ui| {
        if state.settings.running_apps.is_empty() {
            kit::option_disabled(ui, "No other apps are open", "");
            return false;
        }
        let mut picked = false;
        let apps = state.settings.running_apps.clone();
        egui::ScrollArea::vertical().id_salt(("running_apps_scroll", salt)).max_height(280.0).show(ui, |ui| {
            for app in apps {
                let entry = normalize_game_entry(&app.exe_name);
                let (mine, _) = lists(state, list);
                let sel = mine.iter().any(|x| x.eq_ignore_ascii_case(&entry));
                let title = if app.window_title.trim().is_empty() { &app.exe_name } else { &app.window_title };
                let label = format!("{title}  ·  {}", app.exe_name);
                if kit::option(ui, &label, sel) {
                    if sel {
                        lists(state, list).0.retain(|x| !x.eq_ignore_ascii_case(&entry));
                        commit(state, now);
                    } else {
                        add_entry(state, list, &app.exe_name, now);
                    }
                    picked = true;
                }
            }
        });
        picked
    });
}

// ---------------------------------------------------------------------------
// General
// ---------------------------------------------------------------------------

pub(super) fn general(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "App", |ui| {
        row(ui, "Language", "", |ui| language_dropdown(ui, "language", DD_W, state, now));
        divider(ui);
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

pub(super) fn help(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    card(ui, "Setup", |ui| {
        row(ui, "Run setup again", tr_ui("Go through the first steps once more."), |ui| {
            if ui.add(Button::secondary(tr_ui("Start setup"))).clicked() {
                state.first_run.again = true;
                state.first_run.step = 0;
                state.browsing.page = NavTab::Home;
            }
        });
        divider(ui);
        row(ui, "Reset settings", tr_ui("Your clips and folders stay."), |ui| {
            if ui.add(Button::new(tr_ui("Reset"), ButtonKind::Danger)).clicked() {
                state.clean.confirm_reset = true;
            }
        });
    });
    card(ui, "Help", |ui| {
        row(ui, "Report a problem", tr_ui("Tell us what went wrong. Your logs go with it."), |ui| {
            if ui.add(Button::secondary(tr_ui("Report"))).clicked() {
                state.clean.send_logs = Some(crate::ui::clean::send_logs::SendLogs::asked());
            }
        });
        divider(ui);
        row(ui, "Logs", tr_ui("Kept on this PC for 7 days."), |ui| {
            if ui.add(Button::secondary(tr_ui("Open folder"))).clicked() {
                rewarp::win_ffi::reveal_in_explorer(&rewarp::log::log_path().to_string_lossy());
            }
        });
    });
    if !state.clean.confirm_reset {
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
    }
    state.clean.confirm_reset = ask == DialogOutcome::Open;
}
