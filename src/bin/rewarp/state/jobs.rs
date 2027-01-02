//! Longer work in the background: updates and edited copies. Files that are made
//! of a clip are in `making`.

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::ipc::TrimEdit;
use rewarp::updater::ReleaseInfo;

use super::{Made, RewarpUiState, Unfinished, UpdateStatus};

const LOOK_FOR_UPDATES_EVERY: Duration = Duration::from_secs(4 * 60 * 60);

/// `None` while the thread is still busy; a thread that died counts as an error.
pub(super) fn finished<T>(rx: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("it stopped unexpectedly".to_owned())),
    }
}

/// Starts an installer that was downloaded and checked.
pub(super) type Starter = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub(super) struct Updates {
    pub(super) last_check: Instant,
    /// The user asked, so also tell them when there is nothing new.
    pub(super) manual: bool,
    pub(super) check: Option<Receiver<Result<Option<ReleaseInfo>, String>>>,
    /// The download that is running.
    pub(super) install: Option<(ReleaseInfo, Receiver<Result<Starter, String>>)>,
    /// Downloaded, and waiting for a moment when nothing gets lost.
    pub(super) ready: Option<(ReleaseInfo, Starter)>,
}

impl Updates {
    pub(super) fn new() -> Self {
        Self {
            last_check: Instant::now(),
            manual: false,
            check: None,
            install: None,
            ready: None,
        }
    }
}

/// Not in tests: the one of the user is none of our business.
fn photo_window_is_open() -> bool {
    !cfg!(test) && rewarp::photo::window_is_open()
}

impl RewarpUiState {
    pub fn trigger_update_check(&mut self, manual: bool) {
        if rewarp::store::is_store_app() || self.only_photo {
            return;
        }
        // A look at the server must not hide a download that is running.
        if matches!(self.settings.update, UpdateStatus::Downloading(_)) {
            return;
        }
        if self.updates.check.is_some() {
            self.updates.manual |= manual;
            return;
        }
        let (tx, rx) = channel();
        let waker = self.waker.clone();
        thread::spawn(move || {
            rewarp::updater::remove_old_downloads();
            // Nobody listens any more once the window is gone.
            let _ = tx.send(rewarp::updater::check_latest_release());
            waker.wake();
        });
        self.updates.last_check = Instant::now();
        self.updates.manual = manual;
        self.updates.check = Some(rx);
        self.settings.update = UpdateStatus::Checking;
    }

    pub fn start_update_install(&mut self, info: ReleaseInfo) {
        if self.updates.install.is_some() || self.updates.ready.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (wanted, waker) = (info.clone(), self.waker.clone());
        thread::spawn(move || {
            let checked = rewarp::updater::download_installer(&wanted);
            let _ = tx.send(checked.map(|installer| -> Starter { Box::new(move || installer.start()) }));
            waker.wake();
        });
        self.updates.install = Some((info.clone(), rx));
        self.settings.update = UpdateStatus::Downloading(info);
    }

    pub(super) fn poll_updates(&mut self) {
        if self.update_check_due() {
            self.trigger_update_check(false);
        }
        self.take_update_check();
        self.take_download();
        if self.start_ready_update() {
            // The installer replaces this program and waits for it to end.
            crate::ui::editor::keep_draft(self);
            std::process::exit(0);
        }
    }

    pub(super) fn update_check_due(&self) -> bool {
        use UpdateStatus::*;
        !rewarp::store::is_store_app()
            && !self.only_photo
            && matches!(self.settings.update, Idle | UpToDate | CheckFailed(_))
            && self.updates.last_check.elapsed() >= LOOK_FOR_UPDATES_EVERY
    }

    pub(super) fn take_update_check(&mut self) {
        let Some(result) = self.updates.check.as_ref().and_then(finished) else {
            return;
        };
        self.updates.check = None;
        // An install may have been started in the meantime; it goes first.
        if self.settings.update != UpdateStatus::Checking {
            return;
        }
        self.settings.update = match result {
            Ok(Some(info)) => UpdateStatus::Available(info),
            _ if !self.updates.manual => UpdateStatus::Idle,
            Ok(None) => UpdateStatus::UpToDate,
            Err(error) => UpdateStatus::CheckFailed(error),
        };
    }

    pub(super) fn take_download(&mut self) {
        let Some(result) = self
            .updates
            .install
            .as_ref()
            .and_then(|(_, rx)| finished(rx))
        else {
            return;
        };
        let Some((info, _)) = self.updates.install.take() else {
            return;
        };
        match result {
            Ok(start) => self.updates.ready = Some((info, start)),
            Err(error) => self.update_failed(info, error),
        }
    }

    fn update_failed(&mut self, info: ReleaseInfo, error: String) {
        if matches!(&self.settings.update, UpdateStatus::Downloading(current) if *current == info) {
            self.settings.update = UpdateStatus::Error(info, error);
        }
    }

    /// What would be broken off if the window closed now.
    pub fn unfinished(&self) -> Unfinished {
        let making = self.waiting.making.as_ref().map(|making| making.what);
        Unfinished {
            export: self.waiting.export.is_some(),
            compress: making == Some(Made::Smaller),
            copy: self.waiting.copy.is_some() || making == Some(Made::Smoother),
            save: making == Some(Made::Clip),
            upload: self.uploads.asked_for() > 0,
        }
    }

    /// A copy of a clip is being made for the clipboard.
    pub fn is_copying(&self) -> bool {
        self.unfinished().copy
    }

    /// What an update that is ready waits for, in English. The installer ends
    /// this program, and with it whatever is under way.
    pub fn update_waits_for(&self) -> Option<&'static str> {
        self.updates.ready.as_ref()?;
        if self.editor_save.is_some() || self.waiting.making.is_some() {
            return Some("Waits until your video is saved.");
        }
        let recording = &self.snapshot.recording;
        if recording.on || recording.countdown > 0 {
            return Some("Waits until your recording is stopped.");
        }
        if self.uploads.asked_for() > 0 {
            return Some("Waits until your upload is finished.");
        }
        if crate::ui::has_unsaved_trim(self) {
            return Some("Waits until the open clip is saved or closed.");
        }
        let changed = self.photo.as_ref().is_some_and(|photo| photo.is_changed());
        (changed || photo_window_is_open()).then_some("Waits until the screenshot editor is closed. Keep Rewarp open.")
    }

    /// True when the installer runs and this program has to go.
    pub(super) fn start_ready_update(&mut self) -> bool {
        if self.updates.ready.is_none() || self.update_waits_for().is_some() {
            return false;
        }
        // Over in a moment.
        if self.is_sending() || self.waiting.export.is_some() || self.waiting.copy.is_some() {
            return false;
        }
        let Some((info, start)) = self.updates.ready.take() else {
            return false;
        };
        match start() {
            Ok(()) => true,
            Err(error) => {
                self.update_failed(info, error);
                false
            }
        }
    }

    pub(super) fn take_edited_copy(&mut self, now_secs: f64) {
        let Some(result) = self.waiting.copy.as_ref().and_then(|(rx, _)| finished(rx)) else {
            return;
        };
        let trim = self.waiting.copy.take().and_then(|(_, trim)| trim);
        match result {
            Ok(()) => self.show_banner("Edited clip copied", now_secs),
            Err(error) => {
                rewarp::log::warn("ui", &format!("the edited clip was not copied: {error}"));
                self.keep_trim(trim);
                self.show_banner(format!("Nothing was copied: {error}"), now_secs);
            }
        }
    }

    /// The trim of the open clip becomes a file, so it is not lost any more.
    pub fn hand_out_trim(&mut self) -> Option<TrimEdit> {
        let (start_secs, end_secs) = self.viewer.trim.range();
        self.viewer.trim.taken = Some((start_secs, end_secs));
        Some(TrimEdit {
            id: self.viewer.clip?,
            start_secs,
            end_secs,
            muted_audio_tracks: self.viewer.muted_tracks.clone(),
            smoothness: self.viewer.smoothness,
            ..Default::default()
        })
    }

    /// There is no file of it. If the clip was closed in the meantime, it opens
    /// again.
    pub(super) fn keep_trim(&mut self, trim: Option<TrimEdit>) {
        let Some(trim) = trim else { return };
        if self.viewer.clip != Some(trim.id) {
            self.open_again(trim);
        } else if self.viewer.trim.taken == Some((trim.start_secs, trim.end_secs)) {
            self.viewer.trim.taken = None;
        } else if self.viewer.trim.taken.is_none() && !crate::ui::has_unsaved_trim(self) {
            // It was closed and opened by hand.
            self.show_edit(trim);
        }
    }
}
