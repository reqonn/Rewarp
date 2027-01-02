//! What the recorder tells the window about itself, in groups by topic.

use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::capture::PcHardware;
use crate::config::AppConfig;
use crate::library::{SavedClip, StorageWarning};
use crate::win32::unix_time;

/// Everything the window shows about the recorder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecorderState {
    pub recorder: AboutRecorder,
    pub capture: CaptureState,
    pub recording: RecordingState,
    pub library: LibraryState,
    pub sound: SoundState,
    pub news: News,
    pub hardware: PcHardware,
    pub config: AppConfig,
}

/// The program itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AboutRecorder {
    pub version: String,
    /// Another number means it was started anew.
    pub pid: u32,
    pub ram_mb: f32,
    /// Hotkeys that belong to another program.
    pub taken_keys: Vec<String>,
    /// Newest first.
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub message: String,
    pub unix_secs: i64,
}

/// What is being captured for clips.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CaptureState {
    /// Instant replay is switched on.
    pub wanted: bool,
    /// Pictures are really coming in.
    pub running: bool,
    pub game: Option<String>,
    /// What the user chose by hand instead of a game.
    pub source: Option<String>,
    /// The game to prefer while several run.
    pub preferred: Option<String>,
    pub games: Vec<String>,
    /// A game is open that was in front, also while the desktop is recorded.
    #[serde(default)]
    pub playing: bool,
    /// Memory in use for the last seconds.
    pub held_bytes: usize,
    /// Nothing has come for a while although something should.
    #[serde(default)]
    pub trouble: Option<CaptureTrouble>,
}

/// Why nothing is captured although it should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureTrouble {
    /// The graphics card cannot be used now, or has no encoder to spare.
    NoEncoder,
    /// Nothing comes from the game or the screen.
    NoPicture,
    /// The game keeps its window out of all recordings.
    Forbidden,
}

impl CaptureTrouble {
    pub const ALL: [Self; 3] = [Self::NoEncoder, Self::NoPicture, Self::Forbidden];
    /// What to call any of them, in English.
    pub const TITLE: &'static str = "Capture isn't working";

    /// In English, and short enough for a card.
    pub fn why(self) -> &'static str {
        match self {
            Self::NoEncoder => "The graphics card is not ready",
            Self::NoPicture => "There is no picture to record",
            Self::Forbidden => "This game doesn't allow it",
        }
    }
}

/// A recording from start to stop.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecordingState {
    pub on: bool,
    pub secs: u64,
    /// When it began, in Unix seconds. 0 if that is not known, as of an older
    /// recorder.
    #[serde(default)]
    pub since: i64,
    /// Seconds left until it starts.
    pub countdown: u32,
    pub target: Option<String>,
}

impl RecordingState {
    /// How long it goes on at `now`, in seconds. Newer than `secs`, which is as
    /// old as the last answer of the recorder.
    pub fn secs_at(&self, now: i64) -> u64 {
        if self.on && self.since > 0 { now.saturating_sub(self.since).max(0) as u64 } else { self.secs }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryState {
    /// Goes up whenever the lists change.
    pub rev: u64,
    /// The lists were left out because the asker already has this version.
    pub omitted: bool,
    pub clips: Vec<SavedClip>,
    pub trash: Vec<SavedClip>,
    pub used_bytes: u64,
    /// Not in the answer of a recorder from before 2.5.4.
    #[serde(default)]
    pub warning: Option<StorageWarning>,
    /// The clip that "Undo" brings back.
    pub undo: Option<i64>,
    pub backed_up_at: i64,
    pub backups_rev: u32,
}

impl LibraryState {
    /// The clip with this number, if it is not in the Trash.
    pub fn clip(&self, id: i64) -> Option<&SavedClip> {
        by_number(&self.clips, id)
    }

    /// The same of those in the Trash.
    pub fn trashed(&self, id: i64) -> Option<&SavedClip> {
        by_number(&self.trash, id)
    }
}

fn by_number(clips: &[SavedClip], id: i64) -> Option<&SavedClip> {
    clips.iter().find(|clip| clip.id == id)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SoundState {
    pub outputs: Vec<String>,
    pub inputs: Vec<String>,
    /// Programs that make sound right now.
    pub playing: Vec<String>,
}

/// Counters that go up when something happened.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct News {
    pub clips_saved: u64,
    /// The window is to close because a game started.
    pub close_window: u64,
    pub screenshot: Option<String>,
    #[serde(default)]
    pub show_clip: Option<ShowClip>,
}

/// A clip that was asked for outside of the window, by a click on its card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowClip {
    pub id: i64,
    /// When, in Unix seconds.
    asked_at: i64,
    /// Another one for each time.
    pub nth: u32,
}

impl ShowClip {
    /// So long the window may need to start. After that it means nothing any more.
    const FRESH_SECS: i64 = 20;

    pub fn now(id: i64) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self { id, asked_at: unix_time(), nth: NEXT.fetch_add(1, Ordering::Relaxed) }
    }

    pub fn is_fresh(&self) -> bool {
        (0..Self::FRESH_SECS).contains(&unix_time().saturating_sub(self.asked_at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_a_card_counts_for_a_while() {
        let (first, second) = (ShowClip::now(1), ShowClip::now(1));
        assert!(first.is_fresh() && first.nth != second.nth);
        assert!(!ShowClip { asked_at: first.asked_at - ShowClip::FRESH_SECS, ..first }.is_fresh());
        assert!(!ShowClip { asked_at: first.asked_at + 60, ..first }.is_fresh(), "the clock was set back");
    }
}
