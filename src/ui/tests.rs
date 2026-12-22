//! Whole frames without a window. The helpers are used by other tests too.

use super::*;
use crate::ui::viewer::tests::clip;
use crate::state::RebindTarget;
use eframe::egui::{Event, FullOutput, Modifiers, PointerButton, RawInput, Shape};
use rewarp::ipc::{ClipChange, Request};

pub fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
    install_style(&ctx);
    ctx
}

fn input(events: Vec<Event>) -> RawInput {
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
    RawInput { screen_rect: Some(screen), events, ..Default::default() }
}

pub fn with_ui(test: impl FnMut(&mut Ui)) {
    let mut test = test;
    let _ = context().run(input(vec![]), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| test(ui));
    });
}

pub fn frame(ctx: &egui::Context, state: &mut RewarpUiState, events: Vec<Event>) -> FullOutput {
    ctx.run(input(events), |ctx| render_app(ctx, state))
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
fn key(key: Key) -> Vec<Event> {
    let modifiers = Modifiers::NONE;
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    vec![event(true), event(false)]
}

fn commands(output: &FullOutput) -> Vec<ViewportCommand> {
    output.viewport_output.values().flat_map(|v| v.commands.clone()).collect()
}

fn frame_with_close(ctx: &egui::Context, state: &mut RewarpUiState) -> FullOutput {
    let mut input = input(vec![]);
    let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
    window.events.push(egui::ViewportEvent::Close);
    ctx.run(input, |ctx| render_app(ctx, state))
}

#[test]
fn setup_replaces_the_app() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    let app = texts(&frame(&ctx, &mut state, vec![]));
    assert!(app.iter().any(|t| t == "Instant replay"), "{app:?}");
    state.force_onboarding_preview = true;
    let setup = texts(&frame(&ctx, &mut state, vec![]));
    assert!(!setup.is_empty() && !setup.iter().any(|t| t == "Instant replay"));
}

#[test]
fn f11_and_esc() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    frame(&ctx, &mut state, key(Key::F11));
    assert!(state.app_fullscreen);
    state.show_import_modal = true;
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(state.app_fullscreen && !state.show_import_modal);
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(!state.app_fullscreen);
}

#[test]
fn esc_in_a_text_field_belongs_to_the_field() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.app_fullscreen = true;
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
        state.app_fullscreen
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
    state.app_fullscreen = true;
    state.rebind_target = RebindTarget::SaveClip;
    frame(&ctx, &mut state, key(Key::Escape));
    assert_eq!(state.rebind_target, RebindTarget::None);
    assert_eq!(state.snapshot.config.keys.save_clip, "None");
    assert!(state.app_fullscreen);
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
    assert!(!state.show_close_recording_notice && !state.allow_close_now);
    frame_with_close(&ctx, &mut state);
    click(&ctx, &mut state, "Close window");
    assert!(state.allow_close_now && state.sent().is_empty());
    assert!(commands(&frame_with_close(&ctx, &mut state)).is_empty());
}

#[test]
fn quit_waits_for_a_save() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.quit.store(true, std::sync::atomic::Ordering::Relaxed);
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
    state.snapshot.library.clips = vec![rewarp::library::ClipRecord { game: "Rust".into(), ..clip(7) }];
    let open = |state: &mut RewarpUiState| {
        state.rename_modal_clip = Some((7, "Rust Clip 17".into()));
        state.rename_modal_just_opened = true;
        frame(&ctx, state, vec![]);
        frame(&ctx, state, vec![]);
    };
    open(&mut state);
    assert_eq!(state.rename_modal_clip, Some((7, String::new())));
    frame(&ctx, &mut state, vec![Event::Text("  An ace ".into())]);
    frame(&ctx, &mut state, key(Key::Enter));
    assert!(state.rename_modal_clip.is_none());
    let sent = state.sent();
    assert!(matches!(&sent[..], [Request::Clip { id: 7, change: ClipChange::Title(title) }] if title == "An ace"));

    for (typed, end) in [("   ", Key::Enter), ("x", Key::Escape)] {
        open(&mut state);
        frame(&ctx, &mut state, vec![Event::Text(typed.into())]);
        frame(&ctx, &mut state, key(end));
        assert!(state.rename_modal_clip.is_none() && state.sent().is_empty());
    }
}

#[test]
fn start_overlay_comes_and_goes() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot_loaded = false;
    frame(&ctx, &mut state, vec![]);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(shown.iter().any(|t| t == "Starting Rewarp"));
    state.snapshot_loaded = true;
    for _ in 0..30 {
        frame(&ctx, &mut state, vec![]);
    }
    assert_eq!(state.daemon_connecting_since, None);
    let shown = texts(&frame(&ctx, &mut state, vec![]));
    assert!(!shown.iter().any(|t| t == "Starting Rewarp"));
}

#[test]
fn notices_show() {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.snapshot.hardware.encode_budget_pixels_per_sec = 1000;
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

