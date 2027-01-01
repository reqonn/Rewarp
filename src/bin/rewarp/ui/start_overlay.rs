//! Covers the app until the recorder has answered for the first time.

use super::tr_ui;
use crate::art::paint_rounded_image;
use crate::state::RewarpUiState;
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Area, Color32, Id, Order, Painter, Pos2,
    Rect, Rounding, Sense, TextureHandle,
};
use rewarp::ui_kit::theme::{color, space, text};
use std::time::Duration;

const FADE_SECS: f32 = 0.16;
const COLUMN: egui::Vec2 = vec2(260.0, 136.0);
const TRACK: egui::Vec2 = vec2(220.0, 4.0);
const SLOW_AFTER: f64 = 15.0;
const GIVE_UP_AFTER: f64 = 30.0;

pub fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let id = Id::new("start_overlay");
    let waiting = !state.link.answered;
    let shown = ctx.animate_bool_with_time(id, waiting, FADE_SECS);
    if shown <= 0.0 {
        state.link.waiting_since = None;
        return;
    }
    let since = *state.link.waiting_since.get_or_insert(now);
    let waited = (now - since).max(0.0);
    // The first animation value is the target itself, so the way in is ours.
    let alpha = shown * (waited as f32 / FADE_SECS).min(1.0);

    let screen = ctx.screen_rect();
    Area::new(id).order(Order::Foreground).fixed_pos(screen.min).fade_in(false).show(ctx, |ui| {
        ui.allocate_rect(screen, Sense::click_and_drag());
        ui.set_opacity(alpha);
        ui.painter().rect_filled(screen, 0.0, color::BG);
        let column = Rect::from_center_size(screen.center(), COLUMN);
        paint_column(ui.painter(), column, state.pictures.app_icon.as_ref(), waited);
    });
    ctx.request_repaint_after(Duration::from_millis(16));
}

fn paint_column(painter: &Painter, column: Rect, logo: Option<&TextureHandle>, waited: f64) {
    let middle = column.center().x;
    let mut y = column.top();
    if let Some(logo) = logo {
        let place = Rect::from_center_size(pos2(middle, y + 15.0), vec2(30.0, 30.0));
        let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let tint = Color32::WHITE.gamma_multiply(0.6);
        paint_rounded_image(painter, logo.id(), place, Rounding::same(6.6), whole, tint);
    }
    y += 30.0 + space::MD;
    let title = tr_ui("Starting Rewarp");
    let drawn =
        painter.text(pos2(middle, y), Align2::CENTER_TOP, title, text::label(), color::TEXT);
    y = drawn.bottom() + space::XS;

    let mut job = LayoutJob::simple(
        status_line(waited, rewarp::ipc::is_of_another_copy()).to_owned(),
        text::caption(),
        color::TEXT_MUTED,
        COLUMN.x,
    );
    job.halign = Align::Center;
    let line = painter.layout_job(job);
    painter.galley(pos2(middle, y), line, color::TEXT_MUTED);
    y += 32.0 + space::MD;

    let track = Rect::from_min_size(pos2(middle - TRACK.x / 2.0, y), TRACK);
    painter.rect_filled(track, 2.0, color::GREY_BUTTON);
    painter.with_clip_rect(track).rect_filled(band(track, waited), 2.0, color::TEXT_MUTED);
}

fn status_line(waited: f64, another_copy: bool) -> &'static str {
    if another_copy {
        tr_ui("Another Rewarp is already running. Quit it from its tray icon.")
    } else if waited <= SLOW_AFTER {
        tr_ui("Getting the recorder ready…")
    } else if waited <= GIVE_UP_AFTER {
        tr_ui("This takes longer than usual…")
    } else {
        tr_ui("The recorder does not start. Restarting the PC may help.")
    }
}

/// The moving part of the track, partly outside of it at both ends.
fn band(track: Rect, waited: f64) -> Rect {
    // Added up in two parts, so that nothing jumps when it slows down.
    let sweeps = waited.min(SLOW_AFTER) * 0.9 + (waited - SLOW_AFTER).max(0.0) * 0.55;
    let t = sweeps.fract() as f32;
    let eased = t * t * (3.0 - 2.0 * t);
    let width = track.width() * 0.35;
    let left = egui::lerp(track.left() - width..=track.right(), eased);
    Rect::from_min_size(pos2(left, track.top()), vec2(width, track.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_by_waiting_time() {
        assert!(status_line(0.0, false).starts_with("Getting"));
        assert!(status_line(15.0, false).starts_with("Getting"));
        assert!(status_line(15.1, false).starts_with("This takes"));
        assert!(status_line(30.1, false).starts_with("The recorder"));
        // Restarting the PC would not help then.
        assert!([1.0, 40.0].iter().all(|waited| status_line(*waited, true).starts_with("Another")));
    }

    #[test]
    fn band_does_not_jump_when_it_slows_down() {
        let track = Rect::from_min_size(Pos2::ZERO, TRACK);
        let step = band(track, 15.01).left() - band(track, 14.99).left();
        assert!((0.0..10.0).contains(&step), "{step}");
        assert_eq!(band(track, 0.0).right(), track.left());
    }
}
