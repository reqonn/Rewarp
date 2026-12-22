//! The top navigation bar (Medal-style): logo, back/forward, the Recorder
//! button, the clip and record shortcuts and the mic, then notifications,
//! search and window controls. It sits on the window background, outside the
//! content frame, so it reads as one piece with the left rail.

use egui::{
    Align, Align2, Color32, CursorIcon, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke,
    TextEdit, Ui, Vec2, ViewportCommand,
};
use rewarp::config::{ClipLength, FrameRate, Resolution};
use rewarp::ipc::Request;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button, Toggle};

use super::widgets::{self, popout_heading, popout_row};
use crate::state::{NavTab, RewarpUiState, SettingsCategory, UpdateStatus};
use crate::ui::{paint_game_badge, tr_ui, window_ctrl_button, WindowButton};

mod recorder;
mod shortcuts;
mod updates;

use recorder::*;
use shortcuts::*;
use updates::*;

pub(super) const BAR_H: f32 = 60.0;
const CHIP_H: f32 = 38.0;

pub(super) fn render(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut RewarpUiState,
    now_secs: f64,
) {
    let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ui.spacing_mut().item_spacing.x = space::XS;

    if logo(ui, state).clicked() {
        state.navigate(NavTab::Home);
    }
    if back_arrow(ui, state.can_go_back()).clicked() {
        state.go_back();
    }
    if nav_arrow(ui, icons::FORWARD, state.can_go_forward()).clicked() {
        state.go_forward();
    }
    ui.add_space(space::SM);

    let room = Room::of(ui, state);
    let rec_anchor = recorder_button(ui, state, room);
    let clip_anchor = clip_shortcut(ui, state, room);
    let rec_key_anchor = record_shortcut(ui, state, now_secs, room);
    let quality_anchor = if room == Room::Tight { Rect::NOTHING } else { quality_chip(ui, state) };
    mic_button(ui, state, now_secs);

    // Free space drags the window.
    let search_w = (ui.available_width() - RIGHT_W - 24.0).clamp(SEARCH_MIN, SEARCH_MAX);
    let drag_w = (ui.available_width() - RIGHT_W - search_w).max(0.0);
    let drag = ui.allocate_response(Vec2::new(drag_w, BAR_H), Sense::click_and_drag());
    if drag.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        state.frame.want_maximized = Some(!is_maximized);
        ctx.request_repaint();
    }

    let mut bell_anchor = Rect::NOTHING;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        window_controls(ui, ctx, state, is_maximized);
        ui.spacing_mut().item_spacing.x = space::SM;
        ui.add_space(space::SM);
        search_box(ui, state, search_w);
        bell_anchor = bell_button(ui, state);
    });

    if state.clean.recorder_open {
        recorder_popout(ctx, state, rec_anchor, now_secs);
    }
    if state.clean.clips_open {
        clips_popout(ctx, state, clip_anchor, now_secs);
    }
    if state.clean.updates_open {
        updates_popout(ctx, state, bell_anchor);
    }
    if state.clean.quality_open {
        quality_popout(ctx, state, quality_anchor, now_secs);
    }
    if state.clean.record_open {
        record_popout(ctx, state, rec_key_anchor, now_secs);
    }
}

/// Bell and window buttons with their gaps; the search box comes on top.
const RIGHT_W: f32 = 50.0 + WINDOW_CONTROLS_W;
const SEARCH_MIN: f32 = 150.0;
const SEARCH_MAX: f32 = 240.0;

/// How much the bar has to leave out to fit a narrow window.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    All,
    /// No key caps; the names stay.
    NoKeys,
    /// Also no quality, and only a picture for the game.
    Tight,
}

impl Room {
    fn of(ui: &Ui, state: &RewarpUiState) -> Self {
        let cfg = &state.snapshot.config;
        let text_w = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), text::nav(), color::TEXT).size().x;
        let keys: f32 = [&cfg.keys.save_clip, &cfg.keys.record].iter().map(|k| widgets::keycap_width(ui, k) + space::SM).sum();
        let game = text_w(&recorder_status(state).0).min(GAME_W) + 46.0;
        // Labels that change while recording, at their widest.
        let names = text_w("Clip 30m") + text_w(&format!("{} \u{b7} 00:00", tr_ui("Stop"))) + 44.0;
        let quality = text_w(&cfg.top_bar_quality_label()) + 40.0;
        let left = ui.available_width() - RIGHT_W - SEARCH_MIN - CHIP_H - space::XS * 6.0;
        if game + names + quality + keys <= left {
            Self::All
        } else if game + names + quality <= left {
            Self::NoKeys
        } else {
            Self::Tight
        }
    }
}

/// Longest the name of the running game may get.
const GAME_W: f32 = 170.0;

/// The logo, centred over the rail. Also a handle to drag the window.
pub(super) fn logo(ui: &mut Ui, state: &RewarpUiState) -> egui::Response {
    let (place, resp) = ui.allocate_exact_size(Vec2::new(super::shell::RAIL_W, BAR_H), Sense::click_and_drag());
    if let Some(tex) = &state.pictures.app_icon {
        let r = Rect::from_center_size(place.center(), Vec2::splat(30.0));
        ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    resp
}

pub(super) fn back_arrow(ui: &mut Ui, enabled: bool) -> egui::Response {
    nav_arrow(ui, icons::BACK, enabled)
}

fn nav_arrow(ui: &mut Ui, icon: &str, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, CHIP_H), Sense::click());
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::HOVER);
    }
    let fg = if enabled { color::TEXT_MUTED } else { color::HOVER };
    icons::paint(ui.painter(), rect.center(), icon, 16.0, fg);
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A flat chip in the bar. Hover (or its open pop-out) gives it a soft fill
/// and a faint edge, like Medal's.
fn chip(ui: &mut Ui, width: f32, open: bool) -> (Rect, egui::Response) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, CHIP_H), Sense::click());
    // Soft fill on hover or while its pop-out is open; no outline.
    let t = ui.ctx().animate_bool_with_time(resp.id, open || resp.hovered(), 0.10);
    if t > 0.0 {
        ui.painter().rect_filled(rect, Rounding::same(radius::MD), widgets::lerp(color::SIDE, color::SURFACE, t));
    }
    (rect, resp.on_hover_cursor(CursorIcon::PointingHand))
}

fn icon_chip(ui: &mut Ui, icon: &str, fg: Color32, open: bool) -> (Rect, egui::Response) {
    let (rect, resp) = chip(ui, CHIP_H, open);
    icons::paint(ui.painter(), rect.center(), icon, 18.0, fg);
    (rect, resp)
}

fn mic_button(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let on = state.snapshot.config.sound.mic.on;
    let fg = if on { color::TEXT } else { color::DANGER };
    let (rect, resp) = icon_chip(ui, icons::MIC, fg, false);
    if !on {
        let c = rect.center();
        ui.painter().line_segment(
            [c + Vec2::new(-8.0, 8.0), c + Vec2::new(8.0, -8.0)],
            Stroke::new(2.0_f32, color::DANGER),
        );
    }
    let tip = if on { "Microphone is recorded. Click to mute" } else { "Microphone is muted. Click to record it" };
    if resp.on_hover_text(tr_ui(tip)).clicked() {
        state.snapshot.config.sound.mic.on = !on;
        state.dispatch_ipc(Request::Microphone(!on), now_secs);
    }
}

const LEN_DROPDOWN: &str = "clean_clip_len";

/// Width of the window buttons with the margin at the window's edge.
pub(super) const WINDOW_CONTROLS_W: f32 = space::SM + 36.0 * 3.0 + 2.0 * 2.0;

/// Minimize, maximize and close, from the right. The close button ends where
/// the page under it ends.
pub(super) fn window_controls(ui: &mut Ui, ctx: &egui::Context, state: &mut RewarpUiState, is_maximized: bool) {
    ui.spacing_mut().item_spacing.x = 2.0;
    ui.add_space(space::SM);
    if window_ctrl_button(ui, WindowButton::Close).clicked() {
        if state.link.up
            && (state.snapshot.capture.wanted || state.snapshot.recording.on)
            && !state.snapshot.config.app.close_without_notice
        {
            state.frame.close_notice = true;
        } else {
            state.frame.may_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
    if window_ctrl_button(ui, if is_maximized { WindowButton::Restore } else { WindowButton::Maximize }).clicked() {
        state.frame.want_maximized = Some(!is_maximized);
        ctx.request_repaint();
    }
    if window_ctrl_button(ui, WindowButton::Minimize).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

fn search_box(ui: &mut Ui, state: &mut RewarpUiState, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, CHIP_H), Sense::hover());
    let id = Id::new("clean_search");
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), if focused { color::RAISED } else { color::SURFACE });
    if focused {
        ui.painter().rect_stroke(rect, Rounding::same(radius::MD), Stroke::new(1.0_f32, color::LINE));
    }
    icons::paint(ui.painter(), Pos2::new(rect.left() + 16.0, rect.center().y), icons::SEARCH, 14.0, color::TEXT_DIM);
    let pictures = state.browsing.page == NavTab::Screenshots;
    let has_text = !state.browsing.search.is_empty();
    // One text row, centred on the box's middle line (same as the icon).
    let row_h = ui.fonts(|f| f.row_height(&text::body()));
    let edit = Rect::from_min_max(
        Pos2::new(rect.left() + 34.0, rect.center().y - row_h / 2.0),
        Pos2::new(rect.right() - if has_text { 28.0 } else { 10.0 }, rect.center().y + row_h / 2.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit));
    let resp = child.add(
        TextEdit::singleline(&mut state.browsing.search)
            .id(id)
            .frame(false)
            .margin(egui::Margin::ZERO)
            .hint_text(tr_ui(if pictures { "Search screenshots" } else { "Search clips" }))
            .font(text::body())
            .text_color(color::TEXT)
            .desired_width(edit.width()),
    );
    if resp.changed() && !pictures && state.browsing.page != NavTab::AllClips {
        state.navigate(NavTab::AllClips);
    }
    if has_text {
        if rewarp::ui_kit::close_button_at(ui, Pos2::new(rect.right() - 16.0, rect.center().y), 22.0).clicked() {
            state.browsing.search.clear();
        }
    }
    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
        resp.request_focus();
    }
}

fn close_all(state: &mut RewarpUiState) {
    state.clean.recorder_open = false;
    state.clean.clips_open = false;
    state.clean.record_open = false;
    state.clean.updates_open = false;
    state.clean.quality_open = false;
    // The field that waited for keys is gone as well.
    state.settings.rebind = None;
}
