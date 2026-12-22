//! When the player controls show.

use super::*;
use std::time::Duration;

const LINGER_SECS: f64 = 2.5;

fn active_slot(f: &ViewerFrame) -> Id {
    Id::new(("player_hud_active", f.clip.id))
}

fn line_drag_slot(f: &ViewerFrame) -> Id {
    Id::new(("player_scrub_drag", f.clip.id))
}

/// Counts as a movement of the pointer.
pub(super) fn touch(f: &ViewerFrame) {
    f.ctx.data_mut(|d| d.insert_temp(active_slot(f), f.now_secs));
}

pub(super) fn set_line_dragged(f: &ViewerFrame, dragged: bool) {
    f.ctx.data_mut(|d| d.insert_temp(line_drag_slot(f), dragged));
}

/// How visible the controls are, 0 to 1. Hides the mouse cursor with them.
pub(super) fn alpha(state: &RewarpUiState, f: &ViewerFrame, screen: Rect, video: Rect) -> f32 {
    let ctx = f.ctx;
    let (pointer, moved, down) = ctx.input(|i| {
        let p = &i.pointer;
        (p.latest_pos(), p.delta() != Vec2::ZERO || p.any_pressed(), p.any_down())
    });
    let full = state.viewer.fullscreen;
    let over = pointer.is_some_and(|p| full || video.contains(p));
    if over && moved {
        touch(f);
    }
    let (active, line_flag) =
        ctx.data(|d| (d.get_temp::<f64>(active_slot(f)), d.get_temp::<bool>(line_drag_slot(f)).unwrap_or(false)));
    let quiet = f.now_secs - active.unwrap_or(0.0).max(state.viewer.clip_since);
    let lingering = over && quiet < LINGER_SECS;

    let near_arrows = full
        && pointer.is_some_and(|p| {
            let side = (p.x - screen.left()).min(screen.right() - p.x);
            side <= 150.0 && (p.y - screen.center().y).abs() <= 170.0
        });
    let speed_open = menus::is_open(ctx, state, menus::ViewerMenu::Speed);
    let show = !state.player.playing
        || (line_flag && down)
        || speed_open
        || lingering
        || near_arrows
        || crate::dev::hud_pinned(ctx);

    if lingering {
        ctx.request_repaint_after(Duration::from_secs_f64((LINGER_SECS - quiet).max(0.0)));
    }
    if !show && over && !menus::click_is_taken(ctx) {
        ctx.set_cursor_icon(CursorIcon::None);
    }
    ctx.animate_bool_with_time(Id::new(("viewer_hud_fade", f.clip.id)), show, 0.12)
}
