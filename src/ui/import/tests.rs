use super::list::{amount_text, size_text};
use super::*;
use crate::ui::tests::{click, context, frame, texts};
use rewarp::library::ExternalClipPreview;
use std::time::{Duration, Instant};

const MB: u64 = 1024 * 1024;

fn source(folder: &str, count: usize) -> ExternalClipSource {
    let clip = |n| ExternalClipPreview {
        file_name: format!("file {n}.mp4"),
        target_game: "Rust".into(),
        size_bytes: 40 * MB,
    };
    ExternalClipSource {
        app_name: "Medal".into(),
        folder: folder.into(),
        clip_count: count,
        total_bytes: count as u64 * 40 * MB,
        clips: (0..count).map(clip).collect(),
    }
}

fn state_with(sources: Vec<ExternalClipSource>) -> RewarpUiState {
    let mut state = RewarpUiState::for_tests();
    state.show_import_modal = true;
    state.external_scan_done = true;
    state.external_selected = vec![true; sources.len()];
    state.external_sources = sources;
    state
}

#[test]
fn sizes() {
    for (bytes, text) in [
        (0, "1 MB"),
        (MB / 3, "1 MB"),
        (512 * MB, "512 MB"),
        (1024 * MB - 1, "1.0 GB"),
        (1024 * MB, "1.0 GB"),
        (3482 * MB, "3.4 GB"),
    ] {
        assert_eq!(size_text(bytes), text);
    }
}

#[test]
fn counts() {
    assert_eq!(amount_text(1, 5 * MB), "1 clip · 5 MB");
    assert_eq!(amount_text(12, 3482 * MB), "12 clips · 3.4 GB");
    assert_eq!(import_label(0), "Import");
    assert_eq!(import_label(34), "Import (34)");
}

#[test]
fn only_ticked_folders_are_imported() {
    let mut state = state_with(vec![source("C:/a", 3), source("C:/b", 4), source("C:/c", 5)]);
    state.external_selected[1] = false;
    state.external_move_files = true;
    let ctx = context();
    frame(&ctx, &mut state, vec![]);
    click(&ctx, &mut state, "Import (8)");
    assert!(!state.show_import_modal);
    let sent = state.sent();
    let [IpcRequest::ImportExternalClips { folders, move_files: true }] = &sent[..] else {
        panic!("one import expected");
    };
    assert_eq!(folders, &["C:/a", "C:/c"]);
}

#[test]
fn row_and_preview_clicks() {
    let mut state = state_with(vec![source("C:/a", 30)]);
    let ctx = context();
    frame(&ctx, &mut state, vec![]);
    click(&ctx, &mut state, "Preview");
    assert_eq!((state.external_preview_idx, state.external_selected[0]), (Some(0), true));
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(shown.iter().any(|t| t == "file 0.mp4") && shown.iter().any(|t| t == "Hide"));
    click(&ctx, &mut state, "Hide");
    assert_eq!(state.external_preview_idx, None);
    click(&ctx, &mut state, "C:/a");
    assert!(!state.external_selected[0]);
    // Nothing ticked: the button does nothing.
    click(&ctx, &mut state, "Import");
    assert!(state.show_import_modal && state.sent().is_empty());
}

#[test]
fn texts_while_empty() {
    let mut state = state_with(vec![]);
    let ctx = context();
    let has = |state: &mut RewarpUiState, text: &str| {
        frame(&ctx, state, vec![]);
        texts(&frame(&ctx, state, vec![])).iter().any(|t| t == text)
    };
    assert!(has(&mut state, "No clips from other apps found"));
    state.external_scan_done = false;
    assert!(has(&mut state, "Looking for clips…"));
}

#[test]
fn folders_are_added_once() {
    let mut state = state_with(vec![source("C:/a", 3)]);
    add_source(&mut state, source("c:/A", 3));
    assert_eq!(state.external_sources.len(), 1);
    add_source(&mut state, source("C:/b", 2));
    assert_eq!(state.external_selected, [true, true]);
}

#[test]
fn picker_result_waits_for_the_dialog() {
    let ctx = context();
    let mut state = state_with(vec![]);
    AddFolder::of(&ctx).start_with(&ctx, || Added::Source(source("C:/new", 2)));
    state.show_import_modal = false;
    frame(&ctx, &mut state, vec![]);
    assert!(state.external_sources.is_empty() && AddFolder::of(&ctx).is_open());

    state.show_import_modal = true;
    let started = Instant::now();
    while state.external_sources.is_empty() && started.elapsed() < Duration::from_secs(5) {
        frame(&ctx, &mut state, vec![]);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(state.external_selected, [true]);
    assert!(!AddFolder::of(&ctx).is_open());
}

#[test]
fn a_dead_picker_does_not_block_the_button() {
    let ctx = context();
    let add = AddFolder::default();
    add.start_with(&ctx, || std::panic::panic_any(()));
    let started = Instant::now();
    while add.is_open() && started.elapsed() < Duration::from_secs(5) {
        assert!(add.take_result().is_none());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!add.is_open());
}
