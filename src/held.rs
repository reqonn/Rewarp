//! Locks that the recording waits for.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard};

use crate::win32::UrgentThread;

/// A lock somebody has. Whoever needs it next waits for this thread, so one that
/// gives way to the game goes before it until the lock is free again. Otherwise the
/// recording could wait for a thread that gets no turn.
pub struct Held<'a, T> {
    // Free before the thread gives way again.
    lock: MutexGuard<'a, T>,
    _urgent: Option<UrgentThread>,
}

pub fn hold<T>(mutex: &Mutex<T>) -> Held<'_, T> {
    let urgent = UrgentThread::if_it_gives_way();
    Held { lock: lock(mutex), _urgent: urgent }
}

/// Locks, also after a thread panicked while it had the lock. What is kept under one
/// is a set of independent values, so going on is better than a dead recorder.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        crate::log::error("recorder", "a thread crashed while it held a lock; going on");
        mutex.clear_poison();
        poisoned.into_inner()
    })
}

impl<T> Deref for Held<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.lock
    }
}

impl<T> DerefMut for Held<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.lock
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win32::{current_thread_priority, lower_thread_priority};

    #[test]
    fn whoever_has_a_lock_does_not_give_way() {
        let test = || {
            let shared = Mutex::new(0);
            let usual = current_thread_priority();
            let mut held = hold(&shared);
            assert_eq!(current_thread_priority(), usual);
            *held += 1;
            drop(held);
            lower_thread_priority();
            let low = current_thread_priority();
            let mut held = hold(&shared);
            assert!(current_thread_priority().0 > usual.0);
            *held += 1;
            drop(held);
            assert_eq!((current_thread_priority(), *hold(&shared)), (low, 2));
        };
        std::thread::spawn(test).join().unwrap();
    }
}
