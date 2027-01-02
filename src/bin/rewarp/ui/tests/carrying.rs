//! Dragging clips into folders from anywhere on the page.

use super::rest::with_clips;
use super::*;
use crate::state::MainPage;
use pages::LibraryView;

const TITLE: &str = "Move to a folder";

fn library(folders: &[&str]) -> (egui::Context, RewarpUiState) {
    let (ctx, mut state) = (context(), with_clips());
    state.snapshot.config.library.folders = folders.iter().map(|f| (*f).to_owned()).collect();
    state.navigate(MainPage::AllClips);
    for _ in 0..3 {
        frame(&ctx, &mut state, vec![]);
    }
    (ctx, state)
}

fn to(ctx: &egui::Context, state: &mut RewarpUiState, at: Pos2) {
    frame(ctx, state, vec![Event::PointerMoved(at)]);
}

fn button(ctx: &egui::Context, state: &mut RewarpUiState, pos: Pos2, pressed: bool) {
    frame(ctx, state, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
}

/// The words that can be seen after so many frames. What is scrolled away is
/// drawn too, and cut off.
fn rest(ctx: &egui::Context, state: &mut RewarpUiState, frames: usize) -> Vec<(String, Pos2)> {
    let mut output = frame(ctx, state, vec![]);
    for _ in 1..frames {
        output = frame(ctx, state, vec![]);
    }
    let shapes = std::mem::take(&mut output.shapes);
    let seen = shapes.into_iter().flat_map(|shape| {
        let clip = shape.clip_rect;
        let places = text_places(&FullOutput { shapes: vec![shape], ..Default::default() });
        places.into_iter().filter(move |(_, at)| clip.contains(*at))
    });
    seen.collect()
}

fn place(places: &[(String, Pos2)], words: &str) -> Option<Pos2> {
    places.iter().rfind(|(text, _)| text == words).map(|(_, at)| *at)
}

fn scroll_down(ctx: &egui::Context, state: &mut RewarpUiState) {
    let by = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, -900.0), modifiers: Modifiers::NONE };
    frame(ctx, state, vec![Event::PointerMoved(Pos2::new(600.0, 500.0)), by]);
    rest(ctx, state, 40);
}

/// Picks up the clip in the middle of the page and moves it a little.
fn pick_up(ctx: &egui::Context, state: &mut RewarpUiState) {
    let at = Pos2::new(600.0, 500.0);
    to(ctx, state, at);
    button(ctx, state, at, true);
    to(ctx, state, at + Vec2::new(0.0, -30.0));
    to(ctx, state, at + Vec2::new(0.0, -60.0));
}

/// Where the clips were sent, and how many.
fn sent_to(state: &RewarpUiState) -> Option<(usize, Option<String>)> {
    state.sent().into_iter().find_map(|r| match r {
        Request::Clip { change: ClipChange::Folder(to), .. } => Some((1, to)),
        Request::Clips { ids, change: ClipChange::Folder(to) } => Some((ids.len(), to)),
        _ => None,
    })
}

#[test]
fn folders_come_to_the_clip_far_down_the_page() {
    let (ctx, mut state) = library(&["Aces", "Fails"]);
    scroll_down(&ctx, &mut state);
    assert!(place(&rest(&ctx, &mut state, 2), "Aces").is_none(), "the folders are out of sight");
    pick_up(&ctx, &mut state);
    let places = rest(&ctx, &mut state, 20);
    assert!(place(&places, TITLE).is_some());
    let aces = place(&places, "Aces").expect("the folders are over the page");
    assert!(aces.y < 250.0, "{aces:?}");
    to(&ctx, &mut state, aces);
    frame(&ctx, &mut state, vec![]);
    button(&ctx, &mut state, aces, false);
    assert_eq!(sent_to(&state), Some((1, Some("Aces".into()))));
    let places = rest(&ctx, &mut state, 30);
    assert!(place(&places, TITLE).is_none(), "they are gone again");
}

/// Let go anywhere else, nothing happens. Esc ends it as well.
#[test]
fn a_clip_that_is_let_go_beside_the_folders_stays() {
    let (ctx, mut state) = library(&["Aces"]);
    scroll_down(&ctx, &mut state);
    pick_up(&ctx, &mut state);
    rest(&ctx, &mut state, 20);
    button(&ctx, &mut state, Pos2::new(600.0, 440.0), false);
    assert!(place(&rest(&ctx, &mut state, 30), TITLE).is_none());
    assert!(sent_to(&state).is_none() && state.pages.carried.is_none());
}

#[test]
fn folders_that_can_be_seen_are_not_shown_twice() {
    let (ctx, mut state) = library(&["Aces"]);
    pick_up(&ctx, &mut state);
    let places = rest(&ctx, &mut state, 20);
    assert!(place(&places, TITLE).is_none());
    let aces = place(&places, "Aces").expect("on the page");
    to(&ctx, &mut state, aces);
    frame(&ctx, &mut state, vec![]);
    button(&ctx, &mut state, aces, false);
    assert_eq!(sent_to(&state), Some((1, Some("Aces".into()))));
}

/// All that are chosen come along, and a folder with folders in it opens when
/// the pointer stays on it.
#[test]
fn chosen_clips_go_into_a_folder_inside_a_folder() {
    let (ctx, mut state) = library(&["Aces", "Fails", "Fails/Funny"]);
    scroll_down(&ctx, &mut state);
    state.marked.ids = state.snapshot.library.clips.iter().map(|c| c.id).collect();
    pick_up(&ctx, &mut state);
    let places = rest(&ctx, &mut state, 20);
    assert!(place(&places, "Funny").is_none() && place(&places, "40").is_some(), "{places:?}");
    let fails = place(&places, "Fails").expect("a folder");
    to(&ctx, &mut state, fails);
    let places = rest(&ctx, &mut state, 50);
    assert!(place(&places, "Aces").is_none());
    let funny = place(&places, "Funny").expect("it opened");
    to(&ctx, &mut state, funny);
    frame(&ctx, &mut state, vec![]);
    button(&ctx, &mut state, funny, false);
    assert_eq!(sent_to(&state), Some((40, Some("Fails/Funny".into()))));
    assert!(state.marked.ids.is_empty());
}

/// From Home as well, and out of a folder again.
#[test]
fn a_new_folder_is_made_from_home_and_library_takes_clips_out() {
    let (ctx, mut state) = library(&["Aces"]);
    state.navigate(MainPage::Home);
    let places = rest(&ctx, &mut state, 5);
    let card = place(&places, "Recently clipped").expect("the clips on Home") + Vec2::new(60.0, 90.0);
    to(&ctx, &mut state, card);
    button(&ctx, &mut state, card, true);
    to(&ctx, &mut state, card - Vec2::new(0.0, 30.0));
    to(&ctx, &mut state, card - Vec2::new(0.0, 60.0));
    let new = place(&rest(&ctx, &mut state, 20), "New folder").expect("the last of the places");
    to(&ctx, &mut state, new);
    frame(&ctx, &mut state, vec![]);
    button(&ctx, &mut state, new, false);
    assert_eq!(sent_to(&state), Some((1, Some("New folder".into()))));
    assert!(state.browsing.page == MainPage::AllClips && state.pages.rename_folder.is_some());

    let (ctx, mut state) = library(&["Aces"]);
    state.snapshot.library.clips.iter_mut().for_each(|c| c.collection = Some("Aces".into()));
    state.clips_rev += 1;
    state.pages.view = LibraryView::Folder("Aces".into());
    rest(&ctx, &mut state, 5);
    scroll_down(&ctx, &mut state);
    pick_up(&ctx, &mut state);
    let out = rest(&ctx, &mut state, 20).iter().find(|(text, at)| text == "Library" && at.y > 100.0).expect("the way out").1;
    to(&ctx, &mut state, out);
    frame(&ctx, &mut state, vec![]);
    button(&ctx, &mut state, out, false);
    assert_eq!(sent_to(&state), Some((1, None)));
}

/// More folders than fit: they move along when the clip comes near the end.
#[test]
fn many_folders_move_along() {
    let names: Vec<String> = (1..=60).map(|n| format!("Folder {n}")).collect();
    let (ctx, mut state) = library(&names.iter().map(String::as_str).collect::<Vec<_>>());
    scroll_down(&ctx, &mut state);
    scroll_down(&ctx, &mut state);
    pick_up(&ctx, &mut state);
    let places = rest(&ctx, &mut state, 20);
    assert!(place(&places, "Folder 1").is_some() && place(&places, "Folder 60").is_none());
    let low = places.iter().filter(|(text, _)| text.starts_with("Folder ")).map(|(_, at)| at.y).fold(0.0, f32::max);
    // Into the row below, which is cut off.
    to(&ctx, &mut state, Pos2::new(600.0, low + 50.0));
    let places = rest(&ctx, &mut state, 200);
    assert!(place(&places, "Folder 60").is_some(), "{places:?}");
}
