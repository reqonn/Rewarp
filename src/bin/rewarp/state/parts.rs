//! The parts of the window's state, one for each thing on screen.

use crate::ui::pages::settings::{OpenApps, TypedGame};
use rewarp::config::Hotkey;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use egui::TextureHandle;
use rewarp::config::{AppConfig, MotionBlur};
use rewarp::ipc::TrimEdit;
use rewarp::library::FoundFolder;
use rewarp::player::BlurTurnedOn;

use super::{ClipSort, MainPage, SettingsTab, UpdateStep};

/// How things stand between the window and the recorder.
#[derive(Default)]
pub struct Link {
    /// It answered the last time.
    pub up: bool,
    /// It has answered at least once.
    pub answered: bool,
    /// Since when it does not answer any more.
    pub silent_since: Option<f64>,
    /// It is silent for longer than a busy PC explains.
    pub lost: bool,
    pub waiting_since: Option<f64>,
    /// The clips folder whose size the recorder told last. The settings can have
    /// another one already.
    pub counted_folder: String,
    /// Settings that are sent when the user stops changing them.
    pub unsent: Option<AppConfig>,
    pub send_at: f64,
}

impl Link {
    /// The recorder is there. One late answer does not change that.
    pub fn works(&self) -> bool {
        self.answered && !self.lost
    }
}

/// The page that is open, and what is searched for there.
pub struct Browsing {
    pub page: MainPage,
    pub search: String,
    pub sort: ClipSort,
}

impl Default for Browsing {
    fn default() -> Self {
        Self { page: MainPage::Home, search: String::new(), sort: ClipSort::Newest }
    }
}

/// Clips marked for doing something with all of them.
#[derive(Default)]
pub struct Marked {
    pub ids: Vec<i64>,
    /// The clip where a range with Shift starts.
    pub anchor: Option<i64>,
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
    pub fn flip(&mut self, id: i64) {
        let before = self.ids.len();
        self.ids.retain(|&other| other != id);
        if self.ids.len() == before {
            self.ids.push(id);
        }
        self.anchor = Some(id);
    }

    /// Lets go of all but those the page shows: what is marked but cannot be
    /// seen would be deleted unseen.
    pub fn keep_only(&mut self, shown: impl Iterator<Item = i64>) {
        if self.ids.is_empty() && self.anchor.is_none() {
            return;
        }
        let shown: std::collections::HashSet<i64> = shown.collect();
        self.ids.retain(|id| shown.contains(id));
        self.anchor = self.anchor.filter(|id| shown.contains(id));
    }
}

/// Work of the window that ends with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unfinished {
    /// Clips are copied into a folder.
    pub export: bool,
    pub compress: bool,
    /// An edited clip is made for the clipboard.
    pub copy: bool,
    /// A clip is saved with its motion blur.
    pub save: bool,
    pub upload: bool,
}

impl Unfinished {
    pub fn is_any(self) -> bool {
        self != Self::default()
    }

    /// An upload goes on the next time, the others would be lost.
    pub fn would_be_lost(self) -> bool {
        self.export || self.compress || self.copy || self.save
    }
}

/// The window itself.
#[derive(Default)]
pub struct Frame {
    pub fullscreen: bool,
    pub fullscreen_applied: bool,
    /// The window is to be maximized (or not) before the next frame.
    pub want_maximized: Option<bool>,
    /// The window is to come in front of the others with the next frame.
    pub want_front: bool,
    pub motion: Option<crate::ui::FullMotion>,
    pub cover: crate::ui::Cover,
    /// Explains that a recording goes on without the window.
    pub close_notice: bool,
    /// It asks about the work this would break off instead.
    pub asks_about_work: bool,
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
    /// Chosen for the open clip. `None`: as in the settings.
    pub motion_blur: Option<MotionBlur>,
    pub blur_turned_on: BlurTurnedOn,
    pub film: crate::ui::FilmCache,
    pub scrub: crate::ui::ScrubView,
    pub swap: Option<crate::ui::ClipSwap>,
    pub compress_open: bool,
    /// Asks whether unsaved changes may go, because of this.
    pub ask_discard: Option<Leaving>,
}

/// What was wanted while the open clip has unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Leaving {
    Clip,
    /// For this clip.
    ForClip(i64),
    Window,
}

/// The part of the clip to keep, in seconds.
pub struct Trim {
    pub from: f32,
    pub to: f32,
    /// The part that was copied or compressed: that one is not lost.
    pub taken: Option<(f32, f32)>,
    /// Asks whether this clip may be replaced.
    pub ask_replace: Option<i64>,
}

impl Trim {
    pub fn range(&self) -> (f32, f32) {
        (self.from, self.to)
    }
}

impl Default for Trim {
    fn default() -> Self {
        Self { from: 0.0, to: 1.0, taken: None, ask_replace: None }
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
    /// An edited copy, and the trim that is in it.
    pub copy: Option<(Receiver<Result<(), String>>, Option<TrimEdit>)>,
    pub making: Option<Making>,
}

/// A file that is being made of a clip.
pub struct Making {
    pub what: Made,
    /// In percent.
    pub done: Arc<AtomicU32>,
}

impl Making {
    pub fn percent(&self) -> u32 {
        self.done.load(Ordering::Acquire).min(100)
    }

    /// What is going on, in English.
    pub fn word(&self) -> &'static str {
        match self.what {
            Made::Smaller => "Compressing",
            Made::Blurred => "Copying",
            Made::Clip => "Saving your clip",
        }
    }
}

/// What a clip is made into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// A smaller copy for the clipboard.
    Smaller,
    /// One with the motion blur the clip has in the player.
    Blurred,
    /// That as a clip, in place of the old one or beside it.
    Clip,
}

/// Pictures that stay on the graphics card.
#[derive(Default)]
pub struct Pictures {
    pub thumbs: HashMap<String, Option<TextureHandle>>,
    pub app_icon: Option<TextureHandle>,
    /// The logo without its tile.
    pub app_mark: Option<TextureHandle>,
}

pub struct SettingsPage {
    pub startup: crate::ui::pages::settings::Startup,
    pub category: SettingsTab,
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
    /// The field for an accent color of one's own, and whether that is open.
    pub mixer: rewarp::ui_kit::colors::Mixer,
    pub mixing: bool,
    /// The field for the color of a theme of one's own.
    pub theme_mixer: rewarp::ui_kit::colors::Mixer,
    pub update: UpdateStep,
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self {
            startup: Default::default(),
            category: SettingsTab::Capture,
            tab: 0,
            search: String::new(),
            rebind: None,
            typing: None,
            open_apps: OpenApps::default(),
            app_pictures: OpenApps::default(),
            open_profile: None,
            find_profile: String::new(),
            own_sound: None,
            mixer: Default::default(),
            mixing: false,
            theme_mixer: Default::default(),
            update: UpdateStep::NotAsked,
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
    pub found: Vec<FoundFolder>,
    /// One tick per entry of `found`.
    pub ticked: Vec<bool>,
    pub move_files: bool,
    pub preview: Option<usize>,
}
