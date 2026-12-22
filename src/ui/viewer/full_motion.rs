//! Going in and out of fullscreen. The window changes size before a frame
//! starts (see `sync_window`), so no frame is ever laid out for the wrong
//! size, and the video then grows from (or shrinks to) where it was.

use super::*;

const SECS: f32 = 0.12;
/// Frames drawn in the new size before the curtain lifts, so that the first is
/// on the screen for sure.
const BEHIND_CURTAIN: u8 = 2;
/// How long it may wait for a picture as large as the screen. After that the
/// motion starts with the small one.
const WAIT: std::time::Duration = std::time::Duration::from_millis(90);
/// The most one frame moves it on. The frames around a change of the window's
/// size take long; the motion waits for them instead of jumping ahead.
const STEP_SECS: f32 = 0.018;

/// A change of size that is being shown.
pub(crate) struct FullMotion {
    /// Where the video was, in points of the window as it is now.
    from: Rect,
    /// How far it is (0-1), and when that was drawn.
    done: f32,
    drawn: Option<f64>,
    entering: bool,
}

/// Lies over the screen while the window changes its size.
#[derive(Default)]
pub(crate) struct Cover {
    curtain: Option<(rewarp::win_ffi::Curtain, std::time::Instant)>,
    frames: u8,
    /// The video just arrived where it belongs in the window.
    pub(super) landed: bool,
}

/// Puts the OS window in or out of borderless fullscreen to match the viewer
/// (or F11). Runs before the frame and corrects its size.
pub(crate) fn sync_window(ctx: &egui::Context, state: &mut RewarpUiState, raw: &mut egui::RawInput) {
    if let Some((_, since)) = &state.frame.cover.curtain {
        let sharp = !state.viewer.fullscreen || state.player.is_sharp();
        if state.frame.cover.frames >= BEHIND_CURTAIN && (sharp || since.elapsed() >= WAIT) {
            state.frame.cover.curtain = None;
        }
        state.frame.cover.frames = state.frame.cover.frames.saturating_add(1);
        ctx.request_repaint();
    }
    if let Some(on) = state.frame.want_maximized.take().filter(|_| !state.frame.fullscreen_applied) {
        rewarp::win_ffi::set_own_window_maximized(on);
        take_size(ctx, raw);
        if let Some(v) = raw.viewports.get_mut(&raw.viewport_id) {
            v.maximized = Some(on);
        }
        ctx.request_repaint();
    }
    let viewer = state.viewer.clip.is_some() && state.viewer.fullscreen;
    let want = viewer || state.frame.fullscreen;
    if state.frame.fullscreen_applied == want {
        return;
    }
    let ppp = ctx.pixels_per_point().max(0.1);
    let before = rewarp::win_ffi::own_client_origin();
    let curtain = rewarp::win_ffi::Curtain::raise().map(|c| (c, std::time::Instant::now()));
    state.frame.cover = Cover { curtain, frames: 1, landed: false };
    rewarp::win_ffi::set_active_window_borderless_fullscreen(want);
    state.frame.fullscreen_applied = want;
    let after = rewarp::win_ffi::own_client_origin();
    take_size(ctx, raw);
    let shown = ctx.data(|d| d.get_temp::<Rect>(Id::new(swap::VIDEO_RECT)));
    if let (Some(a), Some(b), Some(r), true) = (before, after, shown, state.viewer.clip.is_some()) {
        let moved = Vec2::new((a.0 - b.0) as f32, (a.1 - b.1) as f32) / ppp;
        state.frame.motion = Some(FullMotion { from: r.translate(moved), done: 0.0, drawn: None, entering: want });
    }
    ctx.request_repaint();
}

/// Lays the coming frame out for the size the window has now.
fn take_size(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if let Some((w, h)) = rewarp::win_ffi::own_client_size().filter(|(w, h)| *w > 0 && *h > 0) {
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32) / ctx.pixels_per_point().max(0.1)));
    }
}

/// Where the video is now on its way to `to`, and how far along it is (0-1).
pub(super) fn step(ctx: &egui::Context, state: &mut RewarpUiState, to: Rect, now: f64) -> (Rect, f32) {
    let full = state.viewer.fullscreen;
    let covered = state.frame.cover.curtain.is_some();
    let Some(m) = state.frame.motion.as_mut().filter(|m| m.entering == full) else {
        state.frame.motion = None;
        return (to, 1.0);
    };
    let since = m.drawn.replace(now).map_or(0.0, |at| (now - at) as f32);
    // It starts when it can be seen.
    if !covered {
        m.done = advance(m.done, since);
    }
    let t = crate::dev::motion_at().unwrap_or(m.done);
    if t >= 1.0 {
        state.frame.motion = None;
        // Back in the window the picture is asked for in its small size now.
        state.frame.cover.landed = !full;
        ctx.request_repaint();
        return (to, 1.0);
    }
    ctx.request_repaint();
    let e = ease_out_cubic(t);
    let at = |a: Pos2, b: Pos2| a + (b - a) * e;
    (Rect::from_min_max(at(m.from.min, to.min), at(m.from.max, to.max)), e)
}

fn advance(done: f32, since: f32) -> f32 {
    (done + since.clamp(0.0, STEP_SECS) / SECS).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_frame_does_not_make_it_jump() {
        let even = advance(0.0, 1.0 / 60.0);
        assert!(advance(0.0, 0.09) < even * 1.1, "waits for a slow frame");
        let frames = (0..).scan(0.0, |t, _| { *t = advance(*t, 1.0 / 60.0); Some(*t) }).take_while(|t| *t < 1.0).count() + 1;
        assert!(frames <= 10, "quick: {frames}");
    }
}
