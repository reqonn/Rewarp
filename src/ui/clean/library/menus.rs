//! The right-click menus.

use rewarp::ipc::ClipChange;
use super::*;

pub(in crate::ui) fn page_menus(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    if let Some(pos) = state.clean.panel_menu {
        let id = Id::new("clean_panel_menu");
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
            state.clean.panel_menu = None;
        }
    }
    if let Some((folder, pos)) = state.clean.folder_menu.clone() {
        let id = Id::new("clean_folder_menu");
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
            Some(0) => state.clean.view = LibraryView::Folder(folder),
            Some(1) => state.clean.rename_folder = Some((folder.clone(), folders::leaf(&folder).to_owned())),
            Some(_) => state.clean.delete_folder = Some(folder),
            None => {}
        }
        if action.is_some() || close {
            widgets::forget_menu(ctx, id);
            state.clean.folder_menu = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Clip right-click menu

/// Opens the right-click menu of a clip.
pub(in crate::ui) fn open_clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, clip: i64, at: Pos2) {
    widgets::forget_menu(ctx, Id::new("clean_clip_menu"));
    state.clean.clip_menu = Some((clip, at));
}

/// Puts the clip's file on the clipboard and says so.
pub(in crate::ui) fn copy_clip(state: &mut RewarpUiState, clip: &ClipRecord, now_secs: f64) {
    let ok = rewarp::win_ffi::copy_file_to_clipboard(&clip.file);
    let msg = if ok { "Clip copied. Paste it anywhere with Ctrl+V" } else { "Couldn't copy the clip" };
    state.banner = Some((tr_ui(msg).to_owned(), now_secs));
}

fn chosen<'a>(state: &'a RewarpUiState, ids: &'a [i64]) -> impl Iterator<Item = &'a ClipRecord> {
    state.snapshot.library.clips.iter().filter(|c| ids.contains(&c.id))
}

pub(in crate::ui) fn render_clip_menu(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    crate::ui::clean::trash::confirm(ctx, state, now_secs);
    let Some((clip_id, pos)) = state.clean.clip_menu else {
        return;
    };
    if let Some(clip) = state.snapshot.library.trash.iter().find(|c| c.id == clip_id).cloned() {
        crate::ui::clean::trash::clip_menu(ctx, state, &clip, pos, now_secs);
        return;
    }
    let Some(clip) = state.snapshot.library.clips.iter().find(|c| c.id == clip_id).cloned() else {
        state.clean.clip_menu = None;
        return;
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
    }
    let mut act = None;
    let id = Id::new("clean_clip_menu");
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
            if menu_item(ui, "Copy to clipboard", ItemKind::Normal, None) {
                act = Some(Act::Copy);
            }
            exp_at = menu_submenu(ui, "export", "Compress");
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
        let now = crate::ui::size_now_mb(&clip, clip.secs);
        widgets::submenu(ctx, id.with("export"), at, at.x - MENU_W - 6.0, 220.0, |ui| {
            for (mb, use_for) in crate::ui::COMPRESS_SIZES {
                let kind = if f64::from(mb) >= now { ItemKind::Disabled } else { ItemKind::Normal };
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

    if let Some(a) = act {
        match a {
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
                let o = crate::ui::compress_options(state, mb);
                state.start_compress(&clip, o, None, now_secs)
            },
            Act::Details => state.clean.details = Some(clip.id),
            Act::Favorite => {
                let make_fav = many || !clip.favorite;
                for id in &targets {
                    let is_fav = state.snapshot.library.clips.iter().any(|c| c.id == *id && c.favorite);
                    if is_fav != make_fav {
                        state.dispatch_ipc(Request::Clip { id: *id, change: ClipChange::Star }, now_secs);
                    }
                }
            }
            Act::MoveTo(f) => folders::move_clips(state, &targets, Some(&f), now_secs),
            Act::NewFolder => {
                state.clean.pending_move = targets.clone();
                folders::create_now(ctx, state, now_secs);
            }
            Act::Unfile => {
                folders::move_clips(state, &targets, None, now_secs);
                state.banner = Some((tr_ui("Moved back to your library").to_owned(), now_secs));
            }
            Act::Delete => {
                if viewing {
                    // Lets go of the file first.
                    state.close_clip_modal();
                }
                for id in &targets {
                    if let Some(c) = state.snapshot.library.clips.iter().find(|c| c.id == *id).cloned() {
                        state.snapshot.library.trash.insert(0, c);
                    }
                    state.dispatch_ipc(Request::Clip { id: *id, change: ClipChange::ToTrash }, now_secs);
                }
                state.marked.clear();
            }
        }
        state.clean.clip_menu = None;
        widgets::forget_menu(ctx, id);
    } else if close {
        state.clean.clip_menu = None;
    }
}
