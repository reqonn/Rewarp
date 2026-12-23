//! How much memory the editor keeps pictures in: full pictures on the stage and
//! the frames kept for dragging share one budget.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Bytes for all of them together. What shows at the playhead always stays, so
/// for a moment it can be more.
pub fn budget() -> usize {
    crate::limits::editing_bytes()
}

static HELD: AtomicUsize = AtomicUsize::new(0);

pub fn held() -> usize {
    HELD.load(Ordering::Relaxed)
}

/// Something has to go.
pub fn is_full() -> bool {
    held() > budget()
}

/// Enough is left to load something before it is needed. Well below full, or it
/// would be let go of and loaded again and again.
pub fn has_room() -> bool {
    held() < budget() / 4 * 3
}

/// Bytes that count for as long as this is there.
#[derive(Debug, Default)]
pub struct Held(usize);

impl Held {
    pub fn new(bytes: usize) -> Self {
        let mut held = Self(0);
        held.set(bytes);
        held
    }

    pub fn set(&mut self, bytes: usize) {
        HELD.fetch_add(bytes, Ordering::Relaxed);
        HELD.fetch_sub(self.0, Ordering::Relaxed);
        self.0 = bytes;
    }

    pub fn bytes(&self) -> usize {
        self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_let_go_of_does_not_count_any_more() {
        // More than other tests hold at the same time, but not all there is:
        // those would notice.
        let much = budget() / 5 * 4;
        let mut one = Held::new(much / 2);
        assert!(held() >= much / 2);
        one.set(much);
        assert!(held() >= much && !has_room());
        drop(one);
        assert!(held() < much / 2 && has_room() && !is_full());
    }
}
