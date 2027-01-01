//! Which of the encoder's pictures are free to draw into.

use std::sync::atomic::{AtomicU64, Ordering};

/// One picture of the pool, taken. The round says which pool it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Slot {
    pub(super) index: usize,
    round: u32,
}

/// The round in the upper half, one bit per free picture in the lower. In one
/// number, so a picture of an old pool can never be given back to a new one.
pub(super) struct Slots(AtomicU64);

impl Slots {
    pub(super) fn new(count: usize) -> Self {
        Self(AtomicU64::new(all_free(count)))
    }

    /// The pool was made anew: everything is free, old slots no longer count.
    pub(super) fn reset(&self, count: usize) {
        let round = (self.0.load(Ordering::Acquire) >> 32) as u32;
        let next = (round.wrapping_add(1) as u64) << 32;
        self.0.store(next | all_free(count), Ordering::Release);
    }

    #[cfg(test)]
    pub(super) fn free(&self) -> usize {
        (self.0.load(Ordering::Acquire) as u32).count_ones() as usize
    }

    /// Takes a free picture; `avoid` only if there is no other.
    pub(super) fn take(&self, avoid: Option<usize>) -> Option<Slot> {
        let mut now = self.0.load(Ordering::Acquire);
        loop {
            let free = now as u32;
            let others = avoid.map_or(free, |a| free & !(1 << a));
            let index = if others != 0 { others } else { free }.trailing_zeros();
            if index == u32::BITS {
                return None;
            }
            let then = now & !(1_u64 << index);
            match self.0.compare_exchange_weak(now, then, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Slot { index: index as usize, round: (now >> 32) as u32 }),
                Err(other) => now = other,
            }
        }
    }

    pub(super) fn give_back(&self, slot: Slot) {
        let mut now = self.0.load(Ordering::Acquire);
        while (now >> 32) as u32 == slot.round {
            let then = now | 1 << slot.index;
            match self.0.compare_exchange_weak(now, then, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(other) => now = other,
            }
        }
    }
}

fn all_free(count: usize) -> u64 {
    (1_u64 << count.min(31)) - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_taken_once_and_old_ones_never_come_back() {
        let s = Slots::new(2);
        let a = s.take(Some(0)).unwrap();
        assert_eq!(a.index, 1);
        let b = s.take(Some(0)).unwrap();
        assert_eq!(b.index, 0, "the avoided one, when nothing else is free");
        assert_eq!(s.take(None), None);
        s.give_back(a);
        assert_eq!(s.take(None), Some(a));

        s.reset(1);
        s.give_back(a);
        assert_eq!(s.take(None).unwrap().index, 0);
        assert_eq!(s.take(None), None, "a belonged to the old pool");
        assert_eq!(Slots::new(0).take(None), None);
    }
}
