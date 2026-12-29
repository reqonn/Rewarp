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
    v.state.viewer.ask_discard = true;
    v.key(Key::Escape);
    assert!(!v.state.viewer.ask_discard && v.state.viewer.fullscreen);
    v.key(Key::Escape);
    assert!(!v.state.viewer.fullscreen);
    assert_eq!(v.open_id(), Some(2));
    // Unsaved edits: asks, Esc takes the question back.
    v.key(Key::Escape);
    assert!(v.state.viewer.ask_discard);
    v.key(Key::Escape);
    assert!(!v.state.viewer.ask_discard);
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
fn arrow_keys_go_on_and_ask_with_edits() {
    let mut v = Viewer::new();
    v.key(Key::ArrowRight);
    assert_eq!(v.open_id(), Some(3));
    v.key(Key::ArrowRight);
    assert_eq!(v.open_id(), Some(3));
    v.trim();
    v.key(Key::ArrowLeft);
    assert_eq!(v.open_id(), Some(3));
    assert_eq!((v.state.viewer.ask_discard, v.state.viewer.open_next), (true, Some(2)));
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
fn frame_steps_follow_custom_rates() {
    for fps in [1, 1000] {
        let mut v = Viewer::new();
        v.state.snapshot.library.clips[1].fps = fps;
        v.state.player.playing = false;
        v.state.player.pos_secs = 5.0;
        v.frame(vec![]);
        v.key(Key::Period);
        let want = 5.0 + 1.0 / fps as f32;
        assert!((v.state.player.pos_secs - want).abs() < 1e-4, "fps {fps}: got {}, want {want}", v.state.player.pos_secs);
    }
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
