//! Asks the capture for the middle of the picture now and then, and looks for
//! words that tell of a kill or a win (see `rewarp::auto_clip::words`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rewarp::auto_clip::words::{WordWatch, PARTS, WHOLE};
use rewarp::auto_clip::Highlight;
use rewarp::log;
use rewarp::read_text::built_in::{Grey, TextReader};
use rewarp::screenshot::copy::{FrameSender, ReadFrame};
use rewarp::screenshot::RawFrame;

use super::core::hold;

/// Where the capture loop sends the next picture.
pub(super) static WORDS_PENDING: Mutex<Option<FrameSender>> = Mutex::new(None);
/// Tells the capture loop to look there.
pub(super) static WORDS_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Messages stay up for two seconds and more, so none is missed.
const LOOK_EVERY: Duration = Duration::from_millis(600);
/// When there was no picture.
const TRY_AGAIN: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct ScreenWords {
    /// Made when first needed. The inner `None`: Windows cannot do it.
    reader: Option<Option<TextReader>>,
    waiting: Option<Receiver<ReadFrame>>,
    next: Option<Instant>,
    /// The small letters are read each time, the large ones, which stay
    /// longer, every other time.
    turn: usize,
    watch: WordWatch,
}

impl ScreenWords {
    /// Whether anything is held in memory.
    pub(super) fn is_idle(&self) -> bool {
        self.reader.is_none() && self.waiting.is_none()
    }

    /// What has newly appeared on the screen. Never waits for a new picture.
    pub(super) fn poll(&mut self, now_ms: u64) -> Vec<Highlight> {
        let Some(waiting) = &self.waiting else {
            if self.next.is_none_or(|next| Instant::now() >= next) {
                self.ask();
            }
            return Vec::new();
        };
        match waiting.try_recv() {
            Ok(read) => {
                self.waiting = None;
                self.next = Some(Instant::now() + LOOK_EVERY);
                let Some(frame) = read() else { return Vec::new() };
                let lines = self.read(&frame);
                self.watch.update(lines.iter().map(String::as_str), now_ms)
            }
            // A game that stands still gives no new pictures.
            Err(TryRecvError::Empty) => Vec::new(),
            Err(TryRecvError::Disconnected) => {
                self.waiting = None;
                self.next = Some(Instant::now() + TRY_AGAIN);
                Vec::new()
            }
        }
    }

    fn ask(&mut self) {
        let reader = self.reader.get_or_insert_with(|| {
            let reader = TextReader::new();
            if reader.is_none() {
                log::warn("auto_clip", "Windows has no text recognition for this language");
            }
            reader
        });
        if reader.is_none() {
            return;
        }
        let (tx, rx) = channel();
        *hold(&WORDS_PENDING) = Some(tx);
        WORDS_REQUESTED.store(true, Ordering::Release);
        self.waiting = Some(rx);
    }

    fn read(&mut self, frame: &RawFrame) -> Vec<String> {
        let Some(Some(reader)) = &self.reader else { return Vec::new() };
        self.turn += 1;
        let parts = if self.turn.is_multiple_of(2) { &PARTS[..] } else { &PARTS[..1] };
        let mut lines = Vec::new();
        for (part, height) in parts {
            let Some(picture) = Grey::of(frame, WHOLE, *part, *height) else { continue };
            match reader.read(&picture) {
                Ok(found) => lines.extend(found),
                Err(e) => log::warn_once("auto_clip", &format!("text not read: {e}")),
            }
        }
        lines
    }
}

impl Drop for ScreenWords {
    fn drop(&mut self) {
        WORDS_REQUESTED.store(false, Ordering::Release);
        *hold(&WORDS_PENDING) = None;
    }
}
