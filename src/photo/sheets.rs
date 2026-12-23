//! Layers: every mark lies on one of them. What is drawn on the same layer lies
//! over what was there, and whole layers lie over each other.

use super::{Mark, Photo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub id: u32,
    /// Given by the user. Empty: it is called after its number, "Layer 2".
    pub name: String,
    pub hidden: bool,
}

/// The one every picture begins with.
pub const FIRST: u32 = 1;

/// More letters than that are not kept in a name.
const NAME_LEN: usize = 40;

impl Sheet {
    fn new(id: u32) -> Self {
        Self { id, name: String::new(), hidden: false }
    }

    pub(super) fn first() -> Vec<Self> {
        vec![Self::new(FIRST)]
    }
}

impl Photo {
    /// How far up a layer lies. One that is not known counts as the lowest.
    fn height(&self, sheet: u32) -> usize {
        self.sheets.iter().position(|s| s.id == sheet).unwrap_or(0)
    }

    /// Where in [`Photo::marks`] the next one of a layer comes.
    pub fn end_of(&self, sheet: u32) -> usize {
        let height = self.height(sheet);
        self.marks.iter().rposition(|m| self.height(m.sheet) <= height).map_or(0, |n| n + 1)
    }

    /// Draws on the mark's layer, over all that is on it. One that was hidden
    /// is seen again: nobody draws where nothing is to be seen.
    pub fn add(&mut self, mark: Mark) {
        if let Some(sheet) = self.sheets.iter_mut().find(|s| s.id == mark.sheet) {
            sheet.hidden = false;
        }
        let at = self.end_of(mark.sheet);
        self.marks.insert(at, mark);
    }

    pub fn is_seen(&self, mark: &Mark) -> bool {
        !self.sheets.iter().any(|s| s.hidden && s.id == mark.sheet)
    }

    pub fn is_empty_sheet(&self, sheet: u32) -> bool {
        !self.marks.iter().any(|m| m.sheet == sheet)
    }

    /// A new one right above another. Returns its number.
    pub fn new_sheet(&mut self, above: u32) -> u32 {
        let id = self.sheets.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let at = (self.height(above) + 1).min(self.sheets.len());
        self.sheets.insert(at, Sheet::new(id));
        id
    }

    pub fn name_sheet(&mut self, sheet: u32, name: &str) {
        if let Some(s) = self.sheets.iter_mut().find(|s| s.id == sheet) {
            s.name = name.trim().chars().take(NAME_LEN).collect();
        }
    }

    /// The same once more, right above it. `id` gives each mark its number.
    pub fn copy_sheet(&mut self, sheet: u32, mut id: impl FnMut() -> u64) -> u32 {
        let new = self.new_sheet(sheet);
        let marks: Vec<Mark> = self.marks.iter().filter(|m| m.sheet == sheet).cloned().collect();
        for mark in marks {
            self.add(Mark { id: id(), sheet: new, ..mark });
        }
        new
    }

    /// With all that is on it. The last one is only emptied.
    pub fn remove_sheet(&mut self, sheet: u32) {
        self.clear_sheet(sheet);
        if self.sheets.len() > 1 {
            self.sheets.retain(|s| s.id != sheet);
        }
    }

    pub fn clear_sheet(&mut self, sheet: u32) {
        self.marks.retain(|m| m.sheet != sheet);
    }

    /// Lays a layer between others. `at`: its new place, from the lowest.
    pub fn move_sheet(&mut self, sheet: u32, at: usize) {
        let Some(from) = self.sheets.iter().position(|s| s.id == sheet) else { return };
        let moved = self.sheets.remove(from);
        self.sheets.insert(at.min(self.sheets.len()), moved);
        let mut marks = std::mem::take(&mut self.marks);
        marks.sort_by_key(|m| self.height(m.sheet));
        self.marks = marks;
    }

    /// Puts a mark on top of another layer.
    pub fn to_sheet(&mut self, id: u64, sheet: u32) {
        if let Some(at) = self.marks.iter().position(|m| m.id == id) {
            let mark = Mark { sheet, ..self.marks.remove(at) };
            self.add(mark);
        }
    }

    /// Lays a mark over all others of its layer, or below them.
    pub fn put(&mut self, id: u64, on_top: bool) {
        let Some(at) = self.marks.iter().position(|m| m.id == id) else { return };
        let mark = self.marks.remove(at);
        let first = self.marks.iter().position(|m| m.sheet == mark.sheet);
        let at = first.filter(|_| !on_top).unwrap_or_else(|| self.end_of(mark.sheet));
        self.marks.insert(at, mark);
    }

    /// Whether the finished pictures are the same. Empty layers and the names of
    /// others make no difference.
    pub fn looks_like(&self, other: &Self) -> bool {
        // Asked in every frame of the window: nothing is copied.
        let mut others = other.marks.iter().filter(|m| other.is_seen(m));
        let mut seen = self.marks.iter().filter(|m| self.is_seen(m));
        self.same_base(other)
            && self.size == other.size
            && self.crop == other.crop
            && seen.all(|m| others.next().is_some_and(|o| m.looks_like(o)))
            && others.next().is_none()
    }
}
