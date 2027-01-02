//! Clips that cannot be opened, in the viewer and on the page.

use std::time::{Duration, Instant};

use super::*;
use crate::state::MainPage;
use crate::ui::pages::LibraryView;

/// Draws until this can be read.
fn wait_for(v: &mut Viewer, words: &str) -> Pos2 {
    let start = Instant::now();
    loop {
        v.frame(vec![]);
        if let Some(at) = v.find(words) {
            // The news can come while a frame is drawn: the next one is right.
            v.frame(vec![]);
            return at;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "{words}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_clip_without_its_file_says_what_helps() {
    let mut v = Viewer::with(|_| ());
    wait_for(&mut v, "Clip not found");
    assert!(v.find("The file was moved or deleted.").is_some());
    for (word, is_there) in [("1x", false), ("Compress", false), ("Drag the ends to trim", false), ("Delete", true)] {
        assert_eq!(v.find(word).is_some(), is_there, "{word}");
    }
    let again = v.find("Try again").expect("button");
    v.click(ON_VIDEO - Vec2::new(0.0, 90.0));
    assert_eq!((v.toggles, v.open_id()), (0, Some(2)));
    v.state.player.open_with = ClipPlayer::open_nothing;
    v.click(again);
    v.frame(vec![]);
    assert!(v.find("Clip not found").is_none() && v.find("1x").is_some() && v.find("Compress").is_some());

    // So does the one beside it, also in fullscreen.
    v.state.player.open_with = ClipPlayer::open_clip;
    v.key(Key::ArrowRight);
    wait_for(&mut v, "Clip not found");
    assert_eq!(v.open_id(), Some(3));
    v.key(Key::F);
    wait_for(&mut v, "Try again");
    assert!(v.state.viewer.fullscreen);
}

#[test]
fn a_player_that_did_not_start_is_no_endless_wait() {
    let mut v = Viewer::new();
    v.state.player.decoder = None;
    v.frame(vec![]);
    assert!(v.find("Can't open this clip").is_some() && v.find("Loading").is_none());
}

/// Only there: a file that could never be read is no clip of the library.
#[test]
fn a_tile_in_the_trash_says_what_is_wrong_with_its_clip() {
    let mut v = Viewer::with(|state| {
        let unread = SavedClip { secs: 0.0, width: 0, height: 0, ..clip(1) };
        state.snapshot.library.trash = vec![unread, clip(2), clip(3)];
    });
    v.state.close_viewer();
    v.state.navigate(MainPage::AllClips);
    v.state.pages.view = LibraryView::Trash;
    wait_for(&mut v, "Not found");
    assert!(v.find("0:15").is_some(), "the others have a length");
    assert!(v.find("0:00").is_none());
}
