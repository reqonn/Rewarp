//! The bar over an open clip.

use super::*;
use rewarp::ipc::ClipChange;
use rewarp::ui_kit::icons;

/// Free space in the bar, right of the words.
const FREE: Pos2 = Pos2::new(860.0, 20.0);
/// The window buttons, as in every other bar.
const MINIMIZE: Pos2 = Pos2::new(1178.0, 30.0);
const MAXIMIZE: Pos2 = Pos2::new(1216.0, 30.0);
const CLOSE: Pos2 = Pos2::new(1254.0, 30.0);

impl Viewer {
    /// Whether a frame that begins with these events asks for this.
    fn asks(&mut self, events: Vec<Event>, wanted: &ViewportCommand) -> bool {
        self.frame(events);
        self.out.viewport_output.values().any(|v| v.commands.contains(wanted))
    }

    fn click_asks(&mut self, at: Pos2, wanted: &ViewportCommand) -> bool {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(at, true)]);
        self.asks(vec![button(at, false)], wanted)
    }

    /// True if the window closes, false if it stays and asks something.
    fn closes_with_the_window(&mut self) -> bool {
        self.now += 0.1;
        let mut raw = RawInput { screen_rect: Some(SCREEN), time: Some(self.now), ..Default::default() };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let state = &mut self.state;
        let out = self.ctx.run(raw, |ctx| draw_window(ctx, state));
        (0..4).for_each(|_| self.frame(vec![]));
        !out.viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::CancelClose))
    }
}

#[test]
fn the_window_buttons_work_over_a_clip() {
    let mut v = Viewer::new();
    assert!(v.click_asks(MINIMIZE, &ViewportCommand::Minimized(true)));
    v.click(MAXIMIZE);
    assert_eq!(v.state.frame.want_maximized.take(), Some(true));
    assert_eq!((v.open_id(), v.toggles), (Some(2), 0));
    assert!(v.click_asks(CLOSE, &ViewportCommand::Close));
}

#[test]
fn the_bar_moves_the_window() {
    let mut v = Viewer::new();
    // On the free part, and on the details below the name.
    for at in [FREE, Pos2::new(200.0, 42.0)] {
        v.frame(vec![Event::PointerMoved(at)]);
        v.frame(vec![button(at, true)]);
        let to = at + Vec2::new(30.0, 0.0);
        assert!(v.asks(vec![Event::PointerMoved(to)], &ViewportCommand::StartDrag), "{at:?}");
        v.frame(vec![button(to, false)]);
        v.now += 5.0;
    }
    v.frame(vec![Event::PointerMoved(FREE)]);
    for _ in 0..2 {
        v.frame(vec![button(FREE, true), button(FREE, false)]);
    }
    assert_eq!(v.state.frame.want_maximized, Some(true), "a double click");
    assert_eq!((v.open_id(), v.toggles), (Some(2), 0));
}

#[test]
fn back_closes_or_asks_first() {
    let mut v = Viewer::new();
    let back = v.find(icons::BACK).expect("way back");
    v.trim();
    v.click(back);
    assert_eq!(v.open_id(), Some(2));
    assert_eq!(v.state.viewer.ask_discard, Some(Leaving::Clip));
    let mut v = Viewer::new();
    v.state.viewer.muted_tracks = vec![0];
    v.click(back);
    assert_eq!(v.open_id(), None);
}

#[test]
fn the_window_asks_before_it_closes_with_an_unsaved_trim() {
    let mut v = Viewer::new();
    assert!(v.closes_with_the_window(), "nothing was changed");
    v.state.viewer.muted_tracks = vec![0];
    assert!(v.closes_with_the_window(), "only watched without a sound");
    v.trim();
    assert!(!v.closes_with_the_window());
    v.click(v.find("Keep editing").expect("the question"));
    v.frame(vec![]);
    assert_eq!((v.open_id(), v.state.viewer.trim.from), (Some(2), 3.0));
    assert!(v.find("Keep editing").is_none());
    assert!(!v.closes_with_the_window(), "asks again");
    let discard = v.find("Discard").expect("the button");
    assert!(v.click_asks(discard, &ViewportCommand::Close));
    assert_eq!(v.open_id(), None);
    assert!(v.closes_with_the_window());
}

#[test]
fn the_name_is_in_the_bar_and_can_be_changed() {
    let mut v = Viewer::new();
    let name = v.find("Ace 2").expect("name");
    assert!(name.y < crate::ui::pages::page_bar::H, "{name:?}");
    v.click(name);
    assert!(v.state.viewer.title.editing);
    v.key(Key::Escape);
    assert!(!v.state.viewer.title.editing);
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn the_star_is_beside_the_menu() {
    let mut v = Viewer::new();
    let menu = v.find(icons::MORE).expect("menu button");
    v.click(menu - Vec2::new(40.0, 0.0));
    assert!(matches!(v.state.sent().as_slice(), [Request::Clip { id: 2, change: ClipChange::Star }]));
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn deleted_clips_have_no_star_and_no_menu() {
    let mut v = Viewer::new();
    let menu = v.find(icons::MORE).expect("menu button");
    let gone = v.state.snapshot.library.clips.remove(1);
    v.state.snapshot.library.trash = vec![gone];
    v.state.clips_rev += 1;
    v.frame(vec![]);
    assert!(v.find("Ace 2").is_some() && v.find(icons::BACK).is_some());
    assert!(v.find(icons::MORE).is_none());
    v.click(menu - Vec2::new(40.0, 0.0));
    assert!(v.state.sent().is_empty());
}

#[test]
fn a_stretched_clip_leaves_no_black_beside_it() {
    let mut v = Viewer::new();
    v.state.snapshot.config.video.fill_wide = true;
    let old = SavedClip { width: 1440, height: 1080, ..clip(3) };
    v.state.snapshot.library.clips[2] = old;
    v.state.clips_rev += 1;
    v.key(Key::ArrowRight);
    v.frame(vec![]);
    v.frame(vec![]);
    let card = v.ctx.data(|d| d.get_temp::<Rect>(Id::new(swap::VIDEO_RECT))).unwrap();
    assert_eq!(card, Rect::from_min_max(Pos2::new(151.0, 72.0), Pos2::new(1129.0, 622.0)));
}

#[test]
fn fullscreen_has_no_bar() {
    let mut v = Viewer::new();
    v.state.viewer.fullscreen = true;
    v.frame(vec![]);
    v.frame(vec![]);
    assert!(v.find("Ace 2").is_none() && v.find(icons::BACK).is_none());
}
