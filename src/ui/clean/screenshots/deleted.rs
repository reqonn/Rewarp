//! Deleted screenshots, for the page of the Trash.

use std::path::PathBuf;

use egui::{Id, Pos2, Rect, Sense, Ui, Vec2};

use super::{caption, preview, Job, Place, Screenshots, Shot, MENU};
use crate::state::RewarpUiState;
use crate::ui::clean::tile::{self, GAP, INFO_H};
use crate::ui::clean::trash::{restore_or_delete, Forever};
use crate::ui::clean::widgets::{chosen_edge, forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::tr_ui;

/// How often the folder is looked at while the page is open.
const LOOK: f64 = 4.0;

impl Screenshots {
    pub(in crate::ui::clean) fn deleted(&self) -> &[Shot] {
        self.deleted.as_deref().unwrap_or_default()
    }

    pub(in crate::ui::clean) fn delete_forever(&mut self, paths: Vec<PathBuf>) {
        if let Some(list) = &mut self.deleted {
            list.retain(|s| !paths.contains(&s.path));
        }
        self.ask(Job::Forever(paths));
    }

    fn restore(&mut self, path: PathBuf) {
        if let Some(list) = &mut self.deleted {
            list.retain(|s| s.path != path);
        }
        self.ask(Job::Restore(path));
    }
}

/// Before the page is drawn: brings the list up to date.
pub(in crate::ui::clean) fn tend(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let folder = super::folder_of(state);
    let page = &mut state.clean.screenshots;
    page.enter(Place::Trash);
    page.frame += 1;
    page.start(ctx);
    if page.deleted.is_none() || now - page.looked >= LOOK {
        page.looked = now;
        page.ask(Job::Deleted(folder));
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(LOOK));
    }
    if let Some(words) = page.take(ctx) {
        state.banner = Some((tr_ui(words).to_owned(), now));
    }
    page.tidy();
}

/// The tiles. Restore and delete are on each, and in the menu of a click.
pub(in crate::ui::clean) fn tiles(ui: &mut Ui, state: &mut RewarpUiState) {
    let shots = state.clean.screenshots.deleted().to_vec();
    let (cols, w) = tile::columns(ui.available_width(), state.clean.compact);
    let pic_h = tile::picture_height(w);
    let row_h = pic_h + INFO_H + GAP;
    let rows = shots.len().div_ceil(cols);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), rows as f32 * row_h), Sense::hover());
    for (n, shot) in shots.iter().enumerate() {
        let at = all.min + Vec2::new((n % cols) as f32 * (w + GAP), (n / cols) as f32 * row_h);
        let r = Rect::from_min_size(at, Vec2::new(w, pic_h + INFO_H));
        if ui.is_rect_visible(r) {
            tile(ui, state, shot, r, pic_h);
        }
    }
    menu(ui.ctx(), state);
}

fn tile(ui: &mut Ui, state: &mut RewarpUiState, shot: &Shot, r: Rect, pic_h: f32) {
    let id = Id::new(("deleted_screenshot", &shot.path));
    let resp = ui.interact(r, id, Sense::click());
    let over = ui.rect_contains_pointer(r);
    tile::back(ui.painter(), r);
    let picture = state.clean.screenshots.small(&shot.path);
    let place = Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h));
    preview(ui, place, picture.as_ref(), shot.size, true);
    caption(ui, state, shot, r, true);
    if state.clean.screenshots.menu.as_ref().is_some_and(|(open, _)| *open == shot.path) {
        chosen_edge(ui.painter(), r);
    } else {
        tile::edge(ui, id, r, over);
    }
    match restore_or_delete(ui, Pos2::new(place.right() - 8.0, place.top() + 22.0), id.with("do"), over, true) {
        Some(true) => state.clean.screenshots.restore(shot.path.clone()),
        Some(false) => state.clean.forever = Some(Forever::Screenshot(shot.path.clone())),
        None if resp.clicked() || resp.secondary_clicked() => {
            if let Some(at) = resp.interact_pointer_pos() {
                forget_menu(ui.ctx(), Id::new(MENU));
                state.clean.screenshots.menu = Some((shot.path.clone(), at));
            }
        }
        None => {}
    }
}

fn menu(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.clean.screenshots;
    let Some((path, at)) = page.menu.clone() else { return };
    let mut act = None;
    let close = popup_menu(ctx, Id::new(MENU), at, 200.0, |ui| {
        if menu_item(ui, "Restore", ItemKind::Primary, None) {
            act = Some(true);
        }
        menu_divider(ui);
        if menu_item(ui, "Delete forever", ItemKind::Danger, None) {
            act = Some(false);
        }
    });
    if act.is_none() && !close {
        return;
    }
    forget_menu(ctx, Id::new(MENU));
    page.menu = None;
    match act {
        Some(true) => page.restore(path),
        Some(false) => state.clean.forever = Some(Forever::Screenshot(path)),
        None => {}
    }
}
