//! The tests play the recorder themselves: nothing here reaches a real one,
//! the network, the settings folder or the clipboard.

use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use rewarp::ipc::IpcResponse;

use super::jobs::{Compressed, Muting, RunningExport};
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

    fn answer(&self, to: &Outgoing, response: IpcResponse) {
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
        state.snapshot.config.onboarding_completed = true;
        state.outbox = Some(recorder);
        state
    }

    /// The requests since the last call, without the regular questions.
    pub fn sent(&self) -> Vec<IpcRequest> {
        let outbox = self.outbox.as_ref().expect("a state made by for_tests");
        let requests = outbox.requests.try_iter().map(|out| out.request);
        requests
            .filter(|r| !matches!(r, IpcRequest::GetSnapshot | IpcRequest::GetSnapshotSince(_)))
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
        id,
        file_path: String::new(),
        thumb_path: String::new(),
        title: format!("Clip {id}"),
        game: "Some Game".into(),
        duration_secs,
        width: 1920,
        height: 1080,
        fps: 60,
        codec: "h264".into(),
        size_bytes: 1,
        created_at_unix,
        favorite: false,
        collection: None,
        bookmarks_ms: vec![1500],
    }
}

fn response(snapshot: Option<DaemonSnapshot>) -> IpcResponse {
    IpcResponse {
        ok: true,
        message: None,
        snapshot,
        external_sources: None,
    }
}

fn message(text: &str) -> IpcResponse {
    IpcResponse {
        message: Some(text.into()),
        ..response(None)
    }
}

fn banner(state: &RewarpUiState) -> &str {
    state.status_banner.as_ref().map_or("", |(text, _)| text)
}

fn ids(state: &RewarpUiState) -> Vec<i64> {
    state.filtered_clips().iter().map(|clip| clip.id).collect()
}

#[test]
fn history_works_like_a_browser() {
    let (mut state, _recorder) = test_state();
    state.go_back();
    state.go_forward();
    assert_eq!(state.active_tab, NavTab::Home);
    state.navigate(NavTab::AllClips);
    state.navigate(NavTab::AllClips);
    state.navigate(NavTab::Settings);
    state.go_back();
    state.go_back();
    assert_eq!(state.active_tab, NavTab::Home);
    assert!(!state.can_go_back());
    state.go_forward();
    assert_eq!(state.active_tab, NavTab::AllClips);
    state.navigate(NavTab::Projects);
    assert!(!state.can_go_forward());
    state.go_back();
    assert_eq!(state.active_tab, NavTab::AllClips);
}

#[test]
fn a_page_set_from_outside_does_not_confuse_the_history() {
    let (mut state, _recorder) = test_state();
    state.active_tab = NavTab::Folders;
    state.navigate(NavTab::Home);
    assert_eq!(state.active_tab, NavTab::Home);
    assert!(!state.can_go_back());

    state.settings_search = "mic".into();
    state.open_settings(SettingsCategory::Audio, 2);
    assert_eq!(
        (state.settings_category, state.settings_tab),
        (SettingsCategory::Audio, 2)
    );
    assert_eq!(state.active_tab, NavTab::Settings);
    assert!(state.settings_search.is_empty());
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
fn clips_are_sorted_with_a_fixed_order_for_equal_dates() {
    let (mut state, _recorder) = test_state();
    state.snapshot.clips = vec![clip(1, 10, 5.0), clip(3, 20, 5.0), clip(2, 20, 9.0)];
    assert_eq!(ids(&state), [3, 2, 1]);
    state.sort_order = SortOrder::Oldest;
    assert_eq!(ids(&state), [1, 2, 3]);
    state.sort_order = SortOrder::Longest;
    assert_eq!(ids(&state), [2, 3, 1]);
}

#[test]
fn search_and_favorites_narrow_the_list() {
    let (mut state, _recorder) = test_state();
    let mut favorite = clip(2, 2, 1.0);
    favorite.favorite = true;
    favorite.game = "Käse Quest".into();
    state.snapshot.clips = vec![clip(1, 1, 1.0), favorite];
    state.search_query = "  QUEST ".into();
    assert_eq!(ids(&state), [2]);
    state.search_query = "clip 1".into();
    assert_eq!(ids(&state), [1]);
    state.active_tab = NavTab::Favorites;
    assert!(ids(&state).is_empty());
    state.search_query.clear();
    assert_eq!(ids(&state), [2]);
}

#[test]
fn selection_and_anchor() {
    let (mut state, _recorder) = test_state();
    state.toggle_clip_selection(7, 0);
    state.toggle_clip_selection(8, 1);
    state.toggle_clip_selection(7, 0);
    assert_eq!(state.selected_clips, [8]);
    assert_eq!(state.clip_select_anchor, Some(0));
    assert!(state.clip_selected(8) && !state.clip_selected(7));
    assert!(state.should_show_bulk_action_bar(false));
    assert!(!state.should_show_bulk_action_bar(true));
    state.clear_clip_selection();
    assert!(!state.should_show_bulk_action_bar(false));
    assert_eq!(state.clip_select_anchor, None);
}

#[test]
fn recording_toggle_with_and_without_countdown() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.record_countdown_secs = 3;
    let press = |state: &mut RewarpUiState| {
        state.snapshot.recording_elapsed_secs = 9;
        state.dispatch_ipc(IpcRequest::ToggleRecording, 0.0);
        let now = &state.snapshot;
        (
            now.recording_countdown,
            now.recording_active,
            now.recording_elapsed_secs,
        )
    };
    assert_eq!(press(&mut state), (3, false, 0));
    assert_eq!(press(&mut state), (0, false, 0));
    state.snapshot.config.record_countdown_secs = 0;
    assert_eq!(press(&mut state), (0, true, 9));
    assert_eq!(press(&mut state), (0, false, 0));
}

#[test]
fn clip_changes_show_at_once() {
    let (mut state, recorder) = test_state();
    state.snapshot.clips = vec![clip(1, 1, 1.0), clip(2, 2, 1.0)];
    let rename = |title: &str| IpcRequest::RenameClip {
        id: 1,
        title: title.into(),
    };
    state.dispatch_ipc(rename("  "), 0.0);
    assert_eq!(state.snapshot.clips[0].title, "Clip 1");
    state.dispatch_ipc(rename(" Ace "), 0.0);
    assert_eq!(state.snapshot.clips[0].title, "Ace");
    state.dispatch_ipc(IpcRequest::ToggleFavorite { id: 1 }, 0.0);
    assert!(state.snapshot.clips[0].favorite);
    state.dispatch_ipc(
        IpcRequest::SetCollection {
            id: 99,
            collection: None,
        },
        0.0,
    );
    state.dispatch_ipc(IpcRequest::DeleteClip { id: 1 }, 0.0);
    assert_eq!(ids(&state), [2]);
    assert_eq!(state.snapshot.pending_undo_clip_id, Some(1));
    assert_eq!(state.clips_rev, 6);
    assert_eq!(recorder.requests.try_iter().count(), 5);
}

#[test]
fn omitted_lists_keep_the_clips_and_the_revision() {
    let (mut state, _recorder) = test_state();
    let mut full = empty_snapshot(AppConfig::default());
    full.clips = vec![clip(1, 1, 1.0)];
    state.take_over_snapshot(full.clone());
    assert_eq!(state.clips_rev, 2);
    state.take_over_snapshot(full);
    assert_eq!(state.clips_rev, 2);

    let mut omitted = empty_snapshot(AppConfig::default());
    omitted.clips_omitted = true;
    omitted.used_storage_bytes = 1 << 30;
    state.take_over_snapshot(omitted);
    assert_eq!((state.clips_rev, state.snapshot.clips.len()), (2, 1));
    assert!(!state.snapshot.clips_omitted);
    assert_eq!(state.used_storage_gb(), 1.0);
}

#[test]
fn waiting_settings_survive_a_snapshot() {
    let (mut state, _recorder) = test_state();
    state.snapshot.config.clips_folder = "mine".into();
    state.pending_config_update = Some(state.snapshot.config.clone());
    let mut news = empty_snapshot(AppConfig::default());
    news.replay_on = true;
    state.take_over_snapshot(news.clone());
    assert_eq!(state.snapshot.config.clips_folder, "mine");
    assert!(state.snapshot.replay_on);
    state.pending_config_update = None;
    state.take_over_snapshot(news);
    assert_eq!(state.snapshot.config, AppConfig::default());
}

#[test]
fn settings_are_sent_once_they_settle() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.pending_config_update = Some(AppConfig {
        autoplay_clips: true,
        ..Default::default()
    });
    state.pending_config_at = 1.0;
    state.poll_background_ipc(&ctx, 1.2);
    assert!(recorder
        .requests
        .try_iter()
        .all(|sent| sent.request.is_question()));
    state.poll_background_ipc(&ctx, 1.4);
    assert!(matches!(recorder.next().request, IpcRequest::UpdateConfig(c) if c.autoplay_clips));
    assert!(state.pending_config_update.is_none());
    assert!(state.snapshot.config.autoplay_clips);
}

#[test]
fn waiting_settings_do_not_undo_replay_or_the_folder() {
    let (mut state, recorder) = test_state();
    state.pending_config_update = Some(AppConfig {
        replay_on: false,
        ..Default::default()
    });
    state.dispatch_ipc(IpcRequest::SetReplay(true), 0.0);
    assert!(state.pending_config_update.as_ref().unwrap().replay_on);
    recorder.next();
    state.dispatch_ipc(
        IpcRequest::SetClipsFolder {
            path: "D:/clips".into(),
        },
        0.0,
    );
    assert!(matches!(recorder.next().request, IpcRequest::UpdateConfig(c) if c.replay_on));
    assert!(matches!(
        recorder.next().request,
        IpcRequest::SetClipsFolder { .. }
    ));
    assert!(state.pending_config_update.is_none());
}

#[test]
fn auto_close_only_on_a_higher_number() {
    let (mut state, _recorder) = state_with(false, || {});
    let mut see = |counter| {
        let mut news = empty_snapshot(AppConfig::default());
        news.auto_close_ui_counter = counter;
        state.should_auto_close_now = false;
        state.take_over_snapshot(news);
        state.should_auto_close_now
    };
    // The first number may be old, the drop to 1 is a restart.
    assert_eq!([5, 5, 1, 2].map(&mut see), [false, false, false, true]);
    assert!(state.allow_close_now);
}

#[test]
fn a_snapshot_older_than_a_change_is_ignored() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.poll_background_ipc(&ctx, 1.0);
    let question = recorder.next();
    state.dispatch_ipc(IpcRequest::SetReplay(true), 1.0);
    let change = recorder.next();
    // Both answers arrive before the window looks: the change is answered, but
    // the snapshot is still from before it.
    recorder.answer(
        &question,
        response(Some(empty_snapshot(AppConfig::default()))),
    );
    recorder.answer(&change, response(None));
    state.poll_background_ipc(&ctx, 1.1);
    assert!(state.snapshot.replay_on);

    state.poll_background_ipc(&ctx, 3.0);
    recorder.answer(
        &recorder.next(),
        response(Some(empty_snapshot(AppConfig::default()))),
    );
    state.poll_background_ipc(&ctx, 3.1);
    assert!(!state.snapshot.replay_on);
}

#[test]
fn asks_one_question_at_a_time_by_the_recorders_revision() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.snapshot.clips_rev = 42;
    state.poll_background_ipc(&ctx, 1.0);
    state.poll_background_ipc(&ctx, 5.0);
    let question = recorder.next();
    assert!(matches!(question.request, IpcRequest::GetSnapshotSince(42)));
    assert!(recorder.requests.try_recv().is_err());
    recorder.answer(&question, response(None));
    state.poll_background_ipc(&ctx, 5.1);
    recorder.next();
}

#[test]
fn a_refused_change_asks_for_the_full_lists() {
    let (mut state, recorder) = test_state();
    state.snapshot.clips = vec![clip(1, 1, 1.0)];
    state.dispatch_ipc(IpcRequest::DeleteClip { id: 1 }, 0.0);
    let refused = IpcResponse {
        ok: false,
        ..message("Could not delete")
    };
    recorder.answer(&recorder.next(), refused);
    state.poll_background_ipc(&egui::Context::default(), 1.0);
    assert_eq!(banner(&state), "Could not delete");
    assert!(matches!(recorder.next().request, IpcRequest::GetSnapshot));
}

#[test]
fn a_restarted_recorder_is_asked_for_the_full_lists() {
    let (mut state, _recorder) = test_state();
    let mut news = empty_snapshot(AppConfig::default());
    news.clips_omitted = true;
    news.daemon_pid = 77;
    state.take_over_snapshot(news.clone());
    assert!(state.recorder.needs_full_lists);
    news.clips_omitted = false;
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
    state.quit.store(true, std::sync::atomic::Ordering::SeqCst);
    state.poll_background_ipc(&ctx, 30.0);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(starts(), 1);
}

#[test]
fn messages_become_banners_and_renew_pictures() {
    let (mut state, recorder) = test_state();
    let ctx = egui::Context::default();
    state.thumb_cache.insert("a".into(), None);
    let mut hear = |text: &str| {
        state.send_async(IpcRequest::SetMicEnabled(true));
        let sent = recorder
            .requests
            .try_iter()
            .find(|sent| !sent.request.is_question());
        recorder.answer(&sent.unwrap(), message(text));
        state.poll_background_ipc(&ctx, 1.0);
        (banner(&state).to_owned(), state.thumb_cache.len())
    };
    assert_eq!(hear("Settings applied"), (String::new(), 1));
    assert_eq!(hear("Mic on"), ("Mic on".to_owned(), 1));
    assert_eq!(hear("Trimmed clip"), ("Trimmed clip".to_owned(), 0));
}

#[test]
fn a_finished_scan_closes_the_preview() {
    let (mut state, recorder) = test_state();
    state.external_preview_idx = Some(3);
    state.send_async(IpcRequest::ScanExternalClips);
    let found = IpcResponse {
        external_sources: Some(Vec::new()),
        ..response(None)
    };
    recorder.answer(&recorder.next(), found);
    state.poll_background_ipc(&egui::Context::default(), 0.0);
    assert!(state.external_scan_done);
    assert_eq!(state.external_selected.len(), state.external_sources.len());
    assert_eq!(state.external_preview_idx, None);
}

#[test]
fn the_pace_follows_the_table() {
    let (mut state, _recorder) = test_state();
    let pace = |ask_every_secs, repaint_ms| Pace {
        ask_every_secs,
        repaint_ms,
    };
    assert_eq!(state.pace(false), pace(1.0, 1000));
    state.export_progress = Some(Arc::default());
    assert_eq!(state.pace(false), pace(0.25, 1000));
    state.snapshot.recording_active = true;
    assert_eq!(state.pace(false), pace(0.25, 150));
    assert_eq!(state.pace(true), pace(1.5, 1500));
    state.daemon_connected = false;
    assert_eq!(state.pace(true), pace(0.25, 120));
}

#[test]
fn rebinding_stores_and_sends_the_hotkey() {
    let (mut state, recorder) = test_state();
    state.apply_rebind("F9".into(), 0.0);
    assert!(recorder.requests.try_recv().is_err());
    state.rebind_target = RebindTarget::Screenshot;
    state.apply_rebind("F9".into(), 0.0);
    assert_eq!(state.rebind_target, RebindTarget::None);
    let sent = recorder.next().request;
    assert!(matches!(sent, IpcRequest::UpdateConfig(c) if c.hotkey_screenshot == "F9"));
    state.snapshot.taken_hotkeys = vec!["F9".into()];
    assert!(state.hotkey_taken("F9") && !state.hotkey_taken("f9"));
}

#[test]
fn opening_a_clip_starts_fresh() {
    let (mut state, _recorder) = test_state();
    state.snapshot.trashed_clips = vec![clip(1, 1, 0.2)];
    let (first, second) = (clip(1, 1, 0.2), clip(2, 1, 8.0));
    state.reset_viewer_for(&first, 5.0);
    assert_eq!(state.trim_end_secs, 0.5);
    assert_eq!(state.open_clip_bookmarks(), [1.5]);
    state.edit_muted_tracks = vec![0, 3];
    state.edit_discard_prompt_open = true;
    state.reset_viewer_for(&second, 6.0);
    assert_eq!((state.modal_opened_at, state.clip_opened_at), (5.0, 6.0));
    assert_eq!(
        (state.trim_end_secs, state.rename_buf.as_str()),
        (8.0, "Clip 2")
    );
    assert!(state.edit_muted_tracks.is_empty() && !state.edit_discard_prompt_open);
    state.selected_clip_id = None;
    assert!(state.open_clip_bookmarks().is_empty());
}

#[test]
fn muted_tracks_beyond_the_count_are_left_out() {
    let (mut state, _recorder) = test_state();
    state.edit_muted_tracks = vec![0, 3];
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
    state.export_progress = Some(Arc::default());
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
        assert_eq!(state.status_banner, Some((text.to_owned(), until)));
        assert!(state.export_progress.is_none() && state.export.running.is_none());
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
    assert!(state.export_progress.is_none());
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
        state.bulk_export_rx = Some(rx);
        tx.send(result).unwrap();
        state.poll_background_ipc(&ctx, 1.0);
        assert_eq!(banner(&state), text);
        assert!(state.bulk_export_rx.is_none());
    }
    let (tx, rx) = channel();
    state.copy_rx = Some(rx);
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
        state.update_status = Checking;
        state.updates.manual = manual;
        state.updates.check = Some(rx);
        tx.send(result).unwrap();
        state.take_update_check();
        assert_eq!(state.update_status, status);
    }
    assert!(!state.update_check_due());
}

#[test]
fn an_install_waits_for_the_editor() {
    let (mut state, _recorder) = test_state();
    let info = ReleaseInfo::default();
    let finish = |state: &mut RewarpUiState, result| {
        let (tx, rx) = channel();
        state.updates.install = Some((info.clone(), rx));
        state.update_status = UpdateStatus::Downloading(info.clone());
        tx.send(result).unwrap();
        state.take_install_result()
    };
    assert!(finish(&mut state, Ok(())));
    assert!(!finish(&mut state, Err("no space".into())));
    let failed = UpdateStatus::Error(ReleaseInfo::default(), "no space".into());
    assert_eq!(state.update_status, failed);
}

#[test]
fn a_page_change_ends_waiting_for_a_hotkey() {
    let (mut state, _recorder) = test_state();
    state.navigate(NavTab::Settings);
    state.rebind_target = RebindTarget::SaveClip;
    state.go_back();
    assert_eq!(state.rebind_target, RebindTarget::None);
}

#[test]
fn esc_leaves_a_hotkey_alone_in_a_pop_out() {
    let (mut state, _recorder) = test_state();
    let key = state.snapshot.config.hotkey_save_clip.clone();
    state.clean.clips_open = true;
    state.rebind_target = RebindTarget::SaveClip;
    state.escape_rebind(0.0);
    assert_eq!((state.rebind_target, &state.snapshot.config.hotkey_save_clip), (RebindTarget::None, &key));
    state.clean.clips_open = false;
    state.rebind_target = RebindTarget::SaveClip;
    state.escape_rebind(0.0);
    assert_eq!(state.snapshot.config.hotkey_save_clip, "None");
}
