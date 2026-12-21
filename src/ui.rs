//! The app window: `render_app` draws the Clean interface (`clean`) and the
//! overlays on top of it, plus the theme, text and small widget helpers that
//! the `ui` modules share.

pub(crate) mod clean;
pub mod editor;
mod import;
mod modals;
mod scrub_pictures;
mod toast;
mod viewer;
mod window_edges;

use import::render_import_modal;
use modals::{
    render_close_notice_modal, render_daemon_connecting_overlay, render_encoder_capacity_alert,
    render_rename_clip_modal,
    render_zoom_indicator,
};
pub(crate) use modals::hold_zoom_notice;
use viewer::{format_file_size, render_clip_modal};
pub(crate) use viewer::film::FilmCache;
pub(crate) use viewer::scrub::ScrubView;
pub(crate) use viewer::swap::ClipSwap;
pub(crate) use viewer::full_motion::{sync_window, Cover, FullMotion};
pub(crate) use viewer::compress::{saved_options as compress_options, size_now_mb, SIZES as COMPRESS_SIZES};

use crate::art::{paint_empty_thumb_surface, paint_game_badge_initial, paint_rounded_image};
use crate::state::{RebindTarget, RewarpUiState};
use egui::{
    Align, Color32, CursorIcon, FontId, Id, Key, Layout, Margin, Order, Pos2, Rect, Response,
    RichText, Rounding, Sense, Shadow, Stroke, TextEdit, TextureOptions, Ui, Vec2,
    ViewportCommand,
};
use rewarp::ipc::IpcRequest;
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::color;
use rewarp::win_ffi::{copy_file_to_clipboard};

/// White at the given alpha, premultiplied. egui's unmultiplied constructor
/// blends in linear space, which makes low alphas far brighter than written;
/// a true premultiplied value keeps overlays as faint as intended.
fn white_a(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

thread_local! {
    static UI_LANG: std::cell::Cell<rewarp::config::AppLanguage> =
        const { std::cell::Cell::new(rewarp::config::AppLanguage::English) };
}

fn set_ui_lang(lang: rewarp::config::AppLanguage) {
    UI_LANG.with(|cell| cell.set(lang));
}

fn ui_lang() -> rewarp::config::AppLanguage {
    UI_LANG.with(|cell| cell.get())
}

fn friendly_clip_title(raw: &str, game: &str) -> String {
    let raw_prefix = format!("{game} Clip ");
    if raw.starts_with(&raw_prefix)
        && raw[raw_prefix.len()..]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '_')
    {
        format!("{game} Clip")
    } else {
        raw.to_owned()
    }
}

fn tr_ui(s: &str) -> &str {
    rewarp::i18n::tr_dyn(ui_lang(), s)
}

fn reveal_clip_with_toast(state: &mut RewarpUiState, file_path: &str, _now_secs: f64) {
    let path = file_path.to_owned();
    let tx = state.reveal_tx.clone();
    std::thread::spawn(move || {
        let ok = rewarp::win_ffi::reveal_in_explorer(&path);
        let _ = tx.send(ok);
    });
}

pub fn render_app(ctx: &egui::Context, state: &mut RewarpUiState) {
    set_ui_lang(state.snapshot.config.language);
    let now_secs = ctx.input(|i| i.time);
    state.poll_background_ipc(ctx, now_secs);
    let was_rebinding = state.rebind_target != RebindTarget::None;
    handle_ui_key_rebind(ctx, state, now_secs);
    if !ctx.wants_keyboard_input() && !was_rebinding {
        if ctx.input(|i| i.key_pressed(Key::F11)) {
            state.app_fullscreen = !state.app_fullscreen;
            ctx.request_repaint();
        } else if ctx.input(|i| i.key_pressed(Key::Escape))
            && state.app_fullscreen
            && state.selected_clip_id.is_none()
            && state.editor.is_none()
            && !state.show_import_modal
            && state.rename_modal_clip.is_none()
            && !state.show_close_recording_notice
            && !state.force_onboarding_preview
            && state.snapshot.config.onboarding_completed
        {
            state.app_fullscreen = false;
            ctx.request_repaint();
        }
    }

    state.should_auto_close_now |= state.quit.load(std::sync::atomic::Ordering::Acquire);
    if state.should_auto_close_now && state.editor_save.is_none() {
        state.allow_close_now = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
        return;
    }
    let saving = ctx.input(|i| i.viewport().close_requested()) && editor::hold_close(ctx, state);
    if !saving
        && ctx.input(|i| i.viewport().close_requested())
        && !state.allow_close_now
        && state.daemon_connected
        && (state.snapshot.replay_on || state.snapshot.recording_active)
        && !state.snapshot.config.suppress_recording_close_prompt
    {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        state.show_close_recording_notice = true;
    }

    state.ensure_app_icon(ctx);

    apply_apple_rounding(ctx);
    let modal_opaque = state.selected_clip_id.is_some()
        && (state.modal_fullscreen
            || (state.modal_blur_tex.is_some()
                && (now_secs - state.modal_opened_at) >= 0.22));

    let modal_blocking = state.selected_clip_id.is_some()
        || state.editor.is_some()
        || state.rename_modal_clip.is_some()
        || state.show_close_recording_notice
        || state.show_import_modal
        || !state.snapshot.config.onboarding_completed
        || state.clean.whats_new.is_some()
        || state.clean.send_logs.is_some()
        || state.force_onboarding_preview;

    // Setup covers the whole window with a solid backdrop: skip the app.
    let setup_visible = state.daemon_connected
        && (!state.snapshot.config.onboarding_completed || state.force_onboarding_preview);
    // So does the editor.
    let editing = !setup_visible && editor::render(ctx, state, now_secs);
    if !modal_opaque && !setup_visible && !editing {
        clean::render_shell(ctx, state, now_secs, modal_blocking);
    }

    if state.selected_clip_id.is_some() {
        render_clip_modal(ctx, state, now_secs);
    } else if crate::gl_interop::has_active_ring() {
        let r = Rect::from_min_size(ctx.screen_rect().left_top(), Vec2::splat(2.0));
        ctx.layer_painter(egui::LayerId::new(
            Order::Background,
            Id::new("gl_ring_release"),
        ))
        .add(egui::PaintCallback {
            rect: r,
            callback: std::sync::Arc::new(eframe::egui_glow::CallbackFn::new(
                move |_info, painter| {
                    crate::gl_interop::release_ring_keep_device(painter.gl());
                },
            )),
        });
    }

    if !editing {
        clean::render_selection_bar(ctx, state, now_secs, modal_blocking);
    }
    render_rename_clip_modal(ctx, state, now_secs);
    // Nothing else in front of it: a clip that is opened goes first.
    if !setup_visible && !editing && state.selected_clip_id.is_none() {
        clean::whats_new::render(ctx, state);
    }
    if !setup_visible && state.clean.whats_new.is_none() {
        clean::send_logs::render(ctx, state, now_secs);
    }
    render_close_notice_modal(ctx, state);
    editor::render_close_question(ctx, state);
    toast::render_toast(ctx, state, now_secs, modal_blocking);
    render_encoder_capacity_alert(ctx, state);
    render_daemon_connecting_overlay(ctx, state, now_secs);
    render_import_modal(ctx, state, now_secs);
    render_zoom_indicator(ctx);
    window_edges::render(ctx, state);
    // First-run setup (and its replay from Settings → Help).
    if setup_visible {
        clean::render_setup(ctx, state, now_secs);
    }
}

fn apply_apple_rounding(ctx: &egui::Context) {
    if ctx.style().visuals.window_rounding == Rounding::same(16.0) {
        return;
    }
    ctx.style_mut(|s| {
        s.visuals.window_rounding = Rounding::same(16.0);
        // A thin caret, like the rest of the UI (egui's default is 2 px).
        s.visuals.text_cursor.stroke = Stroke::new(1.0_f32, rewarp::ui_kit::theme::color::TEXT);
        // Tooltips: a small dark rounded card, no border, soft shadow.
        s.visuals.window_fill = rewarp::ui_kit::theme::color::POPOVER;
        s.visuals.window_stroke = Stroke::NONE;
        s.visuals.popup_shadow = Shadow { offset: Vec2::new(0.0, 6.0), blur: 16.0, spread: 0.0, color: Color32::from_black_alpha(130) };
        s.visuals.widgets.noninteractive.fg_stroke.color = rewarp::ui_kit::theme::color::TEXT;
        s.spacing.tooltip_width = 280.0;
        s.interaction.tooltip_delay = 0.35;
        s.visuals.menu_rounding = Rounding::same(14.0);
        s.visuals.widgets.noninteractive.rounding = Rounding::same(12.0);
        s.visuals.widgets.inactive.rounding = Rounding::same(10.0);
        s.visuals.widgets.hovered.rounding = Rounding::same(10.0);
        s.visuals.widgets.active.rounding = Rounding::same(10.0);
        s.visuals.widgets.open.rounding = Rounding::same(10.0);
    });
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn handle_ui_key_rebind(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    if state.rebind_target == RebindTarget::None {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(16));
    if let Some(combo) = rewarp::win_ffi::poll_pressed_hotkey_combo() {
        state.apply_rebind(combo, now_secs);
        return;
    }
    let mut captured: Option<String> = None;
    let mut disable_hotkey = false;
    ctx.input(|i| {
        if i.key_pressed(Key::Escape) {
            disable_hotkey = true;
            return;
        }
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
            {
                if let Some(kname) = key_display_name(*key) {
                    let mut parts = Vec::new();
                    if modifiers.ctrl {
                        parts.push("Ctrl");
                    }
                    if modifiers.alt {
                        parts.push("Alt");
                    }
                    if modifiers.shift {
                        parts.push("Shift");
                    }
                    parts.push(kname);
                    captured = Some(parts.join("+"));
                    break;
                }
            }
        }
    });
    if disable_hotkey {
        state.apply_rebind("None".to_owned(), now_secs);
    } else if let Some(combo) = captured {
        state.apply_rebind(combo, now_secs);
    }
}

fn key_display_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::F13 => "F13",
        Key::F14 => "F14",
        Key::F15 => "F15",
        Key::F16 => "F16",
        Key::F17 => "F17",
        Key::F18 => "F18",
        Key::F19 => "F19",
        Key::F20 => "F20",
        Key::F21 => "F21",
        Key::F22 => "F22",
        Key::F23 => "F23",
        Key::F24 => "F24",
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Space => "Space",
        Key::Tab => "Tab",
        Key::Enter => "Enter",
        Key::Backspace => "Backspace",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Plus => "Plus",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backtick => "`",
        _ => return None,
    })
}

fn format_m_ss(secs: f32) -> String {
    let s = secs.max(0.0).floor() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

#[derive(Clone, Copy, PartialEq)]
enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// One of the buttons at the window's top right. The signs are drawn on whole
/// screen pixels, so all of them have the same size, weight and height.
fn window_ctrl_button(ui: &mut Ui, kind: WindowButton) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 32.0), Sense::click());
    let close = kind == WindowButton::Close;
    if resp.hovered() {
        let bg = if close { Color32::from_rgb(196, 43, 28) } else { color::HOVER };
        ui.painter().rect_filled(rect, Rounding::same(rewarp::ui_kit::theme::radius::MD), bg);
    }
    let fg = if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
    let ppp = ui.ctx().pixels_per_point();
    let line = ppp.round().max(1.0);
    // An odd number of line widths, so that there is a middle to centre on.
    let half = (5.0 * ppp / line).round() * line;
    let mid = ((rect.center().to_vec2() * ppp) / line).floor() * line + Vec2::splat(line / 2.0);
    let at = |x: f32, y: f32| ((mid + Vec2::new(x, y)) / ppp).to_pos2();
    let (p, stroke) = (ui.painter(), Stroke::new(line / ppp, fg));
    match kind {
        WindowButton::Minimize => {
            let h = line / 2.0;
            p.rect_filled(Rect::from_min_max(at(-half - h, -h), at(half + h, h)), Rounding::ZERO, fg);
        }
        WindowButton::Maximize => {
            p.rect_stroke(Rect::from_min_max(at(-half, -half), at(half, half)), Rounding::same(1.5), stroke);
        }
        WindowButton::Restore => {
            let off = (2.0 * ppp / line).round() * line;
            p.rect_stroke(Rect::from_min_max(at(-half, -half + off), at(half - off, half)), Rounding::same(1.5), stroke);
            p.add(egui::Shape::line(vec![at(-half + off, -half), at(half, -half), at(half, half - off)], stroke));
        }
        WindowButton::Close => {
            let cross = Stroke::new(stroke.width * 1.15, fg);
            p.line_segment([at(-half, -half), at(half, half)], cross);
            p.line_segment([at(-half, half), at(half, -half)], cross);
        }
    }
    resp
}

fn fit_text_width(painter: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
    if max_w <= 0.0 {
        return String::new();
    }
    let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
    if galley.size().x <= max_w {
        return text.to_owned();
    }
    let mut trimmed = text.to_owned();
    while !trimmed.is_empty() {
        trimmed.pop();
        let candidate = format!("{}…", trimmed.trim_end());
        let probe = painter.layout_no_wrap(candidate.clone(), font.clone(), Color32::WHITE);
        if probe.size().x <= max_w {
            return candidate;
        }
    }
    String::new()
}


fn paint_desktop_badge(painter: &egui::Painter, rect: Rect, color: Color32) {
    let s = rect.width().min(rect.height());
    let b = Rect::from_center_size(rect.center(), Vec2::splat(s));
    let x0 = b.left() + s * 0.04;
    let x1 = b.right() - s * 0.04;
    let r = (s * 0.10).clamp(1.2, 3.0);

    let top_rect = Rect::from_min_max(
        Pos2::new(x0, b.top() + s * 0.08),
        Pos2::new(x1, b.top() + s * 0.63),
    );
    painter.rect_filled(
        top_rect,
        Rounding {
            nw: r,
            ne: r,
            sw: 0.0,
            se: 0.0,
        },
        color,
    );

    let chin_rect = Rect::from_min_max(
        Pos2::new(x0, b.top() + s * 0.71),
        Pos2::new(x1, b.top() + s * 0.81),
    );
    painter.rect_filled(
        chin_rect,
        Rounding {
            nw: 0.0,
            ne: 0.0,
            sw: r,
            se: r,
        },
        color,
    );

    let cx = b.center().x;
    let stand = vec![
        Pos2::new(cx - s * 0.14, b.top() + s * 0.81),
        Pos2::new(cx + s * 0.14, b.top() + s * 0.81),
        Pos2::new(cx + s * 0.21, b.top() + s * 0.96),
        Pos2::new(cx - s * 0.21, b.top() + s * 0.96),
    ];
    painter.add(egui::Shape::convex_polygon(stand, color, Stroke::NONE));
}

fn paint_game_badge(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    rect: Rect,
    game_name: &str,
    accent: Color32,
) {
    if game_name.eq_ignore_ascii_case("Desktop") {
        paint_desktop_badge(ui.painter(), rect, Color32::from_rgb(186, 196, 214));
        return;
    }
    if game_name.eq_ignore_ascii_case("Rewarp") {
        if let Some(tex) = &state.app_icon_texture {
            paint_rounded_image(
                ui.painter(),
                tex.id(),
                rect,
                Rounding::same(rect.width().min(rect.height()) * 0.22),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }
    }
    // On whole screen pixels, so that the icon's own pixels land on them 1:1.
    let ppp = ui.ctx().pixels_per_point();
    let px = (rect.width().min(rect.height()) * ppp).round().max(1.0);
    let at = ((rect.center().to_vec2() * ppp) - Vec2::splat(px / 2.0)).round() / ppp;
    let rect = Rect::from_min_size(at.to_pos2(), Vec2::splat(px / ppp));
    if let Some(tex) = state.get_or_fetch_game_icon(ui.ctx(), game_name, px as usize) {
        // Barely rounded: many icons have a frame right at their edge (Valorant),
        // and rounder corners would cut into it.
        paint_rounded_image(
            ui.painter(),
            tex.id(),
            rect,
            Rounding::same(rect.width().min(rect.height()) * 0.10),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        paint_game_badge_initial(ui.painter(), rect, game_name, accent);
    }
}
