//! The bar between picture and timeline: undo, cutting, playing, zoom.

use egui::{Align, Align2, Layout, Pos2, Rect, Ui, Vec2};
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{icons, level_slider};

use super::keys::ZOOM;
use super::{clock, parts, Editor};

pub(super) const H: f32 = 50.0;

pub(super) fn render(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let inner = r.shrink2(Vec2::new(space::SM, 0.0));
    let row = |ui: &mut Ui, l| {
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(l));
        c.spacing_mut().item_spacing.x = 2.0;
        c
    };
    let mut left = row(ui, Layout::left_to_right(Align::Center));
    edit(&mut left, e);
    play(ui, e, r.center());
    let mut right = row(ui, place::from_right());
    view(&mut right, e, r.width() > 980.0);
}

fn edit(ui: &mut Ui, e: &mut Editor) {
    if parts::tool(ui, icons::UNDO, "Undo (Ctrl+Z)", e.h.can_undo()).clicked() {
        e.h.undo();
    }
    if parts::tool(ui, icons::REDO, "Redo (Ctrl+Y)", e.h.can_redo()).clicked() {
        e.h.redo();
    }
    parts::divider(ui);
    let inside = e.can_trim();
    let can_delete = e.can_delete();
    if parts::tool(ui, icons::TRIM, if e.splits_picked() { "Split what is selected (S)" } else { "Split all tracks (S)" }, e.can_split()).clicked() {
        e.split();
    }
    if parts::tool(ui, icons::TRIM_START, "Start here (Q)", inside).clicked() {
        e.trim(true);
    }
    if parts::tool(ui, icons::TRIM_END, "End here (W)", inside).clicked() {
        e.trim(false);
    }
    if parts::tool(ui, icons::TRASH, "Delete (Del)", can_delete).clicked() {
        crate::ui::second_click::once(ui.ctx());
        e.delete();
    }
}

fn play(ui: &mut Ui, e: &mut Editor, mid: Pos2) {
    let frame = 1.0 / f64::from(e.h.now().top_fps());
    let mut button = |x: f32, icon: &str, size: f32, tip: &str| {
        let r = Rect::from_center_size(Pos2::new(mid.x + x, mid.y), Vec2::splat(34.0));
        parts::tool_in(ui, r, icon, size, tip, true).clicked()
    };
    if button(-80.0, icons::CUT_BACK, 15.0, "Previous cut (Up)") {
        e.to_cut(true);
    }
    if button(-40.0, icons::FRAME_BACK, 15.0, "Previous frame (Left)") {
        e.step(-frame);
    }
    if button(0.0, if e.preview.playing() { icons::PAUSE } else { icons::PLAY }, 22.0, "Play or pause (Space)") {
        e.play_pause();
    }
    if button(40.0, icons::FRAME_ON, 15.0, "Next frame (Right)") {
        e.step(frame);
    }
    if button(80.0, icons::CUT_ON, 15.0, "Next cut (Down)") {
        e.to_cut(false);
    }
    let p = ui.painter();
    p.text(Pos2::new(mid.x - 108.0, mid.y), Align2::RIGHT_CENTER, clock(e.preview.pos()), text::title(), color::TEXT);
    p.text(Pos2::new(mid.x + 108.0, mid.y), Align2::LEFT_CENTER, clock(e.h.now().total()), text::title(), color::text_muted());
}

fn view(ui: &mut Ui, e: &mut Editor, wide: bool) {
    if parts::tool(ui, icons::KEYBOARD, "Shortcuts (F1)", true).clicked() {
        e.lists_keys = true;
    }
    if parts::tool(ui, icons::FIT, "Zoom to fit (Shift+Z)", !e.line.shows_all()).clicked() {
        e.line.fit = true;
    }
    if parts::tool(ui, icons::ADD, "Zoom in (mouse wheel)", e.line.can_zoom(true)).clicked() {
        e.line.zoom_by = ZOOM;
    }
    if parts::tool(ui, icons::MINUS, "Zoom out (mouse wheel)", e.line.can_zoom(false)).clicked() {
        e.line.zoom_by = 1.0 / ZOOM;
    }
    let snap = e.prefs.snap;
    if parts::switch(ui, icons::SNAP, if snap { "Snapping is on (N)" } else { "Snapping is off (N)" }, snap).clicked() {
        e.prefs.snap = !snap;
    }
    parts::divider(ui);
    if wide {
        let mut v = if e.muted { 0.0 } else { e.volume };
        if level_slider(ui, &mut v, Vec2::new(70.0, 20.0)) {
            e.volume = v;
            e.muted = v <= 0.0;
        }
    }
    if parts::tool(ui, if e.muted { icons::MUTED } else { icons::AUDIO }, "Preview volume", true).clicked() {
        e.muted = !e.muted;
    }
}
