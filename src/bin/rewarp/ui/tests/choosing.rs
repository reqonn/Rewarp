//! Several clips at once: the bar for them, its keys, and what lies above it.

use super::rest::with_clips;
use super::*;
use crate::state::MainPage;
use pages::LibraryView;

fn library() -> (egui::Context, RewarpUiState) {
    let (ctx, mut state) = (context(), with_clips());
    state.navigate(MainPage::AllClips);
    frame(&ctx, &mut state, vec![]);
    (ctx, state)
}

/// Where these words are after everything has come to rest.
fn place_of(ctx: &egui::Context, state: &mut RewarpUiState, words: &str) -> Option<Pos2> {
    let mut places = Vec::new();
    for _ in 0..30 {
        places = text_places(&frame(ctx, state, vec![]));
    }
    places.into_iter().rfind(|(t, _)| t == words).map(|(_, at)| at)
}

#[test]
fn select_all_takes_what_the_page_shows() {
    let (ctx, mut state) = library();
    state.marked.flip(3);
    click(&ctx, &mut state, "Select all");
    assert_eq!(state.marked.ids.len(), 40);
    // There is nothing more to be chosen, so it does nothing.
    click(&ctx, &mut state, "Select all");
    assert_eq!(state.marked.ids.len(), 40);
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(state.marked.ids.is_empty());

    state.browsing.search = "no clip has this name".into();
    frame(&ctx, &mut state, with_ctrl(Key::A));
    assert!(state.marked.ids.is_empty());
    state.browsing.search.clear();
    frame(&ctx, &mut state, with_ctrl(Key::A));
    assert_eq!(state.marked.ids.len(), 40);
}

/// Home shows only the newest. "Select all" is for the pages of the library, and
/// must not take the list of the one that was open before.
#[test]
fn home_has_nothing_to_select_but_what_it_shows() {
    let (ctx, mut state) = library();
    state.pages.view = LibraryView::Trash;
    frame(&ctx, &mut state, vec![]);
    state.navigate(MainPage::Home);
    frame(&ctx, &mut state, vec![]);
    state.marked.flip(5);
    click(&ctx, &mut state, "Select all");
    assert_eq!(state.marked.ids, [5]);
    let add = |state: &mut RewarpUiState, id| {
        state.snapshot.library.clips.push(clip(id));
        state.clips_rev += 1;
    };
    add(&mut state, 0);
    frame(&ctx, &mut state, vec![]);
    assert_eq!(state.marked.ids, [5], "the last one in the row");
    add(&mut state, -1);
    frame(&ctx, &mut state, vec![]);
    assert!(state.marked.ids.is_empty());
}

#[test]
fn what_leaves_the_page_is_not_chosen_any_more() {
    let (ctx, mut state) = library();
    state.snapshot.library.clips.iter_mut().for_each(|c| c.favorite = c.id <= 3);
    state.clips_rev += 1;
    state.navigate(MainPage::Favorites);
    frame(&ctx, &mut state, with_ctrl(Key::A));
    assert_eq!(state.marked.ids.len(), 3);
    // Now they are no favorites any more, and Delete is not about them.
    frame(&ctx, &mut state, key(Key::F));
    frame(&ctx, &mut state, key(Key::Delete));
    assert!(state.marked.ids.is_empty() && state.pages.deleting.is_none());
    let sent = state.sent();
    assert!(!sent.iter().any(|r| matches!(r, Request::Clips { change: ClipChange::ToTrash, .. })), "{sent:?}");
}

/// The question is about the chosen clips, so they have to stay the same.
#[test]
fn keys_do_nothing_behind_a_question() {
    let (ctx, mut state) = library();
    state.snapshot.library.clips.iter_mut().for_each(|c| c.favorite = c.id == 3);
    state.clips_rev += 1;
    (state.marked.ids, state.marked.anchor) = (vec![3, 4], Some(3));
    frame(&ctx, &mut state, key(Key::Delete));
    assert!(state.pages.deleting.is_some());
    for events in [with_ctrl(Key::A), key(Key::F), key(Key::Delete)] {
        frame(&ctx, &mut state, events);
    }
    assert!(state.pages.deleting.is_some() && state.marked.ids == [3, 4]);
    frame(&ctx, &mut state, key(Key::Escape));
    assert!(state.pages.deleting.is_none() && state.marked.ids == [3, 4], "Esc is for the question alone");
    let sent = state.sent();
    assert!(!sent.iter().any(|r| matches!(r, Request::Clips { .. })), "{sent:?}");
}

#[test]
fn a_message_makes_way_for_the_bar() {
    let (ctx, mut state) = library();
    let say = |state: &mut RewarpUiState| state.banner = Some(("Clip saved".into(), 1e9));
    say(&mut state);
    let alone = place_of(&ctx, &mut state, "Clip saved").unwrap();
    state.marked.flip(3);
    let above = place_of(&ctx, &mut state, "Clip saved").unwrap();
    let bar = place_of(&ctx, &mut state, "clip selected").unwrap();
    assert_eq!(above.x, alone.x, "it only goes up");
    assert!(above.y < alone.y && bar.y - above.y > 50.0, "{above:?} and {bar:?}");
    state.marked.clear();
    assert_eq!(place_of(&ctx, &mut state, "Clip saved"), Some(alone), "and back");
    assert_eq!(place_of(&ctx, &mut state, "clip selected"), None);

    // A new one does not come from where the last one was.
    state.banner = None;
    assert_eq!(place_of(&ctx, &mut state, "Clip saved"), None);
    state.marked.flip(3);
    say(&mut state);
    let first = text_places(&frame(&ctx, &mut state, vec![]));
    let first = first.iter().rfind(|(t, _)| t == "Clip saved").unwrap().1;
    assert!((first.y - above.y).abs() <= 11.0, "{first:?} at first, then {above:?}");
}

/// The click in the menu does not let go of the clips it is about.
#[test]
fn the_menu_is_about_all_that_are_chosen() {
    let (ctx, mut state) = library();
    (state.marked.ids, state.marked.anchor) = (vec![1, 2, 3], Some(1));
    pages::open_clip_menu(&ctx, &mut state, 2, Pos2::new(500.0, 300.0));
    click(&ctx, &mut state, "Delete clips");
    assert!(state.pages.clip_menu.is_none() && state.marked.ids.is_empty());
    let sent = state.sent();
    assert!(
        sent.iter().any(|r| matches!(r, Request::Clips { ids, change: ClipChange::ToTrash } if *ids == [1, 2, 3])),
        "{sent:?}"
    );
}

/// Only the page itself lets go of them.
#[test]
fn a_click_beside_the_clips_lets_go_of_them() {
    let (ctx, mut state) = library();
    let press = |ctx: &egui::Context, state: &mut RewarpUiState, pos: Pos2| {
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(ctx, state, vec![Event::PointerMoved(pos)]);
        frame(ctx, state, vec![button(true)]);
        frame(ctx, state, vec![button(false)]);
    };
    state.marked.flip(3);
    state.banner = Some(("Clip saved".into(), 1e9));
    let words = place_of(&ctx, &mut state, "clip selected").unwrap();
    press(&ctx, &mut state, words);
    assert_eq!(state.marked.ids, [3], "on the bar");
    let message = place_of(&ctx, &mut state, "Clip saved").unwrap();
    press(&ctx, &mut state, message);
    assert_eq!(state.marked.ids, [3], "on the message");
    // Beside "New folder", where the page is empty.
    press(&ctx, &mut state, Pos2::new(1000.0, 245.0));
    assert!(state.marked.ids.is_empty());
}

#[test]
fn another_page_has_none_of_them() {
    let (ctx, mut state) = library();
    state.marked.flip(3);
    state.navigate(MainPage::Settings);
    assert_eq!(place_of(&ctx, &mut state, "clip selected"), None);
    state.navigate(MainPage::AllClips);
    frame(&ctx, &mut state, with_ctrl(Key::A));
    state.pages.view = LibraryView::Trash;
    assert_eq!(place_of(&ctx, &mut state, "clips selected"), None);
}
