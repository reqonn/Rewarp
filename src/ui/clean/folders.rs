//! User folders. A folder is a path in `config.library_folders`, nested with
//! `/` up to [`MAX_DEPTH`] levels ("Valorant/Aces/Best"). A clip is in a
//! folder when `ClipRecord::collection` holds that exact path. Folders never
//! touch files on disk. Deleting one moves it (with its subfolders) to the
//! Trash, in the config, and leaves its clips in the library.

use rewarp::config::{TrashedFolder, TrashedSubfolder};
use rewarp::ipc::{ClipChange, Request};
use rewarp::ui_kit::{ConfirmDialog, DialogOutcome};

use super::LibraryView;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

pub(super) const SEP: char = '/';
/// Folders can sit inside folders this many levels deep.
pub(super) const MAX_DEPTH: usize = 3;

/// The last part of a folder path ("Best" for "Valorant/Aces/Best").
pub(super) fn leaf(path: &str) -> &str {
    path.rsplit(SEP).next().unwrap_or(path)
}

pub(super) fn parent(path: &str) -> Option<&str> {
    path.rsplit_once(SEP).map(|(p, _)| p)
}

pub(super) fn depth(path: &str) -> usize {
    path.split(SEP).count()
}

/// `path` is `ancestor` or inside it.
pub(super) fn is_within(path: &str, ancestor: &str) -> bool {
    path == ancestor || path.strip_prefix(ancestor).is_some_and(|rest| rest.starts_with(SEP))
}

/// "Valorant › Aces" for menus and the Trash.
pub(super) fn display(path: &str) -> String {
    path.split(SEP).collect::<Vec<_>>().join(" \u{203a} ")
}

/// Folder list and per-folder clip counts, built once and reused until the
/// clips (`clips_rev`) or the folder list change. Many places ask every
/// frame; without this each ask scanned every clip.
struct Index {
    key: (u64, u64),
    folders: Vec<String>,
    counts: std::collections::HashMap<String, usize>,
}

thread_local! {
    static INDEX: std::cell::RefCell<Option<Index>> = const { std::cell::RefCell::new(None) };
}

fn with_index<R>(state: &RewarpUiState, f: impl FnOnce(&Index) -> R) -> R {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    state.snapshot.config.library.folders.hash(&mut h);
    let key = (state.clips_rev, h.finish());
    INDEX.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.as_ref().is_none_or(|i| i.key != key) {
            let mut counts = std::collections::HashMap::new();
            for c in state.snapshot.library.clips.iter().filter_map(|c| c.collection.as_deref()) {
                *counts.entry(c.to_owned()).or_insert(0) += 1;
            }
            *slot = Some(Index { key, folders: build_folder_list(state), counts });
        }
        f(slot.as_ref().expect("index just built"))
    })
}

/// All folders, user order first, then any found on clips but missing from
/// the config (e.g. made by another install), with their parent folders.
pub(super) fn folder_list(state: &RewarpUiState) -> Vec<String> {
    with_index(state, |i| i.folders.clone())
}

fn build_folder_list(state: &RewarpUiState) -> Vec<String> {
    let mut out = state.snapshot.config.library.folders.clone();
    let mut extra: Vec<String> = Vec::new();
    for c in state.snapshot.library.clips.iter().filter_map(|c| c.collection.as_deref()) {
        let mut p = Some(c);
        while let Some(path) = p {
            if !out.iter().any(|f| f == path) && !extra.iter().any(|f| f == path) {
                extra.push(path.to_owned());
            }
            p = parent(path);
        }
    }
    extra.sort_unstable();
    out.extend(extra);
    out
}

/// Folders directly inside `parent_path` (`None` = the top of the library).
pub(super) fn children(state: &RewarpUiState, parent_path: Option<&str>) -> Vec<String> {
    folder_list(state).into_iter().filter(|f| parent(f) == parent_path).collect()
}

pub(super) fn clip_count_in(state: &RewarpUiState, folder: &str) -> usize {
    with_index(state, |i| i.counts.get(folder).copied().unwrap_or(0))
}

/// `parent/leaf`, or just `leaf` at the top.
fn join(parent_path: Option<&str>, leaf_name: &str) -> String {
    match parent_path {
        Some(p) => format!("{p}{SEP}{leaf_name}"),
        None => leaf_name.to_owned(),
    }
}

/// A free path for `leaf_name` under `parent_path`: the name, or "name 2",
/// "name 3"… when a sibling (other than `except`) already has it.
fn free_path(state: &RewarpUiState, parent_path: Option<&str>, leaf_name: &str, except: Option<&str>) -> String {
    let all = folder_list(state);
    let taken = |p: &str| all.iter().any(|f| Some(f.as_str()) != except && f.eq_ignore_ascii_case(p));
    let first = join(parent_path, leaf_name);
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|i| join(parent_path, &format!("{leaf_name} {i}")))
        .find(|p| !taken(p))
        .unwrap_or(first)
}

/// Cleans a typed folder name: trimmed, no control characters, no `/`
/// (that separates levels), at most 48 characters.
fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == SEP { '-' } else { c })
        .take(48)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Folder names live in the config; skip the daemon's generic "Settings
/// applied" reply and say what actually happened instead.
fn announce(state: &mut RewarpUiState, msg: &str, now_secs: f64) {
    state.quiet_config_toast_until = now_secs + 3.0;
    state.status_banner = Some((tr_ui(msg).to_owned(), now_secs));
}

/// The id of the folder-name text field (shared by every rename).
pub(super) const NAME_EDIT: (&str, bool) = ("clean_folder_name_edit", false);

/// "New folder": creates the folder right away (next free name) inside the
/// folder being viewed (or at the top), files any pending clips into it, and
/// opens its name for editing. An unfinished rename is saved first.
pub(super) fn create_now(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    if let Some((old, new)) = state.clean.rename_folder.take() {
        rename(state, &old, &new, now_secs);
    }
    let parent_path = match &state.clean.view {
        LibraryView::Folder(p) if depth(p) < MAX_DEPTH => Some(p.clone()),
        LibraryView::Folder(p) => parent(p).map(str::to_owned),
        _ => None,
    };
    if !matches!(state.clean.view, LibraryView::Folder(_)) {
        state.clean.view = LibraryView::All;
    }
    let path = free_path(state, parent_path.as_deref(), tr_ui("New folder"), None);
    state.snapshot.config.library.folders.push(path.clone());
    disk_folders(state, vec![path.clone()], Vec::new());
    state.push_config_update(now_secs);
    state.quiet_config_toast_until = now_secs + 3.0;
    let pending = std::mem::take(&mut state.clean.pending_move);
    if !pending.is_empty() {
        move_clips(state, &pending, Some(&path), now_secs);
    }
    if let Some(p) = &parent_path {
        // Show the parent so the new tile (and its name field) is on screen.
        state.clean.view = LibraryView::Folder(p.clone());
    }
    // Fresh focus + select-all for the new name field.
    ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(NAME_EDIT).with("init")));
    state.clean.rename_folder = Some((path.clone(), leaf(&path).to_owned()));
}

/// Puts a folder before or after another one next to it.
pub(super) fn reorder(state: &mut RewarpUiState, name: &str, target: &str, after: bool, now_secs: f64) {
    let mut folders = folder_list(state);
    let before = folders.clone();
    if name == target || parent(name) != parent(target) {
        return;
    }
    folders.retain(|f| f != name);
    let Some(at) = folders.iter().position(|f| f == target) else { return };
    folders.insert(at + usize::from(after), name.to_owned());
    if folders == before {
        return;
    }
    state.snapshot.config.library.folders = folders;
    state.push_config_update(now_secs);
    state.quiet_config_toast_until = now_secs + 3.0;
}

/// Renames the folder at `old` to `new_leaf` (its last part), moving its
/// subfolders and clips along.
pub(super) fn rename(state: &mut RewarpUiState, old: &str, new_leaf: &str, now_secs: f64) {
    let Some(new_leaf) = clean_name(new_leaf) else {
        return;
    };
    if new_leaf == leaf(old) {
        return;
    }
    // Same name as a sibling? Number it instead of refusing.
    let new = free_path(state, parent(old), &new_leaf, Some(old));
    if new == old {
        return;
    }
    let swap = |p: &str| -> String { format!("{new}{}", &p[old.len()..]) };
    let old_paths: Vec<String> = folder_list(state).into_iter().filter(|f| is_within(f, old)).collect();
    disk_folders(state, old_paths.iter().map(|p| swap(p)).collect(), old_paths.clone());
    let mut folders = folder_list(state);
    for f in folders.iter_mut().filter(|f| is_within(f, old)) {
        *f = swap(f);
    }
    state.snapshot.config.library.folders = folders;
    state.push_config_update(now_secs);
    let moves: Vec<(i64, String)> = state
        .snapshot
        .library.clips
        .iter()
        .filter_map(|c| c.collection.as_deref().filter(|p| is_within(p, old)).map(|p| (c.id, swap(p))))
        .collect();
    for (id, to) in moves {
        move_clips_quiet(state, &[id], Some(&to), now_secs);
    }
    // The new name shows on the tile; no toast (it would also fire when
    // naming a brand-new folder).
    state.quiet_config_toast_until = now_secs + 3.0;
    if let LibraryView::Folder(v) = &state.clean.view {
        if is_within(v, old) {
            state.clean.view = LibraryView::Folder(swap(v));
        }
    }
}

/// Moves the folder and everything inside it to the Trash as one item. Its
/// clips stay in the library, unfiled, or go to the Trash too (`with_clips`);
/// either way they go back into it if it is restored. Returns the clips.
pub(super) fn delete(state: &mut RewarpUiState, path: &str, with_clips: bool, now_secs: f64) -> Vec<i64> {
    let ids_in = |p: &str| -> Vec<i64> {
        state.snapshot.library.clips.iter().filter(|c| c.collection.as_deref() == Some(p)).map(|c| c.id).collect()
    };
    let inside: Vec<String> = folder_list(state).into_iter().filter(|f| f != path && is_within(f, path)).collect();
    let subfolders: Vec<TrashedSubfolder> = inside
        .iter()
        .map(|f| TrashedSubfolder { path: f[path.len() + 1..].to_owned(), clip_ids: ids_in(f) })
        .collect();
    let own = ids_in(path);
    let mut all_ids = own.clone();
    for s in &subfolders {
        all_ids.extend(&s.clip_ids);
    }
    let now_unix = rewarp::win_ffi::unix_now_secs();
    let keep = state.snapshot.config.trash_retention_secs();
    let gone: Vec<String> = folder_list(state).into_iter().filter(|f| is_within(f, path)).collect();
    disk_folders(state, Vec::new(), gone);
    let mut folders = folder_list(state);
    folders.retain(|f| !is_within(f, path));
    let cfg = &mut state.snapshot.config;
    cfg.library.folders = folders;
    cfg.library.trashed.retain(|t| t.name != path && now_unix - t.deleted_at_unix < keep);
    cfg.library.trashed.insert(
        0,
        TrashedFolder { name: path.to_owned(), clip_ids: own, deleted_at_unix: now_unix, subfolders, with_clips },
    );
    state.push_config_update(now_secs);
    move_clips_quiet(state, &all_ids, None, now_secs);
    if with_clips {
        for &id in &all_ids {
            if let Some(c) = state.snapshot.library.clips.iter().find(|c| c.id == id).cloned() {
                state.snapshot.library.trash.insert(0, c);
            }
            state.dispatch_ipc(Request::Clip { id, change: ClipChange::ToTrash }, now_secs);
        }
        state.selected_clips.retain(|id| !all_ids.contains(id));
    }
    announce(state, "Folder moved to Trash", now_secs);
    if let LibraryView::Folder(v) = &state.clean.view {
        if is_within(v, path) {
            state.clean.view = match parent(path) {
                Some(p) => LibraryView::Folder(p.to_owned()),
                None => LibraryView::All,
            };
        }
    }
    all_ids
}

/// Brings a folder (and its subfolders) back from the Trash and files their
/// clips back in (those still in the library and not filed elsewhere since).
/// It returns to its old parent; if that parent is gone, to the top level.
pub(super) fn restore(state: &mut RewarpUiState, name: &str, now_secs: f64) {
    let cfg = &mut state.snapshot.config;
    let Some(pos) = cfg.library.trashed.iter().position(|t| t.name == name) else {
        return;
    };
    let t = cfg.library.trashed.remove(pos);
    let all = folder_list(state);
    let parent_ok = parent(&t.name).filter(|p| all.iter().any(|f| f == p));
    let target = free_path(state, parent_ok, leaf(&t.name), None);
    let mut folders = all;
    folders.push(target.clone());
    let mut files: Vec<(String, Vec<i64>)> = vec![(target.clone(), t.clip_ids.clone())];
    for s in &t.subfolders {
        let p = format!("{target}{SEP}{}", s.path);
        if !folders.contains(&p) {
            folders.push(p.clone());
        }
        files.push((p, s.clip_ids.clone()));
    }
    if t.with_clips {
        for (_, ids) in &files {
            super::trash::restore_clips(state, ids, now_secs);
        }
    }
    disk_folders(state, files.iter().map(|(p, _)| p.clone()).collect(), Vec::new());
    state.snapshot.config.library.folders = folders;
    state.push_config_update(now_secs);
    for (path, ids) in files {
        let ids: Vec<i64> = state
            .snapshot
            .library.clips
            .iter()
            .filter(|c| c.collection.is_none() && ids.contains(&c.id))
            .map(|c| c.id)
            .collect();
        move_clips_quiet(state, &ids, Some(&path), now_secs);
    }
    if parent(&t.name).is_some() && parent_ok.is_none() {
        announce(state, "Folder restored to the top of your library (its old folder is gone)", now_secs);
    } else {
        announce(state, "Folder restored", now_secs);
    }
}

/// Removes a folder from the Trash for good. Its clips are untouched.
pub(super) fn delete_forever(state: &mut RewarpUiState, name: &str, now_secs: f64) {
    state.snapshot.config.library.trashed.retain(|t| t.name != name);
    state.push_config_update(now_secs);
    state.quiet_config_toast_until = now_secs + 3.0;
}

/// Like [`move_clips`] without the "Moved to" toast (renames, restores).
fn move_clips_quiet(state: &mut RewarpUiState, ids: &[i64], folder: Option<&str>, now_secs: f64) {
    let banner = state.status_banner.clone();
    move_clips(state, ids, folder, now_secs);
    state.status_banner = banner;
}

pub(super) fn move_clips(state: &mut RewarpUiState, ids: &[i64], folder: Option<&str>, now_secs: f64) {
    // Update our copy now so the UI (and a quick rename) see it at once; the
    // daemon's next snapshot confirms it.
    for c in state.snapshot.library.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
        c.collection = folder.map(str::to_owned);
    }
    state.clips_rev = state.clips_rev.wrapping_add(1);
    for &id in ids {
        state.dispatch_ipc(
            Request::Clip { id, change: ClipChange::Folder(folder.map(str::to_owned)) },
            now_secs,
        );
    }
    if let Some(f) = folder {
        if !ids.is_empty() {
            let msg = if ids.len() == 1 {
                format!("{} {}", tr_ui("Moved to"), display(f))
            } else {
                format!("{} {} {}", ids.len(), tr_ui("clips moved to"), display(f))
            };
            state.status_banner = Some((msg, now_secs));
        }
    }
}

/// Confirmation for deleting a folder. With clips inside it asks what should
/// happen to them.
pub(super) fn render_dialogs(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let Some(name) = state.clean.delete_folder.clone() else {
        return;
    };
    let n: usize = folder_list(state).iter().filter(|f| is_within(f, &name)).map(|f| clip_count_in(state, f)).sum();
    let title = format!("{} \u{201c}{}\u{201d} {}", tr_ui("Move"), leaf(&name), tr_ui("to the Trash?"));
    let inside = format!("{}: {n}. {}", tr_ui("Clips inside"), tr_ui("Keep them in your library, or move them to the Trash too?"));
    let mut ask = ConfirmDialog::new(
        ("clean_delete_folder", &name),
        &title,
        if n == 0 { tr_ui("It moves to the Trash, where you can restore it.") } else { &inside },
    )
    .cancel(tr_ui("Cancel"));
    ask = if n == 0 { ask.confirm(tr_ui("Delete")).destructive() } else { ask.confirm(tr_ui("Keep the clips")).or_danger(tr_ui("Delete the clips too")) };
    let outcome = ask.show(ctx);
    if outcome == DialogOutcome::Open {
        return;
    }
    state.clean.delete_folder = None;
    if outcome == DialogOutcome::Cancelled {
        return;
    }
    let with_clips = outcome == DialogOutcome::Other;
    let ids = delete(state, &name, with_clips, now_secs);
    if let Some(last) = ids.last().filter(|_| with_clips) {
        crate::ui::toast::hide_undo(ctx, *last);
    }
}

#[cfg(test)]
mod tests {
    use super::clean_name;

    #[test]
    fn folder_names_are_trimmed_and_bounded() {
        assert_eq!(clean_name("  Highlights \n"), Some("Highlights".to_owned()));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"x".repeat(80)).map(|s| s.len()), Some(48));
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn folder_paths() {
        assert_eq!(leaf("A/B/C"), "C");
        assert_eq!(parent("A/B/C"), Some("A/B"));
        assert_eq!(parent("A"), None);
        assert_eq!(depth("A/B"), 2);
        assert!(is_within("A/B", "A"));
        assert!(is_within("A", "A"));
        assert!(!is_within("AB", "A"));
        assert_eq!(display("A/B"), "A \u{203a} B");
        assert_eq!(clean_name("a/b"), Some("a-b".to_owned()));
    }
}

/// Real-files mode only: mirrors an empty folder change on disk, off the UI
/// thread. Clips themselves are moved by the daemon (it keeps their paths
/// in step); this only creates new empty folders and removes ones left
/// empty. `remove_dir` never deletes a folder that still has files.
fn disk_folders(state: &RewarpUiState, create: Vec<String>, remove: Vec<String>) {
    if !state.snapshot.config.library.real_files {
        return;
    }
    let root = std::path::PathBuf::from(&state.snapshot.config.library.folder);
    std::thread::spawn(move || {
        for p in create {
            let _ = std::fs::create_dir_all(rewarp::library::folder_dir(&root, Some(&p), ""));
        }
        // Deepest first, so parents empty out before we try them.
        let mut remove = remove;
        remove.sort_by_key(|p| std::cmp::Reverse(depth(p)));
        for p in remove {
            rewarp::library::remove_empty_dirs(&rewarp::library::folder_dir(&root, Some(&p), ""), &root);
        }
    });
}
