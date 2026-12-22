//! What the window remembers: the last word of the recorder, what is on
//! screen, and the work going on in the background.
//!
//! The window thread must never wait. Everything slow runs on another thread
//! and hands its result over a channel, which `poll_background_ipc` empties
//! once per frame.

mod jobs;
mod nav;
mod pictures;
mod player;
mod recorder;
#[cfg(test)]
mod tests;
mod viewer;

use std::cmp::Ordering;
use std::collections::HashMap;
// `player.rs` takes `Path`, `thread`, `ColorImage` and `VideoDecoder` from here.
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;

use egui::{ColorImage, TextureHandle};
use rewarp::config::AppConfig;
use rewarp::ipc::{DaemonSnapshot, IpcRequest};
use rewarp::library::{ClipRecord, ExternalClipSource};
use rewarp::player::VideoDecoder;
use rewarp::updater::ReleaseInfo;

pub use player::Player;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Home,
    AllClips,
    Projects,
    Favorites,
    Folders,
    Settings,
}

impl NavTab {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::AllClips => "all_clips",
            Self::Projects => "projects",
            Self::Favorites => "favorites",
            Self::Folders => "folders",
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

    /// English; the caller translates it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Longest => "Longest",
        }
    }

    fn compare(self, a: &ClipRecord, b: &ClipRecord) -> Ordering {
        // The id settles equal dates, so the order never jumps between frames.
        let newest = || (b.created_at_unix, b.id).cmp(&(a.created_at_unix, a.id));
        match self {
            Self::Newest => newest(),
            Self::Oldest => newest().reverse(),
            Self::Longest => b
                .duration_secs
                .total_cmp(&a.duration_secs)
                .then_with(newest),
        }
    }
}

/// The hotkey that waits for a new key combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebindTarget {
    None,
    SaveClip,
    ToggleMic,
    AddBookmark,
    ToggleRecording,
    ToggleReplay,
    Screenshot,
    PushToTalk,
}

/// The `Debug` names are matched against a developer switch: do not rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    Capture,
    Clipping,
    Screen,
    Audio,
    Hotkeys,
    Games,
    Detection,
    Storage,
    General,
    About,
}

impl SettingsCategory {
    pub const ALL: [Self; 10] = [
        Self::Capture,
        Self::Clipping,
        Self::Screen,
        Self::Audio,
        Self::Hotkeys,
        Self::Games,
        Self::Detection,
        Self::Storage,
        Self::General,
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

pub struct RewarpUiState {
    // The recorder.
    pub snapshot: DaemonSnapshot,
    pub daemon_connected: bool,
    pub snapshot_loaded: bool,
    pub daemon_connecting_since: Option<f64>,
    /// Goes up when the clip or Trash list changes, so lists can be cached.
    pub clips_rev: u64,
    pub pending_config_update: Option<AppConfig>,
    pub pending_config_at: f64,

    // Pages and lists.
    pub active_tab: NavTab,
    pub search_query: String,
    pub sort_order: SortOrder,
    pub selected_clips: Vec<i64>,
    pub clip_select_anchor: Option<usize>,
    pub thumb_cache: HashMap<String, Option<TextureHandle>>,
    pub app_icon_texture: Option<TextureHandle>,
    pub clean: crate::ui::clean::CleanState,

    // The window itself.
    pub app_fullscreen: bool,
    /// The window is to be maximized (or not) before the next frame.
    pub want_maximized: Option<bool>,
    pub viewport_fullscreen_applied: bool,
    pub full_motion: Option<crate::ui::FullMotion>,
    pub cover: crate::ui::Cover,
    pub show_close_recording_notice: bool,
    pub allow_close_now: bool,
    pub should_auto_close_now: bool,
    /// "Quit Rewarp" was chosen in the tray.
    pub quit: Arc<AtomicBool>,
    /// Text and the time it was set; shown for 3.5 s from that time.
    pub status_banner: Option<(String, f64)>,

    // The clip viewer.
    pub selected_clip_id: Option<i64>,
    pub modal_opened_at: f64,
    pub modal_fullscreen: bool,
    pub modal_blur_tex: Option<TextureHandle>,
    pub modal_blur_requested_at: Option<f64>,
    pub player: Player,
    pub clip_opened_at: f64,
    pub trim_start_secs: f32,
    pub trim_end_secs: f32,
    pub trim_replace_confirm: Option<i64>,
    pub rename_buf: String,
    pub rename_editing: bool,
    pub editor_rename_just_opened: bool,
    pub rename_modal_clip: Option<(i64, String)>,
    pub rename_modal_just_opened: bool,
    pub film: crate::ui::FilmCache,
    pub scrub: crate::ui::ScrubView,
    pub swap: Option<crate::ui::ClipSwap>,
    /// The clips of the page the open one was chosen on, in their order there.
    pub viewer_list: Option<Vec<i64>>,

    // The editor.
    pub editor: Option<Box<crate::ui::editor::Editor>>,
    pub editor_save: Option<crate::ui::editor::SaveJob>,
    pub edit_muted_tracks: Vec<usize>,
    pub edit_discard_prompt_open: bool,
    pub discard_then_open: Option<i64>,

    // Background work other files start.
    /// Result of "show in Explorer".
    pub reveal_tx: Sender<bool>,
    /// (copied, failed)
    pub bulk_export_rx: Option<Receiver<(usize, usize)>>,
    pub copy_rx: Option<Receiver<Result<(), String>>>,
    /// Percent of a running compress job.
    pub export_progress: Option<Arc<AtomicU32>>,
    pub compress_open: bool,
    pub update_status: UpdateStatus,

    // Settings, first run and import.
    pub rebind_target: RebindTarget,
    pub custom_game_input: String,
    pub ignored_game_input: String,
    pub running_window_apps: Vec<rewarp::game_detector::RunningWindowApp>,
    pub onboarding_step: usize,
    pub force_onboarding_preview: bool,
    pub settings_category: SettingsCategory,
    pub settings_tab: usize,
    pub settings_search: String,
    pub external_sources: Vec<ExternalClipSource>,
    /// One tick per entry of `external_sources`.
    pub external_selected: Vec<bool>,
    pub external_move_files: bool,
    pub external_scan_done: bool,
    pub show_import_modal: bool,
    pub external_preview_idx: Option<usize>,
    /// Only written, by the folder and Trash pages.
    pub quiet_config_toast_until: f64,

    // Private helpers, each next to its code.
    waker: Waker,
    recorder: recorder::RecorderLink,
    reveal_rx: Receiver<bool>,
    history: nav::History,
    thumbs: pictures::ThumbLoader,
    icons: pictures::IconLoader,
    window_icon: pictures::WindowIcon,
    updates: jobs::Updates,
    export: jobs::ExportJobs,
    audio_tracks: Option<viewer::AudioTracks>,
    #[cfg(test)]
    outbox: Option<tests::FakeRecorder>,
}

impl RewarpUiState {
    /// The state around a first snapshot. `answered` tells whether it came
    /// from the recorder or is only the empty one.
    fn new(
        snapshot: DaemonSnapshot,
        answered: bool,
        recorder: recorder::RecorderLink,
        waker: Waker,
    ) -> Self {
        let (reveal_tx, reveal_rx) = channel();
        Self {
            snapshot,
            daemon_connected: answered,
            snapshot_loaded: answered,
            daemon_connecting_since: None,
            clips_rev: 1,
            pending_config_update: None,
            pending_config_at: 0.0,

            active_tab: NavTab::Home,
            search_query: String::new(),
            sort_order: SortOrder::Newest,
            selected_clips: Vec::new(),
            clip_select_anchor: None,
            thumb_cache: HashMap::new(),
            app_icon_texture: None,
            clean: Default::default(),

            app_fullscreen: false,
            want_maximized: None,
            viewport_fullscreen_applied: false,
            full_motion: None,
            cover: Default::default(),
            show_close_recording_notice: false,
            allow_close_now: false,
            should_auto_close_now: false,
            quit: Arc::new(AtomicBool::new(false)),
            status_banner: None,

            selected_clip_id: None,
            modal_opened_at: 0.0,
            modal_fullscreen: false,
            modal_blur_tex: None,
            modal_blur_requested_at: None,
            player: Player::default(),
            clip_opened_at: 0.0,
            trim_start_secs: 0.0,
            trim_end_secs: 1.0,
            trim_replace_confirm: None,
            rename_buf: String::new(),
            rename_editing: false,
            editor_rename_just_opened: false,
            rename_modal_clip: None,
            rename_modal_just_opened: false,
            film: Default::default(),
            scrub: Default::default(),
            swap: None,
            viewer_list: None,

            editor: None,
            editor_save: None,
            edit_muted_tracks: Vec::new(),
            edit_discard_prompt_open: false,
            discard_then_open: None,

            reveal_tx,
            bulk_export_rx: None,
            copy_rx: None,
            export_progress: None,
            compress_open: false,
            update_status: UpdateStatus::Idle,

            rebind_target: RebindTarget::None,
            custom_game_input: String::new(),
            ignored_game_input: String::new(),
            running_window_apps: Vec::new(),
            onboarding_step: 0,
            force_onboarding_preview: false,
            settings_category: SettingsCategory::Capture,
            settings_tab: 0,
            settings_search: String::new(),
            external_sources: Vec::new(),
            external_selected: Vec::new(),
            external_move_files: false,
            external_scan_done: false,
            show_import_modal: false,
            external_preview_idx: None,
            quiet_config_toast_until: 0.0,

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
        self.status_banner = Some((text.into(), at));
    }

    pub fn should_show_bulk_action_bar(&self, modal_blocking: bool) -> bool {
        !modal_blocking && !self.selected_clips.is_empty()
    }

    pub fn clear_clip_selection(&mut self) {
        self.selected_clips.clear();
        self.clip_select_anchor = None;
    }

    pub fn clip_selected(&self, id: i64) -> bool {
        self.selected_clips.contains(&id)
    }

    pub fn toggle_clip_selection(&mut self, id: i64, idx: usize) {
        match self.selected_clips.iter().position(|&other| other == id) {
            Some(at) => {
                self.selected_clips.remove(at);
            }
            None => self.selected_clips.push(id),
        }
        self.clip_select_anchor = Some(idx);
    }

    /// The clips that match the search, in the chosen order.
    pub fn filtered_clips(&self) -> Vec<&ClipRecord> {
        let wanted = self.search_query.trim();
        let only_favorites = self.active_tab == NavTab::Favorites;
        let mut clips: Vec<&ClipRecord> = self
            .snapshot
            .clips
            .iter()
            .filter(|clip| !only_favorites || clip.favorite)
            .filter(|clip| contains_text(&clip.title, wanted) || contains_text(&clip.game, wanted))
            .collect();
        clips.sort_unstable_by(|a, b| self.sort_order.compare(a, b));
        clips
    }

    /// Looks in the library first, then in the Trash.
    pub fn any_clip(&self, id: i64) -> Option<&ClipRecord> {
        let snapshot = &self.snapshot;
        let mut all = snapshot.clips.iter().chain(&snapshot.trashed_clips);
        all.find(|clip| clip.id == id)
    }

    pub fn used_storage_gb(&self) -> f32 {
        (self.snapshot.used_storage_bytes as f64 / (1u64 << 30) as f64) as f32
    }

    pub fn is_eco_active(&self) -> bool {
        rewarp::capture::is_eco_active(&self.snapshot.config, &self.snapshot.hardware)
    }

    pub fn hotkey_taken(&self, combo: &str) -> bool {
        self.snapshot
            .taken_hotkeys
            .iter()
            .any(|taken| taken == combo)
    }

    /// Stores the pressed combination in the hotkey that waits for one.
    pub fn apply_rebind(&mut self, combo: String, now_secs: f64) {
        let config = &mut self.snapshot.config;
        let hotkey = match self.rebind_target {
            RebindTarget::None => return,
            RebindTarget::SaveClip => &mut config.hotkey_save_clip,
            RebindTarget::ToggleMic => &mut config.hotkey_toggle_mic,
            RebindTarget::AddBookmark => &mut config.hotkey_add_bookmark,
            RebindTarget::ToggleRecording => &mut config.hotkey_toggle_recording,
            RebindTarget::ToggleReplay => &mut config.hotkey_toggle_replay,
            RebindTarget::Screenshot => &mut config.hotkey_screenshot,
            RebindTarget::PushToTalk => &mut config.hotkey_push_to_talk,
        };
        *hotkey = combo;
        self.rebind_target = RebindTarget::None;
        self.push_config_update(now_secs);
    }

    /// Esc while a hotkey is set: in the pop-outs of the top bar everything
    /// stays as it was, anywhere else it switches the hotkey off.
    pub fn escape_rebind(&mut self, now_secs: f64) {
        if self.clean.clips_open || self.clean.record_open {
            self.rebind_target = RebindTarget::None;
        } else {
            self.apply_rebind("None".to_owned(), now_secs);
        }
    }

    /// The folder picker blocks this window on purpose, like any file dialog.
    pub fn pick_clips_folder(&mut self, now_secs: f64) {
        let current = &self.snapshot.config.clips_folder;
        if let Some(path) = rewarp::win_ffi::pick_folder_dialog(current) {
            self.dispatch_ipc(IpcRequest::SetClipsFolder { path }, now_secs);
        }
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

/// Ignores ASCII case and allocates nothing: it runs over the whole library.
fn contains_text(text: &str, wanted: &str) -> bool {
    let wanted = wanted.as_bytes();
    wanted.is_empty()
        || text
            .as_bytes()
            .windows(wanted.len())
            .any(|part| part.eq_ignore_ascii_case(wanted))
}
