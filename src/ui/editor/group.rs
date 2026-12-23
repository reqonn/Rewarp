//! Several things on the timeline at once: a box drawn around them, Ctrl or
//! Shift and a click, and what is done to all of them together.

use egui::{Pos2, Rect, Rounding, Stroke, Ui};
use rewarp::editor::model::MIN_LEN;
use rewarp::editor::Project;
use rewarp::ui_kit::theme::color;

use super::timeline::{Axis, Drag};
use super::Editor;

/// What else is selected besides `of`. It only counts while that one is.
#[derive(Default)]
pub(super) struct Group {
    of: Option<u64>,
    others: Vec<u64>,
}

impl Editor {
    fn others(&self) -> &[u64] {
        if self.sel.is_some() && self.group.of == self.sel { &self.group.others } else { &[] }
    }

    pub(super) fn is_picked(&self, id: u64) -> bool {
        self.sel == Some(id) || self.others().contains(&id)
    }

    pub(super) fn has_several(&self) -> bool {
        !self.others().is_empty()
    }

    pub(super) fn all_picked(&self) -> Vec<u64> {
        self.sel.into_iter().chain(self.others().iter().copied()).collect()
    }

    pub(super) fn pick_these(&mut self, ids: Vec<u64>) {
        let mut ids = ids.into_iter();
        self.sel = ids.next();
        self.sel_sound = None;
        self.group = Group { of: self.sel, others: ids.collect() };
    }

    /// Makes one of them the first, whose settings are shown. Something else is
    /// then selected alone.
    pub(super) fn lead(&mut self, id: u64) {
        let mut all = self.all_picked();
        if !all.contains(&id) {
            all.clear();
        }
        all.retain(|i| *i != id);
        all.insert(0, id);
        self.pick_these(all);
    }

    /// A click with Ctrl or Shift: also this one, or not any more.
    pub(super) fn flip(&mut self, id: u64) {
        let mut all = self.all_picked();
        let before = all.len();
        all.retain(|i| *i != id);
        if all.len() == before {
            all.push(id);
        }
        self.pick_these(all);
    }

    pub(super) fn pick_everything(&mut self) {
        let p = self.h.now();
        let all = p.all_parts().map(|q| q.id).chain(p.titles.iter().map(|t| t.id)).chain(p.music.iter().map(|m| m.id));
        self.pick_these(all.collect());
    }

    /// All as one step for undo.
    pub(super) fn delete_several(&mut self) {
        let (ids, head) = (self.all_picked(), self.preview.pos());
        let head = self.h.edit("delete", |p| p.delete_all(&ids, head));
        self.h.settle();
        self.sel = None;
        if let Some(head) = head {
            self.sync(false);
            self.preview.seek(head);
        }
    }

    pub(super) fn duplicate_several(&mut self) {
        let ids = self.all_picked();
        let new = self.h.edit("duplicate", |p| ids.into_iter().filter_map(|id| p.duplicate(id)).collect());
        self.h.settle();
        self.pick_these(new);
    }

    /// Held at the time `from`. Parts of the main track follow each other and
    /// stay where they are.
    pub(super) fn grab_several(&mut self, from: f64) {
        let p = self.h.now();
        let begins = |id: &u64| Some((*id, begin(p, *id)?));
        self.line.held_group = self.all_picked().iter().filter_map(begins).collect();
        self.line.drag = Some(Drag::Several { from });
    }

    /// Moves all that are held along with the pointer.
    pub(super) fn carry_several(&mut self, a: &Axis, pointer: Pos2) {
        let Some(Drag::Several { from }) = self.line.drag else { return };
        let held = self.line.held_group.clone();
        let by = reach(self.h.now(), &held, a.t(pointer.x) - from);
        self.h.edit("move several", |p| held.iter().for_each(|(id, at)| p.set_begin(*id, at + by)));
    }

    /// Those on tracks above may meet others now.
    pub(super) fn drop_several(&mut self) {
        let held = std::mem::take(&mut self.line.held_group);
        self.h.edit("move several", |p| {
            for (id, _) in held {
                if let Some((at, lane)) = p.layer(id).map(|l| (l.at, l.lane)) {
                    p.lift(id, at, lane);
                }
            }
        });
        self.h.settle();
    }

    /// Selects what the box touches.
    pub(super) fn draw_box(&mut self, ui: &Ui, room: Rect) {
        let Some(Drag::Box { from }) = self.line.drag else { return };
        let Some(to) = ui.input(|i| i.pointer.interact_pos()) else { return };
        let area = Rect::from_two_pos(from, to).intersect(room);
        if area.width().max(area.height()) < 4.0 {
            return;
        }
        let ids = touched(&self.line.blocks, area);
        if ids != self.all_picked() {
            self.pick_these(ids);
        }
        ui.painter().rect(area, Rounding::same(3.0), color::ACCENT_SOFT.gamma_multiply(0.6), Stroke::new(1.0_f32, color::ACCENT_DEFAULT));
    }
}

/// Where something begins that can be moved freely.
fn begin(p: &Project, id: u64) -> Option<f64> {
    let layer = p.layer(id).map(|l| l.at);
    let title = || p.titles.iter().find(|t| t.id == id).map(|t| t.at);
    layer.or_else(title).or_else(|| p.music.iter().find(|m| m.id == id).map(|m| m.at))
}

/// How far they can really go: nothing begins before 0, and text and sound not
/// after the end.
fn reach(p: &Project, held: &[(u64, f64)], by: f64) -> f64 {
    let first = held.iter().map(|h| h.1).fold(f64::MAX, f64::min);
    let loose = held.iter().filter(|h| p.layer(h.0).is_none()).map(|h| h.1).fold(f64::MIN, f64::max);
    let most = if loose == f64::MIN { f64::MAX } else { (p.total() - MIN_LEN - loose).max(0.0) };
    if held.is_empty() { 0.0 } else { by.min(most).max(-first) }
}

/// A part has several blocks: its picture and its sound.
fn touched(blocks: &[(u64, Rect)], area: Rect) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for (id, r) in blocks {
        if r.intersects(area) && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::editor::Media;

    #[test]
    fn a_box_selects_what_it_touches_once() {
        let at = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), egui::vec2(50.0, 20.0));
        let blocks = [(1, at(0.0, 0.0)), (1, at(0.0, 30.0)), (2, at(100.0, 0.0)), (3, at(200.0, 30.0))];
        assert_eq!(touched(&blocks, Rect::from_two_pos(Pos2::new(120.0, 45.0), Pos2::new(10.0, 5.0))), [1, 2]);
        assert!(touched(&blocks, at(60.0, 60.0)).is_empty());
    }

    #[test]
    fn several_move_together_as_far_as_the_first_can() {
        let media = |name: &str| Media { secs: 60.0, still: false, ..Media::picture(name.into(), name.into(), 320, 180) };
        let mut p = Project::new(media("a"));
        let layer = p.add_layer(media("b"), 10.0, 1);
        let title = p.add_title("hi", 4.0);
        let held = [(layer, 10.0), (title, 4.0)];
        assert_eq!((reach(&p, &held, 3.0), reach(&p, &held, -9.0)), (3.0, -4.0));
        p.set_begin(layer, 6.0);
        p.set_begin(title, 0.0);
        assert_eq!((begin(&p, layer), begin(&p, title)), (Some(6.0), Some(0.0)));
        assert_eq!(begin(&p, p.parts[0].id), None);
    }
}
