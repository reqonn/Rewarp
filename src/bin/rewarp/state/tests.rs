//! The tests play the recorder themselves: nothing here reaches a real one,
//! the network, the settings folder or the clipboard.

use std::thread;
use rewarp::config::{AppConfig, Hotkey, Smoothness};
use rewarp::library::Mark;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use rewarp::ipc::{ClipChange, MadePictures, NoAnswer, Reply, ShowClip, TrimEdit};

use super::jobs::Starter;
use super::making::{Copied, Finished, Muting, RunningExport};
use super::recorder::{blank_state, Answer, Outgoing, Pace, RecorderLink, Sight};
use super::*;
use crate::test_dir::TestDir;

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

    fn fail(&self, to: &Outgoing, still_busy: bool) {
        self.answers.send(to.answered(Err(NoAnswer { why: "gone".into(), still_busy }))).unwrap();
    }
}

fn state_with(answered: bool, start: fn()) -> (RewarpUiState, FakeRecorder) {
    let (request_tx, requests) = channel();
    let (answers, answer_rx) = channel();
    let snapshot = blank_state(AppConfig::default());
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

pub(super) fn clip(id: i64, created_at_unix: i64, duration_secs: f32) -> SavedClip {
    SavedClip {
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
    assert_eq!(state.browsing.page, MainPage::Home);
    state.navigate(MainPage::AllClips);
    state.navigate(MainPage::AllClips);
    state.navigate(MainPage::Settings);
    state.go_back();
    state.go_back();
    assert_eq!(state.browsing.page, MainPage::Home);
    assert!(!state.can_go_back());
    state.go_forward();
    assert_eq!(state.browsing.page, MainPage::AllClips);
    state.navigate(MainPage::Projects);
    assert!(!state.can_go_forward());
    state.go_back();
    assert_eq!(state.browsing.page, MainPage::AllClips);
}

#[test]
fn a_page_set_from_outside_does_not_confuse_the_history() {
    let (mut state, _recorder) = test_state();
    state.browsing.page = MainPage::Projects;
    state.navigate(MainPage::Home);
    assert_eq!(state.browsing.page, MainPage::Home);
    assert!(!state.can_go_back());

    state.settings.search = "mic".into();
    state.open_settings(SettingsTab::Audio, 2);
    assert_eq!(
        (state.settings.category, state.settings.tab),
        (SettingsTab::Audio, 2)
    );
    assert_eq!(state.browsing.page, MainPage::Settings);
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
        assert_eq!(time_ago(secs), text);
    }
}

#[test]
fn many_clips_change_with_one_request() {
    let (mut state, recorder) = test_state();
    let trash_ids = |state: &RewarpUiState| -> Vec<i64> { state.snapshot.library.trash.iter().map(|c| c.id).collect() };
    state.snapshot.library.clips = (1..=4).map(|id| clip(id, id, 1.0)).collect();
    state.change_clips(Vec::new(), ClipChange::Star);
    assert!(recorder.requests.try_recv().is_err());

    state.change_clips(vec![1, 3], ClipChange::Star);
    assert!(matches!(recorder.next().request, Request::Clips { ids, change: ClipChange::Star } if ids == [1, 3]));
    let starred: Vec<bool> = state.snapshot.library.clips.iter().map(|c| c.favorite).collect();
    assert_eq!(starred, [true, false, true, false]);
    state.change_clips(vec![1, 2], ClipChange::Folder(Some("Best".into())));
    assert_eq!(state.snapshot.library.clips.iter().filter(|c| c.collection.is_some()).count(), 2);

    let rev = state.clips_rev;
    state.change_clips(vec![1, 3], ClipChange::ToTrash);
    assert_eq!((ids(&state), trash_ids(&state), state.snapshot.library.undo), (vec![2, 4], vec![1, 3], None));
    assert!(state.clips_rev > rev);
    state.change_clips(vec![1, 3], ClipChange::OutOfTrash);
    assert_eq!((ids(&state), trash_ids(&state)), (vec![2, 4, 1, 3], vec![]));
    assert_eq!(recorder.requests.try_iter().count(), 3);

    // One alone can be undone.
    state.change_clips(vec![2], ClipChange::ToTrash);
    assert!(matches!(recorder.next().request, Request::Clip { id: 2, change: ClipChange::ToTrash }));
    assert_eq!((trash_ids(&state), state.snapshot.library.undo), (vec![2], Some(2)));
    state.change_clips(vec![2], ClipChange::OutOfTrash);
    assert!(trash_ids(&state).is_empty() && ids(&state).contains(&2));
}

#[test]
fn closing_waits_for_the_last_changes() {
    let (mut state, recorder) = test_state();
    state.finish_sending(Duration::from_secs(10));
    state.ask_recorder(Request::Microphone(true));
    state.ask_recorder(Request::Microphone(false));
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
    state.ask_recorder(Request::Microphone(true));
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
    assert!(state.shows_selection_bar(false));
    assert!(!state.shows_selection_bar(true));
    state.marked.clear();
    assert!(!state.shows_selection_bar(false));
    assert_eq!(state.marked.anchor, None);
}

#[test]
fn recording_toggle_with_and_without_countdown() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.replay.countdown_secs = 3;
    let press = |state: &mut RewarpUiState| {
        state.snapshot.recording.secs = 9;
        state.ask_recorder(Request::Record);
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
    state.ask_recorder(rename("  "));
    assert_eq!(state.snapshot.library.clips[0].title, "Clip 1");
    state.ask_recorder(rename(" Ace "));
    assert_eq!(state.snapshot.library.clips[0].title, "Ace");
    state.ask_recorder(Request::Clip { id: 1, change: ClipChange::Star });
    assert!(state.snapshot.library.clips[0].favorite);
    state.ask_recorder(Request::Clip { id: 99, change: ClipChange::Folder(None) });
    state.ask_recorder(Request::Clip { id: 1, change: ClipChange::ToTrash });
    assert_eq!(ids(&state), [2]);
    assert_eq!(state.snapshot.library.undo, Some(1));
    assert_eq!(state.clips_rev, 6);
    assert_eq!(recorder.requests.try_iter().count(), 5);
}

#[test]
fn omitted_lists_keep_the_clips_and_the_revision() {
    let (mut state, _recorder) = test_state();
    let mut full = blank_state(AppConfig::default());
    full.library.clips = vec![clip(1, 1, 1.0)];
    state.take_over_snapshot(full.clone());
    assert_eq!(state.clips_rev, 2);
    state.take_over_snapshot(full);
    assert_eq!(state.clips_rev, 2);

    let mut omitted = blank_state(AppConfig::default());
    omitted.library.omitted = true;
    omitted.library.used_bytes = 1 << 30;
    state.take_over_snapshot(omitted);
    assert_eq!((state.clips_rev, state.snapshot.library.clips.len()), (2, 1));
    assert!(!state.snapshot.library.omitted);
    assert_eq!(state.used_gb(), 1.0);
}

#[test]
fn waiting_settings_survive_a_snapshot() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.library.folder = "mine".into();
    state.link.unsent = Some(state.snapshot.config.clone());
    let mut news = blank_state(AppConfig::default());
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
    state.ask_recorder(Request::Window(window.clone()));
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
    state.take_in_results(&ctx, 1.2);
    assert!(recorder
        .requests
        .try_iter()
        .all(|sent| sent.request.is_question()));
    state.take_in_results(&ctx, 1.4);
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
    state.ask_recorder(Request::Replay(true));
    state.ask_recorder(Request::MoveLibrary { to: "D:/clips".into() });
    state.ask_recorder(Request::Limit { gb: 70, delete_oldest: true, agreed: Vec::new() });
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
    state.ask_recorder(Request::MoveLibrary { to: "D:/clips".into() });
    recorder.next();
    // Not answered yet, as while all clips in there are looked at.
    state.snapshot.config.app.welcomed = true;
    state.send_settings();
    assert!(matches!(recorder.next().request, Request::Settings(c) if c.library.folder == "D:/clips" && c.app.welcomed));
}

#[test]
fn clips_are_never_put_where_rewarp_removes_old_files() {
    let (mut state, recorder) = test_state();
    let own = AppConfig::rewarp_folder();
    assert!(own.starts_with(std::env::temp_dir()), "not the folder of whoever runs this");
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
    state.ask_recorder(Request::Restore { path: "b.json".into(), real_folders: true });
    let restore = recorder.next();
    state.snapshot.config.app.welcomed = true;
    state.send_settings();
    let settings = |recorder: &FakeRecorder| {
        recorder.requests.try_iter().find_map(|sent| if let Request::Settings(c) = sent.request { Some(c) } else { None })
    };
    state.take_in_results(&ctx, 5.0);
    assert!(settings(&recorder).is_none() && state.link.unsent.is_some());

    let mut restored = blank_state(AppConfig::default());
    let library = &mut restored.config.library;
    (library.folder, library.real_files, library.trash_days) = ("D:/clips".into(), true, 9);
    library.folders = vec!["Mine".into(), "Best".into()];
    recorder.answer(&restore, response(Some(restored)));
    state.take_in_results(&ctx, 6.0);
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
    state.ask_recorder(Request::Restore { path: "b.json".into(), real_folders: true });
    assert!(matches!(state.last_words(&config), Request::Window(window) if window == config.window));
    recorder.answer(&recorder.next(), response(None));
    state.take_in_results(&egui::Context::default(), 1.0);
    assert!(matches!(state.last_words(&config), Request::Settings(_)));
}

#[test]
fn auto_close_only_on_a_higher_number() {
    let (mut state, _recorder) = state_with(false, || {});
    let mut see = |counter| {
        let mut news = blank_state(AppConfig::default());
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
    state.take_in_results(&ctx, 1.0);
    let question = recorder.next();
    state.ask_recorder(Request::Replay(true));
    let change = recorder.next();
    // Both answers arrive before the window looks: the change is answered, but
    // the snapshot is still from before it.
    recorder.answer(
        &question,
        response(Some(blank_state(AppConfig::default()))),
    );
    recorder.answer(&change, response(None));
    state.take_in_results(&ctx, 1.1);
    assert!(state.snapshot.capture.wanted);

    state.take_in_results(&ctx, 3.0);
    recorder.answer(
        &recorder.next(),
        response(Some(blank_state(AppConfig::default()))),
    );
    state.take_in_results(&ctx, 3.1);
    assert!(!state.snapshot.capture.wanted);
}

#[test]
fn a_clip_is_saved_while_others_are_imported() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.ask_recorder(Request::SaveClip);
    assert!(!recorder.next().overtakes);
    state.ask_recorder(Request::MoveLibrary { to: "D:/clips".into() });
    let long = recorder.next();
    state.ask_recorder(Request::Microphone(true));
    let microphone = recorder.next();
    assert!(!long.overtakes && microphone.overtakes);
    state.ask_recorder(Request::Record);
    let fast = recorder.next();
    assert!(fast.overtakes);

    // It is recording, but of the new folder this answer knows nothing yet.
    let mut now = blank_state(AppConfig::default());
    (now.recording.on, now.recording.secs) = (true, 3);
    recorder.answer(&fast, response(Some(now)));
    state.take_in_results(&ctx, 0.1);
    assert_eq!((state.snapshot.recording.on, state.snapshot.recording.secs), (true, 3));
    assert_eq!(state.snapshot.config.library.folder, "D:/clips");
    assert!(state.snapshot.config.sound.mic.on);

    for asked in [long, microphone].into_iter().chain(recorder.requests.try_iter()) {
        recorder.answer(&asked, response(None));
    }
    state.take_in_results(&ctx, 0.2);
    state.ask_recorder(Request::SaveClip);
    let all: Vec<Outgoing> = recorder.requests.try_iter().collect();
    assert!(!all.last().unwrap().overtakes, "nothing long is left");
}

#[test]
fn a_recording_never_begins_before_the_microphone_is_off() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    // Sent, but not answered yet when a long import begins.
    state.ask_recorder(Request::Microphone(false));
    let mute = recorder.next();
    state.ask_recorder(Request::Import { folders: Vec::new(), move_files: false });
    let import = recorder.next();
    assert!(!mute.overtakes && !import.overtakes);
    state.ask_recorder(Request::Record);
    let record = recorder.next();
    assert!(!record.overtakes, "it waits for the microphone");
    state.ask_recorder(Request::SaveClip);
    assert!(recorder.next().overtakes, "what was recorded already does not change");
    recorder.answer(&mute, response(None));
    state.take_in_results(&ctx, 0.1);
    recorder.requests.try_iter().for_each(drop);
    state.ask_recorder(Request::Record);
    assert!(!recorder.next().overtakes, "it stops what the other one begins");

    recorder.answer(&record, response(None));
    state.take_in_results(&ctx, 0.2);
    recorder.requests.try_iter().for_each(drop);
    state.ask_recorder(Request::Settings(AppConfig::default()));
    assert!(!recorder.next().overtakes, "they also say where clips belong");
}

/// Both go ahead of an import. That ends while the first is still waiting.
#[test]
fn what_overtook_an_import_keeps_its_order_when_that_ends() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.ask_recorder(Request::Import { folders: Vec::new(), move_files: false });
    let import = recorder.next();
    state.ask_recorder(Request::Microphone(false));
    let mute = recorder.next();
    recorder.answer(&import, response(None));
    state.take_in_results(&ctx, 0.1);
    recorder.requests.try_iter().for_each(|question| recorder.answer(&question, response(None)));
    state.ask_recorder(Request::Record);
    let record = recorder.next();
    assert!(mute.overtakes && record.overtakes, "it waits behind the microphone");

    recorder.answer(&mute, response(None));
    recorder.answer(&record, response(None));
    state.take_in_results(&ctx, 0.2);
    state.ask_recorder(Request::Record);
    assert!(!recorder.requests.try_iter().last().unwrap().overtakes, "nothing is left to overtake");
}

#[test]
fn asks_one_question_at_a_time_by_the_recorders_revision() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.snapshot.library.rev = 42;
    state.take_in_results(&ctx, 1.0);
    state.take_in_results(&ctx, 5.0);
    let question = recorder.next();
    assert!(matches!(question.request, Request::StateSince(42)));
    assert!(recorder.requests.try_recv().is_err());
    recorder.answer(&question, response(None));
    state.take_in_results(&ctx, 5.1);
    recorder.next();
}

#[test]
fn an_edit_that_was_not_saved_opens_again() {
    let ctx = egui::Context::default();
    let edit = TrimEdit {
        id: 7,
        starts_at: 3.0,
        ends_at: 9.0,
        overwrite: true,
        silent_tracks: vec![1],
        ..Default::default()
    };
    let answered = |ok: bool, busy_with: Option<i64>| {
        let (mut state, recorder) = test_state();
        state.snapshot.library.clips = vec![clip(7, 1, 20.0), clip(8, 1, 20.0)];
        state.ask_recorder(Request::SaveEdit(edit.clone()));
        state.ask_recorder(Request::Record);
        if let Some(id) = busy_with {
            state.reset_viewer_for(&clip(id, 1, 20.0), 0.0);
        }
        let reply = Reply { ok, message: Some("The clip is in use".into()), ..Default::default() };
        recorder.answer(&recorder.next(), reply);
        // This was refused as well before the window looked.
        recorder.answer(&recorder.next(), Reply::default());
        state.take_in_results(&ctx, 1.0);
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

/// The recorder crashed, or was busy for longer than anybody waits.
#[test]
fn an_edit_without_an_answer_opens_again_if_it_was_not_saved() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("no-answer");
    let file = dir.join("pictures.mp4");
    let before = 5;
    let after = |still_busy: bool, pid: u32, bytes: u64| {
        let (mut state, recorder) = test_state();
        state.snapshot.recorder.pid = before;
        state.snapshot.library.clips = vec![clip(7, 1, 20.0)];
        std::fs::write(&file, "").unwrap();
        let pictures = Some(MadePictures { path: file.to_string_lossy().into_owned(), made_from: 5 });
        let edit = TrimEdit { id: 7, starts_at: 3.0, ends_at: 9.0, overwrite: true, pictures, ..Default::default() };
        state.ask_recorder(Request::SaveEdit(edit));
        recorder.fail(&recorder.next(), still_busy);
        state.take_in_results(&ctx, 1.0);
        assert!(state.viewer.clip.is_none() && file.exists(), "nobody knows yet");
        let question = recorder.next();
        assert!(matches!(question.request, Request::State));
        let mut now = state.snapshot.clone();
        (now.recorder.pid, now.library.clips[0].bytes) = (pid, bytes);
        recorder.answer(&question, response(Some(now)));
        state.take_in_results(&ctx, 2.0);
        state
    };
    // As big as before.
    let same = clip(7, 1, 20.0).bytes;
    for (still_busy, pid) in [(true, 6), (false, 6), (false, before)] {
        let state = after(still_busy, pid, same);
        assert_eq!((state.viewer.clip, state.viewer.trim.range()), (Some(7), (3.0, 9.0)));
        assert_eq!(banner(&state), "Could not save: the recorder stopped. Try again");
        wait_until(|| !file.exists());
    }
    assert!(after(true, before, same).viewer.clip.is_none() && file.exists(), "it may still be busy with it");
    let saved = after(false, 6, same + 1);
    assert!(saved.viewer.clip.is_none() && saved.banner.is_none());
    wait_until(|| !file.exists());
}

#[test]
fn a_refused_change_asks_for_the_full_lists() {
    let (mut state, recorder) = test_state();
    state.snapshot.library.clips = vec![clip(1, 1, 1.0)];
    state.ask_recorder(Request::Clip { id: 1, change: ClipChange::ToTrash });
    let refused = Reply {
        ok: false,
        ..message("Could not delete")
    };
    recorder.answer(&recorder.next(), refused);
    state.take_in_results(&egui::Context::default(), 1.0);
    assert_eq!(banner(&state), "Could not delete");
    assert!(matches!(recorder.next().request, Request::State));
}

#[test]
fn a_restarted_recorder_is_asked_for_the_full_lists() {
    let (mut state, _recorder) = test_state();
    let mut news = blank_state(AppConfig::default());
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
    state.take_in_results(&ctx, 9.0);
    recorder.fail(&recorder.next(), false);
    assert_eq!(starts(), 0);
    state.take_in_results(&ctx, 10.5);
    wait_until(|| starts() == 1);
    state.take_in_results(&ctx, 11.0);
    state.frame.quit.store(true, std::sync::atomic::Ordering::SeqCst);
    state.take_in_results(&ctx, 30.0);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(starts(), 1);
}

#[test]
fn messages_become_banners() {
    let (mut state, recorder) = test_state();
    state.send_aside(Request::Microphone(true));
    recorder.answer(&recorder.next(), message("Mic on"));
    state.take_in_results(&egui::Context::default(), 1.0);
    assert_eq!(banner(&state), "Mic on");
}

#[test]
fn only_the_picture_of_a_replaced_clip_is_read_again() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    let pictures = ["7.jpg", "8.jpg"];
    state.snapshot.library.clips = [7, 8].map(|id| SavedClip { picture: format!("{id}.jpg"), ..clip(id, 1, 9.0) }).to_vec();
    let mut known_after = |overwrite: bool| {
        state.pictures.thumbs = pictures.map(|file| (file.to_owned(), None)).into();
        state.ask_recorder(Request::SaveEdit(TrimEdit { id: 7, ends_at: 5.0, overwrite, ..Default::default() }));
        recorder.answer(&recorder.next(), response(None));
        state.take_in_results(&ctx, 1.0);
        recorder.requests.try_iter().for_each(drop);
        let mut known: Vec<_> = state.pictures.thumbs.keys().cloned().collect();
        known.sort();
        known
    };
    assert_eq!(known_after(false), pictures, "it became a clip of its own");
    assert_eq!(known_after(true), ["8.jpg"]);
}

#[test]
fn a_finished_scan_closes_the_preview() {
    let (mut state, recorder) = test_state();
    state.import.preview = Some(3);
    state.send_aside(Request::FindOtherClips);
    let found = Reply { found: Some(Vec::new()), ..response(None) };
    recorder.answer(&recorder.next(), found);
    state.take_in_results(&egui::Context::default(), 0.0);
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
    state.take_new_keys("F6".into(), 0.0);
    assert!(recorder.requests.try_recv().is_err());
    state.settings.rebind = Some(Hotkey::Screenshot);
    state.take_new_keys("F6".into(), 0.0);
    assert_eq!(state.settings.rebind, None);
    let sent = recorder.next().request;
    assert!(matches!(sent, Request::Settings(c) if c.keys.screenshot == "F6"));
    state.snapshot.recorder.taken_keys = vec!["F6".into()];
    assert!(state.hotkey_taken("F6") && !state.hotkey_taken("f6"));
}

#[test]
fn a_clicked_clip_is_told_once() {
    let (mut state, recorder) = test_state();
    let clicked = ShowClip::now(2);
    state.snapshot.news.show_clip = Some(clicked);
    assert_eq!(state.take_clicked_clip(), None, "it is not in the list yet");
    assert!(recorder.requests.try_recv().is_err());
    state.snapshot.library.clips = vec![clip(2, 1, 8.0)];
    assert_eq!((state.take_clicked_clip(), state.take_clicked_clip()), (Some(2), None));
    assert!(matches!(recorder.next().request, Request::ClipShown(nth) if nth == clicked.nth));
    assert!(recorder.requests.try_recv().is_err());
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
    assert_eq!(state.tracks_muted_now(2), [0]);
    assert_eq!(state.muted_as_volumes(2), [(0, 0.0)]);
    assert!(state.sound_tracks_of(1).is_empty());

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
    let done = SavedClip { smooth: true, ..plain.clone() };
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
    state.close_viewer();
    (state, recorder, made)
}

fn is_as_it_was_left(state: &RewarpUiState) -> bool {
    let viewer = &state.viewer;
    viewer.clip == Some(7) && viewer.trim.from == 3.0 && viewer.muted_tracks == [1] && viewer.smoothness == Some(Smoothness::Cinematic)
}

#[test]
fn a_smoother_clip_is_saved_by_the_recorder() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("made-pictures");
    let file = dir.join("pictures.mp4");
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
        assert_eq!((edit.id, edit.starts_at, edit.overwrite), (7, 3.0, true));
        assert_eq!(edit.pictures.as_ref(), Some(&pictures));
        recorder.answer(&sent, Reply { ok, message: Some("The clip is in use".into()), ..Default::default() });
        state.take_in_results(&ctx, 3.3);
        wait_until(|| !Path::new(&pictures.path).exists());
        assert_eq!(is_as_it_was_left(&state), !ok);
    }
}

/// Nobody may have the clip open then, but what was trimmed since is not thrown away.
#[test]
fn a_clip_that_was_trimmed_again_is_replaced_when_it_is_closed() {
    let opened_again = |overwrite: bool| {
        let (mut state, recorder, made) = saving_smoother(overwrite);
        state.reset_viewer_for(&clip(7, 1, 20.0), 2.0);
        state.viewer.trim.to = 12.0;
        made.send(Ok(Finished::Pictures(MadePictures { path: "made.mp4".into(), made_from: 5 }))).unwrap();
        state.take_made_file(3.0);
        (state, recorder)
    };
    for told_to_close in [false, true] {
        let (mut state, recorder) = opened_again(true);
        assert!(state.saving_waits() && state.unfinished().save);
        assert!(state.viewer.clip == Some(7) && recorder.requests.try_recv().is_err());
        // By hand, or because a game starts.
        if told_to_close { state.frame.close_now = true } else { state.close_viewer() }
        state.take_made_file(4.0);
        assert!(!state.saving_waits() && !state.unfinished().save && state.viewer.clip.is_none());
        assert!(matches!(recorder.next().request, Request::SaveEdit(edit) if edit.starts_at == 3.0));
    }
    // A new clip does not need the file of this one.
    let (state, recorder) = opened_again(false);
    assert!(!state.saving_waits() && state.viewer.clip == Some(7));
    assert!(matches!(recorder.next().request, Request::SaveEdit(_)));
}

#[test]
fn a_smoother_clip_that_was_not_saved_opens_again() {
    let ctx = egui::Context::default();
    let (mut state, recorder, made) = saving_smoother(false);
    made.send(Err("disk full".to_owned())).unwrap();
    state.take_in_results(&ctx, 2.0);
    assert!(is_as_it_was_left(&state));
    assert_eq!(banner(&state), "Could not save the clip: disk full");

    // "Stop" takes back that it was closed for saving, also right at the end.
    let (mut state, _recorder, made) = saving_smoother(false);
    state.stop_making(2.0);
    drop(made);
    state.take_in_results(&ctx, 2.0);
    assert!(is_as_it_was_left(&state) && !state.unfinished().save);
    let (mut state, recorder_2, made) = saving_smoother(false);
    state.link.up = false;
    made.send(Ok(Finished::Pictures(MadePictures { path: "gone.mp4".into(), made_from: 5 }))).unwrap();
    state.take_made_file(2.0);
    state.stop_making(2.1);
    state.link.up = true;
    state.take_in_results(&ctx, 2.2);
    assert!(is_as_it_was_left(&state) && banner(&state) == "Stopped");
    for recorder in [recorder, recorder_2] {
        assert!(recorder.requests.try_iter().all(|sent| sent.request.is_question()), "nothing was saved");
    }
}

/// Stopped in the very moment it was done, or while it went on for a while.
#[test]
fn a_file_that_comes_too_late_is_thrown_away() {
    let dir = TestDir::new("too-late");
    let file = |name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, "").unwrap();
        path
    };
    let pictures = |path: &Path| Finished::Pictures(MadePictures { path: path.to_string_lossy().into_owned(), made_from: 5 });
    let copy = |path: &Path, on_clipboard| Finished::Copy(Copied { path: path.to_owned(), bytes: 1, on_clipboard, not_smooth: false });
    let all @ [made, copied, pasted, late] = &["made", "copied", "pasted", "late"].map(file);
    for done in [pictures(made), copy(copied, false), copy(pasted, true)] {
        let (mut state, _recorder, tx) = saving_smoother(false);
        tx.send(Ok(done)).unwrap();
        state.stop_making(2.0);
    }
    let (mut state, _recorder) = test_state();
    let (go, wait) = channel();
    let done = pictures(late);
    state.make(Made::Clip, None, move |_| {
        wait.recv().unwrap();
        Ok(done)
    });
    state.stop_making(2.0);
    go.send(()).unwrap();
    wait_until(|| all.iter().filter(|path| path.exists()).count() == 1);
    assert!(pasted.exists(), "it is on the clipboard");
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
    state.stop_making(1.0);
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
        state.close_viewer();
        if let Some(id) = open {
            state.reset_viewer_for(&clip(id, 1, 20.0), 2.0);
        }
        state.take_in_results(&ctx, 3.0);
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
        state.close_viewer();
        if let Some(id) = open {
            state.reset_viewer_for(&clip(id, 1, 20.0), 2.0);
        }
        state.stop_making(3.0);
        state.take_in_results(&egui::Context::default(), 3.0);
        assert_eq!(state.viewer.clip, open, "none opens by itself");
        assert_eq!(crate::ui::has_unsaved_trim(&state), open == Some(7));
    }
}

#[test]
fn stopping_a_compress_job_forgets_it() {
    let (mut state, _recorder) = test_state();
    state.stop_making(1.0);
    assert_eq!(banner(&state), "");
    let _thread = running_export(&mut state);
    let cancel = state.export.running.as_ref().unwrap().cancel.clone();
    state.stop_making(1.0);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(banner(&state), "Stopped");
    assert!(state.waiting.making.is_none());
}

#[test]
fn copies_are_told() {
    let (mut state, _recorder) = test_state();
    let ctx = egui::Context::default();
    for (result, text) in [
        ((5, 0), "5 clips copied"),
        ((1, 2), "1 clip copied, 2 failed"),
    ] {
        let (tx, rx) = channel();
        state.waiting.export = Some(rx);
        tx.send(result).unwrap();
        state.take_in_results(&ctx, 1.0);
        assert_eq!(banner(&state), text);
        assert!(state.waiting.export.is_none());
    }
    let (tx, rx) = channel();
    state.waiting.copy = Some((rx, None));
    tx.send(Err("locked".into())).unwrap();
    state.take_in_results(&ctx, 1.0);
    assert_eq!(banner(&state), "Nothing was copied: locked");
}

#[test]
fn update_check_results() {
    use UpdateStep::*;
    let (mut state, _recorder) = test_state();
    let info = ReleaseInfo::default();
    let expected = [
        (Ok(Some(info.clone())), false, Ready(info)),
        (Ok(None), true, Newest),
        (Ok(None), false, NotAsked),
        (
            Err("offline".to_owned()),
            true,
            NoAnswer("offline".into()),
        ),
        (Err("offline".to_owned()), false, NotAsked),
    ];
    for (result, manual, status) in expected {
        let (tx, rx) = channel();
        state.settings.update = Asking;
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
    state.look_for_update(false);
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
        state.settings.update = UpdateStep::Loading(info.clone());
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
    state.ask_recorder(Request::Microphone(true));
    assert!(!state.start_ready_update());
    recorder.answer(&recorder.next(), response(None));
    state.finish_sending(Duration::from_secs(1));
    assert!(state.start_ready_update());
    assert_eq!(started(), 1);
    assert!(!state.start_ready_update(), "only once");

    let failed = |why: &str| UpdateStep::Failed(ReleaseInfo::default(), why.into());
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
    state.take_new_keys("Win+Shift+S".into(), 0.0);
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
    state.take_new_keys(other, 0.0);
    assert_eq!((state.settings.rebind, &state.snapshot.config.keys.save_clip), (Some(Hotkey::SaveClip), &before));
    assert!(state.banner.is_some() && recorder.requests.try_recv().is_err());
    // Nor one that is only written in another way.
    state.snapshot.config.keys.record = "Control+f8".into();
    state.take_new_keys("Ctrl+F8".into(), 0.0);
    assert_eq!((state.settings.rebind, &state.snapshot.config.keys.save_clip), (Some(Hotkey::SaveClip), &before));
    // Its own again, and any number of them can be off.
    state.take_new_keys(before, 0.0);
    assert_eq!(state.settings.rebind, None);
    for key in [Hotkey::SaveClip, Hotkey::Record] {
        state.settings.rebind = Some(key);
        state.take_new_keys("None".into(), 0.0);
        assert_eq!((state.settings.rebind, state.snapshot.config.keys[key].as_str()), (None, "None"));
    }
}

#[test]
fn a_page_change_ends_waiting_for_a_hotkey() {
    let (mut state, _recorder) = test_state();
    state.navigate(MainPage::Settings);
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
