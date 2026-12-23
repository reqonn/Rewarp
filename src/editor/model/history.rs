//! Undo and redo.

use super::*;

/// Undo and redo: whole projects, which are small.
pub struct History {
    pub(super) now: Project,
    pub(super) undo: Vec<Project>,
    pub(super) redo: Vec<Project>,
    /// The edit still going on (a drag); its steps count as one.
    pub(super) open: Option<&'static str>,
    /// Goes up with every change.
    pub rev: u64,
}

pub(super) const STEPS: usize = 200;

impl History {
    pub fn new(p: Project) -> Self {
        Self { now: p, undo: Vec::new(), redo: Vec::new(), open: None, rev: 1 }
    }

    pub fn now(&self) -> &Project {
        &self.now
    }

    /// Changes the project. Edits with the same `what` up to the next
    /// [`Self::settle`] are one step for undo.
    pub fn edit<R>(&mut self, what: &'static str, f: impl FnOnce(&mut Project) -> R) -> R {
        let before = self.now.clone();
        let r = f(&mut self.now);
        if self.now != before {
            if self.open != Some(what) {
                self.undo.push(before);
                if self.undo.len() > STEPS {
                    self.undo.remove(0);
                }
                self.open = Some(what);
            }
            self.redo.clear();
            self.rev += 1;
        }
        r
    }

    /// Like [`Self::edit`], but each edit of a drag starts from how it was before
    /// the drag, so that going back and forth leaves nothing behind.
    pub fn edit_anew(&mut self, what: &'static str, f: impl FnOnce(&mut Project)) {
        let before = self.undo.last().filter(|_| self.open == Some(what)).cloned();
        self.edit(what, |p| {
            if let Some(before) = before {
                *p = before;
            }
            f(p);
        });
    }

    /// The next edit is a step of its own.
    pub fn settle(&mut self) {
        self.open = None;
    }

    /// The picture in a file was edited, and this is the new one.
    pub fn picture_edited(&mut self, from: &str, new: &Media) {
        self.edit("picture file", |p| {
            for m in p.media.iter_mut().filter(|m| m.path == from) {
                (m.path, m.width, m.height) = (new.path.clone(), new.width, new.height);
            }
        });
        self.settle();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(p) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.now, p));
            self.after();
        }
    }

    pub fn redo(&mut self) {
        if let Some(p) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.now, p));
            self.after();
        }
    }

    pub(super) fn after(&mut self) {
        self.open = None;
        self.rev += 1;
    }
}
