//! The tests play the recorder themselves: nothing here reaches a real one,
//! the network, the settings folder or the clipboard.

use std::thread;
use rewarp::config::{AppConfig, Hotkey, Smoothness};
use rewarp::library::Mark;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use rewarp::ipc::{ClipChange, MadePictures, Reply, ShowClip, TrimEdit};

use super::jobs::Starter;
use super::making::{Copied, Finished, Muting, RunningExport};
use super::recorder::{empty_snapshot, Answer, Outgoing, Pace, RecorderLink, Sight};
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
        smooth: false,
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
    state.browsing.page = NavTab::Projects;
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
    state.marked.flip(7);
    state.marked.flip(8);
    state.marked.flip(7);
    assert_eq!(state.marked.ids, [8]);
    assert_eq!(state.marked.anchor, Some(7));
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
    assert!(state.recording_secs() < 3, "it began just now");
    assert_eq!(press(&mut state), (0, false, 0));
    assert_eq!(state.recording_secs(), 0);
}

/// Next to a game the window asks every second or two, and its clock may not
/// jump because of that.
#[test]
fn the_window_counts_the_seconds_by_itself() {
    let (mut state, _recorder) = test_state();
    let recording = &mut state.snapshot.recording;
    (recording.on, recording.secs, recording.since) = (true, 4, 1_000);
    assert_eq!([1_004, 1_005, 1_006, 1_007].map(|now| recording.secs_at(now)), [4, 5, 6, 7]);
    // The clock was set back.
    assert_eq!(recording.secs_at(900), 0);
    // A recorder from before says nothing but this.
    recording.since = 0;
    assert_eq!(recording.secs_at(1_009), 4);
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
fn waiting_settings_do_not_undo_the_place_of_the_window() {
    let (mut state, recorder) = test_state();
    state.link.unsent = Some(state.snapshot.config.clone());
    let window = rewarp::config::WindowSettings { maximized: Some(true), ..Default::default() };
    state.dispatch_ipc(Request::Window(window.clone()), 0.0);
    assert!(matches!(recorder.next().request, Request::Window(sent) if sent == window));
    assert_eq!(state.snapshot.config.window, window);
    assert_eq!(state.link.unsent.unwrap().window, window);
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
fn waiting_settings_do_not_undo_what_has_its_own_request() {
    let (mut state, recorder) = test_state();
    state.link.unsent = Some(AppConfig { replay: rewarp::config::ReplaySettings {
        on: false,
        ..Default::default()
    }, ..Default::default() });
    state.dispatch_ipc(Request::Replay(true), 0.0);
    state.dispatch_ipc(Request::MoveLibrary { to: "D:/clips".into() }, 0.0);
    state.dispatch_ipc(Request::Limit { gb: 70, delete_oldest: true, agreed: Vec::new() }, 0.0);
    assert!(matches!(recorder.next().request, Request::Replay(true)));
    assert!(matches!(recorder.next().request, Request::MoveLibrary { .. }));
    assert!(matches!(recorder.next().request, Request::Limit { gb: 70, .. }));
    for config in [&state.snapshot.config, state.link.unsent.as_ref().unwrap()] {
        let library = &config.library;
        assert!(config.replay.on && library.folder == "D:/clips");
        assert_eq!((library.limit_gb, library.delete_oldest), (70, true));
    }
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
fn clips_are_never_put_where_rewarp_removes_old_files() {
    let (mut state, recorder) = test_state();
    let own = AppConfig::app_data_dir();
    let before = state.snapshot.config.library.folder.clone();
    for folder in [own.clone(), own.join("exports")] {
        state.use_clips_folder(folder.to_string_lossy().into_owned(), 0.0);
        assert!(state.banner.take().is_some() && recorder.requests.try_recv().is_err());
        assert_eq!(state.snapshot.config.library.folder, before);
    }
    state.use_clips_folder("D:/clips".into(), 0.0);
    assert!(matches!(recorder.next().request, Request::MoveLibrary { to } if to == "D:/clips"));
}

#[test]
fn clips_get_a_folder_of_their_own_on_a_whole_drive() {
    let (mut state, recorder) = test_state();
    let free = (b'D'..=b'Z').rev().map(|letter| format!(r"{}:\", char::from(letter)));
    let drive = free.into_iter().find(|drive| !Path::new(drive).exists()).expect("a free letter");
    state.use_clips_folder(drive.clone(), 0.0);
    assert!(matches!(recorder.next().request, Request::MoveLibrary { to } if to == format!("{drive}Rewarp")));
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
fn a_window_that_closes_does_not_undo_a_backup() {
    let (mut state, recorder) = test_state();
    let mut config = AppConfig::default();
    config.window.page = Some("Trash".into());
    assert!(matches!(state.last_words(&config), Request::Settings(all) if all == config));
    state.dispatch_ipc(Request::Restore { path: "b.json".into(), real_folders: true }, 0.0);
    assert!(matches!(state.last_words(&config), Request::Window(window) if window == config.window));
    recorder.answer(&recorder.next(), response(None));
    state.poll_background_ipc(&egui::Context::default(), 1.0);
    assert!(matches!(state.last_words(&config), Request::Settings(_)));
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
fn a_clip_is_saved_while_others_are_imported() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.dispatch_ipc(Request::SaveClip, 0.0);
    assert!(!recorder.next().overtakes);
    state.dispatch_ipc(Request::MoveLibrary { to: "D:/clips".into() }, 0.0);
    let long = recorder.next();
    state.dispatch_ipc(Request::Microphone(true), 0.0);
    let microphone = recorder.next();
    assert!(!long.overtakes && microphone.overtakes);
    state.dispatch_ipc(Request::Record, 0.0);
    let fast = recorder.next();
    assert!(fast.overtakes);

    // It is recording, but of the new folder this answer knows nothing yet.
    let mut now = empty_snapshot(AppConfig::default());
    (now.recording.on, now.recording.secs) = (true, 3);
    recorder.answer(&fast, response(Some(now)));
    state.poll_background_ipc(&ctx, 0.1);
    assert_eq!((state.snapshot.recording.on, state.snapshot.recording.secs), (true, 3));
    assert_eq!(state.snapshot.config.library.folder, "D:/clips");
    assert!(state.snapshot.config.sound.mic.on);

    for asked in [long, microphone].into_iter().chain(recorder.requests.try_iter()) {
        recorder.answer(&asked, response(None));
    }
    state.poll_background_ipc(&ctx, 0.2);
    state.dispatch_ipc(Request::SaveClip, 0.2);
    let all: Vec<Outgoing> = recorder.requests.try_iter().collect();
    assert!(!all.last().unwrap().overtakes, "nothing long is left");
}

#[test]
fn a_recording_never_begins_before_the_microphone_is_off() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    // Sent, but not answered yet when a long import begins.
    state.dispatch_ipc(Request::Microphone(false), 0.0);
    let mute = recorder.next();
    state.dispatch_ipc(Request::Import { folders: Vec::new(), move_files: false }, 0.0);
    let import = recorder.next();
    assert!(!mute.overtakes && !import.overtakes);
    state.dispatch_ipc(Request::Record, 0.0);
    let record = recorder.next();
    assert!(!record.overtakes, "it waits for the microphone");
    state.dispatch_ipc(Request::SaveClip, 0.0);
    assert!(recorder.next().overtakes, "what was recorded already does not change");
    recorder.answer(&mute, response(None));
    state.poll_background_ipc(&ctx, 0.1);
    recorder.requests.try_iter().for_each(drop);
    state.dispatch_ipc(Request::Record, 0.1);
    assert!(!recorder.next().overtakes, "it stops what the other one begins");

    recorder.answer(&record, response(None));
    state.poll_background_ipc(&ctx, 0.2);
    recorder.requests.try_iter().for_each(drop);
    state.dispatch_ipc(Request::Settings(AppConfig::default()), 0.2);
    assert!(!recorder.next().overtakes, "they also say where clips belong");
}

/// Both go ahead of an import. That ends while the first is still waiting.
#[test]
fn what_overtook_an_import_keeps_its_order_when_that_ends() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.dispatch_ipc(Request::Import { folders: Vec::new(), move_files: false }, 0.0);
    let import = recorder.next();
    state.dispatch_ipc(Request::Microphone(false), 0.0);
    let mute = recorder.next();
    recorder.answer(&import, response(None));
    state.poll_background_ipc(&ctx, 0.1);
    recorder.requests.try_iter().for_each(|question| recorder.answer(&question, response(None)));
    state.dispatch_ipc(Request::Record, 0.1);
    let record = recorder.next();
    assert!(mute.overtakes && record.overtakes, "it waits behind the microphone");

    recorder.answer(&mute, response(None));
    recorder.answer(&record, response(None));
    state.poll_background_ipc(&ctx, 0.2);
    state.dispatch_ipc(Request::Record, 0.2);
    assert!(!recorder.requests.try_iter().last().unwrap().overtakes, "nothing is left to overtake");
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
fn an_edit_that_was_not_saved_opens_again() {
    let ctx = egui::Context::default();
    let edit = TrimEdit {
        id: 7,
        start_secs: 3.0,
        end_secs: 9.0,
        overwrite: true,
        muted_audio_tracks: vec![1],
        ..Default::default()
    };
    let answered = |ok: bool, busy_with: Option<i64>| {
        let (mut state, recorder) = test_state();
        state.snapshot.library.clips = vec![clip(7, 1, 20.0), clip(8, 1, 20.0)];
        state.dispatch_ipc(Request::SaveEdit(edit.clone()), 0.0);
        state.dispatch_ipc(Request::Record, 0.0);
        if let Some(id) = busy_with {
            state.reset_viewer_for(&clip(id, 1, 20.0), 0.0);
        }
        let reply = Reply { ok, message: Some("The clip is in use".into()), ..Default::default() };
        recorder.answer(&recorder.next(), reply);
        // This was refused as well before the window looked.
        recorder.answer(&recorder.next(), Reply::default());
        state.poll_background_ipc(&ctx, 1.0);
        assert_eq!(banner(&state), "The clip is in use");
        state
    };
    let state = answered(false, None);
    assert_eq!((state.viewer.clip, state.viewer.trim.range()), (Some(7), (3.0, 9.0)));
    assert_eq!(state.viewer.muted_tracks, [1]);
    assert!(crate::ui::has_unsaved_trim(&state));
    assert_eq!(answered(true, None).viewer.clip, None);
    let busy = answered(false, Some(8));
    assert_eq!((busy.viewer.clip, busy.viewer.trim.from), (Some(8), 0.0), "another clip was opened");
    let again = answered(false, Some(7));
    assert_eq!((again.viewer.trim.range(), again.viewer.muted_tracks.as_slice()), ((3.0, 9.0), [1].as_slice()), "it was open again");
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

/// A busy PC holds up an answer now and then, which is no news.
#[test]
fn the_recorder_is_gone_only_after_a_while() {
    let (mut state, _recorder) = test_state();
    state.link.answered = true;
    for _ in 0..2 {
        state.link.up = false;
        for (now, works) in [(10.0, true), (13.9, true), (14.0, false), (30.0, false)] {
            state.notice_silence(now);
            assert_eq!(state.link.works(), works, "{now}");
        }
        state.link.up = true;
        state.notice_silence(30.2);
        assert!(state.link.works() && state.link.silent_since.is_none());
    }
}

#[test]
fn the_pace_follows_the_table() {
    let (mut state, _recorder) = test_state();
    let pace = |ask_every_secs, repaint_ms| Pace {
        ask_every_secs,
        repaint_ms,
    };
    assert_eq!(state.pace(Sight::Front), pace(1.0, 1000));
    assert_eq!(state.pace(Sight::Behind), pace(1.5, 1500));
    state.waiting.making = Some(making(Made::Smaller));
    assert_eq!(state.pace(Sight::Front), pace(0.25, 1000));
    // Both are to be seen beside a game as well.
    state.snapshot.recording.countdown = 3;
    assert_eq!([Sight::Front, Sight::Behind].map(|sight| state.pace(sight)), [pace(0.25, 250), pace(0.25, 250)]);
    assert_eq!(state.pace(Sight::Minimized), pace(1.5, 1500));
    (state.snapshot.recording.on, state.snapshot.recording.countdown) = (true, 0);
    assert_eq!(state.pace(Sight::Front), pace(0.25, 150));
    assert_eq!(state.pace(Sight::Behind), pace(0.9, 1000));
    assert_eq!(state.pace(Sight::Minimized), pace(1.5, 1500));
    state.link.up = false;
    assert_eq!(state.pace(Sight::Minimized), pace(0.25, 120));
}

#[test]
fn rebinding_stores_and_sends_the_hotkey() {
    let (mut state, recorder) = test_state();
    state.apply_rebind("F6".into(), 0.0);
    assert!(recorder.requests.try_recv().is_err());
    state.settings.rebind = Some(Hotkey::Screenshot);
    state.apply_rebind("F6".into(), 0.0);
    assert_eq!(state.settings.rebind, None);
    let sent = recorder.next().request;
    assert!(matches!(sent, Request::Settings(c) if c.keys.screenshot == "F6"));
    state.snapshot.recorder.taken_keys = vec!["F6".into()];
    assert!(state.hotkey_taken("F6") && !state.hotkey_taken("f6"));
}

#[test]
fn a_clicked_clip_is_told_once() {
    let (mut state, _recorder) = test_state();
    state.snapshot.news.show_clip = Some(ShowClip::now(2));
    assert_eq!(state.take_clicked_clip(), None, "it is not in the list yet");
    state.snapshot.library.clips = vec![clip(2, 1, 8.0)];
    assert_eq!((state.take_clicked_clip(), state.take_clicked_clip()), (Some(2), None));
    // A recorder that was started anew counts from the beginning.
    state.snapshot.recorder.pid += 1;
    assert_eq!(state.take_clicked_clip(), Some(2));
    state.snapshot.news.show_clip = Some(ShowClip::now(2));
    state.only_photo = true;
    assert_eq!(state.take_clicked_clip(), None, "that window has no clips");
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
    state.viewer.smoothness = Some(Smoothness::Extra);
    state.viewer.ask_discard = Some(Leaving::Clip);
    state.reset_viewer_for(&second, 6.0);
    assert_eq!((state.viewer.opened_at, state.viewer.clip_since), (5.0, 6.0));
    assert_eq!(
        (state.viewer.trim.to, state.viewer.title.text.as_str()),
        (8.0, "Clip 2")
    );
    assert!(state.viewer.muted_tracks.is_empty() && state.viewer.ask_discard.is_none());
    assert_eq!(state.smoothness_of(&second), Smoothness::Off);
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

fn making(what: Made) -> Making {
    Making { what, done: Arc::default() }
}

fn running_export(state: &mut RewarpUiState) -> Sender<Result<Finished, String>> {
    let (tx, result) = channel();
    let trim = state.hand_out_trim();
    state.export.running = Some(RunningExport {
        trim,
        cancel: Arc::default(),
        result,
    });
    state.waiting.making = Some(making(Made::Smaller));
    tx
}

#[test]
fn files_that_were_made_are_told() {
    let (mut state, _recorder) = test_state();
    let done = |on_clipboard, not_smooth| {
        Ok(Finished::Copy(Copied {
            path: "out.mp4".into(),
            bytes: 19_084_083,
            on_clipboard,
            not_smooth,
        }))
    };
    let stopped = || Err("Cancelled".to_owned());
    let failed = || Err("disk full".to_owned());
    let rough = "Copied without smoothness. Your graphics card can't make it.";
    let expected = [
        (Made::Smaller, done(true, false), "Ready: 18.2 MB, copied. Paste it with Ctrl+V", 12.5),
        (Made::Smaller, done(true, true), rough, 12.5),
        (Made::Smaller, done(false, false), "Saved 18.2 MB to out.mp4", 12.5),
        (Made::Smaller, stopped(), "Stopped", 12.0),
        (Made::Smaller, failed(), "Could not compress: disk full", 12.0),
        (Made::Smoother, done(true, false), "Clip copied. Paste it anywhere with Ctrl+V", 12.5),
        (Made::Smoother, done(true, true), rough, 12.5),
        (Made::Smoother, done(false, false), "Saved 18.2 MB to out.mp4", 12.5),
        (Made::Smoother, stopped(), "Stopped", 12.0),
        (Made::Smoother, failed(), "Could not copy the clip: disk full", 12.0),
        (Made::Clip, stopped(), "Stopped", 12.0),
        (Made::Clip, failed(), "Could not save the clip: disk full", 12.0),
    ];
    for (what, result, text, until) in expected {
        running_export(&mut state).send(result).unwrap();
        state.waiting.making = Some(making(what));
        state.take_made_file(10.0);
        assert_eq!(state.banner, Some((text.to_owned(), until)));
        assert!(state.waiting.making.is_none() && state.export.running.is_none());
    }
}

/// How a clip is shown in the player is how it is copied.
#[test]
fn clips_are_as_smooth_as_was_chosen() {
    let (mut state, _recorder) = test_state();
    let plain = clip(7, 1, 20.0);
    let done = ClipRecord { smooth: true, ..plain.clone() };
    assert_eq!(state.smoothness_of(&plain), Smoothness::Off);
    state.snapshot.config.app.smoothness = Smoothness::Cinematic;
    assert_eq!(state.smoothness_of(&plain), Smoothness::Cinematic);
    assert_eq!(state.smoothness_of(&done), Smoothness::Off, "it was made smooth already");
    assert!(!state.was_made_smoother(&plain), "every clip is shown like that");

    let whole = crate::ui::editor::as_shown(&state, &plain);
    assert_eq!((whole.total(), whole.has_blur()), (20.0, true));
    assert!(!crate::ui::editor::as_shown(&state, &done).has_blur());
    state.reset_viewer_for(&plain, 1.0);
    (state.viewer.trim.from, state.viewer.trim.to, state.viewer.muted_tracks) = (3.0, 9.0, vec![1]);
    let part = crate::ui::editor::as_shown(&state, &plain);
    assert_eq!(part.total(), 6.0);
    assert_eq!((part.parts[0].sound(0), part.parts[0].sound(1)), (Some(1.0), Some(0.0)));
    // What was trimmed is another clip.
    let other = crate::ui::editor::as_shown(&state, &clip(8, 1, 20.0));
    assert_eq!(other.total(), 20.0);

    // Chosen in the viewer, it is only for the clip in there.
    let looks = |state: &RewarpUiState| [7, 8].map(|id| state.smoothness_of(&clip(id, 1, 20.0)));
    state.viewer.smoothness = Some(Smoothness::Off);
    assert_eq!(looks(&state), [Smoothness::Off, Smoothness::Cinematic]);
    assert!(!state.was_made_smoother(&plain), "it is as it was recorded");
    state.viewer.smoothness = Some(Smoothness::Subtle);
    assert_eq!(looks(&state), [Smoothness::Subtle, Smoothness::Cinematic]);
    assert!(state.was_made_smoother(&plain) && !state.was_made_smoother(&done));
}

/// An edit of clip 7 that is smoother, while its pictures are being made.
fn saving_smoother(overwrite: bool) -> (RewarpUiState, FakeRecorder, Sender<Result<Finished, String>>) {
    let (mut state, recorder) = test_state();
    state.snapshot.library.clips = vec![clip(7, 1, 20.0), clip(8, 1, 20.0)];
    state.reset_viewer_for(&clip(7, 1, 20.0), 1.0);
    (state.viewer.trim.from, state.viewer.muted_tracks) = (3.0, vec![1]);
    state.viewer.smoothness = Some(Smoothness::Cinematic);
    let made = running_export(&mut state);
    state.export.running.as_mut().unwrap().trim.as_mut().unwrap().overwrite = overwrite;
    state.waiting.making = Some(making(Made::Clip));
    state.close_clip_modal();
    (state, recorder, made)
}

fn is_as_it_was_left(state: &RewarpUiState) -> bool {
    let viewer = &state.viewer;
    viewer.clip == Some(7) && viewer.trim.from == 3.0 && viewer.muted_tracks == [1] && viewer.smoothness == Some(Smoothness::Cinematic)
}

#[test]
fn a_smoother_clip_is_saved_by_the_recorder() {
    let ctx = egui::Context::default();
    let file = std::env::temp_dir().join(format!("rewarp_pictures_{}.mp4", std::process::id()));
    for ok in [true, false] {
        let (mut state, recorder, made) = saving_smoother(true);
        assert!(state.unfinished().save);
        let pictures = MadePictures { path: file.to_string_lossy().into_owned(), made_from: 5 };
        std::fs::write(&pictures.path, "").unwrap();
        // It was opened again, and the recorder is just starting.
        state.reset_viewer_for(&clip(7, 1, 20.0), 2.0);
        state.link.up = false;
        made.send(Ok(Finished::Pictures(pictures.clone()))).unwrap();
        state.take_made_file(3.0);
        state.take_made_file(3.1);
        assert!(recorder.requests.try_recv().is_err() && state.unfinished().save);
        assert_eq!(state.viewer.clip, Some(7));

        state.link.up = true;
        state.take_made_file(3.2);
        assert_eq!((state.viewer.clip, state.unfinished().save), (None, false), "its file has to be free");
        let sent = recorder.next();
        let Request::SaveEdit(edit) = &sent.request else { panic!("{:?}", sent.request) };
        assert_eq!((edit.id, edit.start_secs, edit.overwrite), (7, 3.0, true));
        assert_eq!(edit.pictures.as_ref(), Some(&pictures));
        recorder.answer(&sent, Reply { ok, message: Some("The clip is in use".into()), ..Default::default() });
        state.poll_background_ipc(&ctx, 3.3);
        wait_until(|| !Path::new(&pictures.path).exists());
        assert_eq!(is_as_it_was_left(&state), !ok);
    }
}

#[test]
fn a_smoother_clip_that_was_not_saved_opens_again() {
    let ctx = egui::Context::default();
    let (mut state, recorder, made) = saving_smoother(false);
    made.send(Err("disk full".to_owned())).unwrap();
    state.poll_background_ipc(&ctx, 2.0);
    assert!(is_as_it_was_left(&state));
    assert_eq!(banner(&state), "Could not save the clip: disk full");

    // "Stop" takes back that it was closed for saving, also right at the end.
    let (mut state, _recorder, made) = saving_smoother(false);
    state.cancel_export(2.0);
    drop(made);
    state.poll_background_ipc(&ctx, 2.0);
    assert!(is_as_it_was_left(&state) && !state.unfinished().save);
    let (mut state, recorder_2, made) = saving_smoother(false);
    state.link.up = false;
    made.send(Ok(Finished::Pictures(MadePictures { path: "gone.mp4".into(), made_from: 5 }))).unwrap();
    state.take_made_file(2.0);
    state.cancel_export(2.1);
    state.link.up = true;
    state.poll_background_ipc(&ctx, 2.2);
    assert!(is_as_it_was_left(&state) && banner(&state) == "Stopped");
    for recorder in [recorder, recorder_2] {
        assert!(recorder.requests.try_iter().all(|sent| sent.request.is_question()), "nothing was saved");
    }
}

/// One file is made at a time.
#[test]
fn a_second_copy_waits_for_the_first() {
    let (mut state, _recorder) = test_state();
    let under_way = [
        (Made::Smaller, "Already compressing a clip"),
        (Made::Smoother, "Already copying a clip"),
        (Made::Clip, "Already saving a clip"),
    ];
    for (what, text) in under_way {
        let _thread = running_export(&mut state);
        state.waiting.making = Some(making(what));
        state.start_smooth_copy(&clip(7, 1, 20.0), false, 1.0);
        assert_eq!(banner(&state), text);
        assert!(!state.start_smooth_save(&clip(7, 1, 20.0), TrimEdit::default(), 1.0));
    }
}

/// A trim that was copied or compressed is not lost, one that failed is.
#[test]
fn only_a_trim_that_got_somewhere_goes_without_a_question() {
    let (mut state, _recorder) = test_state();
    state.snapshot.library.clips = vec![clip(7, 1, 20.0)];
    let trimmed = |state: &mut RewarpUiState| {
        state.reset_viewer_for(&clip(7, 1, 20.0), 1.0);
        state.viewer.trim.from = 3.0;
        assert!(crate::ui::has_unsaved_trim(state));
        state.hand_out_trim();
        assert!(!crate::ui::has_unsaved_trim(state));
    };
    trimmed(&mut state);
    state.viewer.trim.to = 9.0;
    assert!(crate::ui::has_unsaved_trim(&state), "it was changed since");

    for (result, asks) in [(Ok(()), false), (Err("locked".to_owned()), true)] {
        trimmed(&mut state);
        let (tx, rx) = channel();
        state.waiting.copy = Some((rx, state.hand_out_trim()));
        tx.send(result).unwrap();
        state.take_edited_copy(1.0);
        assert_eq!(crate::ui::has_unsaved_trim(&state), asks);
    }
    let done = Ok(Finished::Copy(Copied { path: "out.mp4".into(), bytes: 1, on_clipboard: true, not_smooth: false }));
    for (result, asks) in [(done, false), (Err("disk full".to_owned()), true)] {
        trimmed(&mut state);
        running_export(&mut state).send(result).unwrap();
        state.take_made_file(1.0);
        assert_eq!(crate::ui::has_unsaved_trim(&state), asks);
    }
    trimmed(&mut state);
    let _thread = running_export(&mut state);
    state.cancel_export(1.0);
    assert!(crate::ui::has_unsaved_trim(&state), "stopped");

    // Another part was copied while the first one was compressed.
    trimmed(&mut state);
    let compressing = running_export(&mut state);
    state.viewer.trim.from = 5.0;
    state.hand_out_trim();
    compressing.send(Err("disk full".to_owned())).unwrap();
    state.take_made_file(1.0);
    assert!(!crate::ui::has_unsaved_trim(&state) && state.viewer.trim.from == 5.0);
}

#[test]
fn a_trim_without_a_file_opens_again() {
    let ctx = egui::Context::default();
    let closed = |fail: &dyn Fn(&mut RewarpUiState), open: Option<i64>| {
        let (mut state, _recorder) = test_state();
        state.snapshot.library.clips = vec![clip(7, 1, 20.0), clip(8, 1, 20.0)];
        state.reset_viewer_for(&clip(7, 1, 20.0), 1.0);
        (state.viewer.trim.from, state.viewer.muted_tracks) = (3.0, vec![1]);
        fail(&mut state);
        state.close_clip_modal();
        if let Some(id) = open {
            state.reset_viewer_for(&clip(id, 1, 20.0), 2.0);
        }
        state.poll_background_ipc(&ctx, 3.0);
        state
    };
    let copying = |state: &mut RewarpUiState| {
        let (tx, rx) = channel();
        state.waiting.copy = Some((rx, state.hand_out_trim()));
        tx.send(Err("locked".to_owned())).unwrap();
    };
    let compressing = |state: &mut RewarpUiState| running_export(state).send(Err("disk full".to_owned())).unwrap();
    for fail in [&copying as &dyn Fn(&mut RewarpUiState), &compressing] {
        let state = closed(fail, None);
        assert_eq!((state.viewer.clip, state.viewer.trim.range()), (Some(7), (3.0, 20.0)));
        assert_eq!(state.viewer.muted_tracks, [1]);
        assert!(crate::ui::has_unsaved_trim(&state));
        let again = closed(fail, Some(7));
        assert_eq!((again.viewer.trim.range(), again.viewer.muted_tracks.as_slice()), ((3.0, 20.0), &[1][..]));
        let busy = closed(fail, Some(8));
        assert_eq!((busy.viewer.clip, busy.viewer.trim.from), (Some(8), 0.0), "another clip was opened");
    }
}

#[test]
fn stopping_puts_the_trim_back_into_its_clip() {
    for open in [None, Some(7), Some(8)] {
        let (mut state, _recorder) = test_state();
        state.snapshot.library.clips = vec![clip(7, 1, 20.0), clip(8, 1, 20.0)];
        state.reset_viewer_for(&clip(7, 1, 20.0), 1.0);
        state.viewer.trim.from = 3.0;
        let _thread = running_export(&mut state);
        state.close_clip_modal();
        if let Some(id) = open {
            state.reset_viewer_for(&clip(id, 1, 20.0), 2.0);
        }
        state.cancel_export(3.0);
        state.poll_background_ipc(&egui::Context::default(), 3.0);
        assert_eq!(state.viewer.clip, open, "none opens by itself");
        assert_eq!(crate::ui::has_unsaved_trim(&state), open == Some(7));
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
    assert!(state.waiting.making.is_none());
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
    state.waiting.copy = Some((rx, None));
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
fn the_window_of_a_screenshot_starts_nothing() {
    let (mut state, _recorder) = test_state();
    state.only_photo = true;
    state.link.up = false;
    state.trigger_update_check(false);
    assert!(state.updates.check.is_none() && !state.update_check_due());
    let calm = Pace { ask_every_secs: 1.5, repaint_ms: 1500 };
    assert_eq!(state.pace(Sight::Front), calm, "without the recorder it does not hurry either");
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
    let open = clip(1, 1, 8.0);
    state.snapshot.library.clips = vec![open.clone()];
    state.reset_viewer_for(&open, 0.0);
    state.viewer.muted_tracks = vec![0];
    assert!(state.update_waits_for().is_none(), "it was only looked at");
    state.viewer.trim.from = 3.0;
    assert!(!state.start_ready_update() && state.update_waits_for().is_some());
    state.viewer.clip = None;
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
fn a_shortcut_of_windows_is_no_hotkey() {
    let (mut state, recorder) = test_state();
    let before = state.snapshot.config.keys.save_clip.clone();
    state.settings.rebind = Some(Hotkey::SaveClip);
    state.apply_rebind("Win+Shift+S".into(), 0.0);
    assert_eq!(state.settings.rebind, Some(Hotkey::SaveClip));
    assert!(state.snapshot.config.keys.save_clip == before && recorder.requests.try_recv().is_err());
    assert!(state.banner.as_ref().is_some_and(|(text, _)| text == TAKEN_BY_WINDOWS));
}

#[test]
fn two_hotkeys_never_get_the_same_key() {
    let (mut state, recorder) = test_state();
    let other = state.snapshot.config.keys.record.clone();
    let before = state.snapshot.config.keys.save_clip.clone();
    state.settings.rebind = Some(Hotkey::SaveClip);
    state.apply_rebind(other, 0.0);
    assert_eq!((state.settings.rebind, &state.snapshot.config.keys.save_clip), (Some(Hotkey::SaveClip), &before));
    assert!(state.banner.is_some() && recorder.requests.try_recv().is_err());
    // Nor one that is only written in another way.
    state.snapshot.config.keys.record = "Control+f8".into();
    state.apply_rebind("Ctrl+F8".into(), 0.0);
    assert_eq!((state.settings.rebind, &state.snapshot.config.keys.save_clip), (Some(Hotkey::SaveClip), &before));
    // Its own again, and any number of them can be off.
    state.apply_rebind(before, 0.0);
    assert_eq!(state.settings.rebind, None);
    for key in [Hotkey::SaveClip, Hotkey::Record] {
        state.settings.rebind = Some(key);
        state.apply_rebind("None".into(), 0.0);
        assert_eq!((state.settings.rebind, state.snapshot.config.keys[key].as_str()), (None, "None"));
    }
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
