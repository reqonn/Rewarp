//! Talking to the recorder: one background thread sends the requests in order,
//! the window shows a change at once and takes over the recorder's state when
//! it comes in.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rewarp::config::AppConfig;
use rewarp::ipc::{DaemonSnapshot, IpcRequest, IpcResponse};
use rewarp::library::{ClipRecord, ExternalClipSource};

use super::{RewarpUiState, Waker};

const RESTART_RECORDER_AFTER_SECS: f64 = 10.0;
/// Sliders change the settings many times a second; only the end result counts.
const SETTINGS_SETTLE_SECS: f64 = 0.35;

/// A request on its way to the recorder.
pub(super) struct Outgoing {
    pub(super) request: IpcRequest,
    question: bool,
    changes_before: u64,
}

impl Outgoing {
    pub(super) fn answered(&self, result: Result<IpcResponse, String>) -> Answer {
        Answer {
            result,
            question: self.question,
            changes_before: self.changes_before,
        }
    }
}

pub(super) struct Answer {
    result: Result<IpcResponse, String>,
    question: bool,
    /// How many changes were sent up to and including this request. Requests
    /// are handled in order, so a snapshot knows exactly those changes.
    changes_before: u64,
}

impl Answer {
    /// The regular answer to "anything new?" can wait for the next frame;
    /// waking the window for each one would only cost power.
    fn is_routine(&self) -> bool {
        let snapshot = self.result.as_ref().ok().and_then(|r| r.snapshot.as_ref());
        self.question && snapshot.is_some_and(|s| s.clips_omitted)
    }
}

pub(super) struct RecorderLink {
    requests: Sender<Outgoing>,
    answers: Receiver<Answer>,
    /// Changes sent so far. Compared with `Answer::changes_before` it tells
    /// whether a snapshot is older than something already shown.
    changes_sent: Cell<u64>,
    questions_open: Cell<u32>,
    last_question_at: f64,
    /// The lists held here cannot be trusted: ask for them, changed or not.
    pub(super) needs_full_lists: bool,
    /// `None` until the recorder has answered once.
    last_auto_close: Option<u64>,
    start_recorder: fn(),
    starting: Arc<AtomicBool>,
    last_start_at: f64,
}

impl RecorderLink {
    pub(super) fn new(
        requests: Sender<Outgoing>,
        answers: Receiver<Answer>,
        first_answer: Option<&DaemonSnapshot>,
        start_recorder: fn(),
    ) -> Self {
        Self {
            requests,
            answers,
            changes_sent: Cell::new(0),
            questions_open: Cell::new(0),
            last_question_at: f64::NEG_INFINITY,
            needs_full_lists: first_answer.is_none(),
            last_auto_close: first_answer.map(|s| s.auto_close_ui_counter),
            start_recorder,
            starting: Arc::default(),
            last_start_at: 0.0,
        }
    }

    /// Starts the thread that does the talking. It ends when the link is dropped.
    fn connect(first_answer: Option<&DaemonSnapshot>, waker: Waker) -> Self {
        let (request_tx, request_rx) = channel::<Outgoing>();
        let (answer_tx, answer_rx) = channel();
        thread::spawn(move || {
            for outgoing in request_rx {
                let result = rewarp::ipc::send_request(&outgoing.request);
                let answer = outgoing.answered(result);
                let routine = answer.is_routine();
                if answer_tx.send(answer).is_err() {
                    return;
                }
                if !routine {
                    waker.wake();
                }
            }
        });
        Self::new(
            request_tx,
            answer_rx,
            first_answer,
            rewarp::ipc::ensure_daemon_running,
        )
    }

    fn send(&self, request: IpcRequest) {
        let question = request.is_question();
        let changes_before = self.changes_sent.get() + u64::from(!question);
        // Only count what really left; the thread may be gone.
        if self
            .requests
            .send(Outgoing {
                request,
                question,
                changes_before,
            })
            .is_ok()
        {
            self.changes_sent.set(changes_before);
            self.questions_open
                .set(self.questions_open.get() + u32::from(question));
        }
    }

    fn next_answer(&self) -> Option<Answer> {
        let answer = self.answers.try_recv().ok()?;
        if answer.question {
            self.questions_open
                .set(self.questions_open.get().saturating_sub(1));
        }
        Some(answer)
    }

    /// Never runs two starts at once.
    fn start_in_background(&self) {
        if self.starting.swap(true, Ordering::AcqRel) {
            return;
        }
        let (start, starting) = (self.start_recorder, self.starting.clone());
        thread::spawn(move || {
            start();
            starting.store(false, Ordering::Release);
        });
    }
}

/// What the window shows until the recorder answers.
pub(super) fn empty_snapshot(config: AppConfig) -> DaemonSnapshot {
    DaemonSnapshot {
        clips_rev: 0,
        clips_omitted: false,
        config,
        hardware: Default::default(),
        replay_on: false,
        capture_active: false,
        active_game: None,
        manual_source: None,
        ring_buffer_bytes: 0,
        clips: Vec::new(),
        used_storage_bytes: 0,
        audio_outputs: vec!["Default System Output".to_owned()],
        audio_inputs: vec!["Default Input Device".to_owned()],
        recent_events: Vec::new(),
        pending_undo_clip_id: None,
        daemon_ram_mb: 0.0,
        clip_flash_counter: 0,
        auto_close_ui_counter: 0,
        daemon_pid: 0,
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        recording_active: false,
        recording_elapsed_secs: 0,
        recording_countdown: 0,
        recording_target_name: None,
        active_audio_apps: Vec::new(),
        trashed_clips: Vec::new(),
        taken_hotkeys: Vec::new(),
        last_screenshot_path: None,
        running_games: Vec::new(),
        preferred_game: None,
        last_backup_unix: 0,
        backups_rev: 0,
    }
}

/// How often to ask the recorder, and when to draw again at the latest.
#[derive(Debug, PartialEq)]
pub(super) struct Pace {
    pub(super) ask_every_secs: f64,
    pub(super) repaint_ms: u64,
}

impl RewarpUiState {
    pub fn connect_and_init() -> Self {
        let waker = Waker::default();
        let first = rewarp::ipc::current_snapshot();
        let answered = first.is_some();
        let recorder = RecorderLink::connect(first.as_ref(), waker.clone());
        if !answered {
            recorder.start_in_background();
        }
        let snapshot = first.unwrap_or_else(|| {
            empty_snapshot(AppConfig::load_from_dir(&AppConfig::app_data_dir()))
        });
        let mut state = Self::new(snapshot, answered, recorder, waker);
        state.trigger_update_check(false);
        state
    }

    /// Takes in everything the background threads have finished. Once a frame.
    pub fn poll_background_ipc(&mut self, ctx: &egui::Context, now_secs: f64) {
        self.waker.attach(ctx);

        let mut changed = self.take_reveal_results(now_secs);
        changed |= self.take_thumbnails(ctx);
        changed |= self.take_game_icons();
        changed |= self.take_bulk_export(now_secs);
        changed |= self.take_answers(now_secs);
        if changed {
            ctx.request_repaint();
        }

        self.restart_lost_recorder(now_secs);
        self.send_settled_settings(ctx, now_secs);
        self.poll_updates();
        self.take_edited_copy(now_secs);
        self.take_compressed(now_secs);
        self.ask_for_news(ctx, now_secs);
    }

    pub fn send_async(&self, req: IpcRequest) {
        self.recorder.send(req);
    }

    /// Shows the change at once, then sends it. The time is not needed.
    pub fn dispatch_ipc(&mut self, req: IpcRequest, _now_secs: f64) {
        // Waiting settings still hold the old clips folder. Sent afterwards
        // they would undo the new one, so they go first.
        if matches!(req, IpcRequest::SetClipsFolder { .. }) {
            if let Some(config) = self.pending_config_update.take() {
                self.show_and_send(IpcRequest::UpdateConfig(config));
            }
        }
        self.show_and_send(req);
    }

    fn show_and_send(&mut self, req: IpcRequest) {
        self.show_change(&req);
        self.send_async(req);
    }

    pub fn push_config_update(&mut self, now_secs: f64) {
        let config = self.snapshot.config.clone();
        self.dispatch_ipc(IpcRequest::UpdateConfig(config), now_secs);
    }

    fn show_change(&mut self, req: &IpcRequest) {
        match req {
            IpcRequest::SetReplay(on) => self.show_replay(*on),
            IpcRequest::SetCaptureSource(source) => {
                self.snapshot.manual_source.clone_from(source);
            }
            IpcRequest::UpdateConfig(config) => {
                self.pending_config_update = None;
                self.snapshot.config.clone_from(config);
            }
            IpcRequest::ToggleFavorite { id } => {
                self.change_clip(*id, |clip| clip.favorite = !clip.favorite);
            }
            IpcRequest::RenameClip { id, title } => {
                let title = title.trim();
                self.change_clip(*id, |clip| {
                    if !title.is_empty() {
                        clip.title = title.to_owned();
                    }
                });
            }
            IpcRequest::SetCollection { id, collection } => {
                self.change_clip(*id, |clip| clip.collection.clone_from(collection));
            }
            IpcRequest::DeleteClip { id } => {
                self.snapshot.clips.retain(|clip| clip.id != *id);
                self.snapshot.pending_undo_clip_id = Some(*id);
                self.bump_clips_rev();
            }
            IpcRequest::ToggleRecording => self.show_recording_toggle(),
            _ => {}
        }
    }

    fn show_replay(&mut self, on: bool) {
        self.snapshot.replay_on = on;
        self.snapshot.config.replay_on = on;
        if !on {
            self.snapshot.capture_active = false;
        }
        // Settings that are about to be sent must not switch it back.
        if let Some(waiting) = &mut self.pending_config_update {
            waiting.replay_on = on;
        }
    }

    fn show_recording_toggle(&mut self) {
        let snapshot = &mut self.snapshot;
        let countdown = snapshot.config.record_countdown_secs;
        if snapshot.recording_countdown > 0 {
            snapshot.recording_countdown = 0;
        } else if !snapshot.recording_active && countdown > 0 {
            snapshot.recording_countdown = countdown;
        } else {
            snapshot.recording_active = !snapshot.recording_active;
        }
        if !snapshot.recording_active {
            snapshot.recording_elapsed_secs = 0;
        }
    }

    fn change_clip(&mut self, id: i64, change: impl FnOnce(&mut ClipRecord)) {
        if let Some(clip) = self.snapshot.clips.iter_mut().find(|clip| clip.id == id) {
            change(clip);
        }
        self.bump_clips_rev();
    }

    fn bump_clips_rev(&mut self) {
        self.clips_rev = self.clips_rev.wrapping_add(1);
    }

    pub(super) fn take_over_snapshot(&mut self, mut new: DaemonSnapshot) {
        let held = &mut self.snapshot;
        if new.clips_omitted {
            // A restarted recorder counts its revisions anew, so "nothing
            // changed" may be a coincidence. Ask it for the real lists.
            if new.daemon_pid != held.daemon_pid {
                self.recorder.needs_full_lists = true;
            }
            new.clips = std::mem::take(&mut held.clips);
            new.trashed_clips = std::mem::take(&mut held.trashed_clips);
            new.clips_omitted = false;
        } else {
            self.recorder.needs_full_lists = false;
            if new.clips != held.clips || new.trashed_clips != held.trashed_clips {
                self.clips_rev = self.clips_rev.wrapping_add(1);
            }
        }
        if self.pending_config_update.is_some() {
            std::mem::swap(&mut new.config, &mut held.config);
        }
        self.snapshot = new;
        self.snapshot_loaded = true;
        self.notice_auto_close();
    }

    /// The recorder counts up when it wants the window closed for a game.
    fn notice_auto_close(&mut self) {
        let counter = self.snapshot.auto_close_ui_counter;
        // The first number we hear says nothing: it may be hours old. A lower
        // one means the recorder was restarted.
        let seen = self.recorder.last_auto_close.replace(counter);
        if seen.is_some_and(|seen| counter > seen) {
            self.should_auto_close_now = true;
            self.allow_close_now = true;
        }
    }

    fn take_reveal_results(&mut self, now_secs: f64) -> bool {
        let mut any = false;
        while let Ok(opened) = self.reveal_rx.try_recv() {
            any = true;
            if !opened {
                let text = rewarp::i18n::tr_dyn(
                    self.snapshot.config.language,
                    "Couldn't open the folder — the file may have been moved",
                )
                .to_owned();
                self.show_banner(text, now_secs);
            }
        }
        any
    }

    fn take_bulk_export(&mut self, now_secs: f64) -> bool {
        let Some(result) = self.bulk_export_rx.as_ref().map(Receiver::try_recv) else {
            return false;
        };
        match result {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {}
            Ok((copied, 0)) => {
                self.show_banner(format!("Copied {copied} clips to folder"), now_secs);
            }
            Ok((copied, failed)) => {
                self.show_banner(format!("Copied {copied} clips, {failed} failed"), now_secs);
            }
        }
        self.bulk_export_rx = None;
        true
    }

    fn take_answers(&mut self, now_secs: f64) -> bool {
        let mut any = false;
        while let Some(answer) = self.recorder.next_answer() {
            any = true;
            self.take_answer(answer, now_secs);
        }
        any
    }

    fn take_answer(&mut self, answer: Answer, now_secs: f64) {
        self.daemon_connected = answer.result.is_ok();
        let Ok(response) = answer.result else {
            self.recorder.needs_full_lists = true;
            return;
        };
        if !response.ok && !answer.question {
            // The change is already on screen but did not happen. The recorder
            // sees no news in that, so ask for its lists explicitly.
            self.recorder.needs_full_lists = true;
        }
        if let Some(snapshot) = response.snapshot {
            // An older snapshot would undo what is already shown.
            if answer.changes_before == self.recorder.changes_sent.get() {
                self.take_over_snapshot(snapshot);
            }
        }
        if let Some(sources) = response.external_sources {
            self.take_external_sources(sources);
        }
        if let Some(message) = response.message {
            self.take_message(message, now_secs);
        }
    }

    fn take_external_sources(&mut self, sources: Vec<ExternalClipSource>) {
        self.external_selected = vec![true; sources.len()];
        self.external_sources = sources;
        self.external_scan_done = true;
        self.external_preview_idx = None;
    }

    fn take_message(&mut self, message: String, now_secs: f64) {
        const PICTURES_CHANGED: [&str; 3] = ["Trimmed", "Saved edits to", "Library updated:"];
        if message == "Settings applied" {
            return;
        }
        if PICTURES_CHANGED.iter().any(|part| message.contains(part)) {
            self.forget_all_thumbnails();
        }
        self.show_banner(message, now_secs);
    }

    fn restart_lost_recorder(&mut self, now_secs: f64) {
        let due = now_secs - self.recorder.last_start_at > RESTART_RECORDER_AFTER_SECS;
        if due && !self.daemon_connected && !self.quit.load(Ordering::Relaxed) {
            self.recorder.last_start_at = now_secs;
            self.recorder.start_in_background();
        }
    }

    fn send_settled_settings(&mut self, ctx: &egui::Context, now_secs: f64) {
        // While the button is down a slider is still being dragged. Letting it
        // go draws a frame by itself.
        if self.pending_config_update.is_none() || ctx.input(|i| i.pointer.primary_down()) {
            return;
        }
        if now_secs - self.pending_config_at < SETTINGS_SETTLE_SECS {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if let Some(config) = self.pending_config_update.take() {
            self.dispatch_ipc(IpcRequest::UpdateConfig(config), now_secs);
        }
    }

    pub(super) fn pace(&self, in_background: bool) -> Pace {
        let snapshot = &self.snapshot;
        let (ask_every_secs, repaint_ms) = if !self.daemon_connected {
            (0.25, 120)
        } else if in_background {
            (1.5, 1500)
        } else if snapshot.recording_active {
            (0.25, 150)
        } else if snapshot.recording_countdown > 0 || self.export_progress.is_some() {
            (0.25, 1000)
        } else {
            (1.0, 1000)
        };
        Pace {
            ask_every_secs,
            repaint_ms,
        }
    }

    fn ask_for_news(&mut self, ctx: &egui::Context, now_secs: f64) {
        let in_background = ctx.input(|i| i.viewport().minimized == Some(true) || !i.focused);
        let pace = self.pace(in_background);
        let due = now_secs - self.recorder.last_question_at >= pace.ask_every_secs;
        if due && self.recorder.questions_open.get() == 0 {
            self.recorder.last_question_at = now_secs;
            self.send_async(if self.recorder.needs_full_lists {
                IpcRequest::GetSnapshot
            } else {
                // The recorder's own number, not the `clips_rev` of the window.
                IpcRequest::GetSnapshotSince(self.snapshot.clips_rev)
            });
        }
        ctx.request_repaint_after(Duration::from_millis(pace.repaint_ms));
    }
}
