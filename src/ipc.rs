//! What the window, the installer and the recorder say to each other over the
//! named pipe: one line of JSON each way.
//!
//! The installer may be older or newer than the recorder it talks to, so
//! `GetSnapshot` and `ShutdownDaemon` must keep their exact wire form.

mod pipe;
mod start;

#[cfg(test)]
mod live;

pub use pipe::run_pipe_server;
pub use start::{ensure_daemon_running, is_recorder_running};

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capture::HardwareInfo;
use crate::config::AppConfig;
use crate::library::{ClipRecord, ExternalClipSource};

pub const RECORDER_EXE: &str = "rewarp-recorder.exe";

const LIVE_PIPE: &str = r"\\.\pipe\RewarpCaptureDaemonPipe";
const DEV_PIPE: &str = r"\\.\pipe\RewarpCaptureDaemonPipe-Dev";

/// The pipe of the installed recorder, or a separate one for a scripted run
/// so that it never talks to the user's own recorder.
pub fn pipe_name() -> &'static str {
    if crate::scripted::alone() {
        DEV_PIPE
    } else {
        LIVE_PIPE
    }
}

/// A line in the window's event list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonEvent {
    pub message: String,
    pub unix_secs: i64,
}

/// Everything the window shows about the recorder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSnapshot {
    /// Goes up whenever the clip lists change.
    #[serde(default)]
    pub clips_rev: u64,
    /// The lists were left out because the asker already has this version.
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
    #[serde(default)]
    pub recording_countdown: u32,
    #[serde(default)]
    pub recording_target_name: Option<String>,
    #[serde(default)]
    pub active_audio_apps: Vec<String>,
    #[serde(default)]
    pub trashed_clips: Vec<ClipRecord>,
    #[serde(default)]
    pub taken_hotkeys: Vec<String>,
    #[serde(default)]
    pub last_screenshot_path: Option<String>,
    #[serde(default)]
    pub running_games: Vec<String>,
    #[serde(default)]
    pub preferred_game: Option<String>,
    #[serde(default)]
    pub last_backup_unix: i64,
    #[serde(default)]
    pub backups_rev: u32,
}

/// The changes the clip editor wants made to a clip. Times are in seconds,
/// audio tracks are counted from 0.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrimEdit {
    pub id: i64,
    pub start_secs: f32,
    pub end_secs: f32,
    pub overwrite: bool,
    pub muted_audio_tracks: Vec<usize>,
    pub cut_ranges: Vec<(f32, f32)>,
    /// (track, from, to)
    pub audio_mute_ranges: Vec<(usize, f32, f32)>,
    /// (track, volume)
    pub track_volumes: Vec<(usize, f32)>,
}

// `UpdateConfig` is far bigger than the rest, but a request lives only for the
// moment between reading and answering it.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "payload")]
pub enum IpcRequest {
    GetSnapshot,
    /// The clip version the asker already has.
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
    DeleteForever { id: i64 },
    EmptyTrash,
    TrimClip(TrimEdit),
    AddEdited { path: String, source_id: i64, title: String },
    SetClipsFolder { path: String },
    ScanExternalClips,
    ReprobeEncoder,
    ImportExternalClips { folders: Vec<String>, move_files: bool },
    SetPreferredGame(Option<String>),
    BackupNow,
    RestoreBackup { path: String, real_folders: bool },
    ShutdownDaemon,
}

impl IpcRequest {
    /// True for requests that change nothing, so they may be asked again.
    pub fn is_question(&self) -> bool {
        matches!(self, Self::GetSnapshot | Self::GetSnapshotSince(_))
    }

    /// How long the asker waits before giving up.
    fn patience(&self) -> Duration {
        Duration::from_secs(match self {
            Self::TrimClip(_) => 180,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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

pub fn send_request(request: &IpcRequest) -> Result<IpcResponse, String> {
    pipe::ask(pipe_name(), request, request.patience())
}

/// Talks to a recorder from before the app was renamed.
pub fn send_request_to_old(request: &IpcRequest) -> Result<IpcResponse, String> {
    pipe::ask(crate::old_name::PIPE_NAME, request, request.patience())
}

/// Gives the recorder the settings while the window closes. It saves them.
pub fn hand_over_settings(settings: AppConfig) -> bool {
    let request = IpcRequest::UpdateConfig(settings);
    pipe::ask(pipe_name(), &request, Duration::from_secs(2)).is_ok_and(|answer| answer.ok)
}

/// The recorder's state, or `None` if it does not answer within a second.
pub fn current_snapshot() -> Option<DaemonSnapshot> {
    let answer = pipe::ask(pipe_name(), &IpcRequest::GetSnapshot, Duration::from_secs(1)).ok()?;
    answer.snapshot.filter(|_| answer.ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(request: &IpcRequest) -> String {
        serde_json::to_string(request).unwrap()
    }

    #[test]
    fn requests_keep_their_wire_form() {
        assert_eq!(json(&IpcRequest::SetReplay(true)), r#"{"cmd":"SetReplay","payload":true}"#);
        assert_eq!(json(&IpcRequest::GetSnapshot), r#"{"cmd":"GetSnapshot"}"#);
        assert_eq!(json(&IpcRequest::ShutdownDaemon), r#"{"cmd":"ShutdownDaemon"}"#);
        assert_eq!(
            json(&IpcRequest::RenameClip { id: 4, title: "a".into() }),
            r#"{"cmd":"RenameClip","payload":{"id":4,"title":"a"}}"#
        );
        let read: IpcRequest = serde_json::from_str(r#"{"cmd":"ToggleRecording"}"#).unwrap();
        assert!(matches!(read, IpcRequest::ToggleRecording));
        assert!(serde_json::from_str::<IpcRequest>(r#"{"cmd":"NotYetInvented"}"#).is_err());
    }

    #[test]
    fn an_answer_without_external_sources_can_be_read() {
        let read: IpcResponse =
            serde_json::from_str(r#"{"ok":true,"message":"hi","snapshot":null}"#).unwrap();
        assert!(read.ok && read.external_sources.is_none());
        assert_eq!(read.message.as_deref(), Some("hi"));
    }

    #[test]
    fn answers_say_whether_it_worked() {
        assert!(IpcResponse::ok("done").ok);
        let failed = IpcResponse::err("no");
        assert!(!failed.ok && failed.snapshot.is_none());
        assert_eq!(failed.message.as_deref(), Some("no"));
    }

    #[test]
    fn only_snapshots_are_questions() {
        assert!(IpcRequest::GetSnapshot.is_question());
        assert!(IpcRequest::GetSnapshotSince(3).is_question());
        assert!(!IpcRequest::ToggleRecording.is_question());
    }

    #[test]
    fn slow_requests_get_more_time() {
        assert_eq!(IpcRequest::EmptyTrash.patience().as_secs(), 60);
        assert_eq!(IpcRequest::BackupNow.patience().as_secs(), 15);
        assert_eq!(IpcRequest::GetSnapshot.patience().as_secs(), 3);
    }
}
