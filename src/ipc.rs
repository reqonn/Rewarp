//! What the window, the installer and the recorder say to each other over the
//! named pipe: one line of JSON each way.
//!
//! The installer may be older or newer than the recorder it talks to, so
//! `State` and `Quit` must keep their exact wire form.

mod pipe;
mod start;
mod state;

#[cfg(test)]
mod live;

pub use pipe::run_pipe_server;
pub use start::{ensure_daemon_running, is_recorder_running, recorder_mutex};
pub use state::*;

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::AppConfig;
use crate::library::ExternalClipSource;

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

/// Something the window or the installer wants from the recorder.
// `Settings` is far bigger than the rest, but a request lives only for the
// moment between reading and answering it.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "payload")]
pub enum Request {
    // These two are also said to, and by, other versions.
    #[serde(rename = "GetSnapshot")]
    State,
    #[serde(rename = "ShutdownDaemon")]
    Quit,
    /// The state without the clip lists if they are still at this version.
    StateSince(u64),

    Settings(AppConfig),
    MeasureEncoder,
    Replay(bool),
    Microphone(bool),
    /// Saves a clip, like the key does.
    SaveClip,
    /// Starts or stops a recording.
    Record,
    /// Opens the bar for screenshots, like the key does.
    Screenshot,
    /// What to capture instead of a game; `None` goes back to games.
    Source(Option<String>),
    /// The game to prefer while several run.
    PinGame(Option<String>),

    Clip { id: i64, change: ClipChange },
    /// The same change to many clips, answered once.
    Clips { ids: Vec<i64>, change: ClipChange },
    SaveEdit(TrimEdit),
    AddEdited { path: String, source_id: i64, title: String },
    EmptyTrash,

    MoveLibrary { to: String },
    FindOtherClips,
    Import { folders: Vec<String>, move_files: bool },
    BackUp,
    Restore { path: String, real_folders: bool },
}

/// What can happen to a single clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipChange {
    /// Makes it a favorite, or no longer one.
    Star,
    Title(String),
    Folder(Option<String>),
    ToTrash,
    OutOfTrash,
    DeleteForever,
}

impl Request {
    /// True for requests that change nothing, so they may be asked again.
    pub fn is_question(&self) -> bool {
        matches!(self, Self::State | Self::StateSince(_))
    }

    /// How long the asker waits before giving up.
    fn patience(&self) -> Duration {
        const EDIT: u64 = 180;
        const MANY_FILES: u64 = 60;
        const SOME_WORK: u64 = 15;
        const AT_ONCE: u64 = 3;
        Duration::from_secs(match self {
            Self::SaveEdit(_) => EDIT,
            Self::Import { .. } | Self::FindOtherClips | Self::MoveLibrary { .. } => MANY_FILES,
            Self::Restore { .. } | Self::AddEdited { .. } | Self::EmptyTrash | Self::Clips { .. } => MANY_FILES,
            Self::MeasureEncoder | Self::Settings(_) | Self::BackUp => SOME_WORK,
            _ => AT_ONCE,
        })
    }
}

/// What the recorder says to a request. Other versions rely on `ok` and
/// `message`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Reply {
    pub ok: bool,
    pub message: Option<String>,
    pub state: Option<RecorderState>,
    /// Clips of other programs, when asked for.
    pub found: Option<Vec<ExternalClipSource>>,
    /// Only read: how a recorder from before 2.2 describes itself.
    #[serde(rename = "snapshot", skip_serializing)]
    pub former: Option<FormerState>,
}

impl Reply {
    pub fn with_state(state: RecorderState, message: Option<String>) -> Self {
        Self { ok: true, message, state: Some(state), ..Self::default() }
    }

    pub fn ok(message: &str) -> Self {
        Self { ok: true, message: Some(message.to_owned()), ..Self::default() }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self { message: Some(message.into()), ..Self::default() }
    }
}

pub fn send_request(request: &Request) -> Result<Reply, String> {
    pipe::ask(pipe_name(), request, request.patience())
}

/// Talks to a recorder from before the app was renamed.
pub fn send_request_to_old(request: &Request) -> Result<Reply, String> {
    pipe::ask(crate::old_name::PIPE_NAME, request, request.patience())
}

/// Gives the recorder the settings while the window closes. It saves them.
pub fn hand_over_settings(settings: AppConfig) -> bool {
    let request = Request::Settings(settings);
    pipe::ask(pipe_name(), &request, Duration::from_secs(2)).is_ok_and(|answer| answer.ok)
}

/// The recorder's state, or `None` if it does not answer within a second.
pub fn current_state() -> Option<RecorderState> {
    let answer = pipe::ask(pipe_name(), &Request::State, Duration::from_secs(1)).ok()?;
    answer.state.filter(|_| answer.ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(request: &Request) -> String {
        serde_json::to_string(request).unwrap()
    }

    #[test]
    fn what_other_versions_say_keeps_its_wire_form() {
        assert_eq!(json(&Request::State), r#"{"cmd":"GetSnapshot"}"#);
        assert_eq!(json(&Request::Quit), r#"{"cmd":"ShutdownDaemon"}"#);
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"NotYetInvented"}"#).is_err());
        let there_and_back = json(&Request::Clip { id: 4, change: ClipChange::Title("a".into()) });
        assert_eq!(json(&serde_json::from_str(&there_and_back).unwrap()), there_and_back);
    }

    #[test]
    fn the_answer_of_an_older_recorder_can_be_read() {
        let read: Reply = serde_json::from_str(r#"{"ok":true,"message":"hi","snapshot":null}"#).unwrap();
        assert!(read.ok && read.state.is_none() && read.former.is_none());
        assert_eq!(read.message.as_deref(), Some("hi"));
        let old = |recording| {
            format!(r#"{{"ok":true,"message":null,"snapshot":{{"daemon_version":"2.1.2","clips":[1],"replay_on":true,"ring_buffer_bytes":0,"recording_active":{recording}}}}}"#)
        };
        for recording in [true, false] {
            let read: Reply = serde_json::from_str(&old(recording)).unwrap();
            assert_eq!(read.former.unwrap().is_busy(), recording);
        }
        // And it finds nothing strange in ours.
        let ours = serde_json::to_value(Reply::with_state(RecorderState::default(), None)).unwrap();
        assert!(ours["ok"] == true && ours.get("snapshot").is_none());
    }

    #[test]
    fn answers_say_whether_it_worked() {
        assert!(Reply::ok("done").ok);
        let failed = Reply::err("no");
        assert!(!failed.ok && failed.state.is_none());
        assert_eq!(failed.message.as_deref(), Some("no"));
    }

    #[test]
    fn only_snapshots_are_questions() {
        assert!(Request::State.is_question());
        assert!(Request::StateSince(3).is_question());
        assert!(!Request::Record.is_question());
    }

    #[test]
    fn slow_requests_get_more_time() {
        assert_eq!(Request::EmptyTrash.patience().as_secs(), 60);
        assert_eq!(Request::BackUp.patience().as_secs(), 15);
        assert_eq!(Request::State.patience().as_secs(), 3);
    }
}
