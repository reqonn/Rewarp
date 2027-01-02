//! What can be done with the chosen clips, in a bar at the bottom of the page.

pub(super) mod bar;

use std::path::Path;

use egui::{Id, Pos2, Rect};
use rewarp::ui_kit::icons;

use super::widgets::{self, menu_heading, menu_item, ItemKind};
use super::{folders, library};
use crate::state::RewarpUiState;
use crate::ui::tr;
use bar::{Chosen, Pressed, Tool};

const FOLDER_MENU_AT: &str = "page_sel_menu_at";

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64, blocked: bool) {
    let shown = state.shows_selection_bar(blocked);
    let all_starred = shown && library::all_starred(state);
    let chosen = shown.then(|| {
        let star = if all_starred { "Unfavorite" } else { "Favorite" };
        let tool = |icon, label, tip| Tool { icon, label, tip, danger: false };
        Chosen {
            count: state.marked.ids.len(),
            all: library::all_marked(state),
            words: ["clip selected", "clips selected"],
            tools: vec![
                tool(icons::FOLDER, "Move to folder", "Choose a folder in your library"),
                tool(icons::FAVORITE, star, "Shortcut: F"),
                tool(icons::EXPORT, "Export", "Copy the selected clips to a folder"),
                Tool { icon: icons::TRASH, label: "Delete", tip: "Moves to the Trash. Shortcut: Delete", danger: true },
            ],
        }
    });
    let (place, pressed) = bar::show(ctx, "clips", chosen);
    match pressed {
        Some(Pressed::All) => library::mark_all(state),
        Some(Pressed::Clear) => state.marked.clear(),
        Some(Pressed::Tool(0, button)) => ctx.data_mut(|d| d.insert_temp(Id::new(FOLDER_MENU_AT), button.left())),
        Some(Pressed::Tool(1, _)) => {
            let ids = state.marked.ids.clone();
            library::star_clips(state, &ids, !all_starred, now_secs);
        }
        Some(Pressed::Tool(2, _)) => export_selected(state),
        Some(Pressed::Tool(..)) => super::deleting::clips(state, state.marked.ids.clone(), now_secs),
        None => {}
    }
    folder_menu(ctx, state, place, now_secs);
}

/// Where the chosen clips are to go, above the bar.
fn folder_menu(ctx: &egui::Context, state: &mut RewarpUiState, bar: Rect, now_secs: f64) {
    let Some(left) = ctx.data(|d| d.get_temp::<f32>(Id::new(FOLDER_MENU_AT))) else { return };
    let id = Id::new("page_sel_folder_menu");
    if bar == Rect::NOTHING {
        widgets::forget_menu(ctx, id);
        ctx.data_mut(|d| d.remove::<f32>(Id::new(FOLDER_MENU_AT)));
        return;
    }
    let names = folders::folder_list(state);
    let mut pick: Option<Option<String>> = None;
    let mut new_folder = false;
    let rows = names.len() as f32 + 2.0;
    let close = widgets::popup_menu(ctx, id, Pos2::new(left, bar.top() - 24.0 - 28.0 - 11.0 - rows * 36.0), 240.0, |ui| {
        menu_heading(ui, "Move to");
        // "Library" takes the clips out of every folder.
        if menu_item(ui, "Library", ItemKind::Normal, None) {
            pick = Some(None);
        }
        for n in &names {
            if menu_item(ui, &folders::display(n), ItemKind::Normal, None) {
                pick = Some(Some(n.clone()));
            }
        }
        widgets::menu_divider(ui);
        if menu_item(ui, "New folder…", ItemKind::Normal, None) {
            new_folder = true;
        }
    });
    let ids = state.marked.ids.clone();
    if let Some(f) = &pick {
        folders::move_clips(state, &ids, f.as_deref(), now_secs);
        if f.is_none() {
            state.banner = Some((tr("Moved back to your library").to_owned(), now_secs));
        }
        state.marked.clear();
    }
    if new_folder {
        state.pages.pending_move = ids;
        folders::create_now(ctx, state, now_secs);
        state.marked.clear();
    }
    if pick.is_some() || new_folder || close {
        widgets::forget_menu(ctx, id);
        ctx.data_mut(|d| d.remove::<f32>(Id::new(FOLDER_MENU_AT)));
    }
}

/// Copies the selected clip files into a folder the user picks.
fn export_selected(state: &mut RewarpUiState) {
    let files: Vec<String> = state
        .marked.ids
        .iter()
        .filter_map(|id| state.snapshot.library.clips.iter().find(|c| c.id == *id).map(|c| c.file.clone()))
        .collect();
    if files.is_empty() || state.waiting.export.is_some() {
        return;
    }
    let Some(dest) = rewarp::win32::ask_where_to_export() else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    state.waiting.export = Some(rx);
    std::thread::spawn(move || {
        let copy = |file: &String| copy_into(Path::new(file), Path::new(&dest));
        let failed: Vec<_> = files.iter().filter_map(|file| copy(file).err()).collect();
        if let Some(why) = failed.first() {
            rewarp::log::warn("export", &format!("{} of {} clips not copied: {why}", failed.len(), files.len()));
        }
        let _ = tx.send((files.len() - failed.len(), failed.len()));
    });
}

/// Under another name if there is a file with this one: clips of two games can
/// have the same.
fn copy_into(file: &Path, folder: &Path) -> std::io::Result<()> {
    let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ending) = (text(file.file_stem()), text(file.extension()));
    let free = |ending: &str| rewarp::library::unique_path(folder, &stem, ending, Path::new(""));
    // Half a copy must never look like a whole clip.
    let half = free(&format!("{ending}.part"));
    let copied = std::fs::copy(file, &half).and_then(|_| {
        let to = free(&ending);
        rewarp::library::rights::when_free(|| rewarp::win32::rename_new(&half, &to))
    });
    copied.inspect_err(|_| drop(std::fs::remove_file(&half)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_with_the_same_name_are_all_exported() {
        let dir = std::env::temp_dir().join(format!("rewarp_export_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["a", "b", "out"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("Win.mp4"), folder).unwrap();
        }
        for folder in ["a", "b"] {
            copy_into(&dir.join(folder).join("Win.mp4"), &dir.join("out")).unwrap();
        }
        let read = |name| std::fs::read_to_string(dir.join("out").join(name)).unwrap();
        assert_eq!([read("Win.mp4"), read("Win_2.mp4"), read("Win_3.mp4")], ["out", "a", "b"]);
        assert!(copy_into(&dir.join("gone.mp4"), &dir.join("out")).is_err());
        assert_eq!(std::fs::read_dir(dir.join("out")).unwrap().count(), 3, "nothing half done stays");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
