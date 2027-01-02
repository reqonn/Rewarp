//! The right-click menus.

use rewarp::ipc::ClipChange;
use super::*;
use crate::ui::viewer::Action;

pub(in crate::ui) fn page_menus(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    if let Some(pos) = state.pages.panel_menu {
        let id = Id::new("page_panel_menu");
        let mut chosen = false;
        let close = widgets::popup_menu(ctx, id, pos, 180.0, |ui| {
            if menu_item(ui, "New folder", ItemKind::Normal, None) {
                chosen = true;
            }
        });
        if chosen {
            folders::create_now(ctx, state, now_secs);
        }
        if chosen || close {
            widgets::forget_menu(ctx, id);
            state.pages.panel_menu = None;
        }
    }
    if let Some((folder, pos)) = state.pages.folder_menu.clone() {
        let id = Id::new("page_folder_menu");
        let mut action = None;
        let close = widgets::popup_menu(ctx, id, pos, 180.0, |ui| {
            if menu_item(ui, "Open", ItemKind::Primary, None) {
                action = Some(0);
            }
            if menu_item(ui, "Rename", ItemKind::Normal, None) {
                action = Some(1);
            }
            menu_divider(ui);
            if menu_item(ui, "Delete", ItemKind::Danger, None) {
                action = Some(2);
            }
        });
        match action {
            Some(0) => state.pages.view = LibraryView::Folder(folder),
            Some(1) => state.pages.rename_folder = Some((folder.clone(), folders::leaf(&folder).to_owned())),
            Some(_) => state.pages.delete_folder = Some(folder),
            None => {}
        }
        if action.is_some() || close {
            widgets::forget_menu(ctx, id);
            state.pages.folder_menu = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Clip right-click menu

/// Opens the right-click menu of a clip.
pub(in crate::ui) fn open_clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, clip: i64, at: Pos2) {
    widgets::forget_menu(ctx, Id::new("page_clip_menu"));
    state.pages.clip_menu = Some((clip, at));
}

/// Puts the clip's file on the clipboard and says so. Where clips look smoother
/// than they are, a file that is so has to be made first.
pub(in crate::ui) fn copy_clip(state: &mut RewarpUiState, clip: &ClipRecord, now_secs: f64) {
    if state.smoothness_of(clip) != Smoothness::Off {
        return state.start_smooth_copy(clip, false, now_secs);
    }
    let ok = rewarp::win_ffi::copy_file_to_clipboard(&clip.file);
    let msg = if ok { "Clip copied. Paste it anywhere with Ctrl+V" } else { "Couldn't copy the clip" };
    state.banner = Some((tr_ui(msg).to_owned(), now_secs));
}

fn chosen<'a>(state: &'a RewarpUiState, ids: &'a [i64]) -> impl Iterator<Item = &'a ClipRecord> {
    state.snapshot.library.clips.iter().filter(|c| ids.contains(&c.id))
}

/// Gives all these clips a star, or takes it away.
pub(in crate::ui) fn star_clips(state: &mut RewarpUiState, ids: &[i64], on: bool, now_secs: f64) {
    let others: Vec<i64> = chosen(state, ids).filter(|c| c.favorite != on).map(|c| c.id).collect();
    state.change_clips(others, ClipChange::Star, now_secs);
}

/// What was chosen for the clip in the viewer is returned: there it may be
/// trimmed, or have sounds switched off.
pub(in crate::ui) fn render_clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) -> Option<Action> {
    crate::ui::pages::trash::confirm(ctx, state, now_secs);
    let (clip_id, pos) = state.pages.clip_menu?;
    if let Some(clip) = state.snapshot.library.trash.iter().find(|c| c.id == clip_id).cloned() {
        crate::ui::pages::trash::clip_menu(ctx, state, &clip, pos, now_secs);
        return None;
    }
    let Some(clip) = state.snapshot.library.clips.iter().find(|c| c.id == clip_id).cloned() else {
        state.pages.clip_menu = None;
        return None;
    };
    let targets: Vec<i64> = if state.viewer.clip.is_none() && state.marked.has(clip_id) && state.marked.ids.len() > 1 {
        state.marked.ids.clone()
    } else {
        vec![clip_id]
    };
    let viewing = state.viewer.clip.is_some();
    let many = targets.len() > 1 && !viewing;
    let folder_names = folders::folder_list(state);

    let can_montage = !viewing && crate::ui::editor::can_be_montage(chosen(state, &targets));
    // Nothing about it until somebody has connected a storage.
    let connected = state.snapshot.config.cloud.is_connected();
    let marks: Vec<Option<CloudMark>> = if connected { chosen(state, &targets).map(|c| state.uploads.mark(c)).collect() } else { Vec::new() };

    enum Act {
        Edit,
        Montage,
        Rename,
        Copy,
        Reveal,
        Compress(u32),
        Details,
        Favorite,
        MoveTo(String),
        NewFolder,
        Unfile,
        Delete,
        Upload,
        StopUpload,
        CopyLinks,
        RemoveFromCloud,
    }
    let mut act = None;
    let id = Id::new("page_clip_menu");
    const MENU_W: f32 = 230.0;
    let mut sub_at = None;
    let mut exp_at = None;
    let close = widgets::popup_menu(ctx, id, pos, MENU_W, |ui| {
        if many {
            menu_heading(ui, &format!("{} {}", targets.len(), tr_ui("clips selected")));
            if can_montage && menu_item(ui, "Make a montage", ItemKind::Primary, None) {
                act = Some(Act::Montage);
            }
        } else {
            if menu_item(ui, "Open in editor", ItemKind::Primary, None) {
                act = Some(Act::Edit);
            }
            if can_montage && menu_item(ui, "Make a montage", ItemKind::Normal, None) {
                act = Some(Act::Montage);
            }
            if menu_item(ui, "Rename", ItemKind::Normal, None) {
                act = Some(Act::Rename);
            }
            if menu_item(ui, "Show in File Explorer", ItemKind::Normal, None) {
                act = Some(Act::Reveal);
            }
            menu_divider(ui);
            let copying = viewing && state.is_copying();
            if menu_item(ui, "Copy to clipboard", if copying { ItemKind::Disabled } else { ItemKind::Normal }, None) {
                act = Some(Act::Copy);
            }
            exp_at = menu_submenu(ui, "export", "Compress");
        }
        if !marks.is_empty() {
            menu_divider(ui);
        }
        if marks.contains(&None) && menu_item(ui, "Upload to cloud", ItemKind::Normal, None) {
            act = Some(Act::Upload);
        }
        let going = marks.iter().flatten().find(|mark| **mark != CloudMark::There);
        if let Some(mark) = going {
            let percent = if let CloudMark::Going(percent) = mark { Some(format!("{percent}%")) } else { None };
            if menu_item(ui, "Stop upload", ItemKind::Normal, percent.as_deref()) {
                act = Some(Act::StopUpload);
            }
        }
        if marks.contains(&Some(CloudMark::There)) {
            if menu_item(ui, if many { "Copy links" } else { "Copy link" }, ItemKind::Normal, None) {
                act = Some(Act::CopyLinks);
            }
            if menu_item(ui, "Remove from cloud", ItemKind::Normal, None) {
                act = Some(Act::RemoveFromCloud);
            }
        }
        menu_divider(ui);
        let fav = !many && clip.favorite;
        if widgets::menu_star_item(ui, if fav { "Unfavorite" } else { "Favorite" }, fav) {
            act = Some(Act::Favorite);
        }
        sub_at = menu_submenu(ui, "move", "Move to");
        menu_divider(ui);
        // Details and new folders are windows of the library page.
        if !many && !viewing && menu_item(ui, "Details", ItemKind::Normal, None) {
            act = Some(Act::Details);
        }
        // Delete last (it still goes to the Trash, where it can be restored).
        let del = if many { "Delete clips" } else { "Delete" };
        if menu_item(ui, del, ItemKind::Danger, None) {
            act = Some(Act::Delete);
        }
    });
    if let Some(at) = exp_at {
        let secs = if viewing { state.viewer.trim.to - state.viewer.trim.from } else { clip.secs };
        let silent = viewing && state.open_clip_is_silent();
        widgets::submenu(ctx, id.with("export"), at, at.x - MENU_W - 6.0, 220.0, |ui| {
            for (mb, use_for) in crate::ui::COMPRESS_SIZES {
                let possible = crate::ui::compress_is_possible(&clip, secs, silent, &crate::ui::compress_options(state, &clip, mb));
                let kind = if possible { ItemKind::Normal } else { ItemKind::Disabled };
                if menu_item(ui, &format!("{mb} MB"), kind, Some(tr_ui(use_for))) {
                    act = Some(Act::Compress(mb));
                }
            }
        });
    }
    if let Some(at) = sub_at {
        widgets::submenu(ctx, id.with("move"), at, at.x - MENU_W - 6.0, 240.0, |ui| {
            // "Library" takes clips out of every folder.
            let unfiled = !many && clip.collection.is_none();
            if menu_item(ui, "Library", if unfiled { ItemKind::Disabled } else { ItemKind::Normal }, unfiled.then_some(icons::CHECK)) {
                act = Some(Act::Unfile);
            }
            for f in &folder_names {
                let here = !many && clip.collection.as_deref() == Some(f.as_str());
                let kind = if here { ItemKind::Disabled } else { ItemKind::Normal };
                if menu_item(ui, &folders::display(f), kind, here.then_some(icons::CHECK)) {
                    act = Some(Act::MoveTo(f.clone()));
                }
            }
            if viewing {
                return;
            }
            menu_divider(ui);
            if menu_item(ui, "New folder…", ItemKind::Normal, None) {
                act = Some(Act::NewFolder);
            }
        });
    }

    let mut for_viewer = None;
    if let Some(a) = act {
        match a {
            Act::Edit if viewing => for_viewer = Some(Action::Edit),
            Act::Copy if viewing => for_viewer = Some(Action::Copy),
            Act::Compress(mb) if viewing => for_viewer = Some(Action::Compress(mb)),
            Act::Delete if viewing => for_viewer = Some(Action::Delete),
            Act::Rename => {
                state.rename.clip = Some((clip.id, clip.title.clone()));
                state.rename.just_opened = true;
            }
            Act::Copy => copy_clip(state, &clip, now_secs),
            Act::Edit => crate::ui::editor::open(ctx, state, &clip),
            Act::Montage => {
                let clips = chosen(state, &targets).cloned().collect();
                crate::ui::editor::start_montage(ctx, state, clips);
            }
            Act::Reveal => crate::ui::reveal_clip_with_toast(state, &clip.file, now_secs),
            Act::Compress(mb) => {
                let o = crate::ui::compress_options(state, &clip, mb);
                state.start_compress(&clip, o, None, now_secs)
            },
            Act::Details => state.pages.details = Some(clip.id),
            Act::Favorite => {
                star_clips(state, &targets, many || !clip.favorite, now_secs);
            }
            Act::MoveTo(f) => folders::move_clips(state, &targets, Some(&f), now_secs),
            Act::NewFolder => {
                state.pages.pending_move = targets.clone();
                folders::create_now(ctx, state, now_secs);
            }
            Act::Unfile => {
                folders::move_clips(state, &targets, None, now_secs);
                state.banner = Some((tr_ui("Moved back to your library").to_owned(), now_secs));
            }
            Act::Delete => crate::ui::pages::deleting::clips(state, targets.clone(), now_secs),
            Act::Upload => state.upload_clips(&targets, now_secs),
            Act::StopUpload => state.uploads.stop(&targets),
            Act::CopyLinks => state.copy_cloud_links(&targets),
            Act::RemoveFromCloud => {
                let there = |c: &&ClipRecord| state.uploads.mark(c) == Some(CloudMark::There);
                let clips = chosen(state, &targets).filter(there).map(|c| c.id).collect();
                state.pages.cloud.ask_to_remove(clips);
            }
        }
        state.pages.clip_menu = None;
        widgets::forget_menu(ctx, id);
    } else if close {
        state.pages.clip_menu = None;
    }
    for_viewer
}
