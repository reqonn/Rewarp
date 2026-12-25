//! The viewer as a card over the app, with the dock below.

use super::*;
use crate::ui::pages::{self, widgets};
use egui::UiBuilder;
use rewarp::ui_kit::theme::radius;

/// A part of `ui` with its own place, clipping and opacity.
pub(super) fn part(ui: &mut Ui, name: &str, rect: Rect, opacity: f32) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().id_salt(name).max_rect(rect));
    child.multiply_opacity(opacity);
    child
}

/// Draws the window view and returns what was chosen in it.
pub(super) fn render(state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) -> Option<Action> {
    let area = egui::Area::new(Id::new("clip_modal_overlay"))
        .order(Order::Foreground)
        .fixed_pos(l.screen.min)
        .constrain(false)
        .fade_in(false);
    let chosen = area.show(f.ctx, |ui| contents(ui, state, f, l)).inner;
    pages::show_clip_menu(f.ctx, state, f.now_secs);
    // The clip menu may have taken the clip away already.
    chosen.filter(|_| state.viewer.clip == Some(f.clip.id))
}

fn contents(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout) -> Option<Action> {
    // Behind everything, so clicks never reach the app below.
    let beside = ui.allocate_rect(l.screen, Sense::click_and_drag());
    backdrop::paint_backdrop(ui, state, l);
    ui.multiply_opacity(l.opened);

    let mut chosen = arrows::show(ui, f, l.screen, 1.0).map(Action::Open);
    let (video, settled) = full_motion::step(f.ctx, state, l.places.video, f.now_secs);

    let card = l.places.card();
    paint_card(&part(ui, "card", card, settled), card);
    chosen = chosen.or(clip_on_card(ui, state, f, l, video, settled));

    let dock = l.places.dock.translate(Vec2::new(0.0, 36.0 * (1.0 - l.opened)));
    let mut dock_ui = part(ui, "dock", dock, settled);
    chosen = chosen.or(render_dock(&mut dock_ui, state, f, l, dock));

    tell_toast(f, l);
    open_menu_on_video(ui, state, f, video);

    let free = !menus::click_is_taken(f.ctx) && f.now_secs - state.viewer.opened_at >= layout::OPEN_SECS;
    if chosen.is_none() && free && beside.clicked() {
        let taken = [card, dock].into_iter().chain(arrows::places(l.screen));
        let at = beside.interact_pointer_pos();
        if at.is_some_and(|p| !taken.into_iter().any(|r| r.contains(p))) {
            chosen = Some(Action::Close);
        }
    }
    chosen
}

pub(super) fn paint_card(ui: &Ui, card: Rect) {
    let shadow =
        Shadow { offset: Vec2::new(0.0, 12.0), blur: 48.0, spread: 0.0, color: Color32::from_black_alpha(170) };
    let top = Rounding { nw: radius::MD, ne: radius::MD, sw: 0.0, se: 0.0 };
    let head = Rect::from_min_size(card.min, Vec2::new(card.width(), layout::HEADER_H));
    ui.painter().add(shadow.as_shape(card, radius::MD));
    ui.painter().rect_filled(card, radius::MD, Color32::BLACK);
    ui.painter().rect_filled(head, top, color::SURFACE);
}

/// Header and video, during a change of clip with the old clip leaving.
fn clip_on_card(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    l: &ModalLayout,
    video: Rect,
    settled: f32,
) -> Option<Action> {
    let card = l.places.card();
    let mut inside = part(ui, "clip", card, 1.0);
    let (moved, visible) = if state.viewer.swap.is_some() {
        if settled >= 1.0 {
            inside.set_clip_rect(ui.clip_rect().intersect(card));
        }
        swap::step(&mut inside, state, l.places.video, f.now_secs)
    } else {
        (Vec2::ZERO, 1.0)
    };
    let mut header_ui = part(&mut inside, "header", l.places.header, settled * visible);
    let chosen = header::render(&mut header_ui, state, f, l.places.header);
    let video = video.translate(moved);
    video::render_video(&mut part(&mut inside, "video", video, visible), state, f, l, video);
    chosen
}

fn render_dock(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, dock: Rect) -> Option<Action> {
    let slide = dock.min - l.places.dock.min;
    ui.painter().rect_filled(dock, 0.0, color::SURFACE);
    ui.painter().hline(dock.x_range(), dock.top(), Stroke::new(1.0_f32, color::LINE));
    if let Some(panel) = l.places.trim {
        trim::render_quick_trim(ui, state, f, l, panel.translate(slide));
    }
    action_row::render(ui, state, f, l, l.places.row.translate(slide))
}

/// Tells the message pill where it covers no button.
fn tell_toast(f: &ViewerFrame, l: &ModalLayout) {
    let bottom = if f.has_unsaved_edits || l.places.dock.width() < 900.0 {
        l.places.dock.top() - 12.0
    } else {
        l.places.row.bottom() + 7.0
    };
    f.ctx.data_mut(|d| d.insert_temp(Id::new(crate::ui::toast::CLEAR_BOTTOM), bottom));
}

fn open_menu_on_video(ui: &Ui, state: &mut RewarpUiState, f: &ViewerFrame, video: Rect) {
    if f.modal_blocked {
        return;
    }
    let Some(pos) = widgets::right_click(f.ctx) else { return };
    if video.contains(pos) && f.ctx.layer_id_at(pos) == Some(ui.layer_id()) {
        pages::open_clip_menu(f.ctx, state, f.clip.id, pos);
    }
}
