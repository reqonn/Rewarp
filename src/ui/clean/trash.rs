//! The Trash: its page with deleted folders and clips, restoring them and
//! deleting them for good (from a card, a menu or the open viewer).

use egui::{Align, Align2, Color32, CursorIcon, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ipc::{ClipChange, Request};
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button, ConfirmDialog, DialogOutcome};

use super::library::{TILE_H, TILE_W};
use super::widgets::{self, menu_divider, menu_item, ItemKind};
use super::{folders, library, screenshots, LibraryView, Section};
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// What is about to be deleted for good, once confirmed.
#[derive(Clone)]
pub enum Forever {
    Clip(i64),
    Folder(String),
    Screenshot(std::path::PathBuf),
    Project(String),
}

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    screenshots::deleted::tend(ui.ctx(), state, now_secs);
    let list = library::visible_clips(state);
    let total = state.snapshot.library.trash.len();
    let pictures = state.clean.screenshots.deleted().len();
    let keeps = state.snapshot.config.trash_retention_secs();
    let projects = state.clean.projects.deleted(ui.ctx(), keeps).cloned().unwrap_or_default();
    let now_unix = rewarp::win_ffi::unix_now_secs();
    let trashed_folders: Vec<rewarp::config::TrashedFolder> = state
        .snapshot
        .config
        .library.trashed
        .iter()
        .filter(|t| now_unix - t.deleted_at_unix < state.snapshot.config.trash_retention_secs())
        .cloned()
        .collect();
    widgets::above_scroll(ui, |ui| ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(tr_ui("Trash")).font(text::heading()).color(color::TEXT));
            ui.label(
                RichText::new(tr_ui("Deleted clips and screenshots wait here for a while."))
                    .font(text::body())
                    .color(color::TEXT_MUTED),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            if (total + pictures + projects.len() > 0 || !trashed_folders.is_empty()) && ui.add(Button::danger(tr_ui("Empty trash"))).clicked() {
                state.clean.confirm_empty_trash = true;
            }
            trash_days_control(ui, state, now_secs);
            if !state.snapshot.library.trash.is_empty() {
                library::game_filter_button(ui, state);
            }
        });
    }));
    ui.add_space(space::LG);
    let section = library::sections(ui, state, &[(Section::Folders, trashed_folders.len()), (Section::Clips, list.len()), (Section::Screenshots, pictures), (Section::Projects, projects.len())]);
    let some_projects = !projects.is_empty() && section.shows(Section::Projects);
    let some_folders = !trashed_folders.is_empty() && section.shows(Section::Folders);
    let some_clips = !list.is_empty() && section.shows(Section::Clips);
    let some_pictures = pictures > 0 && section.shows(Section::Screenshots);
    widgets::page_scroll(ui, ("clean_trash_scroll", section), |ui| {
            if some_folders {
                ui.label(RichText::new(tr_ui("Folders")).font(text::title()).color(color::TEXT));
                ui.add_space(space::MD);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(space::MD, space::MD);
                    for t in &trashed_folders {
                        folder_tile(ui, state, t, now_secs);
                    }
                });
                ui.add_space(space::XL);
                if some_clips {
                    ui.label(RichText::new(tr_ui("Clips")).font(text::title()).color(color::TEXT));
                    ui.add_space(space::MD);
                }
            }
            if some_pictures && !some_folders && some_clips {
                ui.label(RichText::new(tr_ui("Clips")).font(text::title()).color(color::TEXT));
                ui.add_space(space::MD);
            }
            if some_clips {
                library::clip_grid(ui, state, &list, library::Source::Trash, None, now_secs);
            } else if !some_pictures && !some_folders && !some_projects {
                ui.add_space(80.0);
                ui.vertical_centered(|ui| {
                    icons::paint(ui.painter(), ui.cursor().center_top() + Vec2::new(0.0, 20.0), icons::TRASH, 36.0, color::TEXT_DIM);
                    ui.add_space(50.0);
                    ui.label(RichText::new(tr_ui("Trash is empty")).font(text::title()).color(color::TEXT));
                });
            }
            if some_pictures {
                if some_clips {
                    ui.add_space(space::XL);
                }
                if section == Section::All {
                    ui.label(RichText::new(tr_ui("Screenshots")).font(text::title()).color(color::TEXT));
                    ui.add_space(space::MD);
                }
                screenshots::deleted::tiles(ui, state);
            }
            if some_projects {
                if section == Section::All {
                    ui.add_space(space::MD);
                    ui.label(RichText::new(tr_ui("Projects")).font(text::title()).color(color::TEXT));
                    ui.add_space(space::MD);
                }
                super::projects::deleted_tiles(ui, state, &projects);
            }
        });

    folder_menu(ui.ctx(), state, now_secs);

    if state.clean.confirm_empty_trash {
        let msg = if pictures + projects.len() > 0 {
            tr_ui("Everything in it will be deleted from your PC. This can't be undone.").to_owned()
        } else if total == 0 {
            tr_ui("The folders in the Trash will be removed for good. Their clips stay in your library.").to_owned()
        } else {
            format!("{total} {}", tr_ui("clips will be deleted from your PC. This can't be undone."))
        };
        match ConfirmDialog::new("clean_empty_trash", tr_ui("Empty the Trash?"), &msg)
            .confirm(tr_ui("Empty trash"))
            .cancel(tr_ui("Cancel"))
            .destructive()
            .show(ui.ctx())
        {
            DialogOutcome::Confirmed => {
                state.clean.confirm_empty_trash = false;
                let pictures = state.clean.screenshots.deleted().iter().map(screenshots::Shot::place).collect::<Vec<_>>();
                if !pictures.is_empty() {
                    state.clean.screenshots.delete_forever(pictures);
                }
                for p in &projects {
                    state.clean.projects.take_deleted(&p.id, false);
                }
                if !state.snapshot.config.library.trashed.is_empty() {
                    state.snapshot.config.library.trashed.clear();
                    state.push_config_update(now_secs);
                }
                if total > 0 {
                    state.snapshot.library.trash.clear();
                    state.clips_rev = state.clips_rev.wrapping_add(1);
                    state.dispatch_ipc(Request::EmptyTrash, now_secs);
                }
            }
            DialogOutcome::Cancelled => state.clean.confirm_empty_trash = false,
            DialogOutcome::Open | DialogOutcome::Other => {}
        }
    }
}

/// A deleted folder on the Trash page: hovering shows Restore and Delete
/// forever, like the right-click menu.
fn folder_tile(ui: &mut Ui, state: &mut RewarpUiState, t: &rewarp::config::TrashedFolder, now_secs: f64) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(TILE_W, TILE_H), Sense::hover());
    let resp = ui.interact(rect, Id::new(("clean_trash_folder", t.name.as_str())), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), widgets::lerp(color::SURFACE, color::HOVER, hover_t));
    icons::paint(ui.painter(), Pos2::new(rect.left() + 24.0, rect.center().y), icons::FOLDER, 20.0, color::TEXT_DIM);
    let x = rect.left() + 46.0;
    // Full path, so a folder that was inside another says where it was.
    let label = widgets::fit(ui, &folders::display(&t.name), text::label(), rect.right() - x - 68.0);
    let n = t.clip_ids.len() + t.subfolders.iter().map(|s| s.clip_ids.len()).sum::<usize>();
    let subs = t.subfolders.len();
    let name_y = if n == 0 && subs == 0 { rect.center().y } else { rect.center().y - 8.0 };
    ui.painter().text(Pos2::new(x, name_y), Align2::LEFT_CENTER, label, text::label(), color::TEXT_MUTED);
    if n > 0 || subs > 0 {
        let mut parts = Vec::new();
        if subs > 0 {
            parts.push(format!("{subs} {}", tr_ui(if subs == 1 { "folder" } else { "folders" })));
        }
        if n > 0 {
            parts.push(format!("{n} {}", tr_ui(if n == 1 { "clip" } else { "clips" })));
        }
        let sub = parts.join("  \u{b7}  ");
        ui.painter().text(Pos2::new(x, rect.center().y + 9.0), Align2::LEFT_CENTER, sub, text::caption(), color::TEXT_DIM);
    }
    let menu = ui.data(|d| d.get_temp::<(String, Pos2)>(Id::new("clean_trash_folder_at")));
    if menu.is_some_and(|(name, _)| name == t.name) {
        widgets::chosen_edge(ui.painter(), rect);
    }
    let hovered = ui.rect_contains_pointer(rect);
    let picked = restore_or_delete(ui, Pos2::new(rect.right() - 8.0, rect.center().y), Id::new(("clean_trash_folder_do", t.name.as_str())), hovered, false);
    if picked == Some(true) {
        folders::restore(state, &t.name, now_secs);
    } else if picked == Some(false) {
        state.clean.forever = Some(Forever::Folder(t.name.clone()));
    } else if resp.secondary_clicked() {
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            widgets::forget_menu(ui.ctx(), Id::new("clean_trash_folder_menu"));
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("clean_trash_folder_at"), (t.name.clone(), p)));
        }
    }
}

fn folder_menu(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let at_id = Id::new("clean_trash_folder_at");
    let Some((name, pos)) = ctx.data(|d| d.get_temp::<(String, Pos2)>(at_id)) else {
        return;
    };
    let id = Id::new("clean_trash_folder_menu");
    let mut act = None;
    let close = widgets::popup_menu(ctx, id, pos, 200.0, |ui| {
        if menu_item(ui, "Restore", ItemKind::Primary, None) {
            act = Some(true);
        }
        menu_divider(ui);
        if menu_item(ui, "Delete forever", ItemKind::Danger, None) {
            act = Some(false);
        }
    });
    match act {
        Some(true) => folders::restore(state, &name, now_secs),
        Some(false) => state.clean.forever = Some(Forever::Folder(name)),
        None => {}
    }
    if act.is_some() || close {
        widgets::forget_menu(ctx, id);
        ctx.data_mut(|d| d.remove::<(String, Pos2)>(at_id));
    }
}

pub(super) fn clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, clip: &ClipRecord, pos: Pos2, now_secs: f64) {
    let id = Id::new("clean_clip_menu");
    let mut act = None;
    let close = widgets::popup_menu(ctx, id, pos, 200.0, |ui| {
        if menu_item(ui, "Restore", ItemKind::Primary, None) {
            act = Some(true);
        }
        menu_divider(ui);
        if menu_item(ui, "Delete forever", ItemKind::Danger, None) {
            act = Some(false);
        }
    });
    match act {
        Some(true) => restore(ctx, state, clip.id, now_secs),
        Some(false) => state.clean.forever = Some(Forever::Clip(clip.id)),
        None => {}
    }
    if act.is_some() || close {
        state.clean.clip_menu = None;
        widgets::forget_menu(ctx, id);
    }
}

/// The two small buttons on a deleted clip or folder, ending at `right`:
/// restore (true) and delete for good (false). `on_picture`: with a dark back
/// so that they can be seen on it.
pub(super) fn restore_or_delete(ui: &Ui, right: Pos2, id: Id, shown: bool, on_picture: bool) -> Option<bool> {
    const SIZE: f32 = 28.0;
    let mut picked = None;
    for (n, (icon, tip, restore)) in [(icons::TRASH, "Delete forever", false), (icons::RESTORE, "Restore", true)].into_iter().enumerate() {
        let r = Rect::from_center_size(right - Vec2::new(SIZE / 2.0 + n as f32 * (SIZE + 4.0), 0.0), Vec2::splat(SIZE));
        let resp = ui.interact(r, id.with(n), Sense::click());
        if !shown {
            continue;
        }
        let fg = match (resp.hovered(), restore) {
            (true, false) => color::DANGER,
            (true, true) => color::TEXT_BRIGHT,
            _ => color::TEXT,
        };
        if on_picture {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), Color32::from_black_alpha(if resp.hovered() { 225 } else { 165 }));
        } else if resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::HOVER);
        }
        icons::paint(ui.painter(), r.center(), icon, 15.0, fg);
        if resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            picked = Some(restore);
        }
    }
    picked
}

/// The deleted clips as the page lists them.
pub(in crate::ui) fn order(state: &mut RewarpUiState) -> Vec<i64> {
    if state.clean.view != LibraryView::Trash {
        return Vec::new();
    }
    let list = library::visible_clips(state);
    list.iter().filter_map(|&i| state.snapshot.library.trash.get(i)).map(|c| c.id).collect()
}

/// Puts a deleted clip back in the library. The open viewer goes on to the
/// next deleted one.
pub(in crate::ui) fn restore(ctx: &egui::Context, state: &mut RewarpUiState, id: i64, now_secs: f64) {
    let next = neighbour(state, id);
    if let Some(clip) = take(state, id) {
        state.snapshot.library.clips.push(clip);
    }
    state.dispatch_ipc(Request::Clip { id, change: ClipChange::OutOfTrash }, now_secs);
    state.banner = Some((tr_ui("Clip restored").to_owned(), now_secs));
    move_on(ctx, state, id, next, now_secs);
}

/// Asks before something goes for good.
pub(super) fn confirm(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(what) = state.clean.forever.clone() else { return };
    let with_clips = |name: &str| state.snapshot.config.library.trashed.iter().any(|t| t.name == name && t.with_clips);
    let (title, text) = match &what {
        Forever::Screenshot(_) => ("Delete this screenshot forever?", "It is removed from your PC. This can't be undone."),
        Forever::Clip(_) => ("Delete this clip forever?", "It is removed from your PC. This can't be undone."),
        Forever::Project(_) => ("Delete this project forever?", "Your clips are not touched."),
        Forever::Folder(name) if with_clips(name) => ("Delete this folder forever?", "Its clips stay in the Trash."),
        Forever::Folder(_) => ("Delete this folder forever?", "Its clips stay in your library."),
    };
    let ask = ConfirmDialog::new("delete_forever", tr_ui(title), tr_ui(text))
        .confirm(tr_ui("Delete forever"))
        .cancel(tr_ui("Cancel"))
        .destructive()
        .show(ctx);
    if ask != DialogOutcome::Open {
        state.clean.forever = None;
    }
    if ask != DialogOutcome::Confirmed {
        return;
    }
    match what {
        Forever::Screenshot(path) => state.clean.screenshots.delete_forever(vec![path]),
        Forever::Project(id) => state.clean.projects.take_deleted(&id, false),
        Forever::Folder(name) => folders::delete_forever(state, &name, now_secs),
        Forever::Clip(id) => {
            let next = neighbour(state, id);
            take(state, id);
            state.dispatch_ipc(Request::Clip { id, change: ClipChange::DeleteForever }, now_secs);
            move_on(ctx, state, id, next, now_secs);
        }
    }
}

/// Puts the clips that were deleted along with a folder back in the library.
pub(super) fn restore_clips(state: &mut RewarpUiState, ids: &[i64], now_secs: f64) {
    for &id in ids {
        if let Some(clip) = take(state, id) {
            state.snapshot.library.clips.push(clip);
            state.dispatch_ipc(Request::Clip { id, change: ClipChange::OutOfTrash }, now_secs);
        }
    }
}

fn take(state: &mut RewarpUiState, id: i64) -> Option<ClipRecord> {
    let pos = state.snapshot.library.trash.iter().position(|c| c.id == id)?;
    state.clips_rev = state.clips_rev.wrapping_add(1);
    Some(state.snapshot.library.trash.remove(pos))
}

fn neighbour(state: &mut RewarpUiState, id: i64) -> Option<i64> {
    let all = order(state);
    let at = all.iter().position(|x| *x == id)?;
    all.get(at + 1).or_else(|| all.get(at.checked_sub(1)?)).copied()
}

fn move_on(ctx: &egui::Context, state: &mut RewarpUiState, gone: i64, next: Option<i64>, now_secs: f64) {
    if state.viewer.clip != Some(gone) {
        return;
    }
    if !next.is_some_and(|id| crate::ui::viewer::open_other_clip(ctx, state, id, now_secs)) {
        state.close_clip_modal();
    }
}

/// Compact "Auto-delete after  [ - 5 days + ]" pill in the Trash header.
fn trash_days_control(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    const STEPS: [u32; 11] = [1, 2, 3, 4, 5, 6, 7, 10, 14, 21, 30];
    let days = state.snapshot.config.library.trash_days.clamp(1, 90);
    let lbl = ui.painter().layout_no_wrap(tr_ui("Auto-delete after").to_owned(), text::body(), color::TEXT_MUTED);
    let w = 12.0 + lbl.size().x + 10.0 + 128.0 + 3.0;
    let (pill, _) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::hover());
    ui.painter().rect_filled(pill, Rounding::same(radius::SM), color::SURFACE);
    ui.painter().galley(Pos2::new(pill.left() + 12.0, pill.center().y - lbl.size().y / 2.0), lbl, color::TEXT_MUTED);
    // Stepper on the right: [-]  5 days  [+]
    let s = Rect::from_min_max(Pos2::new(pill.right() - 131.0, pill.top() + 3.0), Pos2::new(pill.right() - 3.0, pill.bottom() - 3.0));
    let label = if days == 1 { tr_ui("1 day").to_owned() } else { format!("{days} {}", tr_ui("days")) };
    let next = |up: bool| -> Option<u32> {
        if up {
            STEPS.iter().copied().find(|&d| d > days)
        } else {
            STEPS.iter().rev().copied().find(|&d| d < days)
        }
    };
    if let Some(d) = widgets::stepper(ui, Id::new("clean_trash_days"), s, &label, next(false).is_some(), next(true).is_some()).and_then(next) {
        state.snapshot.config.library.trash_days = d;
        state.push_config_update(now_secs);
    }
}
