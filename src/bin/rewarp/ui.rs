//! One frame of the window: what is drawn, in which order, and who gets the
//! keys. The parts themselves are in the modules below.

pub(crate) mod pages;
pub mod editor;
mod import;
mod modals;
pub mod go_to;
pub mod let_go;
pub(crate) mod photo;
mod scrub_pictures;
pub mod second_click;
mod small_pictures;
mod toast;
mod viewer;
mod window_edges;

mod closing;
mod game_badge;
mod helpers;
pub(crate) mod hotkey_capture;
mod keys;
mod layers;
mod start_overlay;
mod style;
mod window_buttons;

#[cfg(any(debug_assertions, feature = "dev", test))]
pub(crate) use modals::hold_zoom_notice;
pub(crate) use style::{follow_theme, install_style};
pub(crate) use viewer::compress::{
    is_possible as compress_is_possible, saved_options as compress_options, SIZES as COMPRESS_SIZES,
};
pub(crate) use viewer::film::FilmCache;
pub(crate) use viewer::has_unsaved_trim;
pub(crate) use viewer::full_motion::{sync_window, Cover, FullMotion};
pub(crate) use viewer::scrub::ScrubView;
pub(crate) use viewer::swap::ClipSwap;

// The viewer, `toast` and `window_edges` start with `use super::*` and take
// these names from here.
use crate::art::{paint_empty_thumb_surface, paint_rounded_image};
use crate::state::{Leaving, RewarpUiState};
use eframe::egui::{
    self, Align, Color32, CursorIcon, FontId, Id, Key, Layout, Margin, Order, Pos2, Rect, Response,
    RichText, Rounding, Sense, Shadow, Stroke, TextureOptions, Ui, Vec2, ViewportCommand,
};
use game_badge::paint_game_badge;
use helpers::{
    ease_out_cubic, fit_text_width, format_m_ss, friendly_clip_title, reveal_clip_with_toast,
    white_a,
};
pub(crate) use helpers::tr_ui;
use rewarp::ipc::Request;
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::color;
use viewer::{format_file_size, format_kbps};
use window_buttons::{window_ctrl_button, WindowButton};

use layers::Layers;

pub fn render_app(ctx: &egui::Context, state: &mut RewarpUiState) {
    let now = ctx.input(|i| i.time);
    state.poll_background_ipc(ctx, now);
    // Not in the window for a single picture, or both would upload.
    state.poll_uploads(now);

    viewer::open_clicked(ctx, state, now);

    let captured = hotkey_capture::run(ctx, state, now);
    if !captured {
        keys::fullscreen_keys(ctx, state);
    }
    if closing::handle(ctx, state) == closing::Frame::Skip {
        return;
    }
    state.ensure_app_icon(ctx);

    let (setup, before) = (Layers::of(state).setup, layers::shown(state));
    draw_pages(ctx, state, now, setup);
    draw_on_top(ctx, state, now, setup);
    if setup {
        pages::render_setup(ctx, state, now);
    }
    if layers::shown(state) != before {
        second_click::new_page(ctx);
    }
    hotkey_capture::listen(ctx, state.settings.rebind.is_some());
    keys::remember_typing(ctx);
}

/// The window that has nothing but the photo editor in it. It ends with it.
pub fn render_photo_window(ctx: &egui::Context, state: &mut RewarpUiState) {
    let now = ctx.input(|i| i.time);
    state.poll_background_ipc(ctx, now);
    // That recording goes on is a matter of the app. Asked about here, where
    // nothing shows the question, this window could never close.
    state.frame.may_close = true;
    if closing::handle(ctx, state) == closing::Frame::Skip {
        return;
    }
    if !photo::render(ctx, state, now) || state.photo.is_none() {
        if std::mem::take(&mut state.photo_back) {
            go_to::screenshots();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    toast::render_toast(ctx, state, now);
    window_edges::render(ctx, state);
}

/// The full-size parts. What something opaque covers is not drawn at all.
fn draw_pages(ctx: &egui::Context, state: &mut RewarpUiState, now: f64, setup: bool) {
    let editor_covers = !setup && (photo::render(ctx, state, now) || editor::render(ctx, state, now));
    if !editor_covers && !setup && !layers::viewer_is_opaque(state, now) {
        let blocked = Layers::of(state).block_shell(state);
        pages::render_shell(ctx, state, now, blocked);
    }
    if state.viewer.clip.is_some() {
        viewer::render_clip_modal(ctx, state, now);
    }
}

/// Dialogs and notices, bottom to top. Each may open or close another one, so
/// what is open is looked up again where it matters.
fn draw_on_top(ctx: &egui::Context, state: &mut RewarpUiState, now: f64, setup: bool) {
    let open = Layers::of(state);
    if !open.editor && !open.photo {
        pages::render_selection_bar(ctx, state, now, open.block_shell(state));
    }
    modals::render_rename(ctx, state, now);
    if !setup && !open.editor && !open.photo && !open.viewer {
        pages::whats_new::render(ctx, state);
    }
    if !setup && state.pages.whats_new.is_none() {
        pages::send_logs::render(ctx, state, now);
    }
    pages::deleting::render(ctx, state, now);
    pages::cloud::render(ctx, state, now);
    modals::render_close_notice(ctx, state, now);
    editor::render_close_question(ctx, state);
    toast::render_toast(ctx, state, now);
    modals::render_encoder_warning(ctx, &state.snapshot, now);
    start_overlay::render(ctx, state, now);
    import::render(ctx, state, now);
    modals::render_zoom_notice(ctx, now);
    window_edges::render(ctx, state);
}

#[cfg(test)]
mod tests;
