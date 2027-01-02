//! The theme and the accent color in the settings.

use rewarp::config::{Theme, LIME};

use super::*;
use crate::state::SettingsTab;

fn appearance() -> (egui::Context, RewarpUiState) {
    let (ctx, mut state) = (context(), RewarpUiState::for_tests());
    state.open_settings(SettingsTab::Appearance, 0);
    for _ in 0..4 {
        frame(&ctx, &mut state, vec![]);
    }
    state.sent();
    (ctx, state)
}

/// The theme and the accent the recorder is told.
fn told(state: &RewarpUiState) -> Option<(Theme, [u8; 3])> {
    let last = |r| if let Request::Settings(c) = r { Some((c.app.theme, c.app.accent)) } else { None };
    state.sent().into_iter().filter_map(last).last()
}

#[test]
fn a_theme_is_chosen_by_its_picture() {
    let (ctx, mut state) = appearance();
    click(&ctx, &mut state, "Blue");
    assert_eq!(told(&state), Some((Theme::Blue, LIME)));
    assert_eq!(state.snapshot.config.app.theme, Theme::Blue);
    click(&ctx, &mut state, "Blue");
    assert_eq!(told(&state), None, "it is the chosen one already");
    click(&ctx, &mut state, "Black");
    assert_eq!(told(&state), Some((Theme::Black, LIME)));
}

/// The field for its color opens with the last theme, and is gone with any other.
#[test]
fn a_theme_can_have_any_color() {
    let (ctx, mut state) = appearance();
    let code = |state: &RewarpUiState| {
        let [r, g, b] = state.snapshot.config.app.own_theme;
        format!("#{r:02X}{g:02X}{b:02X}")
    };
    let first = code(&state);
    assert!(!texts(&frame(&ctx, &mut state, vec![])).contains(&first));
    click(&ctx, &mut state, "Custom");
    assert_eq!(told(&state), Some((Theme::Custom, LIME)));
    for _ in 0..40 {
        frame(&ctx, &mut state, vec![]);
    }
    click(&ctx, &mut state, &first);
    frame(&ctx, &mut state, with_ctrl(Key::A));
    frame(&ctx, &mut state, vec![Event::Text("#3060C0".into())]);
    assert_eq!(state.snapshot.config.app.own_theme, [0x30, 0x60, 0xC0]);
    assert_eq!(state.snapshot.config.app.theme_color(), [0x30, 0x60, 0xC0]);
    click(&ctx, &mut state, "Black");
    let all = texts(&frame(&ctx, &mut state, vec![]));
    assert!(!all.contains(&code(&state)) && state.snapshot.config.app.theme_color() == [0; 3]);
}

/// The color samples are below the heading, the first one under its left end.
#[test]
fn an_accent_is_one_of_ours_or_any_other() {
    let (ctx, mut state) = appearance();
    let places = text_places(&frame(&ctx, &mut state, vec![]));
    // Opening the field for any color scrolls the page, so they are looked for each time.
    let sample = |n: usize| ctx.read_response(egui::Id::new(("accent", n))).expect("a sample").rect.center();
    let heading = places.iter().find(|(text, _)| text == "Accent color").expect("the heading").1;
    assert!((0..10).all(|n| sample(n).y > heading.y));
    let press = |state: &mut RewarpUiState, n: usize| {
        let pos = sample(n);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(&ctx, state, vec![Event::PointerMoved(pos)]);
        frame(&ctx, state, vec![button(true)]);
        frame(&ctx, state, vec![button(false)]);
    };
    press(&mut state, 2);
    let (_, sky) = told(&state).expect("another color");
    assert!(sky != LIME && !state.settings.mixing);

    // Any other: nothing changes until something is typed or dragged there.
    press(&mut state, 9);
    assert!(state.settings.mixing && told(&state).is_none());
    // The page moves up to the field.
    for _ in 0..40 {
        frame(&ctx, &mut state, vec![]);
    }
    let code = format!("#{:02X}{:02X}{:02X}", sky[0], sky[1], sky[2]);
    click(&ctx, &mut state, &code);
    frame(&ctx, &mut state, with_ctrl(Key::A));
    frame(&ctx, &mut state, vec![Event::Text("#102030".into())]);
    assert_eq!(state.snapshot.config.app.accent, [0x10, 0x20, 0x30]);
    press(&mut state, 0);
    assert!(state.snapshot.config.app.accent == LIME && !state.settings.mixing);
}
