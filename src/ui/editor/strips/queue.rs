//! Work in the background, on a few threads however much there is.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Waiting {
    jobs: VecDeque<Job>,
    quit: bool,
}

/// Dropping it leaves out what was not begun.
pub(super) struct Queue {
    s: Arc<(Mutex<Waiting>, Condvar)>,
}

impl Queue {
    /// `calm`: it may take a little longer, others go first.
    pub(super) fn new(threads: usize, calm: bool) -> Self {
        let s = Arc::new((Mutex::new(Waiting::default()), Condvar::new()));
        for _ in 0..threads {
            let s = s.clone();
            std::thread::spawn(move || {
                if calm {
                    rewarp::win_ffi::lower_thread_priority();
                }
                while let Some(job) = next(&s) {
                    // A broken file must not end the work on all others.
                    let _ = catch_unwind(AssertUnwindSafe(job));
                }
            });
        }
        Self { s }
    }

    /// `now`: before all that waits.
    pub(super) fn add(&self, now: bool, job: impl FnOnce() + Send + 'static) {
        let mut waiting = self.s.0.lock().unwrap_or_else(PoisonError::into_inner);
        if now { waiting.jobs.push_front(Box::new(job)) } else { waiting.jobs.push_back(Box::new(job)) }
        self.s.1.notify_one();
    }
}

fn next(s: &(Mutex<Waiting>, Condvar)) -> Option<Job> {
    let mut waiting = s.0.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if waiting.quit {
            return None;
        }
        if let Some(job) = waiting.jobs.pop_front() {
            return Some(job);
        }
        waiting = s.1.wait(waiting).unwrap_or_else(PoisonError::into_inner);
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let mut waiting = self.s.0.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.quit = true;
        waiting.jobs.clear();
        self.s.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn never_more_at_once_than_there_are_threads() {
        let queue = Queue::new(2, false);
        let (busy, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (tx, rx) = mpsc::channel();
        for n in 0..40 {
            let (busy, most, tx) = (busy.clone(), most.clone(), tx.clone());
            queue.add(false, move || {
                most.fetch_max(busy.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                busy.fetch_sub(1, Ordering::SeqCst);
                tx.send(n).unwrap();
            });
        }
        let mut done: Vec<i32> = (0..40).map(|_| rx.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
        done.sort_unstable();
        assert_eq!(done, (0..40).collect::<Vec<_>>());
        assert!(most.load(Ordering::SeqCst) <= 2);
    }

    #[test]
    fn what_is_needed_now_goes_first() {
        let queue = Queue::new(1, false);
        let (tx, rx) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let (begun, first) = mpsc::channel();
        queue.add(false, move || {
            begun.send(()).unwrap();
            let _ = wait.recv();
        });
        first.recv_timeout(Duration::from_secs(20)).unwrap();
        for (n, now) in [(1, false), (2, false), (3, true)] {
            let tx = tx.clone();
            queue.add(now, move || tx.send(n).unwrap());
        }
        go.send(()).unwrap();
        let order: Vec<i32> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
        assert_eq!(order, [3, 1, 2]);
    }
}
