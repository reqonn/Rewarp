//! Going to the next or previous clip: the old picture slides out and fades
//! while the new one slides in from the side you are heading to.

use super::*;

const SECS: f64 = 0.16;
/// How far the pictures travel.
const TRAVEL: f32 = 70.0;

/// The change in progress.
pub(crate) struct ClipSwap {
    /// 1: to the next clip (comes in from the right), -1: to the previous.
    dir: f32,
    started: f64,
    old: Option<egui::TextureHandle>,
    old_rect: Rect,
}

/// Memory keys: where the video was last drawn, and the arrow to nudge.
pub(super) const VIDEO_RECT: &str = "viewer_video_rect";
const NUDGE: &str = "viewer_arrow_nudge";

/// Call just before another clip opens, while the old one is still there.
pub(super) fn begin(ctx: &egui::Context, state: &mut RewarpUiState, to: i64, now: f64) {
    let trashed = state.snapshot.library.trash.iter().any(|c| c.id == to);
    let clips = neighbours::listed(state, to, trashed);
    let place = |id: Option<i64>| clips.iter().position(|c| Some(*c) == id);
    let dir = if place(Some(to)) < place(state.viewer.clip) { -1.0 } else { 1.0 };
    let old = state.player.texture.clone().or_else(|| {
        let open = state.any_clip(state.viewer.clip?)?;
        state.pictures.thumbs.get(&open.picture).cloned().flatten()
    });
    let old_rect = ctx.data(|d| d.get_temp::<Rect>(Id::new(VIDEO_RECT))).unwrap_or(Rect::NOTHING);
    ctx.data_mut(|d| d.insert_temp(Id::new(NUDGE), (dir, now)));
    state.viewer.swap = Some(ClipSwap { dir, started: now, old, old_rect });
}

/// How visible the new clip is, 0 to 1.
pub(super) fn arrived(state: &RewarpUiState, now: f64) -> f32 {
    state.viewer.swap.as_ref().map_or(1.0, |s| ease_out(((now - s.started) / SECS) as f32))
}

/// Paints the leaving picture. Returns how far the new one still is from its
/// place and how visible it is.
pub(super) fn step(ui: &mut Ui, state: &mut RewarpUiState, video: Rect, now: f64) -> (Vec2, f32) {
    ui.data_mut(|d| d.insert_temp(Id::new(VIDEO_RECT), video));
    let Some(s) = &state.viewer.swap else { return (Vec2::ZERO, 1.0) };
    let t = ((now - s.started) / SECS).clamp(0.0, 1.0) as f32;
    if t >= 1.0 {
        state.viewer.swap = None;
        return (Vec2::ZERO, 1.0);
    }
    ui.ctx().request_repaint();
    let e = ease_out(t);
    if let Some(tex) = s.old.as_ref().filter(|_| s.old_rect.is_positive()) {
        let at = s.old_rect.translate(Vec2::new(-s.dir * TRAVEL * e, 0.0));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        paint_rounded(ui.painter(), tex.id(), at, Rounding::same(VIDEO_RADIUS), uv, Color32::WHITE.gamma_multiply(1.0 - e));
    }
    (Vec2::new(s.dir * TRAVEL * (1.0 - e), 0.0), e)
}

/// A short push of the arrow that was used, by click or key.
pub(super) fn arrow_nudge(ctx: &egui::Context, is_next: bool) -> f32 {
    let Some((dir, at)) = ctx.data(|d| d.get_temp::<(f32, f64)>(Id::new(NUDGE))) else { return 0.0 };
    let t = (ctx.input(|i| i.time) - at) / SECS;
    if (dir > 0.0) != is_next || !(0.0..1.0).contains(&t) {
        return 0.0;
    }
    ctx.request_repaint();
    (t as f32 * std::f32::consts::PI).sin() * 6.0 * dir
}
