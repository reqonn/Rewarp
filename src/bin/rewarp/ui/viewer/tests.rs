//! The viewer in a headless egui, and its numbers.

use super::*;
use crate::ui::pages::trash::Forever;
use egui::{Event, Modifiers, PointerButton, RawInput};
use rewarp::player::ClipPlayer;

mod bars;
mod broken;
mod keys;
mod numbers;
mod pointer;

const SCREEN: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1280.0, 800.0) };
const ON_VIDEO: Pos2 = Pos2::new(640.0, 300.0);

pub(in crate::ui) fn clip(id: i64) -> SavedClip {
    SavedClip {
        file: format!("C:/clips/{id}.mp4"),
        secs: 15.0,
        bytes: 43_725_619,
        picture: String::new(),
        made_at: 1_700_000_000 - id,
        marks: Vec::new(),
        blurred: false,
        id,
        title: format!("Ace {id}"),
        game: "Valorant".into(),
        width: 1920,
        height: 1080,
        fps: 60,
        codec: "h264".into(),
        favorite: false,
        collection: None,
    }
}

struct Viewer {
    ctx: egui::Context,
    state: RewarpUiState,
    now: f64,
    /// How often play and pause changed from one frame to the next.
    toggles: usize,
    out: egui::FullOutput,
}

impl Viewer {
    /// Clips 1, 2, 3 with 2 open, past the opening animation.
    fn new() -> Self {
        Self::with(|state| state.player.open_with = ClipPlayer::open_nothing)
    }

    fn with(prepare: impl FnOnce(&mut RewarpUiState)) -> Self {
        let mut state = RewarpUiState::for_tests();
        // Without the blurred picture behind the viewer.
        state.snapshot.config.video.eco = rewarp::config::EcoMode::On;
        state.snapshot.config.app.autoplay = true;
        state.snapshot.library.clips = vec![clip(1), clip(2), clip(3)];
        prepare(&mut state);
        let mut v = Self { ctx: crate::ui::tests::context(), state, now: 10.0, toggles: 0, out: Default::default() };
        v.state.open_clip(&v.ctx, &clip(2), v.now);
        for _ in 0..4 {
            v.frame(vec![]);
        }
        v
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.now += 0.1;
        let raw = RawInput { screen_rect: Some(SCREEN), time: Some(self.now), events, ..Default::default() };
        let before = self.state.player.playing;
        let state = &mut self.state;
        self.out = self.ctx.run(raw, |ctx| draw_window(ctx, state));
        self.toggles += usize::from(self.state.player.playing != before);
    }

    fn key(&mut self, key: Key) {
        self.frame(vec![key_event(key, true)]);
        self.frame(vec![key_event(key, false)]);
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(at, true)]);
        self.frame(vec![button(at, false)]);
    }

    fn open_id(&self) -> Option<i64> {
        self.state.viewer.clip
    }

    fn trim(&mut self) {
        self.state.viewer.trim.from = 3.0;
        self.frame(vec![]);
    }

    /// Middle of the topmost text on screen that reads `text`.
    fn find(&self, text: &str) -> Option<Pos2> {
        self.out.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().trim() == text => Some(t.pos + t.galley.size() / 2.0),
            _ => None,
        })
    }
}

fn key_event(key: Key, pressed: bool) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}
