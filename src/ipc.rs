//! What the window and the recorder say to each other over the named pipe: one
//! line of JSON each way.

mod pipe;
mod start;
mod state;

#[cfg(test)]
mod live;

pub use pipe::answer_pipe;
pub use start::{is_recorder_running, is_setup_open, keep_recorder_running, recorder_mutex, why_no_recorder, NoRecorder};
pub use state::*;

use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

use crate::config::{AppConfig, Smoothness, WindowSettings};
use crate::library::FoundFolder;

pub const RECORDER_EXE: &str = "rewarp-recorder.exe";

/// The pipe of the recorder in this Windows session. Names of pipes count for
/// the whole PC, and two people can be signed in at once. A scripted run has a
/// pipe of its own, so that it never talks to the user's own recorder.
pub fn pipe_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut session = 0;
        // SAFETY: only writes the number.
        if let Err(e) = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } {
            crate::log::warn("ipc", &format!("Windows does not tell the session: {e}"));
        }
        let dev = if crate::scripted::alone() { "-Dev" } else { "" };
        format!(r"\\.\pipe\RewarpCaptureDaemonPipe-{session}{dev}")
    })
}

/// The changes the clip editor wants made to a clip. Times are in seconds,
/// audio tracks are counted from 0.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrimEdit {
    pub id: i64,
    pub starts_at: f32,
    pub ends_at: f32,
    pub overwrite: bool,
    pub silent_tracks: Vec<usize>,
    pub cuts: Vec<(f32, f32)>,
    /// (track, from, to)
    pub silences: Vec<(usize, f32, f32)>,
    /// (track, volume)
    pub volumes: Vec<(usize, f32)>,
    /// How much smoother it is to look, if that was chosen for this clip.
    #[serde(default)]
    pub smoothness: Option<Smoothness>,
    /// The smoother pictures. The window makes them, the recorder puts them in.
    #[serde(default)]
    pub pictures: Option<MadePictures>,
}

/// A video with the pictures of what is kept of a clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MadePictures {
    /// The window removes it when the recorder has answered.
    pub path: String,
    /// What [`crate::clip_tag::content_mark`] gave for the clip then.
    pub made_from: u64,
}

/// Something the window wants from the recorder.
// `Settings` is far bigger than the rest, but a request lives only for the
// moment between reading and answering it.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Request {
    State,
    /// The state without the clip lists if they are still at this version.
    StateSince(u64),

    Settings(AppConfig),
    /// How the window is now. It is only saved.
    Window(WindowSettings),
    Replay(bool),
    Microphone(bool),
    /// Saves a clip, like the key does.
    SaveClip,
    /// Starts or stops a recording.
    Record,
    /// Opens the bar for screenshots, like the key does.
    Screenshot,
    /// The window of the snipping tool.
    SnippingTool,
    /// What to capture instead of a game; `None` goes back to games.
    Source(Option<String>),
    /// The window has opened this [`ShowClip`], so the next one need not.
    ClipShown(u32),
    /// The game to prefer while several run.
    PinGame(Option<String>),

    Clip { id: i64, change: ClipChange },
    /// The same change to many clips, answered once.
    Clips { ids: Vec<i64>, change: ClipChange },
    SaveEdit(TrimEdit),
    /// A file of the editor. The clips in it are `used`, and `smooth` is what
    /// becomes of [`crate::library::SavedClip::smooth`].
    AddEdited {
        path: String,
        source_id: i64,
        title: String,
        #[serde(default)]
        used: Vec<i64>,
        #[serde(default)]
        smooth: bool,
    },
    EmptyTrash,

    /// How many GB clips may take (0: no limit), and whether the oldest are
    /// deleted for it. `agreed`: those that go at once, as the user was told.
    Limit { gb: u32, delete_oldest: bool, agreed: Vec<i64> },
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

    /// Files have to be read or written for it, maybe a lot of them.
    pub fn takes_long(&self) -> bool {
        self.patience() > Duration::from_secs(Self::SOME_WORK)
    }

    /// What counts is the moment the user asked for it.
    pub fn is_for_now(&self) -> bool {
        let at_once = matches!(self, Self::SaveClip | Self::Screenshot | Self::SnippingTool);
        at_once || self.is_question() || self.sets_recording() && !matches!(self, Self::Settings(_))
    }

    /// Decides what is recorded from then on, so these have to come in the order
    /// they were asked for: no recording begins with a microphone that was
    /// switched off before.
    pub fn sets_recording(&self) -> bool {
        matches!(self, Self::Settings(_) | Self::Record | Self::Replay(_) | Self::Microphone(_) | Self::Source(_) | Self::PinGame(_))
    }

    const SOME_WORK: u64 = 15;

    /// How long the asker waits before giving up.
    fn patience(&self) -> Duration {
        const EDIT: u64 = 180;
        const MANY_FILES: u64 = 60;
        const SOME_WORK: u64 = Request::SOME_WORK;
        const AT_ONCE: u64 = 3;
        Duration::from_secs(match self {
            Self::SaveEdit(_) => EDIT,
            Self::Import { .. } | Self::FindOtherClips | Self::MoveLibrary { .. } => MANY_FILES,
            Self::Restore { .. } | Self::AddEdited { .. } | Self::EmptyTrash | Self::Clips { .. } => MANY_FILES,
            Self::Settings(_) | Self::Limit { .. } | Self::BackUp => SOME_WORK,
            _ => AT_ONCE,
        })
    }
}

/// What the recorder says to a request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Reply {
    pub ok: bool,
    pub message: Option<String>,
    pub state: Option<RecorderState>,
    /// Clips of other programs, when asked for.
    pub found: Option<Vec<FoundFolder>>,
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

/// Why there is no answer from the recorder.
#[derive(Debug, Clone)]
pub struct NoAnswer {
    pub why: String,
    /// The time was over, so it may still do what was asked.
    pub still_busy: bool,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

pub fn ask_and_wait(request: &Request) -> Result<Reply, NoAnswer> {
    pipe::ask(pipe_name(), request, request.patience())
}

/// Gives the recorder something while the window closes. It also does what takes
/// longer than this waits.
pub fn hand_over(request: &Request) -> bool {
    pipe::ask(pipe_name(), request, Duration::from_secs(2)).is_ok_and(|answer| answer.ok)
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
    fn a_request_comes_back_from_json() {
        assert_eq!(json(&Request::State), r#""State""#);
        assert!(serde_json::from_str::<Request>(r#""NotYetInvented""#).is_err());
        let there_and_back = json(&Request::Clip { id: 4, change: ClipChange::Title("a".into()) });
        assert_eq!(json(&serde_json::from_str(&there_and_back).unwrap()), there_and_back);
        // Without what was added later.
        let old = r#"{"AddEdited":{"path":"a","source_id":1,"title":""}}"#;
        assert!(matches!(serde_json::from_str(old).unwrap(), Request::AddEdited { used, smooth: false, .. } if used.is_empty()));
    }

    #[test]
    fn every_windows_session_has_a_pipe_of_its_own() {
        let name = pipe_name();
        let session = name.strip_prefix(r"\\.\pipe\RewarpCaptureDaemonPipe-").unwrap();
        // Programs of a person never run in 0.
        assert!(session.parse::<u32>().is_ok_and(|session| session > 0), "{name}");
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
        assert!(Request::EmptyTrash.takes_long() && !Request::BackUp.takes_long());
        assert!(Request::SaveClip.is_for_now() && Request::Microphone(false).is_for_now());
        assert!(!Request::Settings(AppConfig::default()).is_for_now() && !Request::EmptyTrash.is_for_now());
    }
}
