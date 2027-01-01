//! What lies on the timeline's tracks: the main video with its sound, the
//! tracks above it, text and other sound. Parts of the main track follow each
//! other; everything else goes anywhere, and videos can be dragged up and down
//! between the tracks.

use std::collections::HashMap;

use egui::{Color32, CursorIcon, Id, Mesh, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::editor::media::PEAKS_PER_SEC;
use rewarp::editor::model::MIN_LEN;
use rewarp::editor::{Part, Project};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::track::{self, Tint};
use rewarp::ui_kit::theme::{color, radius, text};

use super::strips::Peaks;
use super::timeline::{Axis, Drag, GAP};
use super::Editor;
use crate::ui::pages::widgets;

pub(super) const TITLE_H: f32 = 34.0;
/// Tracks above the main one.
pub(super) const LAYER_H: f32 = 52.0;
pub(super) const PART_H: f32 = 62.0;
pub(super) const TRACK_H: f32 = 44.0;
pub(super) const MUSIC_H: f32 = 44.0;
/// How close, in points, an edge jumps to something.
const SNAP: f32 = 8.0;

/// A separate sound track of the clips on a video track (0 is the main one),
/// and where its lane is.
pub(super) struct Row {
    pub(super) lane: usize,
    pub(super) index: usize,
    pub(super) y: f32,
}

/// Where the video tracks are on screen.
pub(super) struct Rows {
    /// Top of the highest track above the main one. While a video is dragged
    /// up there the highest one is empty.
    pub(super) above: f32,
    pub(super) lanes: usize,
    pub(super) main: f32,
    pub(super) sound: Vec<Row>,
}

impl Rows {
    pub(super) fn lane_y(&self, lane: usize) -> f32 {
        self.above + (self.lanes - lane.min(self.lanes)) as f32 * (LAYER_H + GAP)
    }

    /// The track above the main one at a height; `None` at the main one and
    /// below.
    fn lane_at(&self, y: f32) -> Option<usize> {
        if y >= self.main - GAP || self.lanes == 0 {
            return None;
        }
        let from_top = ((y - self.above) / (LAYER_H + GAP)).floor().max(0.0) as usize;
        Some(self.lanes.saturating_sub(from_top).max(1))
    }
}

/// Where a video that is being dragged would go.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Spot {
    /// Into the main track, at this place in the order.
    Main(usize),
    /// Onto a track above it.
    Lane { lane: usize, at: f64 },
}

/// Puts overlapping items on lanes of their own. Returns the lane of each and
/// how many there are.
fn lanes(items: &[(f64, f64)]) -> (Vec<usize>, usize) {
    let mut ends: Vec<f64> = Vec::new();
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| items[*a].0.total_cmp(&items[*b].0));
    let mut lane = vec![0; items.len()];
    for i in order {
        let (at, secs) = items[i];
        let free = ends.iter().position(|e| *e <= at + 0.001).unwrap_or_else(|| {
            ends.push(0.0);
            ends.len() - 1
        });
        ends[free] = at + secs;
        lane[i] = free;
    }
    (lane, ends.len())
}

pub(super) fn title_lanes(p: &Project) -> (Vec<usize>, usize) {
    lanes(&p.titles.iter().map(|t| (t.at, t.secs)).collect::<Vec<_>>())
}

/// Without those that have a place among the sound of the clips.
pub(super) fn music_lanes(p: &Project, homes: &HashMap<u64, (usize, usize)>) -> (Vec<usize>, usize) {
    let (n, items): (Vec<usize>, Vec<(f64, f64)>) = p.music.iter().enumerate().filter(|(_, m)| !homes.contains_key(&m.id)).map(|(n, m)| (n, (m.at, m.secs))).unzip();
    let (own, count) = lanes(&items);
    let mut all = vec![0; p.music.len()];
    n.into_iter().zip(own).for_each(|(n, lane)| all[n] = lane);
    (all, count)
}

/// Detached sound that can stay in the row of its sound track, since no other
/// sound is there at that time: video track and sound track. `tracks`: how many
/// a file has.
pub(super) fn homes(p: &Project, tracks: impl Fn(&str) -> usize) -> HashMap<u64, (usize, usize)> {
    let parts = p.starts().zip(&p.parts).map(|(at, q)| (0, at, q)).chain(p.layers.iter().map(|l| (l.lane, l.at, &l.part)));
    let mut rows = vec![0];
    let mut taken: HashMap<(usize, usize), Vec<(f64, f64)>> = HashMap::new();
    for (lane, at, q) in parts.filter(|x| !p.media[x.2.media].still) {
        rows.push(lane);
        let own = (0..tracks(&p.media[q.media].path)).filter(|i| q.sound(*i).is_some());
        own.for_each(|i| taken.entry((lane, i)).or_default().push((at, at + q.len())));
    }
    rows.sort_unstable();
    rows.dedup();
    let mut out = HashMap::new();
    for m in p.music.iter().filter(|m| m.of_clip) {
        // The one it kept.
        let track = (0..).find(|i| m.sounds.iter().all(|s| s.0 != *i)).unwrap_or(0);
        let end = m.at + m.secs;
        let free = |lane: &usize| !taken.get(&(*lane, track)).is_some_and(|row| row.iter().any(|(from, to)| m.at < to - 0.001 && *from < end - 0.001));
        if let Some(lane) = rows.iter().copied().find(free) {
            taken.entry((lane, track)).or_default().push((m.at, end));
            out.insert(m.id, (lane, track));
        }
    }
    out
}

impl Editor {
    fn snap(&self, t: f64, targets: &[f64], pps: f64) -> Option<f64> {
        if self.prefs.snap { snap(t, targets, pps) } else { None }
    }
}

/// Times things snap to, without those of `skip` itself.
fn targets(p: &Project, head: f64, skip: u64) -> Vec<f64> {
    let mut out = vec![0.0, head, p.total()];
    out.extend(p.starts().zip(&p.parts).filter(|x| x.1.id != skip).flat_map(|(at, q)| [at, at + q.len()]));
    out.extend(p.layers.iter().filter(|l| l.part.id != skip).flat_map(|l| [l.at, l.end()]));
    out.extend(p.titles.iter().filter(|t| t.id != skip).flat_map(|t| [t.at, t.at + t.secs]));
    out.extend(p.music.iter().filter(|m| m.id != skip).flat_map(|m| [m.at, m.at + m.secs]));
    out
}

/// Times that stay put while an edge (now at `edge`) of part `i` is dragged:
/// the parts before it, text, music and the playhead.
fn still_targets(p: &Project, head: f64, i: usize, edge: f64) -> Vec<f64> {
    let mut out: Vec<f64> = p.starts().take(i + 1).chain([head]).collect();
    out.extend(p.titles.iter().flat_map(|t| [t.at, t.at + t.secs]));
    out.extend(p.music.iter().flat_map(|m| [m.at, m.at + m.secs]));
    out.retain(|t| (t - edge).abs() > 0.001);
    out
}

/// The nearest target to `t`, if it is close enough on screen.
fn snap(t: f64, targets: &[f64], pps: f64) -> Option<f64> {
    let near = targets.iter().copied().min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))?;
    ((near - t).abs() * pps < f64::from(SNAP)).then_some(near)
}

/// The two edges of something as grab areas, narrower when it is short.
fn edges(ui: &Ui, r: Rect, id: Id) -> [Response; 2] {
    let w = (r.width() / 4.0).clamp(2.0, 10.0);
    let hit = |left: bool| {
        let x = if left { r.left()..=r.left() + w } else { r.right() - w..=r.right() };
        ui.interact(Rect::from_x_y_ranges(x, r.y_range()), id.with(left), Sense::drag()).on_hover_cursor(CursorIcon::ResizeHorizontal)
    };
    [hit(true), hit(false)]
}

/// Frame with a grip at each end around what is selected.
fn selected(ui: &Ui, r: Rect) {
    let p = ui.painter();
    p.rect_stroke(r.shrink(1.0), Rounding::same(radius::SM), Stroke::new(2.0_f32, color::TEXT_BRIGHT));
    if r.width() > 26.0 {
        for (x, round) in [(r.left(), Rounding {
            nw: 6.0,
            sw: 6.0,
            ..Rounding::ZERO
        }), (r.right() - 8.0, Rounding { ne: 6.0, se: 6.0, ..Rounding::ZERO })] {
            let grip = Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(8.0, r.height()));
            p.rect_filled(grip, round, color::TEXT_BRIGHT);
            let h = (r.height() * 0.3).min(14.0);
            p.vline(grip.center().x, grip.center().y - h / 2.0..=grip.center().y + h / 2.0, Stroke::new(1.5_f32, color::BG));
        }
    }
}

// --- video -------------------------------------------------------------------

/// All video tracks and their sound lanes.
pub(super) fn video(ui: &mut Ui, e: &mut Editor, a: &Axis, rows: &Rows) {
    let p = e.h.shared();
    let pointer = ui.input(|i| i.pointer.interact_pos());
    for lane in 1..=rows.lanes {
        let y = rows.lane_y(lane);
        let r = Rect::from_x_y_ranges(a.r.x_range(), y..=y + LAYER_H);
        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::SURFACE.gamma_multiply(0.45));
    }
    // While the left edge is dragged the right one stays where it is.
    let hold = match e.line.drag {
        Some(Drag::Edge { id, left: true, len, .. }) => p.part(id).map(|i| (i, len - p.parts[i].len())),
        _ => None,
    };
    let starts: Vec<f64> = p.starts().enumerate().map(|(i, at)| at + hold.filter(|h| i >= h.0).map_or(0.0, |h| h.1)).collect();
    let last = p.parts.len().saturating_sub(1);
    for (i, part) in p.parts.iter().enumerate() {
        let mut r = a.span(starts[i], part.len(), rows.main, PART_H);
        if i < last {
            r.max.x = (r.max.x - 2.0).max(r.min.x + 2.0);
        }
        let dim = block(ui, e, a, &p, part, starts[i], r, rows);
        if r.right() >= a.r.left() && r.left() <= a.r.right() {
            for row in rows.sound.iter().filter(|r| r.lane == 0) {
                track_part(ui, e, a, &p, part, starts[i], row, r.x_range(), dim, rows);
            }
        }
    }
    for l in &p.layers {
        let r = a.span(l.at, l.part.len(), rows.lane_y(l.lane), LAYER_H);
        let dim = block(ui, e, a, &p, &l.part, l.at, r, rows);
        if r.right() >= a.r.left() && r.left() <= a.r.right() {
            for row in rows.sound.iter().filter(|r| r.lane == l.lane) {
                track_part(ui, e, a, &p, &l.part, l.at, row, r.x_range(), dim, rows);
            }
        }
    }
    let (Some(Drag::Part { id, grab }), Some(at)) = (e.line.drag, pointer) else { return };
    let Some(part) = p.any(id) else { return };
    let spot = spot_for(e, &p, a, rows, at, id, a.t(at.x) - grab, part.len());
    show_spot(ui, &p, a, rows, spot, part.len(), p.part(id));
    // What is held follows the pointer, but not out of the timeline: nothing
    // begins before 0.
    let h = if p.part(id).is_some() { PART_H } else { LAYER_H };
    let seen = a.r.intersect(ui.clip_rect());
    let y = held_y(at.y, h, seen.y_range());
    let ghost = a.span((a.t(at.x) - grab).max(0.0), part.len(), y, h);
    draw_part(ui, e, &p, part, ghost, 0.85);
    selected(ui, ghost);
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
}

/// The top of something `h` high whose middle is at the pointer, kept inside.
fn held_y(pointer: f32, h: f32, room: egui::Rangef) -> f32 {
    (pointer - h / 2.0).min(room.max - h).max(room.min)
}

/// One part of any track: clicks, its edges, dragging, and its picture.
/// Returns how strongly it is drawn.
#[allow(clippy::too_many_arguments)]
fn block(ui: &mut Ui, e: &mut Editor, a: &Axis, p: &Project, part: &Part, at: f64, r: Rect, rows: &Rows) -> f32 {
    let on_screen = r.right() >= a.r.left() && r.left() <= a.r.right();
    let moving = matches!(e.line.drag, Some(Drag::Part { id, .. }) if id == part.id);
    let dim = if moving { 0.3 } else { 1.0 };
    if !on_screen && e.line.drag.is_none() {
        return dim;
    }
    hold(ui, e, a, p, part, at, r, None, rows);
    if on_screen {
        draw_part(ui, e, p, part, r, dim);
        if e.is_picked(part.id) && !moving {
            selected(ui, r);
        }
    }
    dim
}

/// What the mouse does to a part, by its picture or by one of its sound tracks
/// (`sound`): they belong together until the sound is detached.
#[allow(clippy::too_many_arguments)]
fn hold(ui: &Ui, e: &mut Editor, a: &Axis, p: &Project, part: &Part, at: f64, r: Rect, sound: Option<usize>, rows: &Rows) {
    e.line.blocks.push((part.id, r));
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let resp = ui.interact(r, Id::new(("editor_part", part.id, sound)), Sense::click_and_drag());
    let grips = edges(ui, r, Id::new(("editor_part_edge", part.id, sound)));
    let more = ui.input(|i| i.modifiers.command || i.modifiers.shift);
    if resp.secondary_clicked() {
        if e.is_picked(part.id) && e.has_several() { e.lead(part.id) } else { e.pick(part.id, sound) }
        if let Some(at) = pointer {
            e.open_menu(ui.ctx(), part.id, at);
        }
    }
    if resp.clicked() {
        if more { e.flip(part.id) } else { e.pick(part.id, sound) }
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            // A video on its own has nowhere to go: that draws a box, as
            // Shift does everywhere.
            if more || p.alone(part.id) {
                e.line.drag = Some(Drag::Box { from: o });
            } else if e.is_picked(part.id) && e.has_several() && p.part(part.id).is_none() {
                e.grab_several(a.t(o.x));
            } else {
                e.pick(part.id, sound);
                e.line.drag = Some(Drag::Part { id: part.id, grab: a.t(o.x) - at });
            }
        }
    }
    for (resp, left) in grips.iter().zip([true, false]) {
        if resp.drag_started_by(egui::PointerButton::Primary) {
            e.sel = Some(part.id);
            e.preview.pause();
            let source = if left { part.start } else { part.end };
            let edge = if left { at } else { at + part.len() };
            e.line.near = match p.part(part.id) {
                Some(i) => still_targets(p, e.preview.pos(), i, edge),
                None => targets(p, e.preview.pos(), part.id),
            };
            e.line.drag = Some(Drag::Edge { id: part.id, left, source, at, len: part.len() });
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            drag_edge(ui, e, a, pointer);
        }
        if resp.drag_stopped() {
            finish_edge(e);
        }
    }
    if let (true, Some(Drag::Part { id, grab }), Some(at)) = (resp.drag_stopped(), e.line.drag, pointer) {
        if id != part.id {
            return;
        }
        let spot = spot_for(e, p, a, rows, at, part.id, a.t(at.x) - grab, part.len());
        let (id, main) = (part.id, p.part(part.id).is_some());
        e.h.edit("order", |p| match spot {
            Spot::Main(to) if main => p.move_part(id, to),
            Spot::Main(to) => p.lower(id, to),
            Spot::Lane { lane, at } => p.lift(id, at, lane),
        });
        e.h.settle();
    }
}

/// Where a video goes that would begin at `start`, held at `pointer`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spot_for(e: &mut Editor, p: &Project, a: &Axis, rows: &Rows, pointer: Pos2, id: u64, start: f64, len: f64) -> Spot {
    if let Some(lane) = rows.lane_at(pointer.y).filter(|_| !p.alone(id)) {
        let near = targets(p, e.preview.pos(), id);
        let (head, tail) = (e.snap(start, &near, a.pps), e.snap(start + len, &near, a.pps));
        let at = match (head, tail) {
            (Some(h), _) => {
                e.line.line = Some(h);
                h
            }
            (None, Some(t)) => {
                e.line.line = Some(t);
                t - len
            }
            _ => start,
        };
        return Spot::Lane { lane, at: at.max(0.0) };
    }
    // Counted by the middles of the parts as they stand.
    let t = a.t(pointer.x);
    Spot::Main(p.starts().zip(&p.parts).filter(|(at, q)| q.id != id && at + q.len() / 2.0 < t).count())
}

/// Shows where it would go: a line between parts, or a place on a track.
/// `from`: its place in the main track now.
pub(super) fn show_spot(ui: &Ui, p: &Project, a: &Axis, rows: &Rows, spot: Spot, len: f64, from: Option<usize>) {
    match spot {
        Spot::Main(to) => {
            // With the part still drawn in its old place, later gaps lie further on.
            let to = if from.is_some_and(|i| to >= i) { to + 1 } else { to };
            let x = a.x(p.start_of(to)) - 1.0;
            let r = Rect::from_x_y_ranges(x - 1.5..=x + 1.5, rows.main - 3.0..=rows.main + PART_H + 3.0);
            ui.painter().rect_filled(r, Rounding::same(1.5), color::ACCENT_DEFAULT);
        }
        Spot::Lane { lane, at } => {
            let r = a.span(at, len, rows.lane_y(lane), LAYER_H);
            ui.painter().rect_filled(r, Rounding::same(radius::SM), color::ACCENT_SOFT);
            ui.painter().rect_stroke(r.shrink(0.5), Rounding::same(radius::SM), Stroke::new(1.5_f32, color::ACCENT_DEFAULT));
        }
    }
}

fn drag_edge(ui: &Ui, e: &mut Editor, a: &Axis, pointer: Option<Pos2>) {
    let Some(Drag::Edge { id, left, source, at, len }) = e.line.drag else { return };
    let (Some(now), Some(from)) = (pointer, ui.input(|i| i.pointer.press_origin())) else { return };
    let Some((speed, set)) = e.h.now().any(id).map(|p| (f64::from(p.speed), if left { p.start } else { p.end })) else { return };
    // A click alone must not pull the edge to something near.
    const STILL: f32 = 2.0;
    if set == source && (now.x - from.x).abs() < STILL {
        return;
    }
    let edge = if left { at } else { at + len };
    let mut t = edge + f64::from(now.x - from.x) / a.pps;
    if let Some(s) = e.snap(t, &e.line.near, a.pps) {
        t = s;
        e.line.line = Some(s);
    }
    let before = e.h.rev;
    e.h.edit("edge", |p| p.set_edge(id, left, source + (t - edge) * speed));
    if e.h.rev != before {
        e.sync(false);
        // Show the picture at the edge.
        let p = e.h.now();
        if let (Some(start), Some(len)) = (p.begins(id), p.any(id).map(Part::len)) {
            e.preview.seek(if left { start } else { (start + len - 0.02).max(start) });
        }
    }
}

/// Text and music after a trimmed part of the main track move along with it.
fn finish_edge(e: &mut Editor) {
    let Some(Drag::Edge { id, left, at, len, .. }) = e.line.drag else { return };
    if let Some(i) = e.h.now().part(id) {
        let now = e.h.now().parts[i].len();
        let gone = len - now;
        if gone.abs() > 0.001 {
            e.h.edit("edge", |p| p.pull(if left { at } else { at + len.min(now) }, gone));
        }
    } else {
        // Two on one track may meet now.
        e.h.edit("edge", |p| {
            if let Some((at, lane)) = p.layer(id).map(|l| (l.at, l.lane)) {
                p.lift(id, at, lane);
            }
        });
    }
    e.h.settle();
}

/// A name on a block, readable on any picture. It stays in view while the
/// block reaches out of it. Returns where it is.
fn tag(ui: &Ui, painter: &egui::Painter, r: Rect, icon: &str, label: &str, ink: Color32) -> Option<Rect> {
    let r = r.with_min_x(r.left().max(ui.clip_rect().left()));
    if r.width() < 56.0 {
        return None;
    }
    let label = widgets::fit(ui, label, text::label(), r.width() - 54.0);
    let g = painter.layout_no_wrap(label, text::label(), color::TEXT_BRIGHT);
    let back = Rect::from_min_size(r.min + Vec2::new(13.0, 6.0), Vec2::new(g.size().x + 32.0, 21.0));
    painter.rect_filled(back, Rounding::same(5.0), Color32::from_black_alpha(165));
    icons::paint(painter, Pos2::new(back.left() + 13.0, back.center().y), icon, 12.0, ink);
    painter.galley(Pos2::new(back.left() + 25.0, back.center().y - g.size().y / 2.0), g, color::TEXT_BRIGHT);
    Some(back)
}

/// The film of a part.
fn draw_part(ui: &mut Ui, e: &mut Editor, p: &Project, part: &Part, r: Rect, dim: f32) {
    let m = &p.media[part.media];
    let seen = r.intersect(ui.clip_rect());
    if seen.width() <= 0.0 {
        return;
    }
    let round = Rounding::same(radius::SM);
    let painter = ui.painter().with_clip_rect(seen);
    painter.rect_filled(r, round, track::VIDEO.fill.gamma_multiply(dim));
    let tile = (r.height() * m.width.max(1) as f32 / m.height.max(1) as f32).clamp(20.0, 120.0);
    let per_point = (part.end - part.start) / f64::from(r.width());
    let white = Color32::WHITE.gamma_multiply(dim);
    let first = ((seen.left() - r.left()) / tile).floor().max(0.0) as usize;
    for k in first..=((seen.right() - r.left()) / tile) as usize {
        let x = r.left() + k as f32 * tile;
        let t = Rect::from_min_max(Pos2::new(x, r.top()), Pos2::new((x + tile).min(r.right()), r.bottom()));
        if t.width() < 1.0 {
            break;
        }
        let at = part.start + f64::from(x + tile / 2.0 - r.left()) * per_point;
        let Some(tex) = e.strips.picture(ui.ctx(), m, at.min(part.end)) else { continue };
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(t.width() / tile, 1.0));
        let (l, last) = (if k == 0 { radius::SM } else { 0.0 }, if t.right() >= r.right() - 0.5 { radius::SM } else { 0.0 });
        crate::art::paint_rounded_image(&painter, tex.id(), t, Rounding {
            nw: l,
            ne: last,
            sw: l,
            se: last,
        }, uv, white);
    }
    let name = if part.speed == 1.0 { m.name.clone() } else { format!("{}×  {}", part.speed, m.name) };
    let icon = if part.volume > 0.0 || m.still || !e.has_sound(part) { icons::CLIPS } else { icons::MUTED };
    tag(ui, &painter, r, icon, &name, track::VIDEO.ink);
}

/// One sound track of a part, under its picture.
#[allow(clippy::too_many_arguments)]
fn track_part(ui: &mut Ui, e: &mut Editor, a: &Axis, p: &Project, part: &Part, at: f64, row: &Row, x: egui::Rangef, dim: f32, rows: &Rows) {
    let m = &p.media[part.media];
    if m.still {
        return;
    }
    // A clip with a single track has it on the first lane.
    let names = e.strips.tracks(ui.ctx(), &m.path);
    if row.index >= names.len().max(1) {
        return;
    }
    // Detached or deleted: its lane stays free.
    let Some(own) = part.sound(row.index) else { return };
    let own = own * p.track(row.index);
    let name = names.get(row.index).map_or("Sound", String::as_str);
    let tint = track::of_sound(name);
    let r = Rect::from_x_y_ranges(x, row.y..=row.y + TRACK_H);
    let heard = part.volume > 0.0 && own > 0.0;
    let peaks = e.strips.wave(ui.ctx(), &m.path, (!names.is_empty()).then_some(row.index));
    let (per, volume) = (part.len() / f64::from(r.width()), if heard { part.volume * own } else { 1.0 });
    let fade = if heard { dim } else { dim * 0.35 };
    // Selected together with its picture.
    let picked = e.is_picked(part.id);
    hold(ui, e, a, p, part, at, r, Some(row.index), rows);
    sound_block(ui, r, tint, fade, &peaks, picked, |x| {
        let at = f64::from(x) * per;
        (part.source_at(at), volume * part.level(at))
    });
    let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let label = tag(ui, &painter, r, if heard { icons::AUDIO } else { icons::MUTED }, crate::ui::tr_ui(name), tint.ink);
    // The name switches this track off and on.
    if let Some(label) = label {
        let on = own > 0.0;
        let tip = crate::ui::tr_ui(if on { "Mute" } else { "Unmute" });
        let mute = ui.interact(label, Id::new(("editor_track_mute", part.id, row.index)), Sense::click());
        if mute.hovered() {
            painter.rect_stroke(label, Rounding::same(5.0), Stroke::new(1.0_f32, tint.ink.gamma_multiply(0.7)));
        }
        if mute.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            let index = row.index;
            e.h.edit("mute track", |p| {
                if !on && p.track(index) <= 0.0 {
                    p.set_track(index, 1.0);
                }
                if let Some(p) = p.any_mut(part.id) {
                    p.mute_sound(index, on);
                }
            });
            e.h.settle();
        }
    }
}

/// A coloured block with the shape of its sound.
fn sound_block(ui: &Ui, r: Rect, tint: Tint, dim: f32, peaks: &Peaks, on: bool, at: impl Fn(f32) -> (f64, f32)) {
    let round = Rounding::same(radius::SM);
    let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    painter.rect_filled(r, round, tint.fill.gamma_multiply(dim));
    let edge = if on { tint.ink.gamma_multiply(0.9 * dim) } else { tint.ink.gamma_multiply(0.28 * dim) };
    painter.rect_stroke(r.shrink(0.5), round, Stroke::new(1.0_f32, edge));
    if on {
        painter.rect_stroke(r.shrink(1.0), round, Stroke::new(2.0_f32, color::TEXT_BRIGHT));
    }
    wave(&painter, r.shrink2(Vec2::new(0.0, 5.0)), peaks, tint.ink.gamma_multiply(0.85 * dim), at);
}

/// Loudness as rounded bars around the middle. `at` gives the time in the
/// file and the volume for a distance from the left edge.
fn wave(p: &egui::Painter, r: Rect, peaks: &Peaks, c: Color32, at: impl Fn(f32) -> (f64, f32)) {
    const STEP: f32 = 4.0;
    const BAR: f32 = 2.4;
    let seen = p.clip_rect().intersect(r);
    let (peaks, top) = (&peaks.values, peaks.top);
    if peaks.is_empty() || !seen.is_positive() {
        return;
    }
    let bar = |i: i64| -> f32 {
        let x = i as f32 * STEP;
        if x < 0.0 || x > r.width() {
            return 0.0;
        }
        let ((from, level), (to, _)) = (at(x), at(x + STEP));
        let a = (from * PEAKS_PER_SEC as f64) as usize;
        let b = ((to * PEAKS_PER_SEC as f64) as usize).max(a + 1).min(peaks.len());
        let loud = peaks.get(a.min(b)..b).and_then(|s| s.iter().max()).map_or(0.0, |v| f32::from(*v) / 255.0);
        (loud / top * level).min(1.0).powf(0.8)
    };
    let mut mesh = Mesh::default();
    let first = ((seen.left() - r.left()) / STEP).floor() as i64;
    let (mut before, mut now) = (bar(first - 1), bar(first));
    for i in first..=((seen.right() - r.left()) / STEP) as i64 {
        let next = bar(i + 1);
        // A little of the neighbours makes it flow.
        let h = ((before + now * 4.0 + next) / 6.0 * r.height()).max(BAR);
        (before, now) = (now, next);
        let m = Pos2::new(r.left() + i as f32 * STEP + STEP / 2.0, r.center().y);
        mesh.add_colored_rect(Rect::from_center_size(m, Vec2::new(BAR, h)), c);
    }
    p.add(mesh);
}

// --- text and sound --------------------------------------------------------

pub(super) fn items(ui: &mut Ui, e: &mut Editor, a: &Axis, y: f32, titles: bool, rows: &Rows) {
    let p = e.h.shared();
    let (lane, h) = if titles { (title_lanes(&p).0, TITLE_H) } else { (music_lanes(&p, &e.line.homes).0, MUSIC_H) };
    let list: Vec<(u64, f64, f64)> = if titles { p.titles.iter().map(|t| (t.id, t.at, t.secs)).collect() } else { p.music.iter().map(|m| (m.id, m.at, m.secs)).collect() };
    let pointer = ui.input(|i| i.pointer.interact_pos());
    for (n, (id, at, secs)) in list.into_iter().enumerate() {
        let home = e.line.homes.get(&id).and_then(|home| rows.sound.iter().find(|r| (r.lane, r.index) == *home));
        let r = match home {
            Some(row) => a.span(at, secs, row.y, TRACK_H),
            None => a.span(at, secs, y + lane[n] as f32 * (h + GAP), h),
        };
        if r.right() < a.r.left() && e.line.drag.is_none() || r.left() > a.r.right() && e.line.drag.is_none() {
            continue;
        }
        e.line.blocks.push((id, r));
        let resp = ui.interact(r, Id::new(("editor_item", id)), Sense::click_and_drag());
        let grips = edges(ui, r, Id::new(("editor_item_edge", id)));
        let more = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        if resp.secondary_clicked() {
            e.lead(id);
            if let Some(at) = pointer {
                e.open_menu(ui.ctx(), id, at);
            }
        }
        if resp.double_clicked() && titles {
            e.typing = Some(id);
        }
        if resp.clicked() {
            if more { e.flip(id) } else { e.pick_these(vec![id]) }
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                if more {
                    e.line.drag = Some(Drag::Box { from: o });
                } else if e.is_picked(id) && e.has_several() {
                    e.grab_several(a.t(o.x));
                } else {
                    e.pick_these(vec![id]);
                    e.line.drag = Some(Drag::Item { id, grab: a.t(o.x) - at });
                }
            }
        }
        for (g, left) in grips.iter().zip([true, false]) {
            if g.drag_started_by(egui::PointerButton::Primary) {
                e.sel = Some(id);
                e.line.drag = Some(Drag::ItemEdge { id, left });
            }
        }
        let on = e.is_picked(id);
        if titles {
            let tint = track::TEXT;
            let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            painter.rect_filled(r, Rounding::same(radius::SM), tint.fill);
            painter.rect_stroke(r.shrink(0.5), Rounding::same(radius::SM), Stroke::new(1.0_f32, tint.ink.gamma_multiply(0.28)));
            tag(ui, &painter, r, icons::TEXT, &p.titles[n].text.replace('\n', " "), tint.ink);
        } else {
            let m = &p.music[n];
            // Detached sound keeps its colour and shape.
            let names = if m.of_clip { e.strips.tracks(ui.ctx(), &m.path) } else { Default::default() };
            let own = (0..names.len()).filter(|i| m.sounds.iter().all(|s| s.0 != *i)).collect::<Vec<_>>();
            let own = if let [one] = own[..] { Some(one) } else { None };
            let tint = match own {
                Some(i) => track::of_sound(&names[i]),
                None if m.of_clip => track::GAME,
                None => track::MUSIC,
            };
            let peaks = e.strips.wave(ui.ctx(), &m.path, own);
            let heard = m.volume > 0.0;
            sound_block(ui, r, tint, if heard { 1.0 } else { 0.35 }, &peaks, false, |x| {
                let t = f64::from(x) / a.pps;
                let level = rewarp::editor::model::fade_level(t, m.secs, m.fade_in, m.fade_out);
                (m.source_at(t), if heard { m.volume.max(0.35) * level } else { 1.0 })
            });
            let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            let icon = if !heard { icons::MUTED } else if m.of_clip { icons::AUDIO } else { icons::MUSIC };
            tag(ui, &painter, r, icon, if own.is_some() { crate::ui::tr_ui(&m.name) } else { &m.name }, tint.ink);
        }
        if on {
            selected(ui, r);
        }
    }
    if let Some(at) = pointer {
        drag_item(e, a, at);
    }
}

fn drag_item(e: &mut Editor, a: &Axis, pointer: Pos2) {
    let t = a.t(pointer.x);
    let (id, total) = match e.line.drag {
        Some(Drag::Item { id, .. } | Drag::ItemEdge { id, .. }) => (id, e.h.now().total()),
        _ => return,
    };
    let near = targets(e.h.now(), e.preview.pos(), id);
    let p = e.h.now();
    // Place, length, where the file begins and how long it is (music only).
    let found = p.titles.iter().find(|x| x.id == id).map(|x| (x.at, x.secs, None));
    let Some((at, secs, file)) = found.or_else(|| p.music.iter().find(|m| m.id == id).map(|m| (m.at, m.secs, Some((m.start, m.most(), f64::from(m.speed)))))) else { return };
    let (mut to, mut len, mut start) = (at, secs, file.map_or(0.0, |f| f.0));
    match e.line.drag {
        Some(Drag::Item { grab, .. }) => {
            let want = t - grab;
            let (head, tail) = (e.snap(want, &near, a.pps), e.snap(want + secs, &near, a.pps));
            // Whichever end is closer to something.
            let dist = |s: Option<f64>, v: f64| s.map_or(f64::MAX, |s| (s - v).abs());
            let (line, place) = if dist(head, want) <= dist(tail, want + secs) { (head, head.unwrap_or(want)) } else { (tail, tail.unwrap_or(want) - secs) };
            e.line.line = line;
            to = place.clamp(0.0, (total - MIN_LEN).max(0.0));
        }
        Some(Drag::ItemEdge { left, .. }) => {
            let s = e.snap(t, &near, a.pps);
            e.line.line = s;
            let t = s.unwrap_or(t);
            if left {
                let first = file.map_or(0.0, |f| (at - f.0 / f.2).max(0.0));
                to = t.clamp(first, (at + secs - MIN_LEN).max(first));
                len = at + secs - to;
                start += (to - at) * file.map_or(1.0, |f| f.2);
            } else {
                let last = file.map_or(total, |f| at + f.1).min(total.max(at + MIN_LEN));
                len = t.clamp(at + MIN_LEN, last.max(at + MIN_LEN)) - at;
            }
        }
        _ => {}
    }
    e.h.edit("item", |p| {
        p.titles.iter_mut().filter(|x| x.id == id).for_each(|x| (x.at, x.secs) = (to, len));
        p.music.iter_mut().filter(|m| m.id == id).for_each(|m| (m.at, m.secs, m.start) = (to, len, start.max(0.0)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_items_get_their_own_lanes() {
        let (lane, n) = lanes(&[(0.0, 3.0), (1.0, 1.0), (3.0, 1.0)]);
        assert_eq!((lane, n), (vec![0, 1, 0], 2));
        assert_eq!(lanes(&[]).1, 0);
    }

    #[test]
    fn what_is_held_stays_in_the_timeline() {
        let room = egui::Rangef::new(100.0, 300.0);
        assert_eq!([held_y(200.0, 60.0, room), held_y(20.0, 60.0, room), held_y(900.0, 60.0, room)], [170.0, 100.0, 240.0]);
        assert_eq!(held_y(120.0, 400.0, room), 100.0, "too high for it");
    }

    #[test]
    fn detached_sound_stays_in_its_row_while_that_is_free() {
        let video = |name: &str| rewarp::editor::Media { secs: 10.0, still: false, ..rewarp::editor::Media::picture(name.into(), name.into(), 320, 180) };
        let names: Vec<String> = ["Game", "Voice", "Mic"].map(String::from).into();
        let mut p = Project::new(video("a"));
        p.add_media(video("b"), 1);
        let id = p.parts[0].id;
        p.detach_sound(id, &names, None).unwrap();
        let ids: Vec<u64> = p.music.iter().map(|m| m.id).collect();
        let at = |p: &Project, id: u64| homes(p, |_| 3).get(&id).copied();
        assert_eq!([at(&p, ids[0]), at(&p, ids[1]), at(&p, ids[2])], [Some((0, 0)), Some((0, 1)), Some((0, 2))]);
        assert_eq!(music_lanes(&p, &homes(&p, |_| 3)).1, 0, "no row below");
        // Over the sound of the next clip there is no room.
        p.set_begin(ids[1], 5.0);
        assert_eq!((at(&p, ids[0]), at(&p, ids[1])), (Some((0, 0)), None));
    }

    #[test]
    fn snapping_needs_to_be_close_on_screen() {
        assert_eq!(snap(1.05, &[0.0, 1.0], 100.0), Some(1.0));
        assert_eq!(snap(1.05, &[0.0, 1.0], 300.0), None);
    }
}
