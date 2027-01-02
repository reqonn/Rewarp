//! The media panel: the videos and pictures brought into this edit, from the library or
//! from the PC. A green dot marks the ones the edit shows. They are added with
//! a click or dragged onto the timeline.

use egui::{Align2, Color32, CursorIcon, Id, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::editor::Media;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

use super::library::{picture, Chosen, Picked};
use super::{media_of, parts, Editor};
use crate::state::RewarpUiState;
use crate::ui::pages::widgets;
use crate::ui::tr_ui;

/// A video of the panel on its way to the timeline: its place in the edit's
/// list.
#[derive(Clone, Copy)]
pub(super) struct DraggedVideo(pub(super) usize);

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

pub(super) fn render(ui: &mut Ui, e: &mut Editor, state: &mut RewarpUiState) {
    parts::heading(ui, "Media");
    if ui.add(Button::secondary(tr_ui("Import from library")).icon(icons::CLIPS).full_width()).clicked() {
        e.open_picker();
    }
    ui.add_space(space::SM);
    if ui.add(Button::secondary(tr_ui("Import from PC")).icon(icons::FOLDER_OPEN).full_width()).clicked() {
        e.add_files(ui.ctx(), rewarp::win_ffi::pick_media_files_dialog());
    }
    ui.add_space(space::MD);
    const COLS: usize = 2;
    let w = ((ui.available_width() - space::SM) / COLS as f32).floor();
    let h = (w * 9.0 / 16.0).round();
    let row_h = h + 24.0 + space::SM;
    let media = e.h.now().media.clone();
    for row in 0..media.len().div_ceil(COLS) {
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
        if !ui.is_rect_visible(line) {
            continue;
        }
        for col in 0..COLS {
            let i = row * COLS + col;
            let Some(m) = media.get(i) else { break };
            let at = Rect::from_min_size(line.min + Vec2::new(col as f32 * (w + space::SM), 0.0), Vec2::new(w, h));
            tile(ui, e, state, i, m, at);
        }
    }
}

fn tile(ui: &mut Ui, e: &mut Editor, state: &mut RewarpUiState, i: usize, m: &Media, at: Rect) {
    let used = e.h.now().uses(i);
    let resp = ui.interact(at.with_max_y(at.bottom() + 20.0), Id::new(("editor_media", &m.path)), Sense::click_and_drag());
    let known = state.snapshot.library.clips.iter().find(|c| c.file == m.path).map(|c| c.picture.clone());
    let tex = match known.and_then(|t| state.get_or_load_thumbnail(ui.ctx(), &t)) {
        Some(t) => Some(t),
        None => e.strips.picture(ui.ctx(), m, m.secs / 2.0).cloned(),
    };
    picture(ui, at, tex.as_ref(), (!m.still).then_some(m.secs));
    let p = ui.painter().clone();
    let held = resp.dragged();
    if held {
        p.rect_filled(at, Rounding::same(radius::SM), Color32::from_black_alpha(150));
        resp.dnd_set_drag_payload(DraggedVideo(i));
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("editor_media_ghost")));
            let r = Rect::from_center_size(pos, Vec2::new(96.0, 54.0));
            if let Some(t) = &tex {
                crate::art::paint_rounded_image(&top, t.id(), r, Rounding::same(radius::SM), WHOLE, Color32::from_white_alpha(225));
            } else {
                top.rect_filled(r, Rounding::same(radius::SM), color::RAISED);
            }
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if resp.hovered() || ui.rect_contains_pointer(at) {
        let add = at.left_bottom() + Vec2::new(17.0, -17.0);
        p.circle_filled(add, 11.0, color::ACCENT_DEFAULT);
        icons::paint(&p, add, icons::ADD, 12.0, color::ON_PRIMARY);
        if !used {
            // Not shown anywhere: it can go again.
            let x = Rect::from_center_size(at.right_top() + Vec2::new(-12.0, 12.0), Vec2::splat(20.0));
            let x_resp = ui.interact(x, Id::new(("editor_media_x", &m.path)), Sense::click());
            p.circle_filled(x.center(), 9.0, if x_resp.hovered() { color::DANGER } else { Color32::from_black_alpha(190) });
            icons::paint(&p, x.center(), icons::CLOSE, 10.0, color::TEXT_BRIGHT);
            if x_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                e.h.edit("forget", |p| p.forget_media(i));
                e.h.settle();
                return;
            }
        }
    }
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            e.open_media_menu(ui.ctx(), i, pos);
        }
    }
    if used {
        p.circle(at.right_top() + Vec2::new(-10.0, 10.0), 5.0, color::ACCENT_DEFAULT, Stroke::new(2.0_f32, Color32::from_black_alpha(170)));
    }
    let name = widgets::fit(ui, &m.name, text::caption(), at.width());
    let fg = if resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
    p.text(Pos2::new(at.left(), at.bottom() + 11.0), Align2::LEFT_CENTER, name, text::caption(), fg);
    if !held && resp.on_hover_text(tr_ui("Click to add, or drag it to the timeline")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        crate::ui::second_click::once(ui.ctx());
        e.add_video(m.clone());
    }
}

/// Brings what was ticked in the library into the edit.
pub(super) fn picker(ctx: &egui::Context, e: &mut Editor, state: &mut RewarpUiState, now: f64) {
    let Some(mut pick) = e.picker.take() else { return };
    let here: Vec<String> = e.h.now().media.iter().map(|m| m.path.clone()).collect();
    match pick.show(ctx, state, "Import from library", "Import", &|path| here.iter().any(|h| h == path)) {
        Picked::Open => e.picker = Some(pick),
        Picked::Closed => {}
        Picked::Take(chosen) => {
            if !e.bring_in(ctx, state, chosen) {
                state.banner = Some(("Could not find this clip's file".to_owned(), now));
            }
        }
    }
}

impl Editor {
    /// Makes clips and screenshots ready to be used. False when a file is
    /// gone.
    pub(super) fn bring_in(&mut self, ctx: &egui::Context, state: &RewarpUiState, chosen: Vec<Chosen>) -> bool {
        let mut all = true;
        let mut pictures = Vec::new();
        for c in chosen {
            match c {
                Chosen::Clip(c) if std::path::Path::new(&c.file).exists() => {
                    self.h.edit("import", |p| p.import(media_of(state, &c)));
                }
                Chosen::Clip(_) => all = false,
                Chosen::Screenshot(path) => pictures.push(path.to_string_lossy().into_owned()),
            }
        }
        self.add_files(ctx, pictures);
        self.h.settle();
        all
    }
}
