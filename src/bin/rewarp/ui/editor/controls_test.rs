//! Moving around in the timeline with the mouse and the keys.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use rewarp::editor::{Media, Project};

use super::*;

const SIZE: Vec2 = Vec2::new(1400.0, 800.0);
/// On the picture of the second part.
const ON_PART: Pos2 = Pos2::new(600.0, 600.0);

struct Run {
    ctx: egui::Context,
    state: RewarpUiState,
    time: f64,
}

impl Run {
    /// Three parts: 4, 6 and 10 seconds.
    fn start() -> Self {
        let film = |secs: f64| Media { secs, still: false, ..Media::picture("none.mp4".into(), "none".into(), 320, 180) };
        let mut p = Project::new(film(4.0));
        p.add_media(film(6.0), 1);
        p.add_media(film(10.0), 2);
        let ctx = crate::ui::tests::context();
        let mut state = RewarpUiState::for_tests();
        let clip = stand_in(&film(4.0));
        state.editor = Some(Box::new(Editor::open(&ctx, "controls-test".into(), &clip, "Test".into(), p, None)));
        let mut run = Self { ctx, state, time: 1.0 };
        run.frame(vec![]);
        run.frame(vec![]);
        run
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.016;
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)), time: Some(self.time), events, ..Default::default() };
        let (state, now) = (&mut self.state, self.time);
        let _ = self.ctx.run(input, |ctx| {
            render(ctx, state, now);
        });
        // Written down after every test otherwise.
        self.e().saved_rev = self.e().h.rev;
    }

    fn e(&mut self) -> &mut Editor {
        self.state.editor.as_mut().expect("open")
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }]);
        }
    }

    fn button(&mut self, button: PointerButton, pos: Pos2, pressed: bool) {
        self.frame(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]);
    }

    fn drag(&mut self, button: PointerButton, by: f32) {
        self.button(button, ON_PART, true);
        for n in 1..=10 {
            self.frame(vec![Event::PointerMoved(ON_PART + Vec2::new(by * n as f32 / 10.0, 0.0))]);
        }
        self.button(button, ON_PART + Vec2::new(by, 0.0), false);
        self.frame(vec![]);
    }
}

#[test]
fn the_right_and_the_middle_button_move_the_timeline() {
    for button in [PointerButton::Secondary, PointerButton::Middle] {
        let mut run = Run::start();
        for _ in 0..3 {
            run.press(Key::Plus, Modifiers::NONE);
        }
        let before = run.e().line.left;
        let parts = run.e().h.now().parts.clone();
        run.drag(button, -200.0);
        let moved = run.e().line.left - before;
        let expected = 200.0 / run.e().line.pps;
        assert!((moved - expected).abs() < 0.05, "{button:?}: {moved} instead of {expected}");
        assert!(run.e().menu.is_none(), "no menu after moving");
        assert!(run.e().h.now().parts == parts, "nothing was carried away");
        run.drag(button, 2_000.0);
        assert_eq!(run.e().line.left, 0.0, "not past the start");
    }
}

#[test]
fn a_right_click_still_opens_the_menu() {
    let mut run = Run::start();
    run.button(PointerButton::Secondary, ON_PART, true);
    run.button(PointerButton::Secondary, ON_PART, false);
    assert!(run.e().menu.is_some());
    let second = run.e().h.now().parts[1].id;
    assert_eq!(run.e().sel, Some(second));
}

#[test]
fn keys_go_from_cut_to_cut_and_show_where() {
    let mut run = Run::start();
    let go = |run: &mut Run, key| {
        run.press(key, Modifiers::NONE);
        run.e().preview.pos()
    };
    assert_eq!([Key::ArrowDown, Key::ArrowDown, Key::ArrowDown, Key::ArrowDown].map(|k| go(&mut run, k)), [4.0, 10.0, 20.0, 20.0]);
    assert_eq!([Key::ArrowUp, Key::ArrowUp, Key::ArrowUp, Key::ArrowUp].map(|k| go(&mut run, k)), [10.0, 4.0, 0.0, 0.0]);
    for _ in 0..5 {
        run.press(Key::Plus, Modifiers::COMMAND);
    }
    assert!(!run.e().line.shows_all());
    run.press(Key::End, Modifiers::NONE);
    let (left, pps) = (run.e().line.left, run.e().line.pps);
    assert!((left + f64::from(SIZE.x) / pps - 20.0).abs() < 0.1, "the end is in view");
    run.press(Key::Z, Modifiers::SHIFT);
    assert!(run.e().line.shows_all());
    let snap = run.e().prefs.snap;
    run.press(Key::N, Modifiers::NONE);
    assert_ne!(run.e().prefs.snap, snap);
    run.press(Key::N, Modifiers::NONE);
}

#[test]
fn the_list_of_shortcuts_opens_and_closes() {
    let mut run = Run::start();
    for close in [Key::F1, Key::Escape] {
        run.press(Key::F1, Modifiers::NONE);
        assert!(run.e().lists_keys);
        run.press(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(run.e().preview.pos(), 0.0, "the editor rests behind it");
        run.press(close, Modifiers::NONE);
        assert!(!run.e().lists_keys, "{close:?}");
    }
}
