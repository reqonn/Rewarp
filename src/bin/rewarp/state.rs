//! What the window remembers: the last word of the recorder, what is on
//! screen, and the work going on in the background.
//!
//! The window thread must never wait. Everything slow runs on another thread
//! and hands its result over a channel, which `poll_background_ipc` empties
//! once per frame.

mod jobs;
mod making;
mod nav;
mod parts;
mod pictures;
mod player;
mod recorder;
#[cfg(test)]
mod tests;
mod uploads;
mod viewer;

use std::cmp::Ordering;
// `player.rs` takes `Path`, `thread`, `ColorImage` and `VideoDecoder` from here.
use std::path::Path;

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};

use egui::{ColorImage, TextureHandle};
use rewarp::config::{AppConfig, Hotkey};
use rewarp::ipc::{RecorderState, Request};
use rewarp::library::ClipRecord;
use rewarp::player::VideoDecoder;
use rewarp::updater::ReleaseInfo;

pub use parts::*;
pub use player::Player;
pub use uploads::{Mark as CloudMark, Uploads, UPLOADING};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavTab {
    Home,
    AllClips,
    Projects,
    Screenshots,
    Favorites,
    Settings,
}

impl RewarpUiState {
    /// What is open, for the log.
    pub fn place(&self) -> &'static str {
        if self.editor.is_some() {
            "editor"
        } else if self.photo.is_some() {
            "screenshot editor"
        } else if self.viewer.clip.is_some() {
            "clip"
        } else {
            self.browsing.page.as_str()
        }
    }
}

impl NavTab {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::AllClips => "all_clips",
            Self::Projects => "projects",
            Self::Screenshots => "screenshots",
            Self::Favorites => "favorites",
            Self::Settings => "settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Newest,
    Oldest,
    Longest,
}

impl SortOrder {
    pub const ALL: [SortOrder; 3] = [Self::Newest, Self::Oldest, Self::Longest];

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Longest => "Longest",
        }
    }

    pub fn compare(self, a: &ClipRecord, b: &ClipRecord) -> Ordering {
        // The id settles equal dates, so the order never jumps between frames.
        let newest = || (b.made_at, b.id).cmp(&(a.made_at, a.id));
        match self {
            Self::Newest => newest(),
            Self::Oldest => newest().reverse(),
            Self::Longest => b
                .secs
                .total_cmp(&a.secs)
                .then_with(newest),
        }
    }
}

/// The `Debug` names are matched against a developer switch: do not rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    Capture,
    Clipping,
    Screenshots,
    Audio,
    Hotkeys,
    Games,
    Storage,
    Cloud,
    General,
    Appearance,
    About,
}

impl SettingsCategory {
    pub const ALL: [Self; 11] = [
        Self::Capture,
        Self::Clipping,
        Self::Screenshots,
        Self::Audio,
        Self::Hotkeys,
        Self::Games,
        Self::Storage,
        Self::Cloud,
        Self::General,
        Self::Appearance,
        Self::About,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading(ReleaseInfo),
    Error(ReleaseInfo, String),
    CheckFailed(String),
}

/// Lets background threads wake the sleeping window. It knows the window only
/// from the first frame on; until then there is nothing to wake.
#[derive(Clone, Default)]
struct Waker(Arc<OnceLock<egui::Context>>);

impl Waker {
    fn attach(&self, ctx: &egui::Context) {
        self.0.get_or_init(|| ctx.clone());
    }

    fn wake(&self) {
        if let Some(ctx) = self.0.get() {
            ctx.request_repaint();
        }
    }
}

pub const TAKEN_BY_WINDOWS: &str = "Windows uses this shortcut. Choose another one.";

/// Everything the window knows. `parts` says what is in the parts.
pub struct RewarpUiState {
    /// The last word of the recorder, with what the user changed since.
    pub snapshot: RecorderState,
    pub link: Link,
    /// Goes up when the clip or Trash list changes, so lists can be cached.
    pub clips_rev: u64,

    pub frame: Frame,
    pub browsing: Browsing,
    pub marked: Marked,
    pub pages: crate::ui::pages::PagesState,
    pub viewer: Viewer,
    pub player: Player,
    pub editor: Option<Box<crate::ui::editor::Editor>>,
    pub photo: Option<Box<crate::ui::photo::PhotoEditor>>,
    /// It was left with its Back button.
    pub photo_back: bool,
    /// This window is for one screenshot, see `connect_and_init`.
    pub only_photo: bool,
    pub editor_save: Option<crate::ui::editor::SaveJob>,
    pub rename: RenameDialog,
    pub settings: SettingsPage,
    pub first_run: FirstRun,
    pub import: ImportDialog,
    pub pictures: Pictures,
    pub waiting: Waiting,
    pub uploads: Uploads,
    /// Text and the time it was set; shown for 3.5 s from that time.
    pub banner: Option<(String, f64)>,
    /// What the recorder said last when it did not do something.
    pub refused: Option<String>,
    /// Result of "show in Explorer".
    pub reveal_tx: Sender<bool>,

    // Private helpers, each next to its code.
    waker: Waker,
    recorder: recorder::RecorderLink,
    reveal_rx: Receiver<bool>,
    history: nav::History,
    thumbs: pictures::ThumbLoader,
    icons: pictures::IconLoader,
    window_icon: pictures::WindowIcon,
    updates: jobs::Updates,
    export: making::ExportJobs,
    audio_tracks: Option<viewer::AudioTracks>,
    #[cfg(test)]
    outbox: Option<tests::FakeRecorder>,
}

impl RewarpUiState {
    /// The state around a first snapshot. `answered` tells whether it came
    /// from the recorder or is only the empty one.
    fn new(
        snapshot: RecorderState,
        answered: bool,
        recorder: recorder::RecorderLink,
        waker: Waker,
    ) -> Self {
        let (reveal_tx, reveal_rx) = channel();
        Self {
            link: Link {
                up: answered,
                answered,
                counted_folder: snapshot.config.library.folder.clone(),
                ..Default::default()
            },
            snapshot,
            clips_rev: 1,

            frame: Default::default(),
            browsing: Default::default(),
            marked: Default::default(),
            pages: Default::default(),
            viewer: Default::default(),
            player: Default::default(),
            editor: None,
            photo: None,
            photo_back: false,
            only_photo: false,
            editor_save: None,
            rename: Default::default(),
            settings: Default::default(),
            first_run: Default::default(),
            import: Default::default(),
            pictures: Default::default(),
            waiting: Default::default(),
            uploads: Uploads::new(waker.clone()),
            banner: None,
            refused: None,
            reveal_tx,

            thumbs: pictures::ThumbLoader::new(waker.clone()),
            icons: pictures::IconLoader::new(waker.clone()),
            window_icon: Default::default(),
            waker,
            recorder,
            reveal_rx,
            history: nav::History::new(NavTab::Home),
            updates: jobs::Updates::new(),
            export: Default::default(),
            audio_tracks: None,
            #[cfg(test)]
            outbox: None,
        }
    }

    /// `at` may lie a little ahead of now to keep the text up for longer.
    fn show_banner(&mut self, text: impl Into<String>, at: f64) {
        self.banner = Some((text.into(), at));
    }

    pub fn should_show_bulk_action_bar(&self, modal_blocking: bool) -> bool {
        !modal_blocking && !self.marked.ids.is_empty()
    }

    /// Looks in the library first, then in the Trash.
    pub fn any_clip(&self, id: i64) -> Option<&ClipRecord> {
        let snapshot = &self.snapshot;
        let mut all = snapshot.library.clips.iter().chain(&snapshot.library.trash);
        all.find(|clip| clip.id == id)
    }

    pub fn used_storage_gb(&self) -> f32 {
        (self.snapshot.library.used_bytes as f64 / (1u64 << 30) as f64) as f32
    }

    pub fn is_eco_active(&self) -> bool {
        rewarp::capture::is_eco_active(&self.snapshot.config, &self.snapshot.hardware)
    }

    pub fn hotkey_taken(&self, combo: &str) -> bool {
        self.snapshot
            .recorder.taken_keys
            .iter()
            .any(|taken| taken == combo)
    }

    /// Stores the pressed combination in the hotkey that waits for one. It goes
    /// on waiting when Windows or another hotkey needs that combination.
    pub fn apply_rebind(&mut self, combo: String, now_secs: f64) {
        if rewarp::win_ffi::is_windows_shortcut(&combo) {
            if self.settings.rebind.is_some() {
                self.banner = Some((TAKEN_BY_WINDOWS.to_owned(), now_secs));
            }
            return;
        }
        let Some(hotkey) = self.settings.rebind.take() else { return };
        // Only one of the two would work.
        let keys = &self.snapshot.config.keys;
        let pressed = rewarp::win_ffi::parse_hotkey_combo(&combo);
        let has = |other: Hotkey| rewarp::win_ffi::parse_hotkey_combo(&keys[other]) == pressed;
        if pressed.is_some() && Hotkey::ALL.into_iter().any(|other| other != hotkey && has(other)) {
            self.settings.rebind = Some(hotkey);
            self.banner = Some(("Hotkey already in use".to_owned(), now_secs));
            return;
        }
        self.snapshot.config.keys.set(hotkey, combo);
        self.push_config_update(now_secs);
    }

    /// Esc while a hotkey is set: in the pop-outs of the top bar everything
    /// stays as it was, anywhere else it switches the hotkey off.
    pub fn escape_rebind(&mut self, now_secs: f64) {
        if self.pages.clips_open || self.pages.record_open {
            self.settings.rebind = None;
        } else {
            self.apply_rebind("None".to_owned(), now_secs);
        }
    }

    /// The folder picker blocks this window on purpose, like any file dialog.
    pub fn pick_clips_folder(&mut self, now_secs: f64) {
        let current = &self.snapshot.config.library.folder;
        if let Some(path) = rewarp::win_ffi::pick_folder_dialog(current) {
            self.use_clips_folder(path, now_secs);
        }
    }

    /// Any but those of Rewarp itself, where it removes old files.
    fn use_clips_folder(&mut self, path: String, now_secs: f64) {
        if rewarp::library::is_inside(&AppConfig::app_data_dir(), Path::new(&path)) {
            self.banner = Some(("Can't use this folder. Choose another one.".to_owned(), now_secs));
            return;
        }
        let folder = rewarp::library::clips_folder_in(Path::new(&path));
        if folder != Path::new(&path) {
            // Without it the recorder says that the folder is not there.
            let _ = std::fs::create_dir_all(&folder);
        }
        self.dispatch_ipc(Request::MoveLibrary { to: folder.to_string_lossy().into_owned() }, now_secs);
    }

    pub fn format_relative_unix(unix_secs: i64) -> String {
        relative_time(rewarp::win_ffi::unix_now_secs().saturating_sub(unix_secs))
    }
}

/// Rounded down; a time in the future counts as now.
fn relative_time(secs_ago: i64) -> String {
    match secs_ago {
        ..=59 => "Just now".to_owned(),
        60..=3599 => format!("{}m ago", secs_ago / 60),
        3600..=86_399 => format!("{}h ago", secs_ago / 3600),
        _ => format!("{}d ago", secs_ago / 86_400),
    }
}
