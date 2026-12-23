//! The scissors, and making things shorter at the playhead.

use rewarp::editor::model::MIN_LEN;

use super::Editor;

impl Editor {
    /// Cuts all that is selected at the playhead; without a selection
    /// everything there, on all tracks.
    pub(super) fn split(&mut self) {
        let (t, ids) = (self.preview.pos(), self.to_split());
        let some = self.splits_picked();
        let new: Vec<u64> = self.h.edit("split", |p| ids.into_iter().filter_map(|id| p.split_one(id, t)).collect());
        self.h.settle();
        if some && !new.is_empty() {
            self.pick_these(new);
        }
    }

    pub(super) fn to_split(&self) -> Vec<u64> {
        self.h.now().to_split(&self.all_picked(), self.preview.pos())
    }

    /// Something that is selected is at the playhead.
    pub(super) fn splits_picked(&self) -> bool {
        !self.h.now().picked_at(&self.all_picked(), self.preview.pos()).is_empty()
    }

    /// What is shortened at the playhead: what is selected if the playhead is
    /// inside it, else the part of the main track.
    pub(super) fn cuttable(&self) -> Option<u64> {
        let (p, t) = (self.h.now(), self.preview.pos());
        let inside = |at: f64, len: f64| t - at >= MIN_LEN && at + len - t >= MIN_LEN;
        let picked = self.sel.filter(|id| !p.picked_at(&[*id], t).is_empty());
        picked.or_else(|| p.part_at(t).filter(|(i, at)| inside(*at, p.parts[*i].len())).map(|(i, _)| p.parts[i].id))
    }

    pub(super) fn trim(&mut self, left: bool) {
        if self.has_several() {
            let t = self.preview.pos();
            // Those on the main track last: it closes up.
            let mut ids = self.h.now().picked_at(&self.all_picked(), t);
            ids.sort_by_key(|id| self.h.now().part(*id).is_some());
            self.h.edit("trim", |p| ids.into_iter().for_each(|id| { p.trim_to(t, left, Some(id)); }));
            self.h.settle();
            return;
        }
        let (t, id) = (self.preview.pos(), self.cuttable());
        // Only the main track closes up.
        let at = self.h.now().part_at(t).filter(|(i, _)| Some(self.h.now().parts[*i].id) == id).map(|p| p.1);
        if self.h.edit("trim", |p| p.trim_to(t, left, id)) {
            if let (true, Some(at)) = (left, at) {
                self.sync(false);
                self.preview.seek(at);
            }
        }
        self.h.settle();
    }

    /// The playhead is inside a part, not at its very edge.
    pub(super) fn can_split(&self) -> bool {
        !self.to_split().is_empty()
    }

    pub(super) fn can_trim(&self) -> bool {
        self.cuttable().is_some()
    }
}
