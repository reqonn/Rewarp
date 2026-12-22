//! The Projects page: edits that were begun, to go on with, and a button for a
//! new one.

use std::sync::{Arc, OnceLock};

use egui::{Align, Align2, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button, ConfirmDialog, DialogOutcome};

use super::widgets::{self, forget_menu, menu_item, popup_menu, ItemKind};
use crate::state::RewarpUiState;
use crate::ui::editor::{self, Listed, Picked, Picker};
use crate::ui::tr_ui;

const GAP: f32 = 16.0;
const INFO_H: f32 = 64.0;
const MENU: &str = "project_menu";

/// What the page remembers.
#[derive(Default)]
pub struct Projects {
    /// Read again every time the page opens.
    list: Option<Arc<OnceLock<Vec<Listed>>>>,
    /// Shown until a newer list is there.
    shown: Vec<Listed>,
    /// Picking clips for a new project.
    picker: Option<Picker>,
    /// Right-clicked: which one, and where.
    menu: Option<(String, Pos2)>,
    delete: Option<String>,
}

impl Projects {
    /// The list may have changed.
    pub(crate) fn forget(&mut self) {
        self.list = None;
    }
}

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState) {
    let ctx = ui.ctx().clone();
    let slot = state.clean.projects.list.get_or_insert_with(|| {
        let slot = Arc::new(OnceLock::new());
        let (out, ctx) = (slot.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = out.set(editor::projects());
            ctx.request_repaint();
        });
        slot
    });
    let known = slot.get().cloned();
    let ready = known.is_some();
    if let Some(list) = known {
        state.clean.projects.shown = list;
    }
    widgets::above_scroll(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(Pos2::new(r.left(), r.top()), Align2::LEFT_TOP, tr_ui("Projects"), text::heading(), color::TEXT);
        let line = tr_ui("Your edits are kept here by themselves.");
        ui.painter().text(Pos2::new(r.left(), r.bottom() + 1.5), Align2::LEFT_BOTTOM, line, text::body(), color::TEXT_MUTED);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        if right.add(Button::accent(tr_ui("New project")).icon(icons::ADD)).clicked() {
            state.clean.projects.picker = Some(Picker::for_project());
        }
    });
    ui.add_space(space::XL);
    if state.clean.projects.shown.is_empty() {
        if ready {
            ui.add_space(space::XXL * 4.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr_ui("No projects yet")).font(text::title()).color(color::TEXT));
                ui.add_space(space::XS);
                ui.label(RichText::new(tr_ui("Open a clip in the editor and change something.")).font(text::body()).color(color::TEXT_MUTED));
            });
        }
    } else {
        widgets::page_scroll(ui, "clean_projects", |ui| grid(ui, state));
    }
    windows(&ctx, state);
}

fn grid(ui: &mut Ui, state: &mut RewarpUiState) {
    let list = state.clean.projects.shown.clone();
    let cols = ((ui.available_width() + GAP) / (240.0 + GAP)).floor().clamp(2.0, 4.0) as usize;
    let w = (ui.available_width() - GAP * (cols - 1) as f32) / cols as f32;
    let pic_h = (w * 9.0 / 16.0).round();
    for row in list.chunks(cols) {
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), pic_h + INFO_H + GAP), Sense::hover());
        if !ui.is_rect_visible(line) {
            continue;
        }
        for (i, p) in row.iter().enumerate() {
            let r = Rect::from_min_size(line.min + Vec2::new(i as f32 * (w + GAP), 0.0), Vec2::new(w, pic_h + INFO_H));
            card(ui, state, p, r, pic_h);
        }
    }
}

fn card(ui: &mut Ui, state: &mut RewarpUiState, p: &Listed, r: Rect, pic_h: f32) {
    let resp = ui.interact(r, Id::new(("project", &p.id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(r, Rounding::same(radius::MD), if resp.hovered() { color::HOVER } else { color::SURFACE });
    let clip = state.snapshot.library.clips.iter().find(|c| c.file == p.path).map(|c| (c.picture.clone(), editor::clip_name(c)));
    let tex = clip.as_ref().and_then(|c| state.get_or_load_thumbnail(ui.ctx(), &c.0));
    let top = Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h));
    editor::picture(ui, top, tex.as_ref(), Some(p.secs));
    let name = if p.name.trim().is_empty() { clip.map_or_else(|| tr_ui("Untitled").to_owned(), |c| c.1) } else { p.name.clone() };
    let x = r.left() + space::MD;
    let name = widgets::fit(ui, &name, text::title(), r.width() - space::MD * 2.0);
    ui.painter().text(Pos2::new(x, top.bottom() + 21.0), Align2::LEFT_CENTER, name, text::title(), color::TEXT);
    let parts = format!("{} {}", p.clips, tr_ui(if p.clips == 1 { "part" } else { "parts" }));
    let line = format!("{parts}  ·  {}", RewarpUiState::format_relative_unix(p.changed_unix));
    ui.painter().text(Pos2::new(x, top.bottom() + 43.0), Align2::LEFT_CENTER, line, text::body(), color::TEXT_DIM);
    if state.clean.projects.menu.as_ref().is_some_and(|(id, _)| *id == p.id) {
        widgets::chosen_edge(ui.painter(), r);
    }
    if resp.clicked() {
        editor::open_project(ui.ctx(), state, &p.id);
    } else if resp.secondary_clicked() {
        if let Some(at) = resp.interact_pointer_pos() {
            forget_menu(ui.ctx(), Id::new(MENU));
            state.clean.projects.menu = Some((p.id.clone(), at));
        }
    }
}

/// The right-click menu, the question before deleting, and picking clips.
fn windows(ctx: &egui::Context, state: &mut RewarpUiState) {
    if let Some((id, at)) = state.clean.projects.menu.clone() {
        let (mut open, mut delete) = (false, false);
        let close = popup_menu(ctx, Id::new(MENU), at, 200.0, |ui| {
            open = menu_item(ui, "Open in editor", ItemKind::Primary, None);
            delete = menu_item(ui, "Delete project", ItemKind::Danger, None);
        });
        if close || open || delete {
            forget_menu(ctx, Id::new(MENU));
            state.clean.projects.menu = None;
        }
        if open {
            editor::open_project(ctx, state, &id);
        } else if delete {
            state.clean.projects.delete = Some(id);
        }
    }
    if let Some(id) = state.clean.projects.delete.clone() {
        let ask = ConfirmDialog::new("delete_project", tr_ui("Delete this project?"), tr_ui("Your clips are not touched."))
            .confirm(tr_ui("Delete project"))
            .cancel(tr_ui("Cancel"))
            .destructive()
            .show(ctx);
        if ask != DialogOutcome::Open {
            state.clean.projects.delete = None;
        }
        if ask == DialogOutcome::Confirmed {
            // Out of the list that was read too, or it would come right back.
            let p = &mut state.clean.projects;
            p.shown.retain(|p| p.id != id);
            p.list = Some(Arc::new(OnceLock::from(p.shown.clone())));
            std::thread::spawn(move || editor::remove_project(&id));
        }
    }
    if let Some(mut pick) = state.clean.projects.picker.take() {
        match pick.show(ctx, state, "New project", "Start", &|_| false) {
            Picked::Open => state.clean.projects.picker = Some(pick),
            Picked::Closed => {}
            Picked::Take(chosen) => editor::start_project(ctx, state, chosen),
        }
    }
}
