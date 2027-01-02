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
    let pictures = state.pages.screenshots.deleted().len();
    let keeps = state.snapshot.config.trash_retention_secs();
    let projects = state.pages.projects.deleted(ui.ctx(), keeps).cloned();
    // Before that, "everything" would leave some of it behind.
    let all_known = projects.is_some() && state.pages.screenshots.deleted_are_known();
    let projects = projects.unwrap_or_default();
    let now_unix = rewarp::win_ffi::unix_now_secs();
    let trashed_folders: Vec<rewarp::config::TrashedFolder> = state
        .snapshot
        .config
        .library.trashed
        .iter()
        .filter(|t| now_unix - t.deleted_at_unix < state.snapshot.config.trash_retention_secs())
        .cloned()
        .collect();
    widgets::above_scroll(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        right.spacing_mut().item_spacing.x = space::SM;
        if total + pictures + projects.len() > 0 || !trashed_folders.is_empty() {
            state.pages.confirm_empty_trash |= right.add(Button::danger(tr_ui("Empty trash")).enabled(all_known)).clicked();
            state.pages.confirm_restore_all |= right.add(Button::secondary(tr_ui("Restore all")).enabled(all_known)).clicked();
        }
        trash_days_control(&mut right, state, now_secs);
        if !state.snapshot.library.trash.is_empty() {
            library::game_filter_button(&mut right, state);
        }
        let p = ui.painter();
        p.text(r.left_top(), Align2::LEFT_TOP, tr_ui("Trash"), text::heading(), color::TEXT);
        // In a small window the buttons need the room.
        let line = p.layout_no_wrap(tr_ui("Deleted clips and screenshots wait here for a while.").to_owned(), text::body(), color::TEXT_MUTED);
        if r.left() + line.size().x + space::LG <= right.min_rect().left() {
            p.galley(Pos2::new(r.left(), r.bottom() + 1.5 - line.size().y), line, color::TEXT_MUTED);
        }
    });
    ui.add_space(space::LG);
    let section = library::sections(ui, state, &[(Section::Folders, trashed_folders.len()), (Section::Clips, list.len()), (Section::Screenshots, pictures), (Section::Projects, projects.len())]);
    let some_projects = !projects.is_empty() && section.shows(Section::Projects);
    let some_folders = !trashed_folders.is_empty() && section.shows(Section::Folders);
    let some_clips = !list.is_empty() && section.shows(Section::Clips);
    let some_pictures = pictures > 0 && section.shows(Section::Screenshots);
    widgets::page_scroll(ui, ("page_trash_scroll", section), |ui| {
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
            } else if all_known && !some_pictures && !some_folders && !some_projects {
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

    if state.pages.confirm_restore_all {
        let ask = ConfirmDialog::new("page_restore_all", tr_ui("Restore everything?"), tr_ui("Everything in the Trash goes back to where it was."))
            .confirm(tr_ui("Restore all"))
            .cancel(tr_ui("Cancel"))
            .show(ui.ctx());
        if ask == DialogOutcome::Confirmed {
            restore_all(state, &trashed_folders, now_secs);
            for p in &projects {
                state.pages.projects.take_deleted(&p.id, true);
            }
        }
        state.pages.confirm_restore_all = ask == DialogOutcome::Open;
    }
    if state.pages.confirm_empty_trash {
        let msg = if pictures + projects.len() > 0 {
            tr_ui("Everything in it will be deleted from your PC. This can't be undone.").to_owned()
        } else if total == 0 {
            tr_ui("The folders in the Trash will be removed for good. Their clips stay in your library.").to_owned()
        } else {
            format!("{total} {}", tr_ui("clips will be deleted from your PC. This can't be undone."))
        };
        match ConfirmDialog::new("page_empty_trash", tr_ui("Empty the Trash?"), &msg)
            .confirm(tr_ui("Empty trash"))
            .cancel(tr_ui("Cancel"))
            .destructive()
            .show(ui.ctx())
        {
            DialogOutcome::Confirmed => {
                state.pages.confirm_empty_trash = false;
                let pictures = state.pages.screenshots.deleted().iter().map(screenshots::Shot::place).collect::<Vec<_>>();
                if !pictures.is_empty() {
                    state.pages.screenshots.delete_forever(pictures);
                }
                for p in &projects {
                    state.pages.projects.take_deleted(&p.id, false);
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
            DialogOutcome::Cancelled => state.pages.confirm_empty_trash = false,
            DialogOutcome::Open | DialogOutcome::Other => {}
        }
    }
}

/// A deleted folder on the Trash page: hovering shows Restore and Delete
/// forever, like the right-click menu.
fn folder_tile(ui: &mut Ui, state: &mut RewarpUiState, t: &rewarp::config::TrashedFolder, now_secs: f64) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(TILE_W, TILE_H), Sense::hover());
    let resp = ui.interact(rect, Id::new(("page_trash_folder", t.name.as_str())), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), widgets::lerp(color::surface(), color::hover(), hover_t));
    icons::paint(ui.painter(), Pos2::new(rect.left() + 24.0, rect.center().y), icons::FOLDER, 20.0, color::TEXT_DIM);
    let x = rect.left() + 46.0;
    // Full path, so a folder that was inside another says where it was.
    let label = widgets::fit(ui, &folders::display(&t.name), text::label(), rect.right() - x - 68.0);
    let n = t.clip_ids.len() + t.subfolders.iter().map(|s| s.clip_ids.len()).sum::<usize>();
    let subs = t.subfolders.len();
    let name_y = if n == 0 && subs == 0 { rect.center().y } else { rect.center().y - 8.0 };
    ui.painter().text(Pos2::new(x, name_y), Align2::LEFT_CENTER, label, text::label(), color::TEXT_MUTED);
    folders::paint_inside(ui, Pos2::new(x, rect.center().y + 9.0), n, subs);
    let menu = ui.data(|d| d.get_temp::<(String, Pos2)>(Id::new("page_trash_folder_at")));
    if menu.is_some_and(|(name, _)| name == t.name) {
        widgets::chosen_edge(ui.painter(), rect);
    }
    let hovered = ui.rect_contains_pointer(rect);
    let picked = restore_or_delete(ui, Pos2::new(rect.right() - 8.0, rect.center().y), Id::new(("page_trash_folder_do", t.name.as_str())), hovered, false);
    if picked == Some(true) {
        folders::restore(state, &t.name, now_secs);
    } else if picked == Some(false) {
        state.pages.forever = Some(Forever::Folder(t.name.clone()));
    } else if resp.secondary_clicked() {
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            widgets::forget_menu(ui.ctx(), Id::new("page_trash_folder_menu"));
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("page_trash_folder_at"), (t.name.clone(), p)));
        }
    }
}

/// The menu of something deleted. True restores it, false deletes it for good;
/// the second one says that the menu closes.
fn choice_menu(ctx: &egui::Context, id: Id, pos: Pos2) -> (Option<bool>, bool) {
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
    (act, close)
}

fn folder_menu(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let at_id = Id::new("page_trash_folder_at");
    let Some((name, pos)) = ctx.data(|d| d.get_temp::<(String, Pos2)>(at_id)) else {
        return;
    };
    let id = Id::new("page_trash_folder_menu");
    let (act, close) = choice_menu(ctx, id, pos);
    match act {
        Some(true) => folders::restore(state, &name, now_secs),
        Some(false) => state.pages.forever = Some(Forever::Folder(name)),
        None => {}
    }
    if act.is_some() || close {
        widgets::forget_menu(ctx, id);
        ctx.data_mut(|d| d.remove::<(String, Pos2)>(at_id));
    }
}

pub(super) fn clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, clip: &ClipRecord, pos: Pos2, now_secs: f64) {
    let id = Id::new("page_clip_menu");
    let (act, close) = choice_menu(ctx, id, pos);
    match act {
        Some(true) => restore(ctx, state, clip.id, now_secs),
        Some(false) => state.pages.forever = Some(Forever::Clip(clip.id)),
        None => {}
    }
    if act.is_some() || close {
        state.pages.clip_menu = None;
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
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::hover());
        }
        icons::paint(ui.painter(), r.center(), icon, 15.0, fg);
        if resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            picked = Some(restore);
            crate::ui::second_click::once(ui.ctx());
        }
    }
    picked
}

/// The deleted clips as the page lists them.
pub(in crate::ui) fn order(state: &mut RewarpUiState) -> Vec<i64> {
    if state.pages.view != LibraryView::Trash {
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
    let Some(what) = state.pages.forever.clone() else { return };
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
        state.pages.forever = None;
    }
    if ask != DialogOutcome::Confirmed {
        return;
    }
    match what {
        Forever::Screenshot(path) => state.pages.screenshots.delete_forever(vec![path]),
        Forever::Project(id) => state.pages.projects.take_deleted(&id, false),
        Forever::Folder(name) => folders::delete_forever(state, &name, now_secs),
        Forever::Clip(id) => {
            let next = neighbour(state, id);
            take(state, id);
            state.dispatch_ipc(Request::Clip { id, change: ClipChange::DeleteForever }, now_secs);
            move_on(ctx, state, id, next, now_secs);
        }
    }
}

const RESTORED: &str = "Everything restored";

/// Folders come first: they take their clips with them.
fn restore_all(state: &mut RewarpUiState, folders: &[rewarp::config::TrashedFolder], now_secs: f64) {
    for folder in folders {
        folders::restore(state, &folder.name, now_secs);
    }
    let clips = state.snapshot.library.trash.iter().map(|c| c.id).collect();
    state.change_clips(clips, ClipChange::OutOfTrash, now_secs);
    let pictures: Vec<_> = state.pages.screenshots.deleted().iter().map(screenshots::Shot::place).collect();
    if !pictures.is_empty() {
        state.pages.screenshots.restore(pictures, RESTORED);
    }
    state.banner = Some((tr_ui(RESTORED).to_owned(), now_secs));
}

/// Puts the clips that were deleted along with a folder back in the library.
pub(super) fn restore_clips(state: &mut RewarpUiState, ids: &[i64], now_secs: f64) {
    let there = state.snapshot.library.trash.iter().map(|c| c.id).filter(|id| ids.contains(id)).collect();
    state.change_clips(there, ClipChange::OutOfTrash, now_secs);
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
    crate::ui::second_click::once(ctx);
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
    ui.painter().rect_filled(pill, Rounding::same(radius::SM), color::surface());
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
    if let Some(d) = widgets::stepper(ui, Id::new("page_trash_days"), s, &label, next(false).is_some(), next(true).is_some()).and_then(next) {
        state.snapshot.config.library.trash_days = d;
        state.push_config_update(now_secs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::viewer::tests::clip;
    use rewarp::config::{TrashedFolder, TrashedSubfolder};

    #[test]
    fn everything_comes_back_to_where_it_was() {
        let mut state = RewarpUiState::for_tests();
        state.snapshot.config.library.folders = vec!["Old".into()];
        state.snapshot.library.clips = vec![clip(1)];
        state.snapshot.library.trash = (2..=5).map(clip).collect();
        let folder = |name: &str, clip_ids: Vec<i64>, with_clips| TrashedFolder { name: name.into(), clip_ids, deleted_at_unix: 1, subfolders: vec![], with_clips };
        let sub = TrashedSubfolder { path: "Aces".into(), clip_ids: vec![4] };
        let folders = [TrashedFolder { subfolders: vec![sub], ..folder("Best", vec![2, 3], true) }, folder("Fun", vec![1], false)];
        state.snapshot.config.library.trashed = folders.to_vec();

        restore_all(&mut state, &folders, 0.0);
        let library = &state.snapshot.library;
        let mut places: Vec<_> = library.clips.iter().map(|c| (c.id, c.collection.as_deref())).collect();
        places.sort();
        assert_eq!(places, [(1, Some("Fun")), (2, Some("Best")), (3, Some("Best")), (4, Some("Best/Aces")), (5, None)]);
        assert!(library.trash.is_empty() && state.snapshot.config.library.trashed.is_empty());
        assert_eq!(state.snapshot.config.library.folders, ["Old", "Best", "Best/Aces", "Fun"]);
        assert_eq!(state.banner.as_ref().map(|(words, _)| words.as_str()), Some("Everything restored"));
    }
}
