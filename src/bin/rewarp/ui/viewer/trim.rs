//! Simple trim under the video: which audio tracks to keep, the length and
//! size of the result, and the film strip with two handles.

use super::*;
use rewarp::library::MarkKind;
use rewarp::ui_kit::{icons, place};
use rewarp::ui_kit::theme::{color, radius, space, text};

pub(super) const INFO_H: f32 = 28.0;
pub(super) const STRIP_H: f32 = 56.0;
/// Height of the whole panel.
pub(super) const PANEL_H: f32 = INFO_H + space::SM + STRIP_H;
const HANDLE_W: f32 = 12.0;
/// Over everything that will not be in the result.
const CUT_SHADE: Color32 = Color32::from_black_alpha(165);
/// How close to a handle a press still grabs it.
const GRAB_PX: f32 = 16.0;

/// What a drag on the strip moves.
#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    Playhead,
}

pub(super) fn render_quick_trim(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, panel_rect: Rect) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(panel_rect));
    let info = Rect::from_min_size(panel_rect.min, Vec2::new(panel_rect.width(), INFO_H));
    info_row(&mut child, state, f, l, info);
    let strip = Rect::from_min_size(Pos2::new(info.left(), info.bottom() + space::SM), Vec2::new(info.width(), STRIP_H));
    trim_strip(&mut child, state, f, l, strip);
}

/// Audio tracks on the left, "0:04 to 0:19 · 15.2s · 21.9 MB" on the right.
fn info_row(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, rect: Rect) {
    let ViewerFrame { clip, dur, .. } = *f;
    let span = (state.viewer.trim.to - state.viewer.trim.from).max(0.1);
    let size = file_size_text((clip.bytes as f32 * (span / dur).clamp(0.0, 1.0)).round() as u64);
    let trimmed = f.is_trimmed(state);
    let line = if trimmed {
        format!(
            "{} \u{2013} {}  \u{b7}  {span:.1}s  \u{b7}  ~{size}",
            minutes_text(state.viewer.trim.from),
            minutes_text(state.viewer.trim.to)
        )
    } else {
        tr("Drag the ends to trim").to_owned()
    };
    let fg = if trimmed { color::TEXT } else { color::text_dim() };
    let mut g = ui.painter().layout_no_wrap(line, text::body(), fg);
    if pages::audio_ticks_width(ui, l.sound_tracks(), &clip.game) + space::MD + g.size().x > rect.width() {
        // Many tracks: the ticks matter more than the details.
        let short = if trimmed { format!("{span:.1}s") } else { String::new() };
        g = ui.painter().layout_no_wrap(short, text::body(), fg);
    }
    let at = Pos2::new(rect.right() - g.size().x, rect.center().y - g.size().y / 2.0);
    let left = Rect::from_min_max(rect.min, Pos2::new(at.x - space::MD, rect.bottom()));
    ui.painter().galley(at, g, fg);
    let mut tracks = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(Layout::left_to_right(Align::Center)));
    tracks.set_clip_rect(left.intersect(ui.clip_rect()));
    if pages::audio_ticks_width(ui, l.sound_tracks(), &clip.game) <= left.width() {
        pages::audio_track_ticks(&mut tracks, state, l.sound_tracks(), &clip.game);
        return;
    }
    egui::ScrollArea::horizontal()
        .id_salt("viewer_ticks")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut tracks, |ui| {
            ui.horizontal(|ui| pages::audio_track_ticks(ui, state, l.sound_tracks(), &clip.game));
        });
}

/// The film strip: drag an end to trim, drag elsewhere to scrub.
fn trim_strip(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, l: &ModalLayout, rect: Rect) {
    let ViewerFrame { clip, dur, .. } = *f;
    // With the room above it, where the marks are.
    let reach = Rect::from_min_max(rect.min - Vec2::new(0.0, space::SM), rect.max);
    let resp = ui.interact(reach, Id::new(("trim_strip", clip.id)), Sense::click_and_drag());
    let marks = progress::places(state);
    let inner = rect.shrink2(Vec2::new(HANDLE_W, 0.0));
    let x_at = |t: f32| inner.left() + (t / dur).clamp(0.0, 1.0) * inner.width();
    // A handle sits just outside the part it keeps.
    let start_c = |s: &RewarpUiState| x_at(s.viewer.trim.from) - HANDLE_W / 2.0;
    let end_c = |s: &RewarpUiState| x_at(s.viewer.trim.to) + HANDLE_W / 2.0;
    let grab_at = |s: &RewarpUiState, x: f32| {
        let (ds, de) = ((x - start_c(s)).abs(), (x - end_c(s)).abs());
        if ds <= GRAB_PX && ds <= de {
            Grab::Start
        } else if de <= GRAB_PX {
            Grab::End
        } else {
            Grab::Playhead
        }
    };

    // Fixed while dragging: what was grabbed, how far from its edge, and where
    // the playhead was (the snap target; the playhead itself follows along).
    let grab_id = resp.id.with("grab");
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
            let g = grab_at(state, p.x);
            let offset = match g {
                Grab::Start => p.x - x_at(state.viewer.trim.from),
                Grab::End => p.x - x_at(state.viewer.trim.to),
                Grab::Playhead => 0.0,
            };
            ui.data_mut(|d| d.insert_temp(grab_id, (g, offset, state.player.at_secs)));
        }
    }
    let t_at = |x: f32| ((x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0) * dur;
    let (grab, offset, snap_to) =
        ui.data(|d| d.get_temp::<(Grab, f32, f32)>(grab_id)).unwrap_or((Grab::Playhead, 0.0, 0.0));
    let moving = resp.dragged_by(egui::PointerButton::Primary);
    if let Some(p) = resp.interact_pointer_pos() {
        if moving {
            let t = t_at(p.x - offset);
            let t = if grab == Grab::Playhead {
                t
            } else {
                snap(t, marks.iter().map(|(t, _)| *t).chain([snap_to]), inner.width() / dur.max(0.001))
            };
            drag_to(state, f, grab, t);
        } else if resp.clicked() {
            // A plain click only seeks; trimming takes a drag.
            drag_to(state, f, Grab::Playhead, progress::seek_target(p.x, inner, 0.0, dur, &marks).0);
        }
    }

    let (sx, ex) = (x_at(state.viewer.trim.from), x_at(state.viewer.trim.to));
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(radius::MD), color::raised());
    state.viewer.film.paint(p, inner, l.modal_thumb.as_ref(), f.now_secs);
    // What gets cut is dark; what stays sits in a white frame.
    for cut in [Rect::from_min_max(rect.min, Pos2::new(sx, rect.bottom())), Rect::from_min_max(Pos2::new(ex, rect.top()), rect.max)] {
        p.rect_filled(cut, Rounding::same(radius::MD), CUT_SHADE);
    }
    let frame_col = color::TEXT;
    let px = x_at(l.smooth_pos);
    for y in [rect.top(), rect.bottom() - 2.0] {
        p.rect_filled(Rect::from_min_max(Pos2::new(sx, y), Pos2::new(ex, y + 2.0)), Rounding::ZERO, frame_col);
    }
    let r = radius::MD;
    for (c, round) in [
        (start_c(state), Rounding { nw: r, sw: r, ne: 0.0, se: 0.0 }),
        (end_c(state), Rounding { nw: 0.0, sw: 0.0, ne: r, se: r }),
    ] {
        let h = Rect::from_center_size(Pos2::new(c, rect.center().y), Vec2::new(HANDLE_W, rect.height()));
        p.rect_filled(h, round, frame_col);
        p.rect_filled(Rect::from_center_size(h.center(), Vec2::new(2.0, 14.0)), Rounding::same(1.0), color::ON_PRIMARY);
    }
    for &(t, what) in &marks {
        if what == MarkKind::ClipSaved {
            icons::paint(p, Pos2::new(x_at(t), rect.top() - 8.0), icons::TRIM, 12.0, color::TEXT);
        } else {
            p.circle_filled(Pos2::new(x_at(t), rect.top() - 5.0), 3.0, color::TEXT);
        }
    }
    // The playhead: a lime line with a cap, above everything else.
    p.rect_filled(
        Rect::from_center_size(Pos2::new(px, rect.center().y), Vec2::new(2.0, rect.height() + 4.0)),
        Rounding::same(1.0),
        color::accent(),
    );
    p.circle_filled(Pos2::new(px, rect.top() - 3.0), 4.5, color::accent());
    if moving && grab != Grab::Playhead {
        let (c, t) = if grab == Grab::Start { (start_c(state), state.viewer.trim.from) } else { (end_c(state), state.viewer.trim.to) };
        time_bubble(ui, Pos2::new(c, rect.top() - 6.0), t);
    }
    // Hovering shows the frame under the pointer, with a thin line there.
    let pretend = crate::dev::strip_hover().map(|k| Pos2::new(inner.left() + k * inner.width(), rect.center().y));
    if !moving && (resp.hovered() || pretend.is_some()) {
        if let Some(pp) = pretend.or(resp.hover_pos()).filter(|pp| grab_at(state, pp.x) == Grab::Playhead) {
            ui.painter().rect_filled(
                Rect::from_center_size(Pos2::new(pp.x, rect.center().y), Vec2::new(1.0, rect.height() - 4.0)),
                Rounding::ZERO,
                Color32::from_white_alpha(150),
            );
            let (t, what) = progress::seek_target(pp.x, inner, 0.0, dur, &marks);
            // Above the marks.
            let at = progress::Hover { line: reach, x: pp.x, t, what };
            scrub::hover_card(ui, state, f, at, 0.0);
        }
    }
    let over_handle = resp.hover_pos().is_some_and(|pp| grab_at(state, pp.x) != Grab::Playhead);
    let on_handle = if moving { grab != Grab::Playhead } else { over_handle };
    resp.on_hover_cursor(if on_handle { CursorIcon::ResizeHorizontal } else { CursorIcon::PointingHand });
}

/// Moves a trim end or the playhead to `t` and shows that frame.
fn drag_to(state: &mut RewarpUiState, f: &ViewerFrame, grab: Grab, t: f32) {
    let dur = f.dur;
    let to = match grab {
        Grab::Start => {
            state.viewer.trim.from = t.min((state.viewer.trim.to - 0.2).max(0.0));
            state.viewer.trim.from
        }
        Grab::End => {
            state.viewer.trim.to = t.max((state.viewer.trim.from + 0.2).min(dur));
            state.viewer.trim.to
        }
        Grab::Playhead => t.clamp(state.viewer.trim.from, state.viewer.trim.to),
    };
    scrub::drag(state, f, to);
}

/// The exact time above a trim end while it is dragged.
fn time_bubble(ui: &Ui, bottom: Pos2, t: f32) {
    let p = place::over_all(ui.ctx(), "trim_time_bubble");
    let label = scrub::exact_time(t);
    let g = p.layout_no_wrap(label, text::label(), color::TEXT);
    let r = Rect::from_min_size(bottom - Vec2::new(g.size().x / 2.0 + 8.0, g.size().y + 8.0), g.size() + Vec2::new(16.0, 8.0));
    p.rect_filled(r, Rounding::same(radius::SM), color::popover());
    p.galley(r.center() - g.size() / 2.0, g, color::TEXT);
}
