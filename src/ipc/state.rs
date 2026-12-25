//! What the recorder tells the window about itself, in groups by topic.

use serde::{Deserialize, Serialize};

use crate::capture::HardwareInfo;
use crate::config::AppConfig;
use crate::library::{ClipRecord, StorageWarning};

/// Everything the window shows about the recorder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecorderState {
    pub recorder: AboutRecorder,
    pub capture: CaptureState,
    pub recording: RecordingState,
    pub library: LibraryState,
    pub sound: SoundState,
    pub news: News,
    pub hardware: HardwareInfo,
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
    /// Memory in use for the last seconds.
    pub held_bytes: usize,
}

/// A recording from start to stop.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecordingState {
    pub on: bool,
    pub secs: u64,
    /// Seconds left until it starts.
    pub countdown: u32,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryState {
    /// Goes up whenever the lists change.
    pub rev: u64,
    /// The lists were left out because the asker already has this version.
    pub omitted: bool,
    pub clips: Vec<ClipRecord>,
    pub trash: Vec<ClipRecord>,
    pub used_bytes: u64,
    /// Not in the answer of a recorder from before 2.5.4.
    #[serde(default)]
    pub warning: Option<StorageWarning>,
    /// The clip that "Undo" brings back.
    pub undo: Option<i64>,
    pub backed_up_at: i64,
    pub backups_rev: u32,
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
}

/// The little that is read from the answer of a recorder from before 2.2, to
/// close it for the new one at a good moment.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FormerState {
    recording_active: bool,
    replay_on: bool,
    ring_buffer_bytes: u64,
}

impl RecorderState {
    /// Whether closing it now would lose footage.
    pub fn is_busy(&self) -> bool {
        self.recording.on || (self.config.replay.on && self.capture.held_bytes > 0)
    }
}

impl FormerState {
    pub fn is_busy(&self) -> bool {
        self.recording_active || (self.replay_on && self.ring_buffer_bytes > 0)
    }
}
