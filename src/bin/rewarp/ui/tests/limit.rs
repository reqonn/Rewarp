//! The storage limit in the settings, which can delete clips.

use rewarp::library::SavedClip;

use super::*;
use crate::state::SettingsTab;

const DELETE: &str = "Delete oldest clips automatically";
const ASKS: &str = "Delete your oldest clips now?";
const GB: u64 = 1 << 30;
const USED: u64 = 202 * GB;

/// Forty clips of 5 GB, the newest of 7, and the storage page.
fn storage(limit_gb: u32, delete_oldest: bool) -> (egui::Context, RewarpUiState) {
    let (ctx, mut state) = (context(), rest::with_clips());
    let library = &mut state.snapshot.library;
    library.trash.clear();
    for clip in &mut library.clips {
        (clip.file, clip.bytes) = (format!("C:/nowhere/{}.mp4", clip.id), 5 * GB);
    }
    library.clips[0].bytes = 7 * GB;
    library.used_bytes = USED;
    let settings = &mut state.snapshot.config.library;
    (settings.limit_gb, settings.delete_oldest) = (limit_gb, delete_oldest);
    state.link.counted_folder.clone_from(&settings.folder);
    state.open_settings(SettingsTab::Storage, 0);
    for _ in 0..4 {
        frame(&ctx, &mut state, vec![]);
    }
    state.sent();
    (ctx, state)
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn place(ctx: &egui::Context, state: &mut RewarpUiState, text: &str) -> Option<Pos2> {
    let places = text_places(&frame(ctx, state, vec![]));
    places.into_iter().rfind(|(t, _)| t == text).map(|(_, at)| at)
}

fn press(ctx: &egui::Context, state: &mut RewarpUiState, at: Pos2) {
    frame(ctx, state, vec![Event::PointerMoved(at)]);
    frame(ctx, state, vec![button(at, true)]);
    frame(ctx, state, vec![button(at, false)]);
    frame(ctx, state, vec![]);
}

/// The switch is at the right end of its row, below the value of the slider.
fn switch(ctx: &egui::Context, state: &mut RewarpUiState, limit: &str) {
    let (value, name) = (place(ctx, state, limit).unwrap(), place(ctx, state, DELETE).unwrap());
    press(ctx, state, Pos2::new(value.x, name.y));
}

/// What the recorder is told: the limit, whether the oldest go, and which ones go
/// at once.
fn told(state: &RewarpUiState) -> Vec<(u32, bool, Vec<i64>)> {
    let limits = state.sent().into_iter().filter_map(|r| match r {
        Request::Limit { gb, delete_oldest, agreed } => Some((gb, delete_oldest, agreed)),
        _ => None,
    });
    limits.collect()
}

/// So many of the clips, the oldest first.
fn oldest(state: &RewarpUiState, count: usize) -> Vec<i64> {
    state.snapshot.library.clips.iter().rev().take(count).map(|clip| clip.id).collect()
}

#[test]
fn switching_it_on_asks_when_clips_would_go() {
    let (ctx, mut state) = storage(50, false);
    switch(&ctx, &mut state, "50 GB");
    let about = "Your clips take 202.0 GB and the limit is 50 GB. The oldest 155.0 GB are deleted now. Favorites stay.";
    assert!(place(&ctx, &mut state, ASKS).is_some() && place(&ctx, &mut state, about).is_some());
    click(&ctx, &mut state, "Cancel");
    assert!(place(&ctx, &mut state, ASKS).is_none());
    assert!(told(&state).is_empty() && !state.snapshot.config.library.delete_oldest);

    switch(&ctx, &mut state, "50 GB");
    click(&ctx, &mut state, "Delete clips");
    assert_eq!(told(&state), [(50, true, oldest(&state, 31))]);
    assert!(place(&ctx, &mut state, ASKS).is_none());
    switch(&ctx, &mut state, "50 GB");
    assert_eq!(told(&state), [(50, false, vec![])], "off again needs no question");
}

#[test]
fn clips_in_the_trash_go_first_and_favorites_stay() {
    let (ctx, mut state) = storage(200, false);
    let library = &mut state.snapshot.library;
    let thrown = library.clips.remove(5);
    library.clips.last_mut().unwrap().favorite = true;
    let ids = vec![thrown.id, library.clips[library.clips.len() - 2].id];
    library.trash = vec![thrown];
    library.used_bytes += 7 * GB;
    switch(&ctx, &mut state, "200 GB");
    click(&ctx, &mut state, "Delete clips");
    assert_eq!(told(&state), [(200, true, ids)]);
}

#[test]
fn one_that_came_back_from_the_trash_is_not_the_oldest() {
    let (ctx, mut state) = storage(200, false);
    let library = &mut state.snapshot.library;
    let thrown = library.clips.remove(0);
    let (id, oldest) = (thrown.id, library.clips.last().unwrap().id);
    library.trash = vec![thrown];
    // The recorder has not answered yet.
    state.change_clips(vec![id], rewarp::ipc::ClipChange::OutOfTrash, 0.0);
    switch(&ctx, &mut state, "200 GB");
    click(&ctx, &mut state, "Delete clips");
    assert_eq!(told(&state), [(200, true, vec![oldest])]);
}

#[test]
fn a_question_stays_the_same_until_it_is_answered() {
    let (ctx, mut state) = storage(200, false);
    let about = |used: u32, gb: u32| {
        format!("Your clips take {used}.0 GB and the limit is 200 GB. The oldest {gb}.0 GB are deleted now. Favorites stay.")
    };
    switch(&ctx, &mut state, "200 GB");
    assert!(place(&ctx, &mut state, &about(202, 5)).is_some());
    // An import has ended.
    let library = &mut state.snapshot.library;
    let new = SavedClip { id: 99, bytes: 9 * GB, made_at: i64::MAX, ..library.clips[0].clone() };
    library.clips.insert(0, new);
    library.used_bytes += 9 * GB;
    assert!(place(&ctx, &mut state, &about(202, 5)).is_some(), "not under the pointer");
    click(&ctx, &mut state, "Delete clips");
    assert!(told(&state).is_empty() && place(&ctx, &mut state, &about(211, 15)).is_some(), "it asks again");
    // Now there are fewer.
    let gone = state.snapshot.library.clips.remove(0);
    state.snapshot.library.used_bytes -= gone.bytes;
    click(&ctx, &mut state, "Delete clips");
    assert_eq!(told(&state), [(200, true, oldest(&state, 1))]);
}

#[test]
fn the_size_belongs_to_the_folder_it_was_counted_in() {
    let (ctx, mut state) = storage(200, false);
    // Not answered yet, so the size is still that of the folder before.
    state.ask_recorder(Request::MoveLibrary { to: "D:/another".into() }, 0.0);
    state.sent();
    switch(&ctx, &mut state, "200 GB");
    click(&ctx, &mut state, "Delete clips");
    assert_eq!(told(&state), [(200, true, oldest(&state, 1))]);
}

#[test]
fn nothing_is_asked_when_nothing_goes() {
    let (ctx, mut state) = storage(300, false);
    switch(&ctx, &mut state, "300 GB");
    assert_eq!(told(&state), [(300, true, vec![])]);
    let changes: [(fn(&mut SavedClip), &str); 2] = [
        (|clip| clip.favorite = true, "favorites are never deleted"),
        (|clip| clip.file = "D:/before/a.mp4".into(), "these are in another folder"),
    ];
    for (change, why) in changes {
        let (ctx, mut state) = storage(50, false);
        state.snapshot.library.clips.iter_mut().for_each(change);
        switch(&ctx, &mut state, "50 GB");
        assert_eq!(told(&state), [(50, true, vec![])], "{why}");
    }
}

#[test]
fn a_lower_limit_asks_once_the_slider_is_let_go() {
    for delete_oldest in [true, false] {
        let (ctx, mut state) = storage(300, delete_oldest);
        let value = place(&ctx, &mut state, "300 GB").unwrap();
        // The slider ends left of its value.
        let (from, to) = (value - Vec2::new(150.0, 0.0), value - Vec2::new(400.0, 0.0));
        frame(&ctx, &mut state, vec![Event::PointerMoved(from)]);
        frame(&ctx, &mut state, vec![button(from, true)]);
        frame(&ctx, &mut state, vec![Event::PointerMoved(to)]);
        frame(&ctx, &mut state, vec![]);
        assert!(place(&ctx, &mut state, "10 GB").is_some() && place(&ctx, &mut state, ASKS).is_none());
        assert!(told(&state).is_empty(), "still held");
        frame(&ctx, &mut state, vec![button(to, false)]);
        frame(&ctx, &mut state, vec![]);
        if delete_oldest {
            assert!(told(&state).is_empty() && place(&ctx, &mut state, ASKS).is_some());
            click(&ctx, &mut state, "Cancel");
            assert!(place(&ctx, &mut state, "300 GB").is_some() && told(&state).is_empty(), "as it was");
        } else {
            assert_eq!(told(&state), [(10, false, vec![])]);
        }
    }
}
