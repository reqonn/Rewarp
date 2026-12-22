//! What the window (`rewarp.exe`) and the recorder (`rewarp-recorder.exe`) say
//! to each other. The pipe itself is in `pipe`.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capture::HardwareInfo;
use crate::config::AppConfig;
use crate::library::{ClipRecord, ExternalClipSource};

#[cfg(test)]
mod live;
mod pipe;
mod start;

pub use pipe::run_pipe_server;
pub use start::{ensure_daemon_running, is_recorder_running};

/// The program that records, without a window.
pub const RECORDER_EXE: &str = "rewarp-recorder.exe";

/// The pipe the recorder listens on.
pub fn pipe_name() -> &'static str {
    if crate::scripted::alone() {
        r"\\.\pipe\RewarpTestRecorder"
    } else {
        r"\\.\pipe\RewarpCaptureDaemonPipe"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonEvent {
    pub message: String,
    pub unix_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSnapshot {
    /// Version of the clip and Trash lists; bumps whenever either changes.
    #[serde(default)]
    pub clips_rev: u64,
    /// True when `clips` and `trashed_clips` were left out (unchanged since
    /// the version the UI asked about).
    #[serde(default)]
    pub clips_omitted: bool,
    pub config: AppConfig,
    pub hardware: HardwareInfo,
    pub replay_on: bool,
    pub capture_active: bool,
    pub active_game: Option<String>,
    pub manual_source: Option<String>,
    pub ring_buffer_bytes: usize,
    pub clips: Vec<ClipRecord>,
    pub used_storage_bytes: u64,
    pub audio_outputs: Vec<String>,
    pub audio_inputs: Vec<String>,
    pub recent_events: Vec<DaemonEvent>,
    pub pending_undo_clip_id: Option<i64>,
    pub daemon_ram_mb: f32,
    #[serde(default)]
    pub clip_flash_counter: u64,
    #[serde(default)]
    pub auto_close_ui_counter: u64,
    #[serde(default)]
    pub daemon_pid: u32,
    #[serde(default)]
    pub daemon_version: String,
    #[serde(default)]
    pub recording_active: bool,
    #[serde(default)]
    pub recording_elapsed_secs: u64,
    /// Seconds left before a recording starts (0: no countdown running).
    #[serde(default)]
    pub recording_countdown: u32,
    #[serde(default)]
    pub recording_target_name: Option<String>,
    #[serde(default)]
    pub active_audio_apps: Vec<String>,
    /// Clips in the Trash (deleted, kept for 30 days), newest deletion first.
    #[serde(default)]
    pub trashed_clips: Vec<ClipRecord>,
    /// Hotkeys that another program already holds.
    #[serde(default)]
    pub taken_hotkeys: Vec<String>,
    /// Full path of the most recent screenshot saved this session.
    #[serde(default)]
    pub last_screenshot_path: Option<String>,
    /// Games that have a window open right now (display names, refreshed
    /// every ~2 s by the daemon).
    #[serde(default)]
    pub running_games: Vec<String>,
    /// Game pinned for capture; `None` follows the game in the foreground.
    #[serde(default)]
    pub preferred_game: Option<String>,
    /// When the last automatic backup was written (unix seconds, 0 = never).
    #[serde(default)]
    pub last_backup_unix: i64,
    /// Goes up with every backup, so the list in the settings is read again.
    #[serde(default)]
    pub backups_rev: u32,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "payload")]
pub enum IpcRequest {
    GetSnapshot,
    /// Like GetSnapshot, but the clip and Trash lists are left out when they
    /// have not changed since `clips_rev` (the UI already has them).
    GetSnapshotSince(u64),
    SetReplay(bool),
    SetMicEnabled(bool),
    SetCaptureSource(Option<String>),
    ToggleRecording,
    UpdateConfig(AppConfig),
    ToggleFavorite { id: i64 },
    RenameClip { id: i64, title: String },
    SetCollection { id: i64, collection: Option<String> },
    DeleteClip { id: i64 },
    UndoDelete { id: i64 },
    /// Permanently delete one clip that is in the Trash.
    DeleteForever { id: i64 },
    /// Permanently delete everything in the Trash.
    EmptyTrash,
    TrimClip(TrimEdit),
    /// A video the editor made from a clip: it joins the library. An empty
    /// title means the clip is named after its source.
    AddEdited { path: String, source_id: i64, title: String },
    /// Clips folder chosen by the UI (the picker runs in the UI so it is owned by its window).
    SetClipsFolder { path: String },
    ScanExternalClips,
    ReprobeEncoder,
    ImportExternalClips { folders: Vec<String>, move_files: bool },
    /// Pin a game for capture even when another game is in front; `None`
    /// goes back to following the foreground game.
    SetPreferredGame(Option<String>),
    /// Write a library backup now (into the clips folder).
    BackupNow,
    /// Restore names, folders and favourites from a backup file. With
    /// `real_folders`, clips are also moved back into real folders.
    RestoreBackup { path: String, real_folders: bool },
    ShutdownDaemon,
}

/// The quick edit of the viewer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrimEdit {
    pub id: i64,
    pub start_secs: f32,
    pub end_secs: f32,
    /// Replace the clip instead of making a new one.
    pub overwrite: bool,
    pub muted_audio_tracks: Vec<usize>,
    pub cut_ranges: Vec<(f32, f32)>,
    pub audio_mute_ranges: Vec<(usize, f32, f32)>,
    pub track_volumes: Vec<(usize, f32)>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub snapshot: Option<DaemonSnapshot>,
    #[serde(default)]
    pub external_sources: Option<Vec<ExternalClipSource>>,
}

impl IpcResponse {
    pub fn ok_snapshot(snapshot: DaemonSnapshot, message: Option<String>) -> Self {
        Self { ok: true, message, snapshot: Some(snapshot), external_sources: None }
    }

    pub fn ok(message: &str) -> Self {
        Self { ok: true, message: Some(message.to_owned()), ..Self::default() }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self { message: Some(message.into()), ..Self::default() }
    }
}

impl IpcRequest {
    /// Asks for the state, and changes nothing.
    pub fn is_question(&self) -> bool {
        matches!(self, Self::GetSnapshot | Self::GetSnapshotSince(_))
    }

    /// How long the answer may take. Longer than it ever should: giving up
    /// means the recorder counts as gone.
    fn patience(&self) -> Duration {
        Duration::from_secs(match self {
            Self::TrimClip(_) => 180,
            // These look through folders that can be large, or copy files.
            Self::ImportExternalClips { .. }
            | Self::ScanExternalClips
            | Self::SetClipsFolder { .. }
            | Self::RestoreBackup { .. }
            | Self::AddEdited { .. }
            | Self::EmptyTrash => 60,
            Self::ReprobeEncoder | Self::UpdateConfig(_) | Self::BackupNow => 15,
            _ => 3,
        })
    }
}

/// Asks the recorder something and waits for the answer.
pub fn send_request(request: &IpcRequest) -> Result<IpcResponse, String> {
    pipe::ask(pipe_name(), request, request.patience())
}

/// The same, for the recorder of when this app was called Rewind.
pub fn send_request_to_old(request: &IpcRequest) -> Result<IpcResponse, String> {
    pipe::ask(crate::old_name::PIPE_NAME, request, request.patience())
}

/// The state right now, for a window that opens. `None` when the recorder does
/// not answer at once.
pub fn current_snapshot() -> Option<DaemonSnapshot> {
    let answer = pipe::ask(pipe_name(), &IpcRequest::GetSnapshot, Duration::from_secs(1)).ok()?;
    answer.snapshot.filter(|_| answer.ok)
}
