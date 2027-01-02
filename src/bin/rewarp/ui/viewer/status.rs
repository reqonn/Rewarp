//! What the video place says while there is no video.

use super::*;
use rewarp::player::Trouble;
use rewarp::ui_kit::theme::text;
use std::f32::consts::TAU;
use std::time::Duration;

/// Most clips open faster than this and need no sign.
const PATIENCE_SECS: f64 = 0.4;

pub(super) fn paint_player_status(p: &egui::Painter, state: &RewarpUiState, rect: Rect, ready: bool) {
    let rounding = Rounding::same(if state.viewer.fullscreen { 0.0 } else { VIDEO_RADIUS });
    if state.player.decoder.as_ref().is_none_or(|d| d.open_failed()) {
        p.rect_filled(rect, rounding, color::SCRIM);
        let words = match state.player.decoder.as_ref().and_then(|d| d.trouble()) {
            Some(Trouble::NoDecoder("HEVC")) => tr("Install \"HEVC Video Extensions\" from the Microsoft Store to play this clip"),
            Some(Trouble::NoDecoder(_)) => tr("Install \"AV1 Video Extension\" from the Microsoft Store to play this clip"),
            Some(Trouble::NoFile) => tr("The file of this clip can't be found"),
            None => tr("This clip could not be opened"),
        };
        p.text(rect.center(), egui::Align2::CENTER_CENTER, words, text::title(), color::TEXT);
        return;
    }
    if ready {
        return;
    }
    let now = p.ctx().input(|i| i.time);
    let waited = now - state.viewer.clip_since;
    if waited < PATIENCE_SECS {
        p.ctx().request_repaint_after(Duration::from_secs_f64((PATIENCE_SECS - waited).clamp(0.0, PATIENCE_SECS)));
        return;
    }
    p.rect_filled(rect, rounding, color::SCRIM.gamma_multiply(0.6));
    let center = rect.center() - Vec2::new(0.0, 12.0);
    let (from, sweep) = arc_at(now);
    paint_arc(p, center, from, sweep);
    let below = center + Vec2::new(0.0, 36.0);
    p.text(below, egui::Align2::CENTER_CENTER, tr("Loading"), FontId::proportional(13.0), color::text_muted());
    p.ctx().request_repaint_after(Duration::from_millis(16));
}

/// Start and length of the turning arc, in radians.
pub(super) fn arc_at(now: f64) -> (f32, f32) {
    let turn = (now / 2.0).fract() as f32;
    let breath = (now / 1.45).fract() as f32;
    let grown = 0.5 - 0.5 * (breath * TAU).cos();
    (turn * TAU, (0.03 + 0.60 * grown) * TAU)
}

fn paint_arc(p: &egui::Painter, center: Pos2, from: f32, sweep: f32) {
    const RADIUS: f32 = 20.0;
    const THICK: f32 = 3.5;
    let point = |angle: f32| center + RADIUS * Vec2::angled(angle);
    let steps = (sweep / TAU * 64.0).ceil().max(2.0);
    let points: Vec<Pos2> = (0..=steps as usize).map(|i| point(from + sweep * i as f32 / steps)).collect();
    p.circle_stroke(center, RADIUS, Stroke::new(THICK, white_a(20)));
    for end in [point(from), point(from + sweep)] {
        p.circle_filled(end, THICK / 2.0, color::TEXT);
    }
    p.add(egui::Shape::line(points, Stroke::new(THICK, color::TEXT)));
}
