//! Keys: Esc order, going on, deleting, renaming.

use rewarp::ipc::ClipChange;
use super::*;

#[test]
fn esc_closes_the_innermost_thing_only() {
    let mut v = Viewer::new();
    v.trim();
    v.state.viewer.fullscreen = true;
    v.state.viewer.compress_open = true;
    v.key(Key::Escape);
    assert!(!v.state.viewer.compress_open && v.state.viewer.fullscreen);
    v.state.viewer.ask_discard = Some(Leaving::Clip);
    v.key(Key::Escape);
    assert!(v.state.viewer.ask_discard.is_none() && v.state.viewer.fullscreen);
    v.key(Key::Escape);
    assert!(!v.state.viewer.fullscreen);
    assert_eq!(v.open_id(), Some(2));
    // An unsaved trim: asks, Esc takes the question back.
    v.key(Key::Escape);
    assert_eq!(v.state.viewer.ask_discard, Some(Leaving::Clip));
    v.key(Key::Escape);
    assert_eq!(v.state.viewer.ask_discard, None);
    v.state.viewer.trim.from = 0.0;
    v.key(Key::Escape);
    assert_eq!(v.open_id(), None);
}

#[test]
fn esc_in_the_title_only_ends_the_renaming() {
    let mut v = Viewer::new();
    let title = v.find("Ace 2").expect("title");
    v.click(title);
    assert!(v.state.viewer.title.editing);
    v.frame(vec![]);
    // Letters go to the field, not to the keys of the viewer.
    v.frame(vec![key_event(Key::F, true), Event::Text("f".into())]);
    assert!(!v.state.viewer.fullscreen);
    v.key(Key::Escape);
    assert!(!v.state.viewer.title.editing);
    assert!(v.state.sent().is_empty());
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn enter_saves_the_new_title_once() {
    let mut v = Viewer::new();
    v.click(v.find("Ace 2").expect("title"));
    v.frame(vec![]);
    v.state.viewer.title.text = "  Clutch ".into();
    v.key(Key::Enter);
    v.frame(vec![]);
    let sent = v.state.sent();
    assert!(matches!(&sent[..], [Request::Clip {
        id: 2,
        change: ClipChange::Title(title),
    }] if title == "Clutch"), "{sent:?}");
}

#[test]
fn arrow_keys_go_on_and_ask_with_a_trim() {
    let mut v = Viewer::new();
    v.key(Key::ArrowRight);
    assert_eq!(v.open_id(), Some(3));
    v.key(Key::ArrowRight);
    assert_eq!(v.open_id(), Some(3));
    v.trim();
    v.key(Key::ArrowLeft);
    assert_eq!(v.open_id(), Some(3));
    assert_eq!(v.state.viewer.ask_discard, Some(Leaving::ForClip(2)));
}

#[test]
fn a_clip_whose_card_was_clicked_opens() {
    let click = |v: &mut Viewer, id| {
        v.state.snapshot.news.show_clip = Some(rewarp::ipc::ShowClip::now(id));
        v.frame(vec![]);
    };
    let mut v = Viewer::new();
    click(&mut v, 3);
    assert_eq!(v.open_id(), Some(3));
    // The recorder says it for some seconds more.
    v.key(Key::Escape);
    v.frame(vec![]);
    assert_eq!(v.open_id(), None);
    click(&mut v, 3);
    assert_eq!(v.open_id(), Some(3), "clicked once more");
    v.trim();
    click(&mut v, 1);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (Some(3), Some(Leaving::ForClip(1))));
}

#[test]
fn sounds_switched_off_are_not_asked_about() {
    let quiet = || {
        let mut v = Viewer::new();
        v.state.viewer.muted_tracks = vec![0];
        (0..4).for_each(|_| v.frame(vec![]));
        assert!(v.find("Save as new clip").is_some(), "it can still be saved without them");
        v
    };
    let mut v = quiet();
    v.key(Key::Escape);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (None, None));
    let mut v = quiet();
    v.key(Key::ArrowRight);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (Some(3), None));
    assert!(v.state.viewer.muted_tracks.is_empty(), "the next clip has all of its sounds");
    let mut v = quiet();
    v.trim();
    v.key(Key::Escape);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (Some(2), Some(Leaving::Clip)));
}

#[test]
fn a_trim_that_was_copied_is_not_asked_about() {
    let copied = || {
        let mut v = Viewer::new();
        v.trim();
        v.state.viewer.trim.taken = Some((3.0, 15.0));
        v
    };
    let mut v = copied();
    v.key(Key::Escape);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (None, None));
    let mut v = copied();
    v.state.viewer.trim.to = 9.0;
    v.key(Key::ArrowRight);
    assert_eq!((v.open_id(), v.state.viewer.ask_discard), (Some(2), Some(Leaving::ForClip(3))));
}

#[test]
fn fullscreen_closes_the_compress_card() {
    let mut v = Viewer::new();
    v.click(v.find("Compress").expect("the button"));
    v.frame(vec![]);
    assert!(v.state.viewer.compress_open && v.find("Compress and copy").is_some());
    v.key(Key::F);
    assert!(v.state.viewer.fullscreen && !v.state.viewer.compress_open);
    v.click(ON_VIDEO);
    assert_eq!(v.toggles, 1, "the click plays or pauses");
}

#[test]
fn delete_goes_on_with_a_neighbour_and_ignores_a_held_key() {
    let mut v = Viewer::new();
    v.state.viewer.fullscreen = true;
    // The key stays down: egui marks the second press as a repeat.
    v.frame(vec![key_event(Key::Delete, true)]);
    v.frame(vec![key_event(Key::Delete, true)]);
    assert_eq!(v.open_id(), Some(3));
    assert!(v.state.viewer.fullscreen);
    v.frame(vec![key_event(Key::Delete, false)]);
    v.key(Key::Delete);
    assert_eq!(v.open_id(), Some(1));
    v.key(Key::Delete);
    assert_eq!(v.open_id(), None);
    assert_eq!(v.state.sent().len(), 3);
}

#[test]
fn delete_in_the_trash_asks() {
    let mut v = Viewer::new();
    v.state.snapshot.library.trash = v.state.snapshot.library.clips.split_off(1);
    v.state.clips_rev += 1;
    v.frame(vec![]);
    v.key(Key::Delete);
    assert!(matches!(v.state.pages.forever, Some(Forever::Clip(2))));
    assert!(v.state.sent().is_empty());
}

#[test]
fn comma_and_period_step_one_frame_inside_the_trim() {
    let mut v = Viewer::new();
    v.state.player.pos_secs = 5.0;
    v.key(Key::Period);
    assert!(!v.state.player.playing);
    assert!((v.state.player.pos_secs - (5.0 + 1.0 / 60.0)).abs() < 1e-4);
    v.state.viewer.trim.from = 5.0;
    v.key(Key::Comma);
    v.key(Key::Comma);
    assert_eq!(v.state.player.pos_secs, 5.0);
}

#[test]
fn a_favorite_is_only_deleted_after_the_tick() {
    let gone = |v: &mut Viewer| v.state.sent().into_iter().filter(|r| matches!(r, Request::Clip { change: ClipChange::ToTrash, .. })).count();
    let mut v = Viewer::new();
    v.state.snapshot.library.clips.iter_mut().for_each(|c| c.favorite = c.id == 2);
    v.key(Key::Delete);
    assert!(v.state.pages.deleting.is_some() && gone(&mut v) == 0, "asked first");
    assert_eq!(v.open_id(), Some(2));
    v.click(v.find("Delete").expect("the button"));
    assert_eq!(gone(&mut v), 0, "not without the tick");
    v.click(v.find("Also delete the favorite").expect("the box"));
    let button = v.find("Delete").expect("the button");
    v.click(button);
    assert_eq!(gone(&mut v), 1);
    assert!(v.state.pages.deleting.is_none() && v.open_id() != Some(2));
    // Several at once: without the tick only the others go.
    let mut v = Viewer::new();
    v.state.snapshot.library.clips.iter_mut().for_each(|c| c.favorite = c.id == 3);
    crate::ui::pages::deleting::clips(&mut v.state, vec![1, 3], 0.0);
    v.frame(vec![]);
    v.frame(vec![]);
    assert_eq!(gone(&mut v), 0);
    v.click(v.find("Delete").expect("the button"));
    assert_eq!(gone(&mut v), 1);
}
