//! Choosing several screenshots, with Ctrl, Shift or the box on each, and the
//! bar with what can be done to all of them.

use std::path::{Path, PathBuf};

use egui::{Id, Key, Rect, Ui};
use rewarp::ui_kit::icons;

use super::{Screenshots, Shot};
use crate::state::RewarpUiState;
use crate::ui::clean::selection::{self, bar_button};
use crate::ui::tr_ui;

#[derive(Default)]
pub(super) struct Picked {
    paths: Vec<PathBuf>,
    /// Where a range with Shift starts.
    anchor: Option<PathBuf>,
}

impl Picked {
    pub(super) fn has(&self, path: &Path) -> bool {
        self.paths.iter().any(|p| p == path)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.paths.len()
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn flip(&mut self, path: &Path) {
        let before = self.paths.len();
        self.paths.retain(|p| p != path);
        if self.paths.len() == before {
            self.paths.push(path.to_owned());
        }
        self.anchor = Some(path.to_owned());
    }

    /// Everything from the last one clicked to this one.
    pub(super) fn up_to(&mut self, list: &[Shot], path: &Path) {
        let place = |path: &Path| list.iter().position(|s| s.path == path);
        let Some(to) = place(path) else { return };
        let from = self.anchor.as_deref().and_then(place).unwrap_or(to);
        for shot in &list[from.min(to)..=from.max(to)] {
            if !self.has(&shot.path) {
                self.paths.push(shot.path.clone());
            }
        }
        self.anchor.get_or_insert_with(|| path.to_owned());
    }

    pub(super) fn all(&mut self, list: &[Shot]) {
        self.paths = list.iter().map(|s| s.path.clone()).collect();
    }

    /// Lets go of those that are not in the list any more.
    pub(super) fn only_from(&mut self, list: &[Shot]) {
        if self.paths.is_empty() {
            return;
        }
        let there: std::collections::HashSet<&Path> = list.iter().map(|s| s.path.as_path()).collect();
        self.paths.retain(|p| there.contains(p.as_path()));
    }

    pub(super) fn moved(&mut self, from: &Path, to: &Path) {
        for path in self.paths.iter_mut().chain(&mut self.anchor).filter(|p| *p == from) {
            to.clone_into(path);
        }
    }
}

impl Screenshots {
    /// Stars all that are picked, or takes the stars away if all have one.
    pub(super) fn star_picked(&mut self) {
        let all = self.picked_are_favorites();
        for path in self.picked.paths().to_vec() {
            if self.list.iter().flatten().any(|s| s.path == path && s.favorite == all) {
                self.star(&path);
            }
        }
    }

    pub(super) fn picked_are_favorites(&self) -> bool {
        let is_favorite = |path: &PathBuf| self.list.iter().flatten().any(|s| s.path == *path && s.favorite);
        self.picked.paths().iter().all(is_favorite)
    }

    pub(super) fn delete_picked(&mut self) {
        self.to_delete = self.picked.paths.clone();
    }
}

/// Esc, Ctrl+A, Delete and F, as in the library.
pub(super) fn keys(ui: &Ui, page: &mut Screenshots, shown: &[Shot]) {
    let hit = |key| ui.input(|i| i.key_pressed(key) && !i.modifiers.any());
    if ui.input(|i| i.modifiers.command && i.key_pressed(Key::A)) {
        page.picked.all(shown);
    } else if page.picked.is_empty() {
    } else if hit(Key::Escape) {
        page.picked.clear();
    } else if hit(Key::Delete) {
        page.delete_picked();
    } else if hit(Key::F) {
        page.star_picked();
    }
}

pub(super) fn bar(ctx: &egui::Context, state: &mut RewarpUiState) -> Rect {
    let page = &mut state.clean.screenshots;
    let count = page.picked.len();
    let shown = count > 0 && page.large.is_none();
    selection::bar(ctx, "screenshots", 480.0, shown, count, ["screenshot selected", "screenshots selected"], |ui| {
        // Remembered, so the words do not change while the bar fades out.
        let known = Id::new("screenshots_all_favorite");
        let all = if shown { page.picked_are_favorites() } else { ui.data(|d| d.get_temp(known)).unwrap_or(false) };
        ui.data_mut(|d| d.insert_temp(known, all));
        let star = bar_button(ui, icons::FAVORITE, if all { "Unfavorite" } else { "Favorite" }, false);
        if star.on_hover_text(tr_ui("Shortcut: F")).clicked() {
            page.star_picked();
        }
        let delete = bar_button(ui, icons::TRASH, "Delete", true);
        if delete.on_hover_text(tr_ui("Moves to the Trash. Shortcut: Delete")).clicked() {
            page.delete_picked();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if rewarp::ui_kit::close_button(ui, 32.0).on_hover_text(tr_ui("Clear selection (Esc)")).clicked() {
                page.picked.clear();
            }
        });
    })
}
