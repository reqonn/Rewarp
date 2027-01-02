//! Talking to the recorder: a background thread sends the requests in order, and
//! a second one what cannot wait behind something long. The window shows a change
//! at once and takes over the recorder's state when it comes in.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rewarp::config::{AppConfig, LibrarySettings};
use rewarp::ipc::{ClipChange, NoAnswer, RecorderState, Reply, Request, TrimEdit};
use rewarp::library::{clips_in_words, FoundFolder, SavedClip};
use rewarp::win32::unix_time;

use super::making::throw_away_pictures;
use super::{RewarpUiState, Waker};

const RESTART_RECORDER_AFTER_SECS: f64 = 10.0;
/// Before the window says that the recorder is gone. One answer can take 3
/// seconds on a busy PC, and a recorder that crashed is back sooner.
const LOST_AFTER_SECS: f64 = 4.0;
/// Sliders change the settings many times a second; only the end result counts.
const SETTINGS_SETTLE_SECS: f64 = 0.35;

/// A request on its way to the recorder.
pub(super) struct Outgoing {
    pub(super) request: Request,
    question: bool,
    changes_before: u64,
    /// Goes ahead of something long that was asked for before.
    pub(super) overtakes: bool,
}

impl Outgoing {
    /// Others that set the recording wait for this one.
    fn is_in_turn(&self) -> bool {
        self.request.sets_recording() && !self.overtakes
    }

    pub(super) fn answered(&self, result: Result<Reply, NoAnswer>) -> Answer {
        Answer {
            result,
            question: self.question,
            restores: matches!(self.request, Request::Restore { .. }),
            edit: if let Request::SaveEdit(edit) = &self.request { Some(edit.clone()) } else { None },
            changes_before: self.changes_before,
            overtook: self.overtakes,
            long: self.request.takes_long(),
            in_turn: self.is_in_turn(),
        }
    }
}

pub(super) struct Answer {
    result: Result<Reply, NoAnswer>,
    question: bool,
    /// To a request to go back to a backup.
    restores: bool,
    /// The edit that was to be saved.
    edit: Option<TrimEdit>,
    /// How many changes were sent up to and including this request. Requests
    /// are handled in order, so a snapshot knows exactly those changes, unless
    /// it `overtook` some of them.
    changes_before: u64,
    overtook: bool,
    long: bool,
    in_turn: bool,
}

impl Answer {
    /// The regular answer to "anything new?" can wait for the next frame;
    /// waking the window for each one would only cost power.
    fn is_routine(&self) -> bool {
        let snapshot = self.result.as_ref().ok().and_then(|r| r.state.as_ref());
        self.question && snapshot.is_some_and(|s| s.library.omitted)
    }
}

/// Gives the recorder one request after the other until the window ends. At the
/// start it may not run yet, and is `silent`.
fn talk(next: impl Fn() -> Option<Outgoing>, answers: &Sender<Answer>, waker: &Waker, mut silent: bool) {
    while let Some(outgoing) = next() {
        let result = rewarp::ipc::ask_and_wait(&outgoing.request);
        let was_silent = std::mem::replace(&mut silent, result.is_err());
        if let (Err(e), false) = (&result, was_silent) {
            rewarp::log::warn("ipc", &format!("no answer from the recorder: {e}"));
        }
        let answer = outgoing.answered(result);
        let routine = answer.is_routine();
        if answers.send(answer).is_err() {
            return;
        }
        if !routine {
            waker.wake();
        }
    }
}

/// The requests that wait for their turn.
struct Queue(Mutex<Receiver<Outgoing>>);

impl Queue {
    /// The next one, as soon as there is one. `None` at the end.
    fn next(&self) -> Option<Outgoing> {
        self.0.lock().ok()?.recv().ok()
    }

    /// Something long, like an import, keeps all others waiting. At the end the
    /// window gives them to the recorder by itself: that can do several things at
    /// once, and finishes them when the window is gone. Returns how many.
    fn hand_over(&self, give: impl Fn(&Request)) -> usize {
        // Whoever waits for the next one holds this, and then there is none.
        let Ok(waiting) = self.0.try_lock() else { return 0 };
        waiting.try_iter().filter(|outgoing| !outgoing.question).map(|outgoing| give(&outgoing.request)).count()
    }
}

/// An edit that was to be saved, without an answer. What became of it shows when a
/// recorder answers again.
struct Unanswered {
    edit: TrimEdit,
    /// Which recorder may still be busy with it, if it may.
    busy: Option<u32>,
    /// Size of the clip at that time.
    bytes: Option<u64>,
}

pub(super) struct RecorderLink {
    requests: Sender<Outgoing>,
    /// For those that overtake. `None` in tests, which play the recorder.
    fast: Option<Sender<Outgoing>>,
    queue: Option<Arc<Queue>>,
    answers: Receiver<Answer>,
    /// Changes sent so far. Compared with `Answer::changes_before` it tells
    /// whether a snapshot is older than something already shown.
    changes_sent: Cell<u64>,
    questions_open: Cell<u32>,
    /// Changes that were not answered yet, how many of them take long, and how
    /// many set the recording and wait behind the others.
    changes_open: Cell<u32>,
    long_open: Cell<u32>,
    in_turn_open: Cell<u32>,
    /// Requests that overtook others and were not answered yet.
    fast_open: Cell<u32>,
    /// Backups that are being restored, oldest first: the clips folder at the
    /// time each was asked for. Settings wait until they are done.
    restoring: Vec<String>,
    /// An edit that did not become a file, and those nobody knows that of yet.
    not_saved: Option<TrimEdit>,
    unanswered: Vec<Unanswered>,
    last_question_at: f64,
    /// The lists held here cannot be trusted: ask for them, changed or not.
    pub(super) needs_full_lists: bool,
    /// `None` until the recorder has answered once.
    last_auto_close: Option<u64>,
    /// The last clip that was opened because of its card: which recorder said so, and which time.
    clip_shown: Option<(u32, u32)>,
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
            fast: None,
            queue: None,
            answers,
            changes_sent: Cell::new(0),
            questions_open: Cell::new(0),
            changes_open: Cell::new(0),
            long_open: Cell::new(0),
            in_turn_open: Cell::new(0),
            fast_open: Cell::new(0),
            restoring: Vec::new(),
            not_saved: None,
            unanswered: Vec::new(),
            last_question_at: f64::NEG_INFINITY,
            needs_full_lists: first_answer.is_none(),
            last_auto_close: first_answer.map(|s| s.news.close_window),
            clip_shown: None,
            start_recorder,
            starting: Arc::default(),
            last_start_at: 0.0,
        }
    }

    /// Starts the threads that do the talking. They end when the link is dropped.
    fn connect(first_answer: Option<&RecorderState>, waker: Waker, start_recorder: fn()) -> Self {
        let (request_tx, request_rx) = channel::<Outgoing>();
        let (fast_tx, fast_rx) = channel::<Outgoing>();
        let (answer_tx, answer_rx) = channel();
        let queue = Arc::new(Queue(Mutex::new(request_rx)));
        let waiting = queue.clone();
        let silent = first_answer.is_none();
        let (answers, woken) = (answer_tx.clone(), waker.clone());
        thread::spawn(move || talk(|| waiting.next(), &answer_tx, &waker, silent));
        thread::spawn(move || talk(|| fast_rx.recv().ok(), &answers, &woken, false));
        let link = Self::new(request_tx, answer_rx, first_answer, start_recorder);
        Self { queue: Some(queue), fast: Some(fast_tx), ..link }
    }

    fn send(&self, request: Request) {
        let question = request.is_question();
        let changes_before = self.changes_sent.get() + u64::from(!question);
        let long = request.takes_long();
        // A clip saved after an import would not have the right moment any more.
        let has_to_wait = request.sets_recording() && self.in_turn_open.get() > 0;
        // Those on the fast way keep their order too, also when the long one is done.
        let fast_way = self.long_open.get() > 0 || self.fast_open.get() > 0;
        let overtakes = fast_way && request.is_for_now() && !has_to_wait;
        let lane = self.fast.as_ref().filter(|_| overtakes).unwrap_or(&self.requests);
        let outgoing = Outgoing { request, question, changes_before, overtakes };
        let in_turn = outgoing.is_in_turn();
        // Only count what really left; the thread may be gone.
        if lane.send(outgoing).is_ok() {
            self.long_open.set(self.long_open.get() + u32::from(long));
            self.in_turn_open.set(self.in_turn_open.get() + u32::from(in_turn));
            self.fast_open.set(self.fast_open.get() + u32::from(overtakes));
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
        let others = [(&self.long_open, answer.long), (&self.in_turn_open, answer.in_turn), (&self.fast_open, answer.overtook)];
        for (open, was) in others {
            open.set(open.get().saturating_sub(u32::from(was)));
        }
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
pub(super) fn blank_state(config: AppConfig) -> RecorderState {
    let mut state = RecorderState { config, ..Default::default() };
    // So that no list starts out empty.
    state.sound.outputs = vec![state.config.sound.output.clone()];
    state.sound.inputs = vec![state.config.sound.mic.device.clone()];
    state.recorder.version = env!("CARGO_PKG_VERSION").to_owned();
    state
}

/// How much of the window can be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sight {
    Front,
    /// Another window is the one in use. This one may still be seen, as on a
    /// second screen.
    Behind,
    Minimized,
}

/// How often to ask the recorder, and when to draw again at the latest.
#[derive(Debug, PartialEq)]
pub(super) struct Pace {
    pub(super) ask_every_secs: f64,
    pub(super) repaint_ms: u64,
}

impl RewarpUiState {
    /// `only_photo`: the window of a single screenshot. The recorder may be off
    /// on purpose then, and the main window looks for updates.
    pub fn connected(only_photo: bool) -> Self {
        let waker = Waker::default();
        let first = rewarp::ipc::current_state();
        let answered = first.is_some();
        let start: fn() = if only_photo { || () } else { rewarp::ipc::keep_recorder_running };
        let recorder = RecorderLink::connect(first.as_ref(), waker.clone(), start);
        if !answered {
            recorder.start_in_background();
        }
        let snapshot = first.unwrap_or_else(|| {
            blank_state(AppConfig::read_from(&AppConfig::rewarp_folder()))
        });
        let mut state = Self::new(snapshot, answered, recorder, waker);
        state.only_photo = only_photo;
        state.look_for_update(false);
        state
    }

    /// Takes in everything the background threads have finished. Once a frame.
    pub fn take_in_results(&mut self, ctx: &egui::Context, now_secs: f64) {
        self.waker.attach(ctx);

        let mut changed = self.take_reveal_results(now_secs);
        changed |= self.take_thumbnails(ctx);
        changed |= self.take_game_icons();
        changed |= self.take_bulk_export(now_secs);
        changed |= self.take_answers(now_secs);
        self.take_edited_copy(now_secs);
        self.take_made_file(now_secs);
        self.open_unsaved_edit(ctx, now_secs);
        if changed {
            ctx.request_repaint();
        }

        self.notice_silence(now_secs);
        self.restart_lost_recorder(now_secs);
        self.send_settled_settings(ctx, now_secs);
        self.poll_updates();
        self.ask_for_news(ctx, now_secs);
    }

    pub fn send_aside(&self, req: Request) {
        self.recorder.send(req);
    }

    /// Shows the change at once, then sends it.
    pub fn ask_recorder(&mut self, req: Request) {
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
        self.send_aside(req);
    }

    /// The same change to all these clips, as one request.
    pub fn change_clips(&mut self, ids: Vec<i64>, change: ClipChange) {
        let library = &mut self.snapshot.library;
        match ids.len() {
            0 => {}
            // Deleted alone it can be brought back with "Undo".
            1 => {
                let id = ids[0];
                if change == ClipChange::ToTrash {
                    if let Some(clip) = library.clip(id).cloned() {
                        library.trash.insert(0, clip);
                    }
                } else if change == ClipChange::OutOfTrash {
                    if let Some(at) = library.trash.iter().position(|clip| clip.id == id) {
                        let clip = library.trash.remove(at);
                        library.clips.push(clip);
                        self.bump_clips_rev();
                    }
                }
                self.ask_recorder(Request::Clip { id, change });
            }
            _ => self.ask_recorder(Request::Clips { ids, change }),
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
                let give = |request: &Request| {
                    rewarp::ipc::hand_over(request);
                };
                let given = self.recorder.queue.as_ref().map_or(0, |queue| queue.hand_over(give));
                rewarp::log::warn("ui", &format!("closed before everything was answered; {given} changes handed over"));
                return;
            };
            self.take_answer(answer, 0.0);
        }
    }

    /// What the recorder is told at the very end. While it is restoring a backup
    /// it has newer settings than the window.
    pub fn last_words(&self, config: &AppConfig) -> Request {
        if self.recorder.restoring.is_empty() {
            Request::Settings(config.clone())
        } else {
            Request::Window(config.window.clone())
        }
    }

    pub fn send_settings(&mut self) {
        let config = self.snapshot.config.clone();
        self.ask_recorder(Request::Settings(config));
    }

    fn show_change(&mut self, req: &Request) {
        match req {
            Request::Replay(on) => self.show_replay(*on),
            Request::Microphone(on) => {
                self.snapshot.config.sound.mic.on = *on;
                if let Some(waiting) = &mut self.link.unsent {
                    waiting.sound.mic.on = *on;
                }
            }
            Request::Source(source) => {
                self.snapshot.capture.source.clone_from(source);
            }
            Request::Settings(config) => {
                self.link.unsent = None;
                self.snapshot.config.clone_from(config);
            }
            Request::Window(window) => {
                self.snapshot.config.window.clone_from(window);
                if let Some(waiting) = &mut self.link.unsent {
                    waiting.window.clone_from(window);
                }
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
            Request::Limit { gb, delete_oldest, .. } => {
                let waiting = self.link.unsent.as_mut();
                for config in std::iter::once(&mut self.snapshot.config).chain(waiting) {
                    (config.library.limit_gb, config.library.delete_oldest) = (*gb, *delete_oldest);
                }
            }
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
        let wanted = |clip: &SavedClip| ids.contains(&clip.id);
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
            snapshot.recording.since = unix_time();
        }
        if !snapshot.recording.on {
            (snapshot.recording.secs, snapshot.recording.since) = (0, 0);
        }
    }

    fn change_clip(&mut self, id: i64, change: impl FnOnce(&mut SavedClip)) {
        if let Some(clip) = self.snapshot.library.clips.iter_mut().find(|clip| clip.id == id) {
            change(clip);
        }
        self.bump_clips_rev();
    }

    fn bump_clips_rev(&mut self) {
        self.clips_rev = self.clips_rev.wrapping_add(1);
    }

    pub(super) fn take_over_snapshot(&mut self, mut new: RecorderState) {
        self.link.counted_folder.clone_from(&new.config.library.folder);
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
        while let Ok(opened) = self.explorer_results.try_recv() {
            any = true;
            if !opened {
                self.show_banner("This file is not where it was".to_owned(), now_secs);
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
            Ok((copied, failed)) => {
                let told = format!("{} copied", clips_in_words(copied));
                self.show_banner(if failed > 0 { format!("{told}, {failed} failed") } else { told }, now_secs);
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

    pub(super) fn open_again(&mut self, edit: TrimEdit) {
        self.recorder.not_saved = Some(edit);
    }

    /// The clip opens again as it was edited, unless something else was begun.
    fn open_unsaved_edit(&mut self, ctx: &egui::Context, now_secs: f64) {
        let Some(edit) = self.recorder.not_saved.take() else { return };
        let busy = self.viewer.clip.is_some() || self.editor.is_some() || self.photo.is_some();
        let Some(clip) = self.any_clip(edit.id).filter(|_| !busy).cloned() else { return };
        self.open_clip(ctx, &clip, now_secs);
        self.show_edit(edit);
    }

    fn take_answer(&mut self, mut answer: Answer, now_secs: f64) {
        self.link.up = answer.result.is_ok();
        if answer.restores && !self.recorder.restoring.is_empty() {
            let folder_before = self.recorder.restoring.remove(0);
            let now = answer.result.as_ref().ok().and_then(|reply| reply.state.as_ref());
            if let Some(now) = now {
                self.take_restored(&folder_before, &now.config.library);
            }
        }
        let response = match answer.result {
            Ok(response) => response,
            Err(silence) => {
                self.recorder.needs_full_lists = true;
                let busy = silence.still_busy.then_some(self.snapshot.recorder.pid);
                let unanswered = answer.edit.map(|edit| {
                    let bytes = self.any_clip(edit.id).map(|clip| clip.bytes);
                    Unanswered { edit, busy, bytes }
                });
                self.recorder.unanswered.extend(unanswered);
                return;
            }
        };
        // They are in the clip now, or of no use any more.
        answer.edit.iter_mut().for_each(throw_away_pictures);
        let replaced = answer.edit.as_ref().filter(|edit| edit.overwrite).map(|edit| edit.id);
        if !response.ok && !answer.question {
            // The change is already on screen but did not happen. The recorder
            // sees no news in that, so ask for its lists explicitly.
            self.recorder.needs_full_lists = true;
            self.keep_trim(answer.edit);
        }
        if let Some(snapshot) = response.state {
            // An older snapshot would undo what is already shown.
            let knows_all = answer.changes_before == self.recorder.changes_sent.get();
            if knows_all && answer.overtook {
                // Except what is still being done.
                self.snapshot.recording = snapshot.recording;
            } else if knows_all {
                self.take_over_snapshot(snapshot);
                self.look_after_unanswered(now_secs);
            }
        }
        // The file of its picture is another one now.
        if let Some(picture) = replaced.and_then(|id| self.any_clip(id)).map(|clip| clip.picture.clone()) {
            self.read_thumbnail_again(&picture);
        }
        if let Some(sources) = response.found {
            self.take_external_sources(sources);
        }
        if let Some(message) = response.message {
            if !response.ok {
                self.refused = Some(message.clone());
            }
            self.show_banner(message, now_secs);
        }
    }

    /// Once the lists are new they tell whether an edit without an answer was saved.
    /// If not, its clip opens again.
    fn look_after_unanswered(&mut self, now_secs: f64) {
        if self.recorder.needs_full_lists {
            return;
        }
        for Unanswered { mut edit, busy, bytes } in std::mem::take(&mut self.recorder.unanswered) {
            if busy == Some(self.snapshot.recorder.pid) {
                // Nobody knows, and it may still read the pictures.
                continue;
            }
            throw_away_pictures(&mut edit);
            if self.any_clip(edit.id).is_some_and(|clip| Some(clip.bytes) == bytes) {
                self.keep_trim(Some(edit));
                self.show_banner("Could not save: the recorder stopped. Try again", now_secs);
            }
        }
    }

    fn take_external_sources(&mut self, sources: Vec<FoundFolder>) {
        self.import.ticked = vec![true; sources.len()];
        self.import.found = sources;
        self.import.looked = true;
        self.import.preview = None;
    }

    pub(super) fn notice_silence(&mut self, now_secs: f64) {
        let link = &mut self.link;
        if !link.answered {
            return;
        }
        if !link.up {
            let since = *link.silent_since.get_or_insert(now_secs);
            link.lost = now_secs - since >= LOST_AFTER_SECS;
        } else if let Some(since) = link.silent_since.take() {
            link.lost = false;
            rewarp::log::info("ipc", &format!("the recorder answers again after {:.1} s", now_secs - since));
        }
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
            self.ask_recorder(Request::Settings(config));
        }
    }

    /// How long the recording goes on. The window counts by itself, as it asks
    /// the recorder too seldom for an even clock.
    pub fn recording_secs(&self) -> u64 {
        self.snapshot.recording.secs_at(unix_time())
    }

    pub(super) fn pace(&self, sight: Sight) -> Pace {
        let snapshot = &self.snapshot;
        let (ask_every_secs, repaint_ms) = if self.only_photo {
            // It only follows the settings.
            (1.5, 1500)
        } else if !self.link.up {
            (0.25, 120)
        } else if sight == Sight::Minimized {
            (1.5, 1500)
        } else if snapshot.recording.countdown > 0 {
            (0.25, 250)
        } else if sight == Sight::Behind {
            // The clock beside a game goes on with each second.
            if snapshot.recording.on { (0.9, 1000) } else { (1.5, 1500) }
        } else if snapshot.recording.on {
            (0.25, 150)
        } else if self.waiting.making.is_some() {
            (0.25, 1000)
        } else {
            (1.0, 1000)
        };
        Pace {
            ask_every_secs,
            repaint_ms,
        }
    }

    /// The clip whose card was clicked. Once, as the recorder says it for a while.
    pub fn take_clicked_clip(&mut self) -> Option<i64> {
        let clicked = self.snapshot.news.show_clip.filter(|_| !self.only_photo)?;
        let which = Some((self.snapshot.recorder.pid, clicked.nth));
        // The list can be older than the clip.
        if self.recorder.clip_shown == which || self.any_clip(clicked.id).is_none() {
            return None;
        }
        self.recorder.clip_shown = which;
        Some(clicked.id)
    }

    /// Asks the recorder in the next frame, as the window was just opened or came to the front.
    pub fn ask_soon(&mut self) {
        self.recorder.last_question_at = f64::NEG_INFINITY;
    }

    fn ask_for_news(&mut self, ctx: &egui::Context, now_secs: f64) {
        let sight = ctx.input(|i| match (i.viewport().minimized, i.focused) {
            (Some(true), _) => Sight::Minimized,
            (_, false) => Sight::Behind,
            (_, true) => Sight::Front,
        });
        let pace = self.pace(sight);
        let due = now_secs - self.recorder.last_question_at >= pace.ask_every_secs;
        if due && self.recorder.questions_open.get() == 0 {
            self.recorder.last_question_at = now_secs;
            self.send_aside(if self.recorder.needs_full_lists {
                Request::State
            } else {
                // The recorder's own number, not the `clips_rev` of the window.
                Request::StateSince(self.snapshot.library.rev)
            });
        }
        let mut wait = Duration::from_millis(pace.repaint_ms);
        if self.snapshot.recording.on && sight != Sight::Minimized {
            wait = wait.min(until_next_second());
        }
        ctx.request_repaint_after(wait);
    }
}

/// Until the clock shows the next second, and a little more so that it does.
fn until_next_second() -> Duration {
    let into_this_one = rewarp::win32::unix_now().subsec_millis();
    Duration::from_millis(1005 - u64::from(into_this_one))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outgoing(request: Request) -> Outgoing {
        Outgoing { question: request.is_question(), request, changes_before: 0, overtakes: false }
    }

    #[test]
    fn what_waits_behind_something_long_is_handed_over_once() {
        let (requests, waiting) = channel();
        let queue = Arc::new(Queue(Mutex::new(waiting)));
        let limit = Request::Limit { gb: 20, delete_oldest: true, agreed: vec![1] };
        for request in [Request::BackUp, limit, Request::State, Request::Microphone(true)] {
            requests.send(outgoing(request)).unwrap();
        }
        // The thread is busy with this one, for a long time.
        assert!(matches!(queue.next().unwrap().request, Request::BackUp));
        let given = std::cell::RefCell::new(Vec::new());
        let give = |request: &Request| given.borrow_mut().push(serde_json::to_string(request).unwrap());
        assert_eq!((queue.hand_over(give), queue.hand_over(give)), (2, 0));
        let given = given.into_inner();
        assert!(given[0].contains("Limit") && given[1].contains("Microphone"), "{given:?}");

        // The thread waits for the next one: nothing is left, and nobody waits.
        let thread = { let queue = queue.clone(); thread::spawn(move || queue.next().is_none()) };
        thread::sleep(Duration::from_millis(50));
        assert_eq!(queue.hand_over(|_| panic!("there is nothing")), 0);
        drop(requests);
        assert!(thread.join().unwrap());
    }
}
