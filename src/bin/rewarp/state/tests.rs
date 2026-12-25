//! The tests play the recorder themselves: nothing here reaches a real one,
//! the network, the settings folder or the clipboard.

use std::thread;
use rewarp::config::{AppConfig, Hotkey};
use rewarp::library::Mark;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use rewarp::ipc::{ClipChange, Reply};

use super::jobs::{Compressed, Muting, RunningExport, Starter};
use super::recorder::{empty_snapshot, Answer, Outgoing, Pace, RecorderLink};
use super::*;

pub(super) struct FakeRecorder {
    requests: Receiver<Outgoing>,
    answers: Sender<Answer>,
}

impl FakeRecorder {
    fn next(&self) -> Outgoing {
        self.requests.try_recv().expect("a request")
    }

    fn answer(&self, to: &Outgoing, response: Reply) {
        self.answers.send(to.answered(Ok(response))).unwrap();
    }

    fn fail(&self, to: &Outgoing) {
        self.answers.send(to.answered(Err("gone".into()))).unwrap();
    }
}

fn state_with(answered: bool, start: fn()) -> (RewarpUiState, FakeRecorder) {
    let (request_tx, requests) = channel();
    let (answers, answer_rx) = channel();
    let snapshot = empty_snapshot(AppConfig::default());
    let first = answered.then_some(&snapshot);
    let link = RecorderLink::new(request_tx, answer_rx, first, start);
    let state = RewarpUiState::new(snapshot, answered, link, Waker::default());
    (state, FakeRecorder { requests, answers })
}

/// Connected to a recorder that is played by the test.
pub(super) fn test_state() -> (RewarpUiState, FakeRecorder) {
    state_with(true, || {})
}

impl RewarpUiState {
    /// For tests of the window: connected, set up, nothing open. What would go
    /// to the recorder is read with `sent`.
    pub fn for_tests() -> Self {
        let (mut state, recorder) = test_state();
        state.snapshot.config.app.welcomed = true;
        state.outbox = Some(recorder);
        state
    }

    /// The requests since the last call, without the regular questions.
    pub fn sent(&self) -> Vec<Request> {
        let outbox = self.outbox.as_ref().expect("a state made by for_tests");
        let requests = outbox.requests.try_iter().map(|out| out.request);
        requests
            .filter(|r| !matches!(r, Request::State | Request::StateSince(_)))
            .collect()
    }
}

pub(super) fn wait_until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "took too long");
        thread::sleep(Duration::from_millis(5));
    }
}

fn clip(id: i64, created_at_unix: i64, duration_secs: f32) -> ClipRecord {
    ClipRecord {
        file: String::new(),
        picture: String::new(),
        secs: duration_secs,
        bytes: 1,
        made_at: created_at_unix,
        marks: vec![Mark::plain(1500)],
        id,
        title: format!("Clip {id}"),
        game: "Some Game".into(),
        width: 1920,
        height: 1080,
        fps: 60,
        codec: "h264".into(),
        favorite: false,
        collection: None,
    }
}

fn response(snapshot: Option<RecorderState>) -> Reply {
    Reply { ok: true, state: snapshot, ..Reply::default() }
}

fn message(text: &str) -> Reply {
    Reply {
        message: Some(text.into()),
        ..response(None)
    }
}

fn banner(state: &RewarpUiState) -> &str {
    state.banner.as_ref().map_or("", |(text, _)| text)
}

fn ids(state: &RewarpUiState) -> Vec<i64> {
    state.snapshot.library.clips.iter().map(|clip| clip.id).collect()
}

#[test]
fn history_works_like_a_browser() {
    let (mut state, _recorder) = test_state();
    state.go_back();
    state.go_forward();
    assert_eq!(state.browsing.page, NavTab::Home);
    state.navigate(NavTab::AllClips);
    state.navigate(NavTab::AllClips);
    state.navigate(NavTab::Settings);
    state.go_back();
    state.go_back();
    assert_eq!(state.browsing.page, NavTab::Home);
    assert!(!state.can_go_back());
    state.go_forward();
    assert_eq!(state.browsing.page, NavTab::AllClips);
    state.navigate(NavTab::Projects);
    assert!(!state.can_go_forward());
    state.go_back();
    assert_eq!(state.browsing.page, NavTab::AllClips);
}

#[test]
fn a_page_set_from_outside_does_not_confuse_the_history() {
    let (mut state, _recorder) = test_state();
    state.browsing.page = NavTab::Folders;
    state.navigate(NavTab::Home);
    assert_eq!(state.browsing.page, NavTab::Home);
    assert!(!state.can_go_back());

    state.settings.search = "mic".into();
    state.open_settings(SettingsCategory::Audio, 2);
    assert_eq!(
        (state.settings.category, state.settings.tab),
        (SettingsCategory::Audio, 2)
    );
    assert_eq!(state.browsing.page, NavTab::Settings);
    assert!(state.settings.search.is_empty());
}

#[test]
fn relative_times_round_down() {
    let expected = [
        (-5, "Just now"),
        (59, "Just now"),
        (60, "1m ago"),
        (3599, "59m ago"),
        (3600, "1h ago"),
        (86_399, "23h ago"),
        (86_400, "1d ago"),
    ];
    for (secs, text) in expected {
        assert_eq!(relative_time(secs), text);
    }
}

#[test]
fn many_clips_change_with_one_request() {
    let (mut state, recorder) = test_state();
    let trash_ids = |state: &RewarpUiState| -> Vec<i64> { state.snapshot.library.trash.iter().map(|c| c.id).collect() };
    state.snapshot.library.clips = (1..=4).map(|id| clip(id, id, 1.0)).collect();
    state.change_clips(Vec::new(), ClipChange::Star, 0.0);
    assert!(recorder.requests.try_recv().is_err());

    state.change_clips(vec![1, 3], ClipChange::Star, 0.0);
    assert!(matches!(recorder.next().request, Request::Clips { ids, change: ClipChange::Star } if ids == [1, 3]));
    let starred: Vec<bool> = state.snapshot.library.clips.iter().map(|c| c.favorite).collect();
    assert_eq!(starred, [true, false, true, false]);
    state.change_clips(vec![1, 2], ClipChange::Folder(Some("Best".into())), 0.0);
    assert_eq!(state.snapshot.library.clips.iter().filter(|c| c.collection.is_some()).count(), 2);

    let rev = state.clips_rev;
    state.change_clips(vec![1, 3], ClipChange::ToTrash, 0.0);
    assert_eq!((ids(&state), trash_ids(&state), state.snapshot.library.undo), (vec![2, 4], vec![1, 3], None));
    assert!(state.clips_rev > rev);
    state.change_clips(vec![1, 3], ClipChange::OutOfTrash, 0.0);
    assert_eq!((ids(&state), trash_ids(&state)), (vec![2, 4, 1, 3], vec![]));
    assert_eq!(recorder.requests.try_iter().count(), 3);

    // One alone can be undone.
    state.change_clips(vec![2], ClipChange::ToTrash, 0.0);
    assert!(matches!(recorder.next().request, Request::Clip { id: 2, change: ClipChange::ToTrash }));
    assert_eq!((trash_ids(&state), state.snapshot.library.undo), (vec![2], Some(2)));
    state.change_clips(vec![2], ClipChange::OutOfTrash, 0.0);
    assert!(trash_ids(&state).is_empty() && ids(&state).contains(&2));
}

#[test]
fn closing_waits_for_the_last_changes() {
    let (mut state, recorder) = test_state();
    state.finish_sending(Duration::from_secs(10));
    state.dispatch_ipc(Request::Microphone(true), 0.0);
    state.dispatch_ipc(Request::Microphone(false), 0.0);
    assert!(state.is_sending());
    let player = thread::spawn(move || {
        for _ in 0..2 {
            thread::sleep(Duration::from_millis(20));
            recorder.answer(&recorder.next(), response(None));
        }
        recorder
    });
    state.finish_sending(Duration::from_secs(10));
    assert!(!state.is_sending());
    let _recorder = player.join().unwrap();

    // Not for ever.
    state.dispatch_ipc(Request::Microphone(true), 0.0);
    state.finish_sending(Duration::from_millis(20));
    assert!(state.is_sending());
}

#[test]
fn selection_and_anchor() {
    let (mut state, _recorder) = test_state();
    state.marked.flip(7, 0);
    state.marked.flip(8, 1);
    state.marked.flip(7, 0);
    assert_eq!(state.marked.ids, [8]);
    assert_eq!(state.marked.anchor, Some(0));
    assert!(state.marked.has(8) && !state.marked.has(7));
    assert!(state.should_show_bulk_action_bar(false));
    assert!(!state.should_show_bulk_action_bar(true));
    state.marked.clear();
    assert!(!state.should_show_bulk_action_bar(false));
    assert_eq!(state.marked.anchor, None);
}

#[test]
fn recording_toggle_with_and_without_countdown() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.replay.countdown_secs = 3;
    let press = |state: &mut RewarpUiState| {
        state.snapshot.recording.secs = 9;
        state.dispatch_ipc(Request::Record, 0.0);
        let now = &state.snapshot;
        (
            now.recording.countdown,
            now.recording.on,
            now.recording.secs,
        )
    };
    assert_eq!(press(&mut state), (3, false, 0));
    assert_eq!(press(&mut state), (0, false, 0));
    state.snapshot.config.replay.countdown_secs = 0;
    assert_eq!(press(&mut state), (0, true, 9));
    assert_eq!(press(&mut state), (0, false, 0));
}

#[test]
fn clip_changes_show_at_once() {
    let (mut state, recorder) = test_state();
    state.snapshot.library.clips = vec![clip(1, 1, 1.0), clip(2, 2, 1.0)];
    let rename = |title: &str| Request::Clip { id: 1, change: ClipChange::Title(title.into()) };
    state.dispatch_ipc(rename("  "), 0.0);
    assert_eq!(state.snapshot.library.clips[0].title, "Clip 1");
    state.dispatch_ipc(rename(" Ace "), 0.0);
    assert_eq!(state.snapshot.library.clips[0].title, "Ace");
    state.dispatch_ipc(Request::Clip { id: 1, change: ClipChange::Star }, 0.0);
    assert!(state.snapshot.library.clips[0].favorite);
    state.dispatch_ipc(
        Request::Clip { id: 99, change: ClipChange::Folder(None) },
        0.0,
    );
    state.dispatch_ipc(Request::Clip { id: 1, change: ClipChange::ToTrash }, 0.0);
    assert_eq!(ids(&state), [2]);
    assert_eq!(state.snapshot.library.undo, Some(1));
    assert_eq!(state.clips_rev, 6);
    assert_eq!(recorder.requests.try_iter().count(), 5);
}

#[test]
fn omitted_lists_keep_the_clips_and_the_revision() {
    let (mut state, _recorder) = test_state();
    let mut full = empty_snapshot(AppConfig::default());
    full.library.clips = vec![clip(1, 1, 1.0)];
    state.take_over_snapshot(full.clone());
    assert_eq!(state.clips_rev, 2);
    state.take_over_snapshot(full);
    assert_eq!(state.clips_rev, 2);

    let mut omitted = empty_snapshot(AppConfig::default());
    omitted.library.omitted = true;
    omitted.library.used_bytes = 1 << 30;
    state.take_over_snapshot(omitted);
    assert_eq!((state.clips_rev, state.snapshot.library.clips.len()), (2, 1));
    assert!(!state.snapshot.library.omitted);
    assert_eq!(state.used_storage_gb(), 1.0);
}

#[test]
fn waiting_settings_survive_a_snapshot() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.library.folder = "mine".into();
    state.link.unsent = Some(state.snapshot.config.clone());
    let mut news = empty_snapshot(AppConfig::default());
    news.capture.wanted = true;
    state.take_over_snapshot(news.clone());
    assert_eq!(state.snapshot.config.library.folder, "mine");
    assert!(state.snapshot.capture.wanted);
    state.link.unsent = None;
    state.take_over_snapshot(news);
    assert_eq!(state.snapshot.config, AppConfig::default());
}

#[test]
fn settings_are_sent_once_they_settle() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.link.unsent = Some(AppConfig { app: rewarp::config::AppSettings {
        autoplay: true,
        ..Default::default()
    }, ..Default::default() });
    state.link.send_at = 1.0;
    state.poll_background_ipc(&ctx, 1.2);
    assert!(recorder
        .requests
        .try_iter()
        .all(|sent| sent.request.is_question()));
    state.poll_background_ipc(&ctx, 1.4);
    assert!(matches!(recorder.next().request, Request::Settings(c) if c.app.autoplay));
    assert!(state.link.unsent.is_none());
    assert!(state.snapshot.config.app.autoplay);
}

#[test]
fn waiting_settings_do_not_undo_replay_or_the_folder() {
    let (mut state, recorder) = test_state();
    state.link.unsent = Some(AppConfig { replay: rewarp::config::ReplaySettings {
        on: false,
        ..Default::default()
    }, ..Default::default() });
    state.dispatch_ipc(Request::Replay(true), 0.0);
    assert!(state.link.unsent.as_ref().unwrap().replay.on);
    recorder.next();
    state.dispatch_ipc(
        Request::MoveLibrary { to: "D:/clips".into(),
        },
        0.0,
    );
    assert!(matches!(recorder.next().request, Request::Settings(c) if c.replay.on));
    assert!(matches!(
        recorder.next().request,
        Request::MoveLibrary { .. }
    ));
    assert!(state.link.unsent.is_none());
}

#[test]
fn settings_changed_during_a_move_keep_the_new_folder() {
    let (mut state, recorder) = test_state();
    state.dispatch_ipc(Request::MoveLibrary { to: "D:/clips".into() }, 0.0);
    recorder.next();
    // Not answered yet, as while all clips in there are looked at.
    state.snapshot.config.app.welcomed = true;
    state.push_config_update(0.0);
    assert!(matches!(recorder.next().request, Request::Settings(c) if c.library.folder == "D:/clips" && c.app.welcomed));
}

#[test]
fn settings_wait_for_a_backup_and_keep_what_it_brings() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.snapshot.config.library.folders = vec!["Mine".into()];
    state.dispatch_ipc(Request::Restore { path: "b.json".into(), real_folders: true }, 0.0);
    let restore = recorder.next();
    state.snapshot.config.app.welcomed = true;
    state.push_config_update(0.0);
    let settings = |recorder: &FakeRecorder| {
        recorder.requests.try_iter().find_map(|sent| if let Request::Settings(c) = sent.request { Some(c) } else { None })
    };
    state.poll_background_ipc(&ctx, 5.0);
    assert!(settings(&recorder).is_none() && state.link.unsent.is_some());

    let mut restored = empty_snapshot(AppConfig::default());
    let library = &mut restored.config.library;
    (library.folder, library.real_files, library.trash_days) = ("D:/clips".into(), true, 9);
    library.folders = vec!["Mine".into(), "Best".into()];
    recorder.answer(&restore, response(Some(restored)));
    state.poll_background_ipc(&ctx, 6.0);
    let sent = settings(&recorder).expect("sent once the backup is there");
    assert!(sent.app.welcomed &&sent.library.real_files && sent.library.trash_days == 9);
    assert_eq!((sent.library.folder.as_str(), sent.library.folders.len()), ("D:/clips", 2));
    assert_eq!(state.snapshot.config, sent);
}

#[test]
fn auto_close_only_on_a_higher_number() {
    let (mut state, _recorder) = state_with(false, || {});
    let mut see = |counter| {
        let mut news = empty_snapshot(AppConfig::default());
        news.news.close_window = counter;
        state.frame.close_now = false;
        state.take_over_snapshot(news);
        state.frame.close_now
    };
    // The first number may be old, the drop to 1 is a restart.
    assert_eq!([5, 5, 1, 2].map(&mut see), [false, false, false, true]);
    assert!(state.frame.may_close);
}

#[test]
fn a_snapshot_older_than_a_change_is_ignored() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.poll_background_ipc(&ctx, 1.0);
    let question = recorder.next();
    state.dispatch_ipc(Request::Replay(true), 1.0);
    let change = recorder.next();
    // Both answers arrive before the window looks: the change is answered, but
    // the snapshot is still from before it.
    recorder.answer(
        &question,
        response(Some(empty_snapshot(AppConfig::default()))),
    );
    recorder.answer(&change, response(None));
    state.poll_background_ipc(&ctx, 1.1);
    assert!(state.snapshot.capture.wanted);

    state.poll_background_ipc(&ctx, 3.0);
    recorder.answer(
        &recorder.next(),
        response(Some(empty_snapshot(AppConfig::default()))),
    );
    state.poll_background_ipc(&ctx, 3.1);
    assert!(!state.snapshot.capture.wanted);
}

#[test]
fn asks_one_question_at_a_time_by_the_recorders_revision() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.snapshot.library.rev = 42;
    state.poll_background_ipc(&ctx, 1.0);
    state.poll_background_ipc(&ctx, 5.0);
    let question = recorder.next();
    assert!(matches!(question.request, Request::StateSince(42)));
    assert!(recorder.requests.try_recv().is_err());
    recorder.answer(&question, response(None));
    state.poll_background_ipc(&ctx, 5.1);
    recorder.next();
}

#[test]
fn a_refused_change_asks_for_the_full_lists() {
    let (mut state, recorder) = test_state();
    state.snapshot.library.clips = vec![clip(1, 1, 1.0)];
    state.dispatch_ipc(Request::Clip { id: 1, change: ClipChange::ToTrash }, 0.0);
    let refused = Reply {
        ok: false,
        ..message("Could not delete")
    };
    recorder.answer(&recorder.next(), refused);
    state.poll_background_ipc(&egui::Context::default(), 1.0);
    assert_eq!(banner(&state), "Could not delete");
    assert!(matches!(recorder.next().request, Request::State));
}

#[test]
fn a_restarted_recorder_is_asked_for_the_full_lists() {
    let (mut state, _recorder) = test_state();
    let mut news = empty_snapshot(AppConfig::default());
    news.library.omitted = true;
    news.recorder.pid = 77;
    state.take_over_snapshot(news.clone());
    assert!(state.recorder.needs_full_lists);
    news.library.omitted = false;
    state.take_over_snapshot(news);
    assert!(!state.recorder.needs_full_lists);
}

#[test]
fn a_lost_recorder_is_started_every_ten_seconds() {
    static STARTS: AtomicUsize = AtomicUsize::new(0);
    fn starts() -> usize {
        STARTS.load(std::sync::atomic::Ordering::SeqCst)
    }
    let (mut state, recorder) = state_with(false, || {
        STARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let ctx = egui::Context::default();
    state.poll_background_ipc(&ctx, 9.0);
    recorder.fail(&recorder.next());
    assert_eq!(starts(), 0);
    state.poll_background_ipc(&ctx, 10.5);
    wait_until(|| starts() == 1);
    state.poll_background_ipc(&ctx, 11.0);
    state.frame.quit.store(true, std::sync::atomic::Ordering::SeqCst);
    state.poll_background_ipc(&ctx, 30.0);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(starts(), 1);
}

#[test]
fn messages_become_banners_and_renew_pictures() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.pictures.thumbs.insert("a".into(), None);
    let mut hear = |text: &str| {
        state.send_async(Request::Microphone(true));
        let sent = recorder
            .requests
            .try_iter()
            .find(|sent| !sent.request.is_question());
        recorder.answer(&sent.unwrap(), message(text));
        state.poll_background_ipc(&ctx, 1.0);
        (banner(&state).to_owned(), state.pictures.thumbs.len())
    };
    assert_eq!(hear("Settings applied"), (String::new(), 1));
    assert_eq!(hear("Mic on"), ("Mic on".to_owned(), 1));
    assert_eq!(hear("Trimmed clip"), ("Trimmed clip".to_owned(), 0));
}

#[test]
fn a_finished_scan_closes_the_preview() {
    let (mut state, recorder) = test_state();
    state.import.preview = Some(3);
    state.send_async(Request::FindOtherClips);
    let found = Reply { found: Some(Vec::new()), ..response(None) };
    recorder.answer(&recorder.next(), found);
    state.poll_background_ipc(&egui::Context::default(), 0.0);
    assert!(state.import.looked);
    assert_eq!(state.import.ticked.len(), state.import.found.len());
    assert_eq!(state.import.preview, None);
}

#[test]
fn the_pace_follows_the_table() {
    let (mut state, _recorder) = test_state();
    let pace = |ask_every_secs, repaint_ms| Pace {
        ask_every_secs,
        repaint_ms,
    };
    assert_eq!(state.pace(false), pace(1.0, 1000));
    state.waiting.compress = Some(Arc::default());
    assert_eq!(state.pace(false), pace(0.25, 1000));
    state.snapshot.recording.on = true;
    assert_eq!(state.pace(false), pace(0.25, 150));
    assert_eq!(state.pace(true), pace(1.5, 1500));
    state.link.up = false;
    assert_eq!(state.pace(true), pace(0.25, 120));
}

#[test]
fn rebinding_stores_and_sends_the_hotkey() {
    let (mut state, recorder) = test_state();
    state.apply_rebind("F9".into(), 0.0);
    assert!(recorder.requests.try_recv().is_err());
    state.settings.rebind = Some(Hotkey::Screenshot);
    state.apply_rebind("F9".into(), 0.0);
    assert_eq!(state.settings.rebind, None);
    let sent = recorder.next().request;
    assert!(matches!(sent, Request::Settings(c) if c.keys.screenshot == "F9"));
    state.snapshot.recorder.taken_keys = vec!["F9".into()];
    assert!(state.hotkey_taken("F9") && !state.hotkey_taken("f9"));
}

#[test]
fn opening_a_clip_starts_fresh() {
    let (mut state, _recorder) = test_state();
    state.snapshot.library.trash = vec![clip(1, 1, 0.2)];
    let (first, second) = (clip(1, 1, 0.2), clip(2, 1, 8.0));
    state.reset_viewer_for(&first, 5.0);
    assert_eq!(state.viewer.trim.to, 0.5);
    assert_eq!(state.open_clip_marks(), [Mark::plain(1500)]);
    state.viewer.muted_tracks = vec![0, 3];
    state.viewer.ask_discard = true;
    state.reset_viewer_for(&second, 6.0);
    assert_eq!((state.viewer.opened_at, state.viewer.clip_since), (5.0, 6.0));
    assert_eq!(
        (state.viewer.trim.to, state.viewer.title.text.as_str()),
        (8.0, "Clip 2")
    );
    assert!(state.viewer.muted_tracks.is_empty() && !state.viewer.ask_discard);
    state.viewer.clip = None;
    assert!(state.open_clip_marks().is_empty());
}

#[test]
fn muted_tracks_beyond_the_count_are_left_out() {
    let (mut state, _recorder) = test_state();
    state.viewer.muted_tracks = vec![0, 3];
    assert_eq!(state.effective_muted_tracks(2), [0]);
    assert_eq!(state.active_stem_gains_vec(2), [(0, 0.0)]);
    assert!(state.audio_tracks_cached(1).is_empty());

    assert_eq!(Muting::plan(0, vec![]), Muting::Nothing);
    assert_eq!(Muting::plan(1, vec![(0, 0.0)]), Muting::CutFirst);
    assert_eq!(
        Muting::plan(2, vec![(0, 0.0)]),
        Muting::Gains(vec![(0, 0.0)])
    );
}

fn running_export(state: &mut RewarpUiState) -> Sender<Result<Compressed, String>> {
    let (tx, result) = channel();
    state.export.running = Some(RunningExport {
        cancel: Arc::default(),
        result,
    });
    state.waiting.compress = Some(Arc::default());
    tx
}

#[test]
fn compress_results_are_told() {
    let (mut state, _recorder) = test_state();
    let done = |on_clipboard| {
        Ok(Compressed {
            path: "out.mp4".into(),
            bytes: 19_084_083,
            on_clipboard,
        })
    };
    let expected = [
        (
            done(true),
            "Ready: 18.2 MB, copied. Paste it with Ctrl+V",
            12.5,
        ),
        (done(false), "Saved 18.2 MB to out.mp4", 12.5),
        (Err("Cancelled".to_owned()), "Stopped", 12.0),
        (
            Err("disk full".to_owned()),
            "Could not compress: disk full",
            12.0,
        ),
    ];
    for (result, text, until) in expected {
        running_export(&mut state).send(result).unwrap();
        state.take_compressed(10.0);
        assert_eq!(state.banner, Some((text.to_owned(), until)));
        assert!(state.waiting.compress.is_none() && state.export.running.is_none());
    }
}

#[test]
fn stopping_a_compress_job_forgets_it() {
    let (mut state, _recorder) = test_state();
    state.cancel_export(1.0);
    assert_eq!(banner(&state), "");
    let _thread = running_export(&mut state);
    let cancel = state.export.running.as_ref().unwrap().cancel.clone();
    state.cancel_export(1.0);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(banner(&state), "Stopped");
    assert!(state.waiting.compress.is_none());
}

#[test]
fn copies_are_told() {
    let (mut state, _recorder) = test_state();
    let ctx = egui::Context::default();
    for (result, text) in [
        ((5, 0), "Copied 5 clips to folder"),
        ((3, 1), "Copied 3 clips, 1 failed"),
    ] {
        let (tx, rx) = channel();
        state.waiting.export = Some(rx);
        tx.send(result).unwrap();
        state.poll_background_ipc(&ctx, 1.0);
        assert_eq!(banner(&state), text);
        assert!(state.waiting.export.is_none());
    }
    let (tx, rx) = channel();
    state.waiting.copy = Some(rx);
    tx.send(Err("locked".into())).unwrap();
    state.poll_background_ipc(&ctx, 1.0);
    assert_eq!(banner(&state), "Nothing was copied: locked");
}

#[test]
fn update_check_results() {
    use UpdateStatus::*;
    let (mut state, _recorder) = test_state();
    let info = ReleaseInfo::default();
    let expected = [
        (Ok(Some(info.clone())), false, Available(info)),
        (Ok(None), true, UpToDate),
        (Ok(None), false, Idle),
        (
            Err("offline".to_owned()),
            true,
            CheckFailed("offline".into()),
        ),
        (Err("offline".to_owned()), false, Idle),
    ];
    for (result, manual, status) in expected {
        let (tx, rx) = channel();
        state.settings.update = Checking;
        state.updates.manual = manual;
        state.updates.check = Some(rx);
        tx.send(result).unwrap();
        state.take_update_check();
        assert_eq!(state.settings.update, status);
    }
    assert!(!state.update_check_due());
}

#[test]
fn an_install_waits_for_the_editor() {
    static STARTED: AtomicUsize = AtomicUsize::new(0);
    let started = || STARTED.load(std::sync::atomic::Ordering::SeqCst);
    let (mut state, recorder) = test_state();
    let info = ReleaseInfo::default();
    let download = |state: &mut RewarpUiState, result: Result<Starter, String>| {
        let (tx, rx) = channel();
        state.updates.install = Some((info.clone(), rx));
        state.settings.update = UpdateStatus::Downloading(info.clone());
        assert!(tx.send(result).is_ok());
        state.take_download();
    };
    let installer = || -> Starter {
        Box::new(|| {
            STARTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
    };
    assert!(!state.start_ready_update() && state.update_waits_for().is_none());

    state.editor_save = Some(crate::ui::editor::SaveJob::for_tests());
    download(&mut state, Ok(installer()));
    assert!(!state.start_ready_update() && state.update_waits_for().is_some());
    assert_eq!(started(), 0, "the edit is still being saved");
    state.editor_save = None;
    state.snapshot.recording.on = true;
    assert!(!state.start_ready_update() && state.update_waits_for().is_some());
    state.snapshot.recording.on = false;
    // Nor while the recorder has not heard everything.
    state.dispatch_ipc(Request::Microphone(true), 0.0);
    assert!(!state.start_ready_update());
    recorder.answer(&recorder.next(), response(None));
    state.finish_sending(Duration::from_secs(1));
    assert!(state.start_ready_update());
    assert_eq!(started(), 1);
    assert!(!state.start_ready_update(), "only once");

    let failed = |why: &str| UpdateStatus::Error(ReleaseInfo::default(), why.into());
    download(&mut state, Err("no space".into()));
    assert_eq!(state.settings.update, failed("no space"));
    download(&mut state, Ok(Box::new(|| Err("blocked".into()))));
    assert!(!state.start_ready_update());
    assert_eq!(state.settings.update, failed("blocked"));
}

#[test]
fn a_page_change_ends_waiting_for_a_hotkey() {
    let (mut state, _recorder) = test_state();
    state.navigate(NavTab::Settings);
    state.settings.rebind = Some(Hotkey::SaveClip);
    state.go_back();
    assert_eq!(state.settings.rebind, None);
}

#[test]
fn esc_leaves_a_hotkey_alone_in_a_pop_out() {
    let (mut state, _recorder) = test_state();
    let key = state.snapshot.config.keys.save_clip.clone();
    state.pages.clips_open = true;
    state.settings.rebind = Some(Hotkey::SaveClip);
    state.escape_rebind(0.0);
    assert_eq!((state.settings.rebind, &state.snapshot.config.keys.save_clip), (None, &key));
    state.pages.clips_open = false;
    state.settings.rebind = Some(Hotkey::SaveClip);
    state.escape_rebind(0.0);
    assert_eq!(state.snapshot.config.keys.save_clip, "None");
}
