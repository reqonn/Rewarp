//! Whole frames without a window. The helpers are used by other tests too.

use rewarp::config::Hotkey;
use super::*;
use crate::ui::viewer::tests::clip;
use eframe::egui::{Event, FullOutput, Modifiers, PointerButton, RawInput, Shape};
use rewarp::ipc::{ClipChange, Request};

mod appearance;
mod carrying;
mod choosing;
mod cloud;
mod fits;
mod limit;
mod rest;

pub fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
    install_style(&ctx);
    ctx
}

fn input(events: Vec<Event>) -> RawInput {
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
    let held = |e: &Event| if let Event::Key { modifiers, .. } = e { Some(*modifiers) } else { None };
    let modifiers = events.iter().find_map(held).unwrap_or_default();
    RawInput { screen_rect: Some(screen), modifiers, events, ..Default::default() }
}

pub fn with_ui(test: impl FnMut(&mut Ui)) {
    let mut test = test;
    let _ = context().run(input(vec![]), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| test(ui));
    });
}

pub fn frame(ctx: &egui::Context, state: &mut RewarpUiState, events: Vec<Event>) -> FullOutput {
    ctx.run(input(events), |ctx| draw_window(ctx, state))
}

fn text_places(output: &FullOutput) -> Vec<(String, Pos2)> {
    fn collect(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
            Shape::Text(t) => {
                found.push((t.galley.text().to_owned(), t.visual_bounding_rect().center()));
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    output.shapes.iter().for_each(|s| collect(&s.shape, &mut found));
    found
}

pub fn texts(output: &FullOutput) -> Vec<String> {
    text_places(output).into_iter().map(|(text, _)| text).collect()
}

/// Clicks on the last text that reads like this.
pub fn click(ctx: &egui::Context, state: &mut RewarpUiState, text: &str) {
    // Dialogs find their size and place in the first frames.
    for _ in 0..8 {
        frame(ctx, state, vec![]);
    }
    let places = text_places(&frame(ctx, state, vec![]));
    let Some((_, pos)) = places.iter().rfind(|(t, _)| t == text) else {
        panic!("{text:?} not among {places:?}");
    };
    let button = |pressed| Event::PointerButton {
        pos: *pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(ctx, state, vec![Event::PointerMoved(*pos)]);
    frame(ctx, state, vec![button(true)]);
    frame(ctx, state, vec![button(false)]);
}

/// A short press.
pub fn key(key: Key) -> Vec<Event> {
    let modifiers = Modifiers::NONE;
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    vec![event(true), event(false)]
}

/// The same with Ctrl held.
pub fn with_ctrl(key: Key) -> Vec<Event> {
    let modifiers = Modifiers { ctrl: true, command: true, ..Default::default() };
    [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec()
}

fn commands(output: &FullOutput) -> Vec<ViewportCommand> {
    output.viewport_output.values().flat_map(|v| v.commands.clone()).collect()
}

fn frame_with_close(ctx: &egui::Context, state: &mut RewarpUiState) -> FullOutput {
    let mut input = input(vec![]);
    let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    window.events.push(egui::ViewportEvent::Close);
    ctx.run(input, |ctx| draw_window(ctx, state))
}

#[test]
fn setup_replaces_the_app() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    let app = texts(&frame(&ctx, &mut state, vec![]));
    assert!(app.iter().any(|t| t == "Instant replay"), "{app:?}");
    state.first_run.again = true;
    let setup = texts(&frame(&ctx, &mut state, vec![]));
    assert!(!setup.is_empty() && !setup.iter().any(|t| t == "Instant replay"));
}

/// Its bar is the one of every other page.
#[test]
fn setup_has_all_window_buttons() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.first_run.again = true;
    frame(&ctx, &mut state, vec![]);
    // The one in the middle, between minimize and close.
    let middle = Pos2::new(1280.0 - 8.0 - 36.0 - 2.0 - 18.0, 30.0);
    let button = |pressed| Event::PointerButton { pos: middle, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    frame(&ctx, &mut state, vec![Event::PointerMoved(middle)]);
    frame(&ctx, &mut state, vec![button(true)]);
    frame(&ctx, &mut state, vec![button(false)]);
    assert_eq!(state.frame.want_maximized, Some(true));
}

#[test]
fn f11_and_esc() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    frame(&ctx, &mut state, key(Key::F11));
    assert!(state.frame.fullscreen);
    state.import.open = true;
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(state.frame.fullscreen && !state.import.open);
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(!state.frame.fullscreen);
}

#[test]
fn esc_in_a_text_field_belongs_to_the_field() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.frame.fullscreen = true;
    let mut text = String::new();
    let mut run = |events: Vec<Event>, focus: bool| {
        let _ = ctx.run(input(events), |ctx| {
            keys::fullscreen_keys(ctx, &mut state);
            egui::CentralPanel::default().show(ctx, |ui| {
                let field = ui.text_edit_singleline(&mut text);
                if focus {
                    field.request_focus();
                }
            });
            keys::remember_typing(ctx);
        });
        state.frame.fullscreen
    };
    run(vec![], true);
    run(vec![], false);
    assert!(run(key(Key::Escape), false));
    assert!(!run(key(Key::F11), true), "nobody types any more");
    assert!(!run(key(Key::F11), false));
}

#[test]
fn hotkey_capture_takes_esc() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.frame.fullscreen = true;
    state.settings.rebind = Some(Hotkey::SaveClip);
    frame(&ctx, &mut state, key(Key::Escape));
    assert_eq!(state.settings.rebind, None);
    assert_eq!(state.snapshot.config.keys.save_clip, "None");
    assert!(state.frame.fullscreen);
}

/// The page behind has keys of its own.
#[test]
fn a_key_chosen_as_hotkey_does_nothing_else() {
    let (ctx, mut state) = (context(), rest::with_clips());
    state.navigate(crate::state::MainPage::AllClips);
    frame(&ctx, &mut state, vec![]);
    state.marked.flip(3);
    state.pages.clips_open = true;
    state.settings.rebind = Some(Hotkey::SaveClip);
    for keys in [key(Key::Delete), key(Key::F), with_ctrl(Key::A)] {
        frame(&ctx, &mut state, keys);
    }
    assert_eq!(state.marked.ids, [3]);
    assert!(state.sent().is_empty() && state.settings.rebind.is_some());
    // Afterwards they are for the page again.
    (state.pages.clips_open, state.settings.rebind) = (false, None);
    frame(&ctx, &mut state, with_ctrl(Key::A));
    assert_eq!(state.marked.ids.len(), 40);
}

#[test]
fn closing_names_all_that_is_under_way() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    let (_copied, export) = std::sync::mpsc::channel();
    let (_made, copy) = std::sync::mpsc::channel();
    (state.waiting.export, state.waiting.copy) = (Some(export), Some((copy, None)));
    frame_with_close(&ctx, &mut state);
    let mut asked = || {
        let shown = (0..8).map(|_| texts(&frame(&ctx, &mut state, vec![]))).last().unwrap();
        let has = |words: &str| shown.iter().any(|t| t.contains(words));
        (has("Close Rewarp while it is still working?"), has("missing in the folder"), has("ready to paste"))
    };
    assert_eq!(asked(), (true, true, true));
    drop(_copied);
    assert_eq!(asked(), (false, false, true), "one of them is done");
    drop(_made);
    assert_eq!(asked(), (false, false, false));
    assert!(!state.frame.close_notice && !state.frame.may_close);
}

#[test]
fn closing_asks_and_remembers_the_switch() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot.recording.on = true;
    let output = frame_with_close(&ctx, &mut state);
    assert_eq!(commands(&output), [ViewportCommand::CancelClose]);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(shown.iter().any(|t| t == "Rewarp is still recording"));

    click(&ctx, &mut state, "Cancel");
    assert!(!state.frame.close_notice && !state.frame.may_close);
    frame_with_close(&ctx, &mut state);
    click(&ctx, &mut state, "Close window");
    assert!(state.frame.may_close && state.sent().is_empty());
    assert!(commands(&frame_with_close(&ctx, &mut state)).is_empty());
}

#[test]
fn a_question_about_closing_comes_to_the_front() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot.recording.on = true;
    let mut closed = |minimized, focused| {
        let mut input = input(vec![]);
        let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        window.events.push(egui::ViewportEvent::Close);
        (window.minimized, window.focused) = (Some(minimized), Some(focused));
        let told = commands(&ctx.run(input, |ctx| draw_window(ctx, &mut state)));
        (told, std::mem::take(&mut state.frame.want_front))
    };
    let (cancel, up) = (ViewportCommand::CancelClose, ViewportCommand::Minimized(false));
    assert_eq!(closed(false, true), (vec![cancel.clone()], false), "it is in front already");
    assert_eq!(closed(false, false), (vec![cancel.clone()], true));
    assert_eq!(closed(true, false), (vec![cancel, up], true));
}

#[test]
fn the_photo_window_closes_while_replay_is_on() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.link.up = true;
    state.snapshot.capture.wanted = true;
    let mut raw = input(vec![]);
    raw.viewports.entry(raw.viewport_id).or_default().events.push(egui::ViewportEvent::Close);
    // The x, or "Back", which has closed the picture already.
    let output = ctx.run(raw, |ctx| render_photo_window(ctx, &mut state));
    assert!(!commands(&output).contains(&ViewportCommand::CancelClose));
    assert!(commands(&output).contains(&ViewportCommand::Close));
    assert!(!state.frame.close_notice);
}

#[test]
fn quit_waits_for_a_save() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.frame.quit.store(true, std::sync::atomic::Ordering::Relaxed);
    state.editor_save = Some(editor::SaveJob::for_tests());
    assert!(commands(&frame(&ctx, &mut state, vec![])).is_empty());
    state.editor_save = None;
    let output = frame(&ctx, &mut state, vec![]);
    assert_eq!(commands(&output), [ViewportCommand::Close]);
    assert!(texts(&output).is_empty());
}

#[test]
fn rename_dialog() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot.library.clips = vec![rewarp::library::SavedClip { game: "Rust".into(), ..clip(7) }];
    let open = |state: &mut RewarpUiState| {
        state.rename.clip = Some((7, "Rust Clip 17".into()));
        state.rename.just_opened = true;
        frame(&ctx, state, vec![]);
        frame(&ctx, state, vec![]);
    };
    open(&mut state);
    assert_eq!(state.rename.clip, Some((7, String::new())));
    frame(&ctx, &mut state, vec![Event::Text("  An ace ".into())]);
    frame(&ctx, &mut state, key(Key::Enter));
    assert!(state.rename.clip.is_none());
    let sent = state.sent();
    assert!(matches!(&sent[..], [Request::Clip { id: 7, change: ClipChange::Title(title) }] if title == "An ace"));

    for (typed, end) in [("   ", Key::Enter), ("x", Key::Escape)] {
        open(&mut state);
        frame(&ctx, &mut state, vec![Event::Text(typed.into())]);
        frame(&ctx, &mut state, key(end));
        assert!(state.rename.clip.is_none() && state.sent().is_empty());
    }
}

#[test]
fn start_overlay_comes_and_goes() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.link.answered = false;
    frame(&ctx, &mut state, vec![]);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(shown.iter().any(|t| t == "Starting Rewarp"));
    state.link.answered = true;
    for _ in 0..30 {
        frame(&ctx, &mut state, vec![]);
    }
    assert_eq!(state.link.waiting_since, None);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(!shown.iter().any(|t| t == "Starting Rewarp"));
}

#[test]
fn notices_show() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot.hardware.pixels_per_sec = 1000;
    frame(&ctx, &mut state, vec![]);
    hold_zoom_notice(&ctx);
    frame(&ctx, &mut state, vec![]);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(shown.iter().any(|t| t.contains("Too much for this graphics card")));
    assert!(shown.iter().any(|t| t == "Ctrl+0") && shown.iter().any(|t| t == "100%"));
}

#[test]
fn zoom_reset_button() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    frame(&ctx, &mut state, vec![]);
    ctx.set_zoom_factor(1.2);
    click(&ctx, &mut state, "Reset");
    frame(&ctx, &mut state, vec![]);
    assert_eq!(ctx.zoom_factor(), 1.0);
}

