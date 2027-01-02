//! The timeline: a ruler and the tracks (drawn by `lanes`) from edge to edge. Zoom, scrolling and the playhead are here.

use std::collections::HashMap;

use egui::{CursorIcon, Id, PointerButton, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::ui_kit::theme::{color, text};

use super::lanes::{self, Row, Rows, Spot, LAYER_H, MUSIC_H, PART_H, TITLE_H, TRACK_H};
use super::{child, clips::DraggedVideo, clock, Editor};

const RULER_H: f32 = 38.0;
pub(super) const GAP: f32 = 4.0;
/// Left and right of the tracks: they go from edge to edge.
const PAD: f32 = 0.0;
/// How long a new track takes to open up.
const OPEN_SECS: f64 = 0.12;
/// Empty space at the end, to begin a box in.
const FREE: f32 = 30.0;
/// Scroll bars.
const BAR: f32 = 10.0;
const MAX_PPS: f64 = 900.0;
/// Something held this close to the left or right edge takes the view along.
const NEAR: f32 = 36.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Head,
    /// Left or right edge of a part: where its file was cut, where it stood.
    Edge { id: u64, left: bool, source: f64, at: f64, len: f64 },
    /// A part on its way to another place: how far in it is held.
    Part { id: u64, grab: f64 },
    /// Several at once, held at this time.
    Several { from: f64 },
    /// A box around what is to be selected.
    Box { from: Pos2 },
    /// Text or music; and its edges.
    Item { id: u64, grab: f64 },
    ItemEdge { id: u64, left: bool },
}

pub(super) struct View {
    /// Points per second, the time at the left edge, and how far down the
    /// lanes are scrolled.
    pub(super) pps: f64,
    pub(super) left: f64,
    down: f32,
    /// Asked for: show the whole edit.
    pub(super) fit: bool,
    /// Asked for: zoom around the playhead.
    pub(super) zoom_by: f64,
    /// The zoom that shows everything, and the width it was worked out for.
    all: f64,
    width: f32,
    /// Asked for: bring the playhead into view.
    pub(super) show_head: bool,
    /// The view was moved away from the playhead by hand, and stays there.
    away: bool,
    /// The mouse pulls the timeline along.
    pulled: bool,
    /// Something is being dragged.
    pub(super) held: bool,
    pub(super) drag: Option<Drag>,
    /// What a dragged edge of a part can snap to, as it was at the start.
    pub(super) near: Vec<f64>,
    /// Several that are moved, and when each began.
    pub(super) held_group: Vec<(u64, f64)>,
    /// Everything as it is drawn in this frame.
    pub(super) blocks: Vec<(u64, Rect)>,
    /// Detached sound that lies among the sound of the clips: its video track
    /// and sound track.
    pub(super) homes: HashMap<u64, (usize, usize)>,
    /// Where a dragged edge or item snapped to.
    pub(super) line: Option<f64>,
    /// Since when there is an empty track on top: while a video is held above
    /// the others.
    room_since: Option<f64>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            pps: 50.0,
            left: 0.0,
            down: 0.0,
            fit: true,
            zoom_by: 1.0,
            all: 50.0,
            width: 0.0,
            show_head: false,
            away: false,
            pulled: false,
            held: false,
            drag: None,
            near: Vec::new(),
            held_group: Vec::new(),
            blocks: Vec::new(),
            homes: HashMap::new(),
            line: None,
            room_since: None,
        }
    }
}

impl View {
    pub(super) fn shows_all(&self) -> bool {
        (self.pps / self.all - 1.0).abs() < 0.002 && self.left <= 0.001
    }
    pub(super) fn can_zoom(&self, closer: bool) -> bool {
        if closer { self.pps < self.most() - 0.01 } else { self.pps > self.least() + 0.01 }
    }
    fn least(&self) -> f64 {
        self.all * 0.4
    }
    fn most(&self) -> f64 {
        MAX_PPS.max(self.all)
    }
}

/// The space the lanes are drawn in, and how time maps to it.
#[derive(Clone, Copy)]
pub(super) struct Axis {
    pub(super) r: Rect,
    left: f64,
    pub(super) pps: f64,
}

impl Axis {
    pub(super) fn x(&self, t: f64) -> f32 {
        self.r.left() + PAD + ((t - self.left) * self.pps) as f32
    }
    pub(super) fn t(&self, x: f32) -> f64 {
        f64::from(x - self.r.left() - PAD) / self.pps + self.left
    }
    pub(super) fn span(&self, at: f64, secs: f64, y: f32, h: f32) -> Rect {
        Rect::from_min_max(Pos2::new(self.x(at), y), Pos2::new(self.x(at + secs).max(self.x(at) + 3.0), y + h))
    }
}

/// Where each kind of lane begins, from the top of all lanes.
struct Places {
    above: f32,
    lanes: usize,
    video: f32,
    tracks: f32,
    /// The sound rows below: the video track they belong to (0 is the main
    /// one) and the sound track of its clips.
    sound: Vec<(usize, usize)>,
    music: f32,
    end: f32,
}

fn places(ui: &Ui, e: &mut Editor) -> Places {
    let p = e.h.now();
    let titles = lanes::title_lanes(p).1;
    let now = ui.input(|i| i.time);
    let open = e.line.room_since.map_or(0.0, |t| ((now - t) / OPEN_SECS).clamp(0.0, 1.0) as f32);
    if open > 0.0 && open < 1.0 {
        ui.ctx().request_repaint();
    }
    let lanes = p.lanes() + usize::from(e.line.room_since.is_some());
    // Every video track has its sound below, a row for each sound track that
    // one of its clips still has.
    let all = p.parts.iter().map(|q| (0, q)).chain(p.layers.iter().map(|l| (l.lane, &l.part)));
    let mut sound: Vec<(usize, usize)> = Vec::new();
    for (lane, q) in all.filter(|x| !p.media[x.1.media].still) {
        let count = e.strips.tracks(ui.ctx(), &p.media[q.media].path).len().max(1);
        sound.extend((0..count).filter(|i| q.sound(*i).is_some()).map(|i| (lane, i)));
    }
    if p.all_parts().next().is_none() {
        sound.push((0, 0));
    }
    // Sound that was detached stays where it was as long as there is room.
    e.line.homes = lanes::homes(p, |path| e.strips.known_tracks(path).len().max(1));
    sound.extend(e.line.homes.values());
    let musics = lanes::music_lanes(p, &e.line.homes).1;
    sound.sort_unstable();
    sound.dedup();
    // Comes out from behind what is above it.
    let hidden = if e.line.room_since.is_some() { (1.0 - open) * (LAYER_H + GAP) } else { 0.0 };
    let above = titles as f32 * (TITLE_H + GAP) - hidden;
    let video = above + lanes as f32 * (LAYER_H + GAP);
    let tracks = video + PART_H + GAP;
    let music = tracks + sound.len() as f32 * (TRACK_H + GAP);
    Places { above, lanes, video, tracks, sound, music, end: music + musics as f32 * (MUSIC_H + GAP) + FREE }
}

pub(super) fn render(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let mut ui = child(ui, r);
    let ui = &mut ui;
    let at = places(ui, e);
    let body = r;
    let room = Rect::from_min_max(Pos2::new(r.left(), r.top() + RULER_H + GAP), Pos2::new(r.right(), r.bottom() - BAR));
    let over = (at.end - room.height()).max(0.0);
    e.line.line = None;
    e.line.blocks.clear();
    let axis = scale(ui, e, r, body, over);

    ruler(ui, &axis, body, e.h.now().total());
    // The ruler moves the playhead, empty space begins a box.
    let back = ui.interact(body.with_max_y(room.bottom()), Id::new("editor_lanes"), Sense::click_and_drag());
    let top = room.top() - e.line.down;
    {
        let mut ui = child(ui, Rect::from_min_max(Pos2::new(body.left(), room.top()), Pos2::new(body.right(), room.bottom())));
        let ui = &mut ui;
        let sound = at.sound.iter().enumerate().map(|(i, &(lane, index))| Row {
            lane,
            index,
            y: top + at.tracks + i as f32 * (TRACK_H + GAP),
        }).collect();
        let rows = Rows { above: top + at.above, lanes: at.lanes, main: top + at.video, sound };
        lanes::items(ui, e, &axis, top, true, &rows);
        lanes::items(ui, e, &axis, top + at.music, false, &rows);
        lanes::video(ui, e, &axis, &rows);
        drop_video(ui, e, &axis, r, &rows);
        e.draw_box(ui, room);
    }
    make_room(ui, e, r, top + at.above);
    let origin = ui.input(|i| i.pointer.press_origin()).or_else(|| back.interact_pointer_pos());
    let on_ruler = origin.is_some_and(|p| p.y <= body.top() + RULER_H);
    if back.clicked() && !on_ruler {
        e.sel = None;
    }
    if back.drag_started_by(egui::PointerButton::Primary) || back.clicked() && on_ruler {
        e.line.drag = match origin {
            Some(from) if !on_ruler => Some(Drag::Box { from }),
            _ => Some(Drag::Head),
        };
    }
    if let (Some(Drag::Several { .. }), Some(p)) = (e.line.drag, ui.input(|i| i.pointer.interact_pos())) {
        e.carry_several(&axis, p);
    }
    if e.line.drag == Some(Drag::Head) {
        if let Some(p) = back.interact_pointer_pos() {
            e.preview.pause();
            let t = axis.t(p.x).clamp(0.0, e.h.now().total());
            if (t - e.preview.pos()).abs() * axis.pps > 0.25 {
                e.preview.seek(t);
            }
        }
    }
    if ui.input(|i| !i.pointer.any_down()) {
        if matches!(e.line.drag, Some(Drag::Several { .. })) {
            e.drop_several();
        }
        e.line.drag = None;
    }
    e.line.held = e.line.drag.is_some();
    head(ui, e, &axis, body.with_max_y(room.bottom()));
    bars(ui, e, &axis, room, body, at.end);
    if e.line.pulled {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
}

/// How far the mouse moved the timeline, with the right or the middle button
/// held. A click without moving is the menu.
fn pulled(ui: &Ui, r: Rect) -> Option<Vec2> {
    let (held, from, by) = ui.input(|i| {
        let p = &i.pointer;
        let held = p.button_down(PointerButton::Secondary) || p.button_down(PointerButton::Middle);
        (held && p.is_decidedly_dragging(), p.press_origin(), p.delta())
    });
    let here = |at: Pos2| r.contains(at) && ui.ctx().layer_id_at(at) == Some(ui.layer_id());
    (held && from.is_some_and(here)).then_some(by)
}

/// How fast something that is held near an edge takes the view along, in
/// points per second.
fn push(x: f32, r: Rect) -> f32 {
    let over = (x - r.right() + NEAR).max(0.0) - (r.left() + NEAR - x).max(0.0);
    over.clamp(-NEAR, NEAR) * 16.0
}

/// Opens an empty track on top while a video is held above the highest one.
/// It stays until the video is let go, so nothing jumps back and forth.
fn make_room(ui: &Ui, e: &mut Editor, all: Rect, highest: f32) {
    // A video on its own has nothing to lie on.
    let carried = egui::DragAndDrop::has_payload_of_type::<DraggedVideo>(ui.ctx()) && !e.h.now().alone(0);
    if !carried && !matches!(e.line.drag, Some(Drag::Part { id, .. }) if !e.h.now().alone(id)) {
        e.line.room_since = None;
        return;
    }
    let over = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| all.contains(p) && p.y < highest + 10.0);
    if over && e.line.room_since.is_none() {
        e.line.room_since = Some(ui.input(|i| i.time));
        ui.ctx().request_repaint();
    }
}

/// A video carried over from the clips panel: its place is shown.
fn drop_video(ui: &Ui, e: &mut Editor, a: &Axis, all: Rect, rows: &Rows) {
    let (Some(p), Some(held)) = (ui.input(|i| i.pointer.interact_pos()), egui::DragAndDrop::payload::<DraggedVideo>(ui.ctx())) else { return };
    if !all.contains(p) {
        return;
    }
    let now = e.h.now().clone();
    let Some(m) = now.media.get(held.0).cloned() else { return };
    let len = if m.still { rewarp::editor::model::STILL_SECS } else { m.secs };
    let spot = lanes::spot_for(e, &now, a, rows, p, 0, a.t(p.x), len);
    lanes::show_spot(ui, &now, a, rows, spot, len, None);
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        match spot {
            Spot::Main(to) => e.put_video(m, to),
            Spot::Lane { lane, at } => e.put_above(m, at, lane),
        }
    }
}

/// Works out the zoom and scroll for this frame. `over`: how far the lanes
/// reach below what is visible.
fn scale(ui: &Ui, e: &mut Editor, all_r: Rect, r: Rect, over: f32) -> Axis {
    // Empty: ten seconds to drop something on.
    let total = Some(e.h.now().total()).filter(|t| *t > 0.0).unwrap_or(10.0).max(0.1);
    let room = f64::from(r.width() - PAD * 2.0).max(50.0);
    let head = e.preview.pos();
    let playing = e.preview.playing();
    let v = &mut e.line;
    let shown_all = v.shows_all();
    v.all = room / total;
    // The zoom stays as it is while editing; only a new window width or a
    // click on the button shows everything again.
    if v.fit || (v.width != r.width() && shown_all) {
        (v.pps, v.left, v.fit) = (v.all, 0.0, false);
    }
    v.width = r.width();
    v.pps = v.pps.clamp(v.least(), v.most());
    if v.zoom_by != 1.0 {
        let x = ((head - v.left) * v.pps).clamp(0.0, room) as f32;
        let by = std::mem::replace(&mut v.zoom_by, 1.0);
        zoom_at(v, by, x);
    }
    let before = v.left;
    let by = pulled(ui, all_r).filter(|_| !v.held);
    v.pulled = by.is_some();
    if let Some(by) = by {
        v.left -= f64::from(by.x) / v.pps;
        v.down -= by.y;
    }
    if ui.rect_contains_pointer(all_r) && !v.held {
        let (scroll, zoom, shift) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift || i.modifiers.alt));
        // The wheel zooms, with Shift or Alt it moves along. Ctrl scrolls the tracks,
        // and so does the wheel over their scroll bar.
        let on_bar = over > 0.0 && ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| p.x > all_r.right() - BAR * 3.0);
        if on_bar {
            v.down -= scroll.y;
        }
        let by = if on_bar || shift || over > 0.0 && zoom != 1.0 { 1.0 } else if zoom != 1.0 { zoom } else { (scroll.y / 240.0).exp() };
        if over > 0.0 && zoom != 1.0 {
            v.down -= zoom.ln() * 240.0;
        }
        if by != 1.0 {
            let at = ui.input(|i| i.pointer.hover_pos()).map_or(r.center().x, |p| p.x);
            zoom_at(v, f64::from(by), (at - r.left() - PAD).max(0.0));
        }
        v.left -= f64::from(if shift { scroll.x + scroll.y } else { scroll.x }) / v.pps;
    }
    v.down = v.down.clamp(0.0, over);
    let most = (total - room / v.pps).max(0.0);
    if !v.held {
        let x = (head - v.left) * v.pps;
        let seen = (0.0..=room * 0.95).contains(&x);
        v.away = !seen && (v.away || v.left != before);
        // Follow along while playing, and to where a key moved the playhead.
        let asked = std::mem::take(&mut v.show_head);
        if !seen && (asked || playing && !v.away) {
            v.left = head - room * if playing { 0.08 } else { 0.5 } / v.pps;
            v.away = false;
        }
        v.left = v.left.clamp(0.0, most);
    } else if matches!(v.drag, Some(Drag::Head | Drag::Part { .. } | Drag::Several { .. } | Drag::Item { .. } | Drag::ItemEdge { .. })) {
        let (at, secs) = ui.input(|i| (i.pointer.interact_pos(), i.stable_dt.min(0.05)));
        let to = v.left + f64::from(at.map_or(0.0, |p| push(p.x, r)) * secs) / v.pps;
        if to != v.left && (0.0..=most).contains(&v.left) {
            v.left = to.clamp(0.0, most);
            ui.ctx().request_repaint();
        }
    }
    Axis { r, left: v.left, pps: v.pps }
}

/// Zooms so that the time under `x` (from the start of the lanes) stays put.
fn zoom_at(v: &mut View, by: f64, x: f32) {
    let t = v.left + f64::from(x) / v.pps;
    v.pps = (v.pps * by).clamp(v.least(), v.most());
    v.left = t - f64::from(x) / v.pps;
}

/// Scroll bars, only where there is something to scroll to.
fn bars(ui: &Ui, e: &mut Editor, a: &Axis, room: Rect, body: Rect, end: f32) {
    let bar = |ui: &Ui, id: &str, track: Rect, across: bool, from: f32, size: f32| -> f32 {
        let len = if across { track.width() } else { track.height() };
        let size = size.max(24.0 / len);
        let a = from * len / (1.0_f32).max(from + size);
        let r = if across {
            Rect::from_min_size(track.min + Vec2::new(a, 2.0), Vec2::new(size * len, BAR - 4.0))
        } else {
            Rect::from_min_size(track.min + Vec2::new(2.0, a), Vec2::new(BAR - 4.0, size * len))
        };
        let resp = ui.interact(r.expand(6.0), Id::new(id), Sense::drag());
        let c = if resp.dragged() || resp.hovered() { color::text_dim() } else { color::line() };
        ui.painter().rect_filled(r, Rounding::same(3.0), c);
        let d = resp.drag_delta();
        if resp.dragged() { (if across { d.x } else { d.y }) / len } else { 0.0 }
    };
    let total = e.h.now().total().max(0.1);
    let shown = f64::from(body.width() - PAD * 2.0) / a.pps;
    if shown < total * 0.999 {
        let track = Rect::from_min_max(Pos2::new(body.left(), room.bottom()), Pos2::new(body.right(), room.bottom() + BAR));
        let d = bar(ui, "editor_bar_x", track, true, (a.left / total) as f32, (shown / total) as f32);
        if d != 0.0 {
            e.line.left += f64::from(d) * total;
            (e.line.held, e.line.away) = (false, true);
        }
    }
    if end > room.height() + 0.5 {
        let track = Rect::from_min_max(Pos2::new(body.right() - BAR, room.top()), room.max);
        e.line.down += bar(ui, "editor_bar_y", track, false, e.line.down / end, room.height() / end) * end;
    }
}

fn ruler(ui: &Ui, a: &Axis, r: Rect, total: f64) {
    const STEPS: [f64; 13] = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    let step = STEPS.into_iter().find(|s| s * a.pps >= 84.0).unwrap_or(1200.0);
    let small = step / 5.0;
    let base = r.top() + RULER_H - 3.0;
    let (first, last) = ((a.left / small).floor().max(0.0) as u64, (a.t(r.right()) / small).floor() as u64);
    for i in first..=last {
        let t = i as f64 * small;
        let x = a.x(t);
        // Past the end it goes on more quietly.
        let k = if t <= total + 0.001 { 1.0 } else { 0.4 };
        if i % 5 == 0 {
            let label = if step < 1.0 { clock(t) } else { format!("{}:{:02}", t.round() as u64 / 60, t.round() as u64 % 60) };
            let g = ui.painter().layout_no_wrap(label, text::label(), color::text_muted().gamma_multiply(k));
            // The first one does not reach out of view.
            let lx = (x - g.size().x / 2.0).max(a.r.left() + 4.0);
            ui.painter().galley(Pos2::new(lx, r.top() + 7.0), g, color::text_muted());
            ui.painter().vline(x, (base - 9.0)..=base, Stroke::new(1.0_f32, color::text_muted().gamma_multiply(k)));
        } else {
            ui.painter().vline(x, (base - 5.0)..=base, Stroke::new(1.0_f32, color::text_dim().gamma_multiply(k)));
        }
    }
}

fn head(ui: &Ui, e: &Editor, a: &Axis, r: Rect) {
    let p = ui.painter();
    if let Some(t) = e.line.line {
        p.vline(a.x(t), r.top() + RULER_H..=r.bottom(), Stroke::new(1.0_f32, color::accent()));
    }
    let x = a.x(e.preview.pos());
    if x < r.left() || x > r.right() {
        return;
    }
    let top = r.top() + RULER_H - 13.0;
    p.vline(x, top..=r.bottom() - 2.0, Stroke::new(2.0_f32, color::TEXT_BRIGHT));
    // At either end it stays whole.
    let mid = x.clamp(r.left() + 7.0, r.right() - 7.0);
    let knob = Rect::from_center_size(Pos2::new(mid, top), Vec2::new(14.0, 12.0));
    p.rect_filled(knob, Rounding { nw: 3.0, ne: 3.0, sw: 0.0, se: 0.0 }, color::TEXT_BRIGHT);
    let tip = vec![knob.left_bottom(), knob.right_bottom(), Pos2::new(mid, knob.bottom() + 6.0)];
    p.add(egui::Shape::convex_polygon(tip, color::TEXT_BRIGHT, Stroke::NONE));
}
