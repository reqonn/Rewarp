//! The app's interface: icon rail, library panel with folders, top bar, clip
//! grid, settings and first-run setup.
//!
//! The clip viewer, dialogs and toasts live in the sibling modules of
//! `src/bin/rewarp/ui/`.

pub(in crate::ui) mod cloud;
mod folders;
mod clip_audio;
mod home;
pub mod hover_play;
mod library;
pub(in crate::ui) mod page_bar;
mod screens;
pub(super) mod deleting;
mod selection;
pub(in crate::ui) mod projects;
pub(in crate::ui) mod screenshots;
pub(in crate::ui) use library::{copy_clip, open_clip_menu, render_clip_menu as show_clip_menu};
pub(crate) mod settings;
mod setup;
mod shell;
mod stills;
mod tile;
mod topbar;
pub(in crate::ui) mod trash;
pub(crate) mod send_logs;
pub(crate) mod whats_new;
pub(crate) mod widgets;

pub(super) use settings::settings_slider;
pub(super) use screens::recorded_size;
pub(super) use shell::{render_shell, title_line};
pub(super) use setup::render as render_setup;
pub(super) use selection::render as render_selection_bar;
pub(super) use clip_audio::{push_edit_state, track_ticks as audio_track_ticks, ticks_width as audio_ticks_width};
pub(super) use library::{game_label, is_unknown_game, page_order};

/// What the library is showing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum LibraryView {
    #[default]
    All,
    Favorites,
    /// A user-created folder (matches `SavedClip::collection`).
    Folder(String),
    /// Deleted clips, kept for 30 days.
    Trash,
}

/// Which of the things on a page with several kinds are shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Section {
    #[default]
    All,
    Folders,
    Clips,
    Screenshots,
    Projects,
}

impl Section {
    fn shows(self, kind: Self) -> bool {
        self == Self::All || self == kind
    }
}

/// A name that is typed right where it stands.
pub struct Naming<T> {
    /// What gets it.
    pub of: T,
    pub text: String,
    /// The field for it is not on the screen yet.
    pub fresh: bool,
}

impl<T> Naming<T> {
    pub fn new(of: T, text: impl Into<String>) -> Self {
        Self { of, text: text.into(), fresh: true }
    }
}

/// Everything the Clean interface remembers between frames.
#[derive(Default)]
pub struct PagesState {
    /// "What's new", after an update.
    pub whats_new: Option<whats_new::WhatsNew>,
    /// "Send logs", asked for or after a crash.
    pub send_logs: Option<send_logs::SendLogs>,
    pub view: LibraryView,
    /// On the pages for favorites and the Trash.
    pub section: Section,
    /// Only show clips of this game (library filter).
    pub game_filter: Option<String>,
    /// Smaller clip cards (the "Style" toggle).
    pub compact: bool,
    /// Recorder pop-out in the top bar is open.
    pub recorder_open: bool,
    /// Clips (save-clip hotkey) pop-out in the top bar is open.
    pub clips_open: bool,
    /// Updates / activity pop-out in the top bar is open.
    pub updates_open: bool,
    /// Full-recording pop-out in the top bar is open.
    pub record_open: bool,
    /// Quality pop-out in the top bar is open.
    pub quality_open: bool,
    /// "Empty trash" waiting for confirmation.
    pub confirm_empty_trash: bool,
    pub confirm_restore_all: bool,
    /// The folder that is getting another name.
    pub rename_folder: Option<Naming<String>>,
    /// Folder waiting for delete confirmation.
    pub delete_folder: Option<String>,
    /// Right-click menu on empty library space, at this position.
    pub panel_menu: Option<egui::Pos2>,
    /// Right-click menu on a folder row: (folder, position).
    pub folder_menu: Option<(String, egui::Pos2)>,
    /// Clip right-click menu: (clip id, position).
    pub clip_menu: Option<(i64, egui::Pos2)>,
    /// Waits for a yes before it is deleted for good.
    pub forever: Option<trash::Forever>,
    /// Clips waiting to be moved into a folder that is being created.
    pub pending_move: Vec<i64>,
    /// Clips that are dragged, and the folders shown for them.
    pub carried: Option<library::Carried>,
    /// The folders on the page were to be seen when it was last drawn.
    pub folders_in_sight: bool,
    /// Previews play with sound. Never saved: each start begins muted.
    pub preview_sound: bool,
    /// Preview of the card under the pointer.
    pub hover: Option<hover_play::HoverPlay>,
    /// Set while drawing when some card is hovered this frame.
    pub hover_seen: bool,
    /// Clip whose Details window is open.
    pub details: Option<i64>,
    /// The clip whose name is typed on its card.
    pub title_edit: Option<Naming<i64>>,
    /// Running "Test microphone" meter, if any.
    pub mic_test: Option<rewarp::audio::mic_meter::MicMeter>,
    /// Free and total bytes of the drive with the clips, looked up in the
    /// background when the storage page opens.
    pub drive: Option<std::sync::Arc<std::sync::OnceLock<Option<(u64, u64)>>>>,
    /// "Reset settings" waiting for a yes.
    pub confirm_reset: bool,
    /// Favorites that are to be deleted, waiting for a yes.
    pub deleting: Option<deleting::Asking>,
    /// Another order for the clips on the disk, waiting for a yes.
    pub new_layout: Option<rewarp::library::Layout>,
    /// Another storage limit, until the slider is let go or for a yes.
    pub new_limit: Option<settings::NewLimit>,
    pub projects: projects::Projects,
    pub screenshots: screenshots::Screenshots,
    /// Backups page of the settings.
    pub backups: settings::Backups,
    pub cloud: cloud::Cloud,
    list_cache: library::ClipListCache,
    home_cache: library::ClipListCache,
    /// The sharp picture of the latest clip on Home.
    poster: stills::Poster,
}
