//! Files that are made of a clip: a smaller copy for the clipboard, or one that is
//! as smooth as the clip looks in the player, for the clipboard or as a clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use rewarp::clip_tag::content_len;
use rewarp::config::Smoothness;
use rewarp::editor::render::{render, Options};
use rewarp::editor::Project;
use rewarp::ipc::{MadePictures, Request, TrimEdit};
use rewarp::library::ClipRecord;
use rewarp::remuxer::ClipEditSpec;
use rewarp::transcoder::{copy_path, pictures_path, CompressOptions};

use super::jobs::finished;
use super::{Made, Making, RewarpUiState};

pub(super) enum Finished {
    Copy(Copied),
    /// For a clip, which the recorder makes of them.
    Pictures(MadePictures),
}

pub(super) struct Copied {
    pub(super) path: PathBuf,
    pub(super) bytes: u64,
    pub(super) on_clipboard: bool,
    /// It should be smoother than the clip, but this PC cannot do that.
    pub(super) not_smooth: bool,
}

pub(super) struct RunningExport {
    /// What was done to the clip in the viewer. Nothing when it is copied whole.
    pub(super) trim: Option<TrimEdit>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) result: Receiver<Result<Finished, String>>,
}

#[derive(Default)]
pub(super) struct ExportJobs {
    pub(super) running: Option<RunningExport>,
    /// An edit whose pictures are made, until the recorder hears of it.
    pub(super) made: Option<TrimEdit>,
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

/// How the window hears of the work, and the work of a click on "Stop".
#[derive(Clone, Default)]
struct Reins {
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl Reins {
    /// After "Stop" the clipboard of the user is none of our business.
    fn to_clipboard(&self, file: &Path) -> bool {
        !self.cancel.load(Ordering::Relaxed) && rewarp::win_ffi::copy_file_to_clipboard(&file.to_string_lossy())
    }
}

/// Everything the thread needs for a smaller copy.
struct CompressJob {
    source: PathBuf,
    title: String,
    clip_id: i64,
    duration_secs: f32,
    options: CompressOptions,
    trim: Option<(f32, f32)>,
    muting: Muting,
}

impl CompressJob {
    fn run(&self, reins: &Reins) -> Result<Finished, String> {
        let out = rewarp::transcoder::compress_path(&self.title, self.clip_id, self.options);
        let whole = |gains| self.encode(&self.source, &out, self.trim, self.duration_secs, gains, reins);
        let made = match &self.muting {
            Muting::Nothing => whole(None),
            Muting::Gains(gains) => whole(Some(gains)),
            Muting::CutFirst => {
                let cut = out.with_extension("cut.mp4");
                // One that was left behind is not replaced.
                let _ = std::fs::remove_file(&cut);
                let result = self
                    .cut_silent(&cut, reins)
                    .and_then(|secs| self.encode(&cut, &out, None, secs, None, reins));
                // Also after an error; it may never have been written.
                let _ = std::fs::remove_file(&cut);
                result
            }
        }?;
        Ok(Finished::Copy(Copied {
            on_clipboard: reins.to_clipboard(&made.path),
            path: made.path,
            bytes: made.bytes,
            not_smooth: made.not_smooth,
        }))
    }

    fn encode(
        &self,
        source: &Path,
        out: &Path,
        trim: Option<(f32, f32)>,
        duration_secs: f32,
        gains: Option<&[(usize, f32)]>,
        reins: &Reins,
    ) -> Result<rewarp::transcoder::Compressed, String> {
        rewarp::transcoder::compress(
            source,
            out,
            self.options,
            trim,
            duration_secs,
            &reins.progress,
            &reins.cancel,
            gains,
        )
    }

    /// Writes the trimmed clip without its only sound track; gives its length.
    fn cut_silent(&self, cut: &Path, reins: &Reins) -> Result<f32, String> {
        let (start_secs, end_secs) = self.trim.unwrap_or((0.0, self.duration_secs.max(0.1)));
        let spec = ClipEditSpec {
            start_secs,
            end_secs,
            muted_audio_tracks: &[0],
            cancel: Some(&reins.cancel),
            ..Default::default()
        };
        rewarp::remuxer::edit_mp4_lossless(&self.source, cut, &spec).map(|made| made.duration_secs)
    }
}

/// Everything the thread needs to make a clip as smooth as it is shown.
struct SmoothJob {
    source: PathBuf,
    smoothness: Smoothness,
    /// The clip as it is in the viewer.
    project: Project,
    options: Options,
}

impl SmoothJob {
    fn new(state: &RewarpUiState, clip: &ClipRecord) -> Self {
        let project = crate::ui::editor::as_shown(state, clip);
        Self {
            source: PathBuf::from(&clip.file),
            smoothness: state.smoothness_of(clip),
            options: crate::ui::editor::format_like(clip, &project),
            project,
        }
    }

    /// A video for the clipboard, with all sounds in one.
    fn copy(&self, reins: &Reins) -> Result<Finished, String> {
        let path = copy_path(&self.source, self.smoothness);
        let made = render(&self.project, &path, self.options, &reins.progress, &reins.cancel)?;
        let on_clipboard = reins.to_clipboard(&path);
        Ok(Finished::Copy(Copied { on_clipboard, path, bytes: made.bytes, not_smooth: made.blur_is_missing }))
    }

    /// Only the pictures: the recorder leaves the clip its separate sounds.
    fn pictures(&self, reins: &Reins) -> Result<Finished, String> {
        let made_from = content_len(&self.source);
        let path = pictures_path(&self.source);
        let made = render(&self.project, &path, self.options, &reins.progress, &reins.cancel)?;
        if made.blur_is_missing {
            // They look just like those of the clip.
            let _ = std::fs::remove_file(&path);
            return Err("your graphics card can't make it smoother".to_owned());
        }
        Ok(Finished::Pictures(MadePictures { path: path.to_string_lossy().into_owned(), made_from }))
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
        if self.is_making(now_secs) {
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
        };
        let trim = trim_range.and_then(|_| self.hand_out_trim());
        self.make(Made::Smaller, trim, move |reins| job.run(reins));
    }

    /// Copies a clip as smooth as it is shown, which takes a while: every picture
    /// is made anew. The one in the viewer as it is there, maybe `trimmed`.
    pub fn start_smooth_copy(&mut self, clip: &ClipRecord, trimmed: bool, now_secs: f64) {
        if self.is_making(now_secs) {
            return;
        }
        let job = SmoothJob::new(self, clip);
        let trim = if trimmed { self.hand_out_trim() } else { None };
        self.make(Made::Smoother, trim, move |reins| {
            // Games come first.
            rewarp::win_ffi::lower_thread_priority();
            job.copy(reins)
        });
    }

    /// Saves the clip in the viewer as smooth as it is shown there. False when
    /// another file is being made.
    pub fn start_smooth_save(&mut self, clip: &ClipRecord, edit: TrimEdit, now_secs: f64) -> bool {
        if self.is_making(now_secs) {
            return false;
        }
        let job = SmoothJob::new(self, clip);
        self.make(Made::Clip, Some(edit), move |reins| {
            rewarp::win_ffi::lower_thread_priority();
            job.pictures(reins)
        });
        true
    }

    /// One file at a time. Says so if there is one already.
    fn is_making(&mut self, now_secs: f64) -> bool {
        let Some(making) = &self.waiting.making else { return false };
        let text = match making.what {
            Made::Smaller => "Already compressing a clip",
            Made::Smoother => "Already copying a clip",
            Made::Clip => "Already saving a clip",
        };
        self.show_banner(text, now_secs);
        true
    }

    fn make(&mut self, what: Made, trim: Option<TrimEdit>, work: impl FnOnce(&Reins) -> Result<Finished, String> + Send + 'static) {
        let reins = Reins::default();
        self.waiting.making = Some(Making { what, done: reins.progress.clone() });
        let cancel = reins.cancel.clone();
        let (tx, result) = channel();
        let (waker, previous) = (self.waker.clone(), self.export.last_thread.take());
        self.export.last_thread = Some(thread::spawn(move || {
            // A stopped job may still write to the very same file.
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            let _ = tx.send(work(&reins));
            waker.wake();
        }));
        self.export.running = Some(RunningExport { trim, cancel, result });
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
        let trim = if let Some(job) = self.export.running.take() {
            job.cancel.store(true, Ordering::Relaxed);
            job.trim
        } else if let Some(mut edit) = self.export.made.take() {
            if let Some(made) = edit.pictures.take() {
                thread::spawn(move || std::fs::remove_file(made.path));
            }
            Some(edit)
        } else {
            return;
        };
        let saving = self.waiting.making.take().is_some_and(|making| making.what == Made::Clip);
        // Stopped on purpose, so a clip that was closed stays closed. Unless it was
        // closed for saving it: that is taken back.
        self.keep_trim(trim.filter(|trim| saving || self.viewer.clip == Some(trim.id)));
        self.show_banner("Stopped", now_secs);
    }

    pub(super) fn take_made_file(&mut self, now_secs: f64) {
        self.hand_over_pictures(now_secs);
        let Some(result) = self
            .export
            .running
            .as_ref()
            .and_then(|job| finished(&job.result))
        else {
            return;
        };
        let trim = self.export.running.take().and_then(|job| job.trim);
        let copied = match result {
            Ok(Finished::Copy(copied)) => Ok(copied),
            Ok(Finished::Pictures(made)) => {
                self.export.made = trim.map(|edit| TrimEdit { pictures: Some(made), ..edit });
                return self.hand_over_pictures(now_secs);
            }
            Err(error) => Err(error),
        };
        let what = self.waiting.making.take().map_or(Made::Smaller, |making| making.what);
        if copied.is_err() {
            self.keep_trim(trim);
        }
        let (text, extra_secs) = match copied {
            Ok(copied) => (told(what, &copied), 2.5),
            Err(error) if error == "Cancelled" => ("Stopped".to_owned(), 2.0),
            Err(error) => {
                let failed = match what {
                    Made::Smaller => {
                        rewarp::log::warn("ui", &format!("not compressed: {error}"));
                        "Could not compress"
                    }
                    // Logged where it went wrong, without the name of the clip that can be in it.
                    Made::Smoother => "Could not copy the clip",
                    Made::Clip => "Could not save the clip",
                };
                (format!("{failed}: {error}"), 2.0)
            }
        };
        self.show_banner(text, now_secs + extra_secs);
    }

    /// The recorder makes a clip of them. When it is just starting again, it hears of
    /// it later.
    fn hand_over_pictures(&mut self, now_secs: f64) {
        let Some(edit) = self.export.made.take_if(|_| self.link.up) else { return };
        self.waiting.making = None;
        if edit.overwrite && self.viewer.clip == Some(edit.id) {
            // It was opened again, but now its file has to be free.
            self.close_clip_modal();
        }
        self.dispatch_ipc(Request::SaveEdit(edit), now_secs);
    }
}

/// What the user is told about a copy that is ready.
fn told(what: Made, copied: &Copied) -> String {
    let mb = copied.bytes as f64 / (1024.0 * 1024.0);
    match (copied.on_clipboard, what) {
        (false, _) => format!("Saved {mb:.1} MB to {}", copied.path.display()),
        (true, _) if copied.not_smooth => "Copied without smoothness. Your graphics card can't make it.".to_owned(),
        (true, Made::Smaller) => format!("Ready: {mb:.1} MB, copied. Paste it with Ctrl+V"),
        (true, Made::Smoother | Made::Clip) => "Clip copied. Paste it anywhere with Ctrl+V".to_owned(),
    }
}
