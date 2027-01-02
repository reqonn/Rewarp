//! The progress line on the upper edge of the controls.

use super::*;
use rewarp::auto_clip::Highlight;
use rewarp::ui_kit;

/// How far from the line it still reacts.
const REACH: f32 = 8.0;
const BOOKMARK_REACH: f32 = 7.0;

/// The pointer rests on the line.
pub(super) struct Hover {
    pub line: Rect,
    pub x: f32,
    pub t: f32,
    /// What happened there, if it is marked.
    pub what: Option<Highlight>,
}

/// Length of the part that is kept.
pub(super) fn kept_len(state: &RewarpUiState) -> f32 {
    (state.viewer.trim.to - state.viewer.trim.from).max(0.1)
}

/// The bookmark within reach of `x`, or the time under it.
pub(super) fn seek_target(x: f32, line: Rect, start: f32, len: f32, marks: &[f32]) -> f32 {
    let x_of = |t: f32| line.left() + (t - start) / len * line.width();
    let distance = |t: &f32| (x_of(*t) - x).abs();
    let near = marks.iter().copied().filter(|t| distance(t) <= BOOKMARK_REACH);
    near.min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or_else(|| time_at(x, line, start, len))
}

fn time_at(x: f32, line: Rect, start: f32, len: f32) -> f32 {
    start + ((x - line.left()) / line.width().max(1.0)).clamp(0.0, 1.0) * len
}

pub(super) fn line(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, bar: Rect) -> Option<Hover> {
    let start = state.viewer.trim.from;
    let len = kept_len(state);
    let line = Rect::from_min_max(bar.left_top(), bar.right_top());
    let id = Id::new(("viewer_progress", f.clip.id));
    let resp = ui.interact(line.expand2(Vec2::new(0.0, REACH)), id, Sense::click_and_drag());
    let named: Vec<(f32, Option<Highlight>)> = state.open_clip_marks().iter().map(|mark| (mark.secs() as f32, mark.what)).collect();
    let marks: Vec<f32> = named.iter().map(|(t, _)| *t).filter(|t| (start..=start + len).contains(t)).collect();

    let held = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    hud::set_line_dragged(f, held);
    let pointer = resp.interact_pointer_pos().filter(|_| held || resp.clicked());
    if let Some(p) = pointer {
        let snaps = !resp.dragged();
        let t = seek_target(p.x, line, start, len, if snaps { &marks } else { &[] });
        state.player.at_secs = t;
        scrub::drag(state, f, t);
        hud::touch(f);
    }

    let hot = resp.hovered() || held;
    let active = f.ctx.animate_bool_with_time(id.with("active"), hot, 0.10);
    let frac = ((state.player.at_secs - start) / len).clamp(0.0, 1.0);
    ui_kit::progress_line(ui.painter(), line.left(), line.right(), line.top(), frac, active);
    for &t in &marks {
        let x = egui::lerp(line.x_range(), (t - start) / len);
        let mark = Rect::from_center_size(Pos2::new(x, line.top()), Vec2::new(3.0, 11.0));
        ui.painter().rect_filled(mark, 1.5, Color32::WHITE);
    }

    if !hot {
        return None;
    }
    f.ctx.set_cursor_icon(CursorIcon::PointingHand);
    let x = resp.hover_pos().filter(|_| !held && f.dur > 0.2)?.x;
    let t = seek_target(x, line, start, len, &marks);
    let what = named.iter().find(|(at, _)| *at == t).and_then(|(_, what)| *what);
    Some(Hover { line, x, t, what })
}
