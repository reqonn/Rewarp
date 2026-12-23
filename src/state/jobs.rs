//! Longer work in the background: updates, edited copies, compressing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rewarp::library::ClipRecord;
use rewarp::remuxer::ClipEditSpec;
use rewarp::transcoder::CompressOptions;
use rewarp::updater::ReleaseInfo;
use windows::core::PCWSTR;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

use super::{RewarpUiState, UpdateStatus};

const LOOK_FOR_UPDATES_EVERY: Duration = Duration::from_secs(4 * 60 * 60);

/// `None` while the thread is still busy; a thread that died counts as an error.
fn finished<T>(rx: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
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

/// The photo editor may also be open in a window of its own, which is another
/// process. The installer would end that too.
fn photo_window_is_open() -> bool {
    if cfg!(test) {
        return false; // The one of the user is none of our business.
    }
    let title = rewarp::win_ffi::to_wide_null(crate::app::PHOTO_TITLE);
    // SAFETY: a plain call; the title lives until it returns.
    let window = unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) };
    window.is_ok_and(|window| rewarp::win_ffi::is_hwnd_process_exe(window, "rewarp.exe"))
}

impl RewarpUiState {
    pub fn trigger_update_check(&mut self, manual: bool) {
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
        matches!(self.settings.update, Idle | UpToDate | CheckFailed(_))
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

    /// What an update that is ready waits for, in English. The installer ends
    /// this program, and with it whatever is under way.
    pub fn update_waits_for(&self) -> Option<&'static str> {
        self.updates.ready.as_ref()?;
        if self.editor_save.is_some() || self.waiting.compress.is_some() {
            return Some("Waits until your video is saved.");
        }
        let changed = self.photo.as_ref().is_some_and(|photo| photo.is_changed());
        (changed || photo_window_is_open()).then_some("Waits until you close the screenshot editor.")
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
        let Some(result) = self.waiting.copy.as_ref().and_then(finished) else {
            return;
        };
        self.waiting.copy = None;
        match result {
            Ok(()) => self.show_banner("Edited clip copied", now_secs),
            Err(error) => self.show_banner(format!("Nothing was copied: {error}"), now_secs),
        }
    }
}

pub(super) struct Compressed {
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    pub(super) on_clipboard: bool,
}

pub(super) struct RunningExport {
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) result: Receiver<Result<Compressed, String>>,
}

#[derive(Default)]
pub(super) struct ExportJobs {
    pub(super) running: Option<RunningExport>,
    /// The newest thread, which may still be busy stopping after a cancel.
    last_thread: Option<JoinHandle<()>>,
}

/// How the muted tracks get out of the result.
#[derive(Debug, PartialEq)]
pub(super) enum Muting {
    Nothing,
    Gains(Vec<(usize, f32)>),
    /// The encoder cannot drop the only track, so a lossless cut does it first.
    CutFirst,
}

impl Muting {
    pub(super) fn plan(track_count: usize, gains: Vec<(usize, f32)>) -> Self {
        match (track_count, gains.is_empty()) {
            (_, true) => Self::Nothing,
            (1, false) => Self::CutFirst,
            _ => Self::Gains(gains),
        }
    }
}

/// Everything the compress thread needs.
struct CompressJob {
    source: PathBuf,
    title: String,
    clip_id: i64,
    duration_secs: f32,
    options: CompressOptions,
    trim: Option<(f32, f32)>,
    muting: Muting,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl CompressJob {
    fn run(&self) -> Result<Compressed, String> {
        let out = rewarp::transcoder::compress_path(&self.title, self.clip_id, self.options);
        let (path, bytes) = match &self.muting {
            Muting::Nothing => self.encode(&self.source, &out, self.trim, self.duration_secs, None),
            Muting::Gains(gains) => self.encode(
                &self.source,
                &out,
                self.trim,
                self.duration_secs,
                Some(gains),
            ),
            Muting::CutFirst => {
                let cut = out.with_extension("cut.mp4");
                let result = self
                    .cut_silent(&cut)
                    .and_then(|secs| self.encode(&cut, &out, None, secs, None));
                // Also after an error; it may never have been written.
                let _ = std::fs::remove_file(&cut);
                result
            }
        }?;
        // After "Stop" the clipboard of the user is none of our business.
        let on_clipboard = !self.cancel.load(Ordering::Relaxed)
            && rewarp::win_ffi::copy_file_to_clipboard(&path.to_string_lossy());
        Ok(Compressed {
            path,
            bytes,
            on_clipboard,
        })
    }

    fn encode(
        &self,
        source: &Path,
        out: &Path,
        trim: Option<(f32, f32)>,
        duration_secs: f32,
        gains: Option<&[(usize, f32)]>,
    ) -> Result<(PathBuf, u64), String> {
        rewarp::transcoder::compress(
            source,
            out,
            self.options,
            trim,
            duration_secs,
            &self.progress,
            &self.cancel,
            gains,
        )
    }

    /// Writes the trimmed clip without its only sound track; gives its length.
    fn cut_silent(&self, cut: &Path) -> Result<f32, String> {
        let (start_secs, end_secs) = self.trim.unwrap_or((0.0, self.duration_secs.max(0.1)));
        let spec = ClipEditSpec {
            start_secs,
            end_secs,
            cut_ranges: &[],
            muted_audio_tracks: &[0],
            audio_mute_ranges: &[],
            track_volumes: &[],
            cancel: Some(&self.cancel),
        };
        rewarp::remuxer::edit_mp4_lossless(&self.source, cut, &spec).map(|made| made.duration_secs)
    }
}

impl RewarpUiState {
    pub fn start_compress(
        &mut self,
        clip: &ClipRecord,
        o: CompressOptions,
        trim_range: Option<(f32, f32)>,
        now_secs: f64,
    ) {
        if self.export.running.is_some() {
            self.show_banner("Already compressing a clip", now_secs);
            return;
        }
        let job = CompressJob {
            source: PathBuf::from(&clip.file),
            title: clip.title.clone(),
            clip_id: clip.id,
            duration_secs: clip.secs,
            options: o,
            trim: trim_range,
            muting: self.muting_for(clip.id),
            progress: Arc::default(),
            cancel: Arc::default(),
        };
        self.waiting.compress = Some(job.progress.clone());
        let cancel = job.cancel.clone();
        let (tx, result) = channel();
        let (waker, previous) = (self.waker.clone(), self.export.last_thread.take());
        self.export.last_thread = Some(thread::spawn(move || {
            // A stopped job may still write to the very same file.
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            let _ = tx.send(job.run());
            waker.wake();
        }));
        self.export.running = Some(RunningExport { cancel, result });
    }

    /// Muting is chosen in the viewer, so it only counts for the clip in there.
    fn muting_for(&mut self, clip_id: i64) -> Muting {
        if self.viewer.clip != Some(clip_id) {
            return Muting::Nothing;
        }
        let track_count = self.audio_tracks_cached(clip_id).len();
        Muting::plan(track_count, self.active_stem_gains_vec(track_count))
    }

    /// The thread ends by itself; nobody waits for its result.
    pub fn cancel_export(&mut self, now_secs: f64) {
        if let Some(job) = self.export.running.take() {
            job.cancel.store(true, Ordering::Relaxed);
            self.waiting.compress = None;
            self.show_banner("Stopped", now_secs);
        }
    }

    pub(super) fn take_compressed(&mut self, now_secs: f64) {
        let Some(result) = self
            .export
            .running
            .as_ref()
            .and_then(|job| finished(&job.result))
        else {
            return;
        };
        self.export.running = None;
        self.waiting.compress = None;
        let (text, extra_secs) = match result {
            Ok(done) => (compressed_text(&done), 2.5),
            Err(error) if error == "Cancelled" => ("Stopped".to_owned(), 2.0),
            Err(error) => (format!("Could not compress: {error}"), 2.0),
        };
        self.show_banner(text, now_secs + extra_secs);
    }
}

fn compressed_text(done: &Compressed) -> String {
    let mb = done.bytes as f64 / (1024.0 * 1024.0);
    if done.on_clipboard {
        format!("Ready: {mb:.1} MB, copied. Paste it with Ctrl+V")
    } else {
        format!("Saved {mb:.1} MB to {}", done.path.display())
    }
}
