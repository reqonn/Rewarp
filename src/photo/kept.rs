//! Finished drawings, kept for as long as a picture is edited. Most of them are
//! needed again and again, by several threads at once.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::editor::titles::Picture;

/// Whoever asks first draws, the others wait for it.
type Cell = Arc<OnceLock<Option<Arc<Picture>>>>;

/// Bytes, before the ones not needed for longest are let go of. There are three
/// of these stores, but only one is ever large.
fn most() -> usize {
    // One picture can need this much at a time. With less, each of its strips
    // would draw all of it again.
    (crate::limits::editing_bytes() / 2).max(256 << 20)
}

pub(super) struct Kept<K> {
    all: OnceLock<Mutex<All<K>>>,
}

struct All<K> {
    cells: HashMap<K, (Cell, u64)>,
    /// Counts up with every question.
    now: u64,
}

fn weight(cell: &Cell) -> usize {
    cell.get().and_then(Option::as_ref).map_or(0, |p| p.rgba.len())
}

impl<K: Hash + Eq + Clone> Kept<K> {
    pub(super) const fn new() -> Self {
        Self { all: OnceLock::new() }
    }

    fn lock(&self) -> MutexGuard<'_, All<K>> {
        let all = self.all.get_or_init(|| Mutex::new(All { cells: HashMap::new(), now: 0 }));
        all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn get(&self, key: &K, draw: impl FnOnce() -> Option<Picture>) -> Option<Arc<Picture>> {
        let cell = {
            let mut all = self.lock();
            all.now += 1;
            let now = all.now;
            if let Some((cell, used)) = all.cells.get_mut(key) {
                *used = now;
                cell.clone()
            } else {
                all.make_room();
                let cell = Cell::default();
                all.cells.insert(key.clone(), (cell.clone(), now));
                cell
            }
        };
        cell.get_or_init(|| draw().map(Arc::new)).clone()
    }

    pub(super) fn forget(&self) {
        self.lock().cells.clear();
    }
}

impl<K: Hash + Eq + Clone> All<K> {
    fn make_room(&mut self) {
        let most = most();
        let mut all: usize = self.cells.values().map(|(c, _)| weight(c)).sum();
        if all <= most {
            return;
        }
        let mut oldest: Vec<(u64, K)> = self.cells.iter().map(|(k, (_, used))| (*used, k.clone())).collect();
        oldest.sort_unstable_by_key(|o| o.0);
        for (_, key) in oldest {
            if all <= most / 2 {
                break;
            }
            all -= self.cells.remove(&key).map_or(0, |(c, _)| weight(&c));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_drawn_once_however_many_ask() {
        static KEPT: Kept<u32> = Kept::new();
        let drawn = std::sync::atomic::AtomicU32::new(0);
        let ask = |n: u32| {
            KEPT.get(&n, || {
                drawn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (n > 0).then(|| Picture { width: n, height: 1, rgba: vec![0; n as usize * 4], ink: [0; 4] })
            })
        };
        std::thread::scope(|s| (0..8).for_each(|_| drop(s.spawn(|| (0..20).for_each(|n| assert_eq!(ask(n).map(|p| p.width), (n > 0).then_some(n)))))));
        assert_eq!(drawn.load(std::sync::atomic::Ordering::Relaxed), 20);
        KEPT.forget();
        ask(3);
        assert_eq!(drawn.load(std::sync::atomic::Ordering::Relaxed), 21);
    }
}
