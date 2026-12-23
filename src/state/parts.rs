//! The parts of the window's state, one for each thing on screen.

use crate::ui::clean::settings::{OpenApps, TypedGame};
use rewarp::config::Hotkey;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use egui::TextureHandle;
use rewarp::config::AppConfig;
use rewarp::library::ExternalClipSource;

use super::{NavTab, SettingsCategory, SortOrder, UpdateStatus};

/// How things stand between the window and the recorder.
#[derive(Default)]
pub struct Link {
    pub up: bool,
    /// It has answered at least once.
    pub answered: bool,
    pub waiting_since: Option<f64>,
    /// Settings that are sent when the user stops changing them.
    pub unsent: Option<AppConfig>,
    pub send_at: f64,
}

/// The page that is open, and what is searched for there.
pub struct Browsing {
    pub page: NavTab,
    pub search: String,
    pub sort: SortOrder,
}

impl Default for Browsing {
    fn default() -> Self {
        Self { page: NavTab::Home, search: String::new(), sort: SortOrder::Newest }
    }
}

/// Clips marked for doing something with all of them.
#[derive(Default)]
pub struct Marked {
    pub ids: Vec<i64>,
    /// Where a range with Shift starts: a place in the list.
    pub anchor: Option<usize>,
}

impl Marked {
    pub fn clear(&mut self) {
        self.ids.clear();
        self.anchor = None;
    }

    pub fn has(&self, id: i64) -> bool {
        self.ids.contains(&id)
    }

    /// Marks a clip or takes the mark away.
    pub fn flip(&mut self, id: i64, place: usize) {
        let before = self.ids.len();
        self.ids.retain(|&other| other != id);
        if self.ids.len() == before {
            self.ids.push(id);
        }
        self.anchor = Some(place);
    }
}

/// The window itself.
#[derive(Default)]
pub struct Frame {
    pub fullscreen: bool,
    pub fullscreen_applied: bool,
    /// The window is to be maximized (or not) before the next frame.
    pub want_maximized: Option<bool>,
    pub motion: Option<crate::ui::FullMotion>,
    pub cover: crate::ui::Cover,
    /// Explains that a recording goes on without the window.
    pub close_notice: bool,
    pub may_close: bool,
    pub close_now: bool,
    /// "Quit Rewarp" was chosen in the tray.
    pub quit: Arc<AtomicBool>,
    /// Told to close, it asked about the picture that is being edited. It
    /// closes when that is saved or let go.
    pub photo_asked: bool,
}

/// The clip viewer.
#[derive(Default)]
pub struct Viewer {
    /// The open clip; `None` while the viewer is closed.
    pub clip: Option<i64>,
    /// When the viewer opened, and when it came to this clip.
    pub opened_at: f64,
    pub clip_since: f64,
    pub fullscreen: bool,
    pub backdrop: Option<TextureHandle>,
    pub backdrop_asked_at: Option<f64>,
    /// The clips of the page the open one was chosen on, in their order there.
    pub list: Option<Vec<i64>>,
    pub trim: Trim,
    pub title: TitleField,
    pub muted_tracks: Vec<usize>,
    pub film: crate::ui::FilmCache,
    pub scrub: crate::ui::ScrubView,
    pub swap: Option<crate::ui::ClipSwap>,
    pub compress_open: bool,
    /// Asks whether unsaved changes may go.
    pub ask_discard: bool,
    /// The clip to open once they are gone.
    pub open_next: Option<i64>,
}

/// The part of the clip to keep, in seconds.
pub struct Trim {
    pub from: f32,
    pub to: f32,
    /// Asks whether this clip may be replaced.
    pub ask_replace: Option<i64>,
}

impl Default for Trim {
    fn default() -> Self {
        Self { from: 0.0, to: 1.0, ask_replace: None }
    }
}

#[derive(Default)]
pub struct TitleField {
    pub text: String,
    pub editing: bool,
    pub just_opened: bool,
}

/// The dialog for renaming a clip in the library.
#[derive(Default)]
pub struct RenameDialog {
    pub clip: Option<(i64, String)>,
    pub just_opened: bool,
}

/// Work in the background that something on screen waits for.
#[derive(Default)]
pub struct Waiting {
    /// (copied, failed)
    pub export: Option<Receiver<(usize, usize)>>,
    pub copy: Option<Receiver<Result<(), String>>>,
    /// Percent of a running compress job.
    pub compress: Option<Arc<AtomicU32>>,
}

/// Pictures that stay on the graphics card.
#[derive(Default)]
pub struct Pictures {
    pub thumbs: HashMap<String, Option<TextureHandle>>,
    pub app_icon: Option<TextureHandle>,
}

pub struct SettingsPage {
    pub category: SettingsCategory,
    pub tab: usize,
    pub search: String,
    /// The hotkey that waits for keys.
    pub rebind: Option<Hotkey>,
    /// The name of a game that is being typed.
    pub typing: Option<TypedGame>,
    pub open_apps: OpenApps,
    /// For the pictures of the apps in the audio settings.
    pub app_pictures: OpenApps,
    /// The game whose own settings are open, and what is searched for there.
    pub open_profile: Option<String>,
    pub find_profile: String,
    /// A sound file the user chose, once it was read.
    pub own_sound: Option<Receiver<Result<rewarp::config::OwnSound, String>>>,
    pub update: UpdateStatus,
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self {
            category: SettingsCategory::Capture,
            tab: 0,
            search: String::new(),
            rebind: None,
            typing: None,
            open_apps: OpenApps::default(),
            app_pictures: OpenApps::default(),
            open_profile: None,
            find_profile: String::new(),
            own_sound: None,
            update: UpdateStatus::Idle,
        }
    }
}

#[derive(Default)]
pub struct FirstRun {
    pub step: usize,
    /// Shown again to look at it.
    pub again: bool,
}

/// Bringing in clips of other programs.
#[derive(Default)]
pub struct ImportDialog {
    pub open: bool,
    pub looked: bool,
    pub found: Vec<ExternalClipSource>,
    /// One tick per entry of `found`.
    pub ticked: Vec<bool>,
    pub move_files: bool,
    pub preview: Option<usize>,
}
