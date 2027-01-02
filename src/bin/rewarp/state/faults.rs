//! Why clips cannot be opened that the recorder could not read. A thread of its own looks at
//! their files, as a drive may have to wake up first.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::library::SavedClip;
use rewarp::player::{find_fault, Fault};

use super::{RewarpUiState, Waker};

/// A drive is plugged in, another program is done: what can pass by itself is looked at again.
pub const LOOK_AGAIN: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Faults {
    /// By the path of the file.
    known: HashMap<String, Known>,
    looker: Option<Looker>,
}

struct Known {
    /// How large the file was.
    bytes: u64,
    asked: Instant,
    fault: Option<Fault>,
}

/// The thread. It ends with the window.
struct Looker {
    ask: Sender<String>,
    answers: Receiver<(String, Fault)>,
}

impl Looker {
    fn start(waker: Waker) -> Self {
        let (ask, asked) = channel::<String>();
        let (answer, answers) = channel();
        thread::spawn(move || {
            for file in asked {
                let fault = find_fault(Path::new(&file));
                if answer.send((file, fault)).is_err() {
                    break;
                }
                waker.wake();
            }
        });
        Self { ask, answers }
    }
}

fn can_pass(fault: Fault) -> bool {
    matches!(fault, Fault::Gone | Fault::NoDrive | Fault::InCloud | Fault::InUse | Fault::Growing)
}

impl RewarpUiState {
    /// What is wrong with a clip that could not be read. `None` until its file was looked at.
    pub fn fault_of(&mut self, clip: &SavedClip) -> Option<Fault> {
        let Faults { known, looker } = &mut self.faults;
        let looker = looker.get_or_insert_with(|| Looker::start(self.waker.clone()));
        for (file, fault) in looker.answers.try_iter() {
            if let Some(known) = known.get_mut(&file) {
                known.fault = Some(fault);
            }
        }
        let now = Instant::now();
        if let Some(known) = known.get(&clip.file).filter(|known| known.bytes == clip.bytes) {
            let is_old = now.duration_since(known.asked) >= LOOK_AGAIN;
            if !known.fault.is_some_and(|fault| can_pass(fault) && is_old) {
                return known.fault;
            }
        }
        // The last answer stays until the new one is there.
        let fault = known.get(&clip.file).and_then(|known| known.fault);
        known.insert(clip.file.clone(), Known { bytes: clip.bytes, asked: now, fault });
        let _ = looker.ask.send(clip.file.clone());
        fault
    }

    /// Whether a clip that could not be opened can be tried again by itself, as what was wrong
    /// with it has passed. Looks every ten seconds.
    pub fn has_passed(&mut self, clip: &SavedClip, fault: Fault) -> bool {
        let passed = can_pass(fault) && self.fault_of(clip).is_some_and(|now| !can_pass(now));
        if passed {
            // Should it fail again, that is not seen before the next look.
            let known = Known { bytes: clip.bytes, asked: Instant::now(), fault: Some(fault) };
            self.faults.known.insert(clip.file.clone(), known);
        }
        passed
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::clip;
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn a_clip_is_tried_again_when_its_file_is_back() {
        let dir = TestDir::new("fault-passes");
        let mut state = RewarpUiState::for_tests();
        let clip = SavedClip { file: dir.join("clip.mp4").to_string_lossy().into_owned(), ..clip(1, 1, 9.0) };
        let wait_for = |state: &mut RewarpUiState, what: &dyn Fn(&mut RewarpUiState) -> bool| {
            let start = Instant::now();
            while !what(state) {
                assert!(start.elapsed() < Duration::from_secs(30), "nobody looked");
                thread::sleep(Duration::from_millis(2));
            }
        };
        wait_for(&mut state, &|s| s.fault_of(&clip) == Some(Fault::Gone));
        assert!(!state.has_passed(&clip, Fault::Gone));
        std::fs::write(&clip.file, "something").unwrap();
        assert!(!state.has_passed(&clip, Fault::Gone), "not looked again yet");
        state.faults.known.get_mut(&clip.file).unwrap().asked -= LOOK_AGAIN;
        wait_for(&mut state, &|s| s.has_passed(&clip, Fault::Gone));
        assert!(!state.has_passed(&clip, Fault::Gone), "once, and then in ten seconds");
        assert!(!state.has_passed(&clip, Fault::Damaged));
    }
}
