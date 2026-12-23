//! Talking to the recorder: one background thread sends the requests in order,
//! the window shows a change at once and takes over the recorder's state when
//! it comes in.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::config::{AppConfig, LibrarySettings};
use rewarp::ipc::{ClipChange, RecorderState, Request, Reply};
use rewarp::library::{ClipRecord, ExternalClipSource};

use super::{RewarpUiState, Waker};

const RESTART_RECORDER_AFTER_SECS: f64 = 10.0;
/// Sliders change the settings many times a second; only the end result counts.
const SETTINGS_SETTLE_SECS: f64 = 0.35;

/// A request on its way to the recorder.
pub(super) struct Outgoing {
    pub(super) request: Request,
    question: bool,
    changes_before: u64,
}

impl Outgoing {
    pub(super) fn answered(&self, result: Result<Reply, String>) -> Answer {
        Answer {
            result,
            question: self.question,
            restores: matches!(self.request, Request::Restore { .. }),
            changes_before: self.changes_before,
        }
    }
}

pub(super) struct Answer {
    result: Result<Reply, String>,
    question: bool,
    /// To a request to go back to a backup.
    restores: bool,
    /// How many changes were sent up to and including this request. Requests
    /// are handled in order, so a snapshot knows exactly those changes.
    changes_before: u64,
}

impl Answer {
    /// The regular answer to "anything new?" can wait for the next frame;
    /// waking the window for each one would only cost power.
    fn is_routine(&self) -> bool {
        let snapshot = self.result.as_ref().ok().and_then(|r| r.state.as_ref());
        self.question && snapshot.is_some_and(|s| s.library.omitted)
    }
}

pub(super) struct RecorderLink {
    requests: Sender<Outgoing>,
    answers: Receiver<Answer>,
    /// Changes sent so far. Compared with `Answer::changes_before` it tells
    /// whether a snapshot is older than something already shown.
    changes_sent: Cell<u64>,
    questions_open: Cell<u32>,
    /// Changes that were not answered yet.
    changes_open: Cell<u32>,
    /// Backups that are being restored, oldest first: the clips folder at the
    /// time each was asked for. Settings wait until they are done.
    restoring: Vec<String>,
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
        first_answer: Option<&RecorderState>,
        start_recorder: fn(),
    ) -> Self {
        Self {
            requests,
            answers,
            changes_sent: Cell::new(0),
            questions_open: Cell::new(0),
            changes_open: Cell::new(0),
            restoring: Vec::new(),
            last_question_at: f64::NEG_INFINITY,
            needs_full_lists: first_answer.is_none(),
            last_auto_close: first_answer.map(|s| s.news.close_window),
            start_recorder,
            starting: Arc::default(),
            last_start_at: 0.0,
        }
    }

    /// Starts the thread that does the talking. It ends when the link is dropped.
    fn connect(first_answer: Option<&RecorderState>, waker: Waker) -> Self {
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

    fn send(&self, request: Request) {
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
            self.changes_open
                .set(self.changes_open.get() + u32::from(!question));
        }
    }

    fn next_answer(&self) -> Option<Answer> {
        self.answers.try_recv().ok().map(|answer| self.counted(answer))
    }

    /// Like `next_answer`, but waits for one.
    fn wait_for_answer(&self, at_most: Duration) -> Option<Answer> {
        self.answers.recv_timeout(at_most).ok().map(|answer| self.counted(answer))
    }

    fn counted(&self, answer: Answer) -> Answer {
        let open = if answer.question { &self.questions_open } else { &self.changes_open };
        open.set(open.get().saturating_sub(1));
        answer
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
pub(super) fn empty_snapshot(config: AppConfig) -> RecorderState {
    let mut state = RecorderState { config, ..Default::default() };
    // So that no list starts out empty.
    state.sound.outputs = vec![state.config.sound.output.clone()];
    state.sound.inputs = vec![state.config.sound.mic.device.clone()];
    state.recorder.version = env!("CARGO_PKG_VERSION").to_owned();
    state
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
        let first = rewarp::ipc::current_state();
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

    pub fn send_async(&self, req: Request) {
        self.recorder.send(req);
    }

    /// Shows the change at once, then sends it. The time is not needed.
    pub fn dispatch_ipc(&mut self, req: Request, _now_secs: f64) {
        // Waiting settings still hold the old clips folder. Sent afterwards
        // they would undo the new one, so they go first.
        if matches!(req, Request::MoveLibrary { .. }) {
            if let Some(config) = self.link.unsent.take() {
                self.show_and_send(Request::Settings(config));
            }
        }
        self.show_and_send(req);
    }

    fn show_and_send(&mut self, req: Request) {
        let req = match req {
            // They do not know yet what the backup brings, and would undo it.
            Request::Settings(config) if !self.recorder.restoring.is_empty() => {
                self.snapshot.config.clone_from(&config);
                self.link.unsent = Some(config);
                return;
            }
            req => req,
        };
        self.show_change(&req);
        self.send_async(req);
    }

    /// The same change to all these clips, as one request.
    pub fn change_clips(&mut self, ids: Vec<i64>, change: ClipChange, now_secs: f64) {
        let library = &mut self.snapshot.library;
        match ids.len() {
            0 => {}
            // Deleted alone it can be brought back with "Undo".
            1 => {
                let id = ids[0];
                if change == ClipChange::ToTrash {
                    if let Some(clip) = library.clips.iter().find(|clip| clip.id == id).cloned() {
                        library.trash.insert(0, clip);
                    }
                } else if change == ClipChange::OutOfTrash {
                    if let Some(at) = library.trash.iter().position(|clip| clip.id == id) {
                        let clip = library.trash.remove(at);
                        library.clips.push(clip);
                        self.bump_clips_rev();
                    }
                }
                self.dispatch_ipc(Request::Clip { id, change }, now_secs);
            }
            _ => self.dispatch_ipc(Request::Clips { ids, change }, now_secs),
        }
    }

    /// Whether the recorder still has to hear or answer something.
    pub(super) fn is_sending(&self) -> bool {
        self.recorder.changes_open.get() > 0 || self.link.unsent.is_some()
    }

    /// The window ends, and what is still on its way to the recorder would end
    /// with it: waits for the answers.
    pub fn finish_sending(&mut self, at_most: Duration) {
        let end = Instant::now() + at_most;
        while self.recorder.changes_open.get() > 0 {
            let left = end.saturating_duration_since(Instant::now());
            let Some(answer) = self.recorder.wait_for_answer(left) else {
                rewarp::log::warn("ui", "closed before the recorder had answered everything");
                return;
            };
            self.take_answer(answer, 0.0);
        }
    }

    pub fn push_config_update(&mut self, now_secs: f64) {
        let config = self.snapshot.config.clone();
        self.dispatch_ipc(Request::Settings(config), now_secs);
    }

    fn show_change(&mut self, req: &Request) {
        match req {
            Request::Replay(on) => self.show_replay(*on),
            Request::Source(source) => {
                self.snapshot.capture.source.clone_from(source);
            }
            Request::Settings(config) => {
                self.link.unsent = None;
                self.snapshot.config.clone_from(config);
            }
            Request::Clip { id, change: ClipChange::Star } => {
                self.change_clip(*id, |clip| clip.favorite = !clip.favorite);
            }
            Request::Clip { id, change: ClipChange::Title(title) } => {
                let title = title.trim();
                self.change_clip(*id, |clip| {
                    if !title.is_empty() {
                        clip.title = title.to_owned();
                    }
                });
            }
            Request::Clip { id, change: ClipChange::Folder(collection) } => {
                self.change_clip(*id, |clip| clip.collection.clone_from(collection));
            }
            Request::Clip { id, change: ClipChange::ToTrash } => {
                self.snapshot.library.clips.retain(|clip| clip.id != *id);
                self.snapshot.library.undo = Some(*id);
                self.bump_clips_rev();
            }
            Request::Clips { ids, change } => self.show_many(ids, change),
            // Every later change of the settings carries the folder along.
            Request::MoveLibrary { to } => {
                self.snapshot.config.library.folder.clone_from(to);
                if let Some(waiting) = &mut self.link.unsent {
                    waiting.library.folder.clone_from(to);
                }
            }
            Request::Restore { .. } => {
                let folder = self.snapshot.config.library.folder.clone();
                self.recorder.restoring.push(folder);
            }
            Request::Record => self.show_recording_toggle(),
            _ => {}
        }
    }

    fn show_many(&mut self, ids: &[i64], change: &ClipChange) {
        let ids: HashSet<i64> = ids.iter().copied().collect();
        let library = &mut self.snapshot.library;
        let wanted = |clip: &ClipRecord| ids.contains(&clip.id);
        match change {
            ClipChange::Star => {
                library.clips.iter_mut().filter(|clip| wanted(clip)).for_each(|clip| clip.favorite = !clip.favorite);
            }
            ClipChange::Folder(folder) => {
                library.clips.iter_mut().filter(|clip| wanted(clip)).for_each(|clip| clip.collection.clone_from(folder));
            }
            ClipChange::ToTrash => {
                let (gone, left): (Vec<_>, Vec<_>) = std::mem::take(&mut library.clips).into_iter().partition(wanted);
                library.clips = left;
                let before = std::mem::replace(&mut library.trash, gone);
                library.trash.extend(before);
                library.undo = None;
            }
            ClipChange::OutOfTrash => {
                let (back, left): (Vec<_>, Vec<_>) = std::mem::take(&mut library.trash).into_iter().partition(wanted);
                library.trash = left;
                library.clips.extend(back);
            }
            ClipChange::Title(_) | ClipChange::DeleteForever => {}
        }
        self.bump_clips_rev();
    }

    /// A backup was restored: its folders go into our settings too, also into
    /// those that wait to be sent.
    fn take_restored(&mut self, folder_before: &str, restored: &LibrarySettings) {
        let waiting = self.link.unsent.as_mut().map(|config| &mut config.library);
        for mine in std::iter::once(&mut self.snapshot.config.library).chain(waiting) {
            if mine.folder == folder_before {
                mine.folder.clone_from(&restored.folder);
            }
            for folder in &restored.folders {
                if !mine.folders.contains(folder) {
                    mine.folders.push(folder.clone());
                }
            }
            for folder in &restored.trashed {
                if !mine.trashed.iter().any(|known| known.name == folder.name) {
                    mine.trashed.push(folder.clone());
                }
            }
            mine.real_files = restored.real_files;
            mine.trash_days = restored.trash_days;
        }
    }

    fn show_replay(&mut self, on: bool) {
        self.snapshot.capture.wanted = on;
        self.snapshot.config.replay.on = on;
        if !on {
            self.snapshot.capture.running = false;
        }
        // Settings that are about to be sent must not switch it back.
        if let Some(waiting) = &mut self.link.unsent {
            waiting.replay.on = on;
        }
    }

    fn show_recording_toggle(&mut self) {
        let snapshot = &mut self.snapshot;
        let countdown = snapshot.config.replay.countdown_secs;
        if snapshot.recording.countdown > 0 {
            snapshot.recording.countdown = 0;
        } else if !snapshot.recording.on && countdown > 0 {
            snapshot.recording.countdown = countdown;
        } else {
            snapshot.recording.on = !snapshot.recording.on;
        }
        if !snapshot.recording.on {
            snapshot.recording.secs = 0;
        }
    }

    fn change_clip(&mut self, id: i64, change: impl FnOnce(&mut ClipRecord)) {
        if let Some(clip) = self.snapshot.library.clips.iter_mut().find(|clip| clip.id == id) {
            change(clip);
        }
        self.bump_clips_rev();
    }

    fn bump_clips_rev(&mut self) {
        self.clips_rev = self.clips_rev.wrapping_add(1);
    }

    pub(super) fn take_over_snapshot(&mut self, mut new: RecorderState) {
        let held = &mut self.snapshot;
        if new.library.omitted {
            // A restarted recorder counts its revisions anew, so "nothing
            // changed" may be a coincidence. Ask it for the real lists.
            if new.recorder.pid != held.recorder.pid {
                self.recorder.needs_full_lists = true;
            }
            new.library.clips = std::mem::take(&mut held.library.clips);
            new.library.trash = std::mem::take(&mut held.library.trash);
            new.library.omitted = false;
        } else {
            self.recorder.needs_full_lists = false;
            if new.library.clips != held.library.clips || new.library.trash != held.library.trash {
                self.clips_rev = self.clips_rev.wrapping_add(1);
            }
        }
        if self.link.unsent.is_some() {
            std::mem::swap(&mut new.config, &mut held.config);
        }
        self.snapshot = new;
        self.link.answered = true;
        self.notice_auto_close();
    }

    /// The recorder counts up when it wants the window closed for a game.
    fn notice_auto_close(&mut self) {
        let counter = self.snapshot.news.close_window;
        // The first number we hear says nothing: it may be hours old. A lower
        // one means the recorder was restarted.
        let seen = self.recorder.last_auto_close.replace(counter);
        if seen.is_some_and(|seen| counter > seen) {
            self.frame.close_now = true;
            self.frame.may_close = true;
        }
    }

    fn take_reveal_results(&mut self, now_secs: f64) -> bool {
        let mut any = false;
        while let Ok(opened) = self.reveal_rx.try_recv() {
            any = true;
            if !opened {
                let text = rewarp::i18n::tr_dyn(
                    self.snapshot.config.app.language,
                    "This file is not where it was",
                )
                .to_owned();
                self.show_banner(text, now_secs);
            }
        }
        any
    }

    fn take_bulk_export(&mut self, now_secs: f64) -> bool {
        let Some(result) = self.waiting.export.as_ref().map(Receiver::try_recv) else {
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
        self.waiting.export = None;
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
        self.link.up = answer.result.is_ok();
        if answer.restores && !self.recorder.restoring.is_empty() {
            let folder_before = self.recorder.restoring.remove(0);
            let now = answer.result.as_ref().ok().and_then(|reply| reply.state.as_ref());
            if let Some(now) = now {
                self.take_restored(&folder_before, &now.config.library);
            }
        }
        let Ok(response) = answer.result else {
            self.recorder.needs_full_lists = true;
            return;
        };
        if !response.ok && !answer.question {
            // The change is already on screen but did not happen. The recorder
            // sees no news in that, so ask for its lists explicitly.
            self.recorder.needs_full_lists = true;
        }
        if let Some(snapshot) = response.state {
            // An older snapshot would undo what is already shown.
            if answer.changes_before == self.recorder.changes_sent.get() {
                self.take_over_snapshot(snapshot);
            }
        }
        if let Some(sources) = response.found {
            self.take_external_sources(sources);
        }
        if let Some(message) = response.message {
            self.take_message(message, now_secs);
        }
    }

    fn take_external_sources(&mut self, sources: Vec<ExternalClipSource>) {
        self.import.ticked = vec![true; sources.len()];
        self.import.found = sources;
        self.import.looked = true;
        self.import.preview = None;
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
        if due && !self.link.up && !self.frame.quit.load(Ordering::Relaxed) {
            self.recorder.last_start_at = now_secs;
            self.recorder.start_in_background();
        }
    }

    fn send_settled_settings(&mut self, ctx: &egui::Context, now_secs: f64) {
        // While the button is down a slider is still being dragged. Letting it
        // go draws a frame by itself.
        if self.link.unsent.is_none() || ctx.input(|i| i.pointer.primary_down()) {
            return;
        }
        // The answer to that draws a frame as well.
        if !self.recorder.restoring.is_empty() {
            return;
        }
        if now_secs - self.link.send_at < SETTINGS_SETTLE_SECS {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if let Some(config) = self.link.unsent.take() {
            self.dispatch_ipc(Request::Settings(config), now_secs);
        }
    }

    pub(super) fn pace(&self, in_background: bool) -> Pace {
        let snapshot = &self.snapshot;
        let (ask_every_secs, repaint_ms) = if !self.link.up {
            (0.25, 120)
        } else if in_background {
            (1.5, 1500)
        } else if snapshot.recording.on {
            (0.25, 150)
        } else if snapshot.recording.countdown > 0 || self.waiting.compress.is_some() {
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
                Request::State
            } else {
                // The recorder's own number, not the `clips_rev` of the window.
                Request::StateSince(self.snapshot.library.rev)
            });
        }
        ctx.request_repaint_after(Duration::from_millis(pace.repaint_ms));
    }
}
