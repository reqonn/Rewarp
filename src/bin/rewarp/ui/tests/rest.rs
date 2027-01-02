//! Where nothing moves, nothing is drawn: each page, menu and dialog has to come
//! to rest. One that goes on drawing by itself takes from the game beside it.

use std::time::{Duration, Instant};

use super::*;
use crate::state::{MainPage, SettingsTab};
use pages::LibraryView;

pub(super) type Open = fn(&egui::Context, &mut RewarpUiState);

pub(super) const PLACES: &[(&str, Open)] = &[
    ("Home", |_, s| s.navigate(MainPage::Home)),
    ("Clips", |_, s| s.navigate(MainPage::AllClips)),
    ("Projects", |_, s| s.navigate(MainPage::Projects)),
    ("Screenshots", |_, s| s.navigate(MainPage::Screenshots)),
    ("Favorites", |_, s| s.navigate(MainPage::Favorites)),
    ("Trash", |_, s| in_library(s, LibraryView::Trash)),
    ("folder", |_, s| in_library(s, LibraryView::Folder("Aces".into()))),
    ("marked clips", |_, s| {
        s.navigate(MainPage::AllClips);
        s.marked.ids = vec![1, 2];
    }),
    ("menu of a clip", |ctx, s| {
        s.navigate(MainPage::AllClips);
        pages::open_clip_menu(ctx, s, 1, Pos2::new(500.0, 300.0));
    }),
    ("details of a clip", |_, s| s.pages.details = Some(1)),
    ("renaming a clip", |_, s| (s.rename.clip, s.rename.just_opened) = (Some((1, "Ace".into())), true)),
    ("name on a card", |_, s| s.pages.title_edit = Some(pages::Naming::new(1, "Ace"))),
    ("emptying the Trash", |_, s| s.pages.confirm_empty_trash = true),
    ("restoring everything", |_, s| s.pages.confirm_restore_all = true),
    ("resetting the settings", |_, s| s.pages.confirm_reset = true),
    ("recorder", |_, s| s.pages.recorder_open = true),
    ("clip hotkey", |_, s| s.pages.clips_open = true),
    ("full recording", |_, s| s.pages.record_open = true),
    ("quality", |_, s| s.pages.quality_open = true),
    ("updates", |_, s| s.pages.updates_open = true),
    ("news", |_, s| s.pages.whats_new = Some(pages::whats_new::WhatsNew::all())),
    ("sending logs", |_, s| s.pages.send_logs = Some(pages::send_logs::SendLogs::asked())),
    ("import", |_, s| s.import.open = true),
    ("closing", |_, s| s.frame.close_notice = true),
    ("message", |_, s| s.banner = Some(("Clip saved".into(), 0.0))),
    ("message with Undo", |_, s| s.snapshot.library.undo = Some(1)),
    ("zoom", |ctx, _| hold_zoom_notice(ctx)),
    ("weak graphics card", |_, s| s.snapshot.hardware.pixels_per_sec = 1000),
    ("while recording", |_, s| s.snapshot.recording.on = true),
    ("clip", |ctx, s| s.open_clip(ctx, &clip(2), 0.0)),
    ("cut clip", |ctx, s| {
        s.open_clip(ctx, &clip(2), 0.0);
        s.viewer.trim.from = 3.0;
    }),
    ("compressing a clip", |ctx, s| {
        s.open_clip(ctx, &clip(2), 0.0);
        s.viewer.compress_open = true;
    }),
    ("editor", |ctx, s| editor::open(ctx, s, &clip(2))),
    ("clips in the cloud", |_, s| {
        connect(s);
        s.navigate(MainPage::AllClips);
    }),
    ("cloud storage", |_, s| {
        connect(s);
        s.open_settings(SettingsTab::Cloud, 0);
    }),
    ("connecting a storage", |_, s| s.pages.cloud.connect(&s.snapshot.config.cloud)),
    ("changing the storage", |_, s| {
        connect(s);
        s.pages.cloud.connect(&s.snapshot.config.cloud);
    }),
    ("links that never expire", |_, s| {
        connect(s);
        s.pages.cloud.set_up_links(&s.snapshot.config.cloud);
    }),
    ("disconnecting the storage", |_, s| s.pages.cloud.ask_to_disconnect()),
    ("removing clips from the cloud", |_, s| s.pages.cloud.ask_to_remove(vec![1, 2])),
    ("closing during an export", |_, s| {
        s.waiting.export = Some(std::sync::mpsc::channel().1);
        (s.frame.close_notice, s.frame.asks_about_work) = (true, true);
    }),
    ("closing during an upload", |_, s| {
        connect(s);
        (s.frame.close_notice, s.frame.asks_about_work) = (true, true);
    }),
];

fn connect(state: &mut RewarpUiState) {
    *state = std::mem::replace(state, RewarpUiState::for_tests()).with_uploads();
}

fn in_library(state: &mut RewarpUiState, view: LibraryView) {
    state.navigate(MainPage::AllClips);
    state.pages.view = view;
}

pub(super) fn with_clips() -> RewarpUiState {
    let mut state = RewarpUiState::for_tests();
    state.snapshot.config.library.folder = "C:/nowhere".into();
    state.snapshot.library.clips = (1..=40).map(clip).collect();
    state.snapshot.library.trash = (41..=50).map(clip).collect();
    state
}

/// Whether the window stops asking for the next frame within ten seconds.
fn comes_to_rest(ctx: &egui::Context, state: &mut RewarpUiState) -> bool {
    const CALM: usize = 10;
    let mut calm = 0;
    (0..600).any(|_| {
        let next = frame(ctx, state, vec![]).viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        calm = if next < Duration::from_millis(100) { 0 } else { calm + 1 };
        calm == CALM
    })
}

/// Those that do not, with the pointer outside and on a few places.
fn restless(name: &str, open: impl Fn(&egui::Context, &mut RewarpUiState)) -> Vec<String> {
    const POINTER: [Option<Pos2>; 4] =
        [None, Some(Pos2::new(100.0, 200.0)), Some(Pos2::new(500.0, 30.0)), Some(Pos2::new(640.0, 400.0))];
    let mut found = Vec::new();
    for at in POINTER {
        let (ctx, mut state) = (context(), with_clips());
        frame(&ctx, &mut state, vec![]);
        open(&ctx, &mut state);
        // There is no such clip. Another thread finds that out, and "Loading"
        // moves until then.
        let opens = |s: &RewarpUiState| s.player.decoder.as_ref().is_some_and(|d| !d.open_failed());
        let start = Instant::now();
        while opens(&state) && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(5));
        }
        frame(&ctx, &mut state, at.map(Event::PointerMoved).into_iter().collect());
        if !comes_to_rest(&ctx, &mut state) {
            found.push(format!("{name}, pointer at {at:?}"));
        }
    }
    found
}

#[test]
fn every_page_and_dialog_comes_to_rest() {
    let look = |places: &[(&str, Open)]| -> Vec<String> { places.iter().flat_map(|(name, open)| restless(name, open)).collect() };
    let found = std::thread::scope(|s| {
        let parts: Vec<_> = PLACES.chunks(6).map(|places| s.spawn(move || look(places))).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap()).collect::<Vec<_>>()
    });
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_settings_come_to_rest() {
    let mut found = Vec::new();
    for page in SettingsTab::ALL {
        for tab in 0..3 {
            found.extend(restless(&format!("{page:?} {tab}"), |_, s| s.open_settings(page, tab)));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_hotkey_that_waits_for_its_key_comes_to_rest() {
    let found = restless("hotkey", |ctx, s| {
        s.open_settings(SettingsTab::Hotkeys, 0);
        frame(ctx, s, vec![]);
        s.settings.rebind = Some(Hotkey::SaveClip);
    });
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_first_steps_come_to_rest() {
    let found: Vec<String> = (0..5)
        .flat_map(|step| restless(&format!("step {step}"), |_, s| (s.first_run.again, s.first_run.step) = (true, step)))
        .collect();
    assert!(found.is_empty(), "{found:#?}");
}
