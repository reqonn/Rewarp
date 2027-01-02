//! Deleted screenshots, for the page of the Trash.

use std::path::{Path, PathBuf};

use egui::{Id, Pos2, Rect, Sense, Ui, Vec2};

use super::{caption, preview, Job, Place, Screenshots, Shot, MENU};
use crate::state::RewarpUiState;
use crate::ui::pages::tile::{self, GAP, INFO_H};
use crate::ui::pages::trash::{restore_or_delete, Forever};
use crate::ui::pages::widgets::{chosen_edge, forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::tr;

/// How often the folder is looked at while the page is open.
const LOOK: f64 = 4.0;
const RESTORED: &str = "Screenshot restored";

/// When the folder was looked at. What was found before something was deleted
/// or restored does not count any more.
#[derive(Default)]
pub(super) struct Look {
    number: u64,
    /// When the newest one was asked for, and whether it is still under way.
    asked: Option<f64>,
    waits: bool,
}

impl Look {
    pub(super) fn out_of_date(&mut self) {
        *self = Self { number: self.number + 1, ..Self::default() };
    }

    /// Whether what this look found still counts.
    pub(super) fn is_up_to_date(&mut self, number: u64) -> bool {
        let counts = number == self.number;
        self.waits &= !counts;
        counts
    }

    /// The number of the next look, when it is time for one.
    fn next(&mut self, now: f64) -> Option<u64> {
        if self.waits || self.asked.is_some_and(|at| now - at < LOOK) {
            return None;
        }
        (self.asked, self.waits) = (Some(now), true);
        Some(self.number)
    }
}

impl Screenshots {
    pub(in crate::ui::pages) fn deleted(&self) -> &[Shot] {
        self.deleted.as_deref().unwrap_or_default()
    }

    /// Whether the folder was looked at.
    pub(in crate::ui::pages) fn deleted_are_known(&self) -> bool {
        self.deleted.is_some()
    }

    pub(in crate::ui::pages) fn delete_forever(&mut self, paths: Vec<PathBuf>) {
        self.take_deleted(&paths);
        self.ask(Job::Forever(paths));
    }

    /// `says` when it worked.
    pub(in crate::ui::pages) fn restore(&mut self, paths: Vec<PathBuf>, says: &'static str) {
        self.take_deleted(&paths);
        self.ask(Job::Restore(paths, says));
    }

    /// `folder`: that of the screenshots. True when it was asked for.
    pub(super) fn look_again(&mut self, folder: &Path, now: f64) -> bool {
        let next = self.look.next(now);
        if let Some(look) = next {
            self.ask(Job::Deleted(folder.to_owned(), look));
        }
        next.is_some()
    }

    fn take_deleted(&mut self, paths: &[PathBuf]) {
        if let Some(list) = &mut self.deleted {
            list.retain(|s| !paths.contains(&s.path));
        }
        self.look.out_of_date();
    }
}

/// Before the page is drawn: brings the list up to date.
pub(in crate::ui::pages) fn tend(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let folder = super::folder_of(state);
    let page = &mut state.pages.screenshots;
    page.enter(Place::Trash);
    page.small.begin_frame(ctx);
    page.start(ctx);
    if let Some(words) = page.take(ctx) {
        state.banner = Some((tr(words).to_owned(), now));
    }
    if page.look_again(&folder, now) {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(LOOK));
    }
}

/// The tiles. Restore and delete are on each, and in the menu of a click.
pub(in crate::ui::pages) fn tiles(ui: &mut Ui, state: &mut RewarpUiState) {
    let shots = state.pages.screenshots.deleted().to_vec();
    let (cols, w) = tile::columns(ui.available_width(), state.pages.compact);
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
    let picture = state.pages.screenshots.small.get(ui.ctx(), &shot.path);
    let place = Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h));
    preview(ui, place, picture.as_ref(), shot.size, true);
    caption(ui, state, shot, r, true);
    if state.pages.screenshots.menu.as_ref().is_some_and(|(open, _)| *open == shot.path) {
        chosen_edge(ui.painter(), r);
    } else {
        tile::edge(ui, id, r, over);
    }
    match restore_or_delete(ui, Pos2::new(place.right() - 8.0, place.top() + 22.0), id.with("do"), over, true) {
        Some(true) => state.pages.screenshots.restore(vec![shot.path.clone()], RESTORED),
        Some(false) => state.pages.forever = Some(Forever::Screenshot(shot.path.clone())),
        None if resp.clicked() || resp.secondary_clicked() => {
            if let Some(at) = resp.interact_pointer_pos() {
                forget_menu(ui.ctx(), Id::new(MENU));
                state.pages.screenshots.menu = Some((shot.path.clone(), at));
            }
        }
        None => {}
    }
}

fn menu(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.pages.screenshots;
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
        Some(true) => page.restore(vec![path], RESTORED),
        Some(false) => state.pages.forever = Some(Forever::Screenshot(path)),
        None => {}
    }
}
