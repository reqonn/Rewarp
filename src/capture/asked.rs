//! A question to Windows, asked on a thread of its own.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread;

/// Whether a game has the screen to itself is something the taskbar is asked
/// about, and while that is busy the answer can take a second. No picture waits
/// for it. `Q` is what the question is about.
pub(super) struct Asked<Q, A> {
    ask: SyncSender<Q>,
    answers: Receiver<A>,
    /// The answer is still to come.
    open: bool,
}

impl<Q: Send + 'static, A: Send + 'static> Asked<Q, A> {
    /// Without its thread there never is an answer.
    pub(super) fn new(mut question: impl FnMut(Q) -> A + Send + 'static) -> Self {
        let (ask, asked) = sync_channel(1);
        let (answer, answers) = sync_channel(1);
        let _ = thread::Builder::new().name("asks windows".into()).spawn(move || {
            while asked.recv().is_ok_and(|about| answer.send(question(about)).is_ok()) {}
        });
        Self { ask, answers, open: false }
    }

    /// Does nothing while the last answer is still to come, and says so.
    pub(super) fn ask(&mut self, about: Q) -> bool {
        let asks = !self.open && self.ask.try_send(about).is_ok();
        self.open |= asks;
        asks
    }

    /// Each answer once.
    pub(super) fn answer(&mut self) -> Option<A> {
        let answer = self.answers.try_recv().ok()?;
        self.open = false;
        Some(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    fn wait_for(asked: &mut Asked<u32, bool>) -> bool {
        let start = Instant::now();
        loop {
            if let Some(answer) = asked.answer() {
                return answer;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no answer");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn nobody_waits_for_a_slow_answer() {
        let (go, wait) = mpsc::channel::<()>();
        let count = Arc::new(AtomicU32::new(0));
        let counted = count.clone();
        let mut asked = Asked::new(move |about| {
            let _ = wait.recv();
            counted.fetch_add(1, Ordering::SeqCst) == about
        });
        assert_eq!(asked.answer(), None, "nothing was asked");
        for n in 0..5 {
            assert_eq!(asked.ask(n), n == 0);
            assert_eq!(asked.answer(), None);
        }
        go.send(()).unwrap();
        assert!(wait_for(&mut asked));
        assert_eq!(asked.answer(), None, "each answer once");
        // Asked five times, answered once: then the next one.
        assert!(asked.ask(7));
        go.send(()).unwrap();
        assert!(!wait_for(&mut asked));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn its_thread_ends_with_it() {
        let (alive, over) = mpsc::channel::<()>();
        let mut asked = Asked::new(move |_| alive.send(()).is_ok());
        asked.ask(0);
        assert!(wait_for(&mut asked));
        assert!(over.recv().is_ok());
        drop(asked);
        assert_eq!(over.recv_timeout(Duration::from_secs(20)), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}
