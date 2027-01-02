//! Pointer, menus, saving, drawing.

use std::thread;
use std::time::{Duration, Instant};

use super::*;
use rewarp::config::MotionBlur;
use rewarp::library::MarkKind;
use rewarp::ui_kit::icons;

#[test]
fn ten_quick_presses_are_ten_toggles() {
    let mut v = Viewer::new();
    v.frame(vec![Event::PointerMoved(ON_VIDEO)]);
    for i in 0..10 {
        let at = ON_VIDEO + Vec2::new(i as f32 * 12.0, 0.0);
        v.frame(vec![Event::PointerMoved(at), button(at, true)]);
        let away = at + Vec2::splat(9.0);
        v.frame(vec![Event::PointerMoved(away), button(away, false)]);
    }
    assert_eq!(v.toggles, 10);
    assert!(v.state.player.playing);
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn two_presses_in_one_frame_count_twice() {
    let mut v = Viewer::new();
    v.frame(vec![Event::PointerMoved(ON_VIDEO)]);
    v.frame(vec![button(ON_VIDEO, true), button(ON_VIDEO, false), button(ON_VIDEO, true)]);
    assert_eq!(v.toggles, 0, "on and off again");
}

#[test]
fn presses_beside_the_video_do_not_play() {
    let mut v = Viewer::new();
    for at in [Pos2::new(640.0, 700.0), Pos2::new(500.0, 30.0), Pos2::new(640.0, 600.0)] {
        v.click(at);
    }
    assert_eq!(v.toggles, 0);
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn the_play_button_and_space() {
    let mut v = Viewer::new();
    v.key(Key::Space);
    assert!(!v.state.player.playing);
    // Paused, so the bar shows: its first button is 30 wide, 12 from the left.
    v.frame(vec![]);
    v.frame(vec![]);
    v.click(Pos2::new(151.0 + 27.0, 622.0 - 24.0));
    assert!(v.state.player.playing);
}

#[test]
fn a_click_beside_closes_but_not_while_a_menu_is_open() {
    let mut v = Viewer::new();
    let beside = Pos2::new(90.0, 100.0);
    let more = v.find(icons::MORE).expect("menu button");
    v.click(more);
    v.frame(vec![]);
    assert!(v.find("Open in editor").is_some());
    v.click(beside);
    v.frame(vec![]);
    assert!(v.find("Open in editor").is_none());
    assert_eq!(v.open_id(), Some(2));
    v.click(beside);
    assert_eq!(v.open_id(), None);
}

#[test]
fn the_menu_button_closes_its_menu_again() {
    let mut v = Viewer::new();
    let more = v.find(icons::MORE).expect("menu button");
    for open in [true, false, true] {
        v.click(more);
        v.frame(vec![]);
        assert_eq!(v.find("Open in editor").is_some(), open);
    }
    v.key(Key::Escape);
    v.frame(vec![]);
    assert!(v.find("Open in editor").is_none());
    assert_eq!(v.open_id(), Some(2));
}

#[test]
fn the_speed_menu_sets_the_speed() {
    let mut v = Viewer::new();
    v.key(Key::Space);
    v.frame(vec![]);
    v.click(v.find("1x").expect("speed button"));
    v.frame(vec![]);
    v.click(v.find("0.5x").expect("entry"));
    assert_eq!(v.state.player.speed, 0.5);
}

/// Opens the menu, chooses this and waits until the buttons are there or gone.
fn choose_blur(v: &mut Viewer, entry: &str) {
    v.click(v.find(icons::MOTION_BLUR).expect("button"));
    v.frame(vec![]);
    v.click(v.find(entry).expect(entry));
    for _ in 0..4 {
        v.frame(vec![]);
    }
}

/// Clip 2, 3 and the settings.
fn blurs(v: &Viewer) -> [MotionBlur; 3] {
    [v.state.motion_blur_of(&clip(2)), v.state.motion_blur_of(&clip(3)), v.state.snapshot.config.app.motion_blur]
}

#[test]
fn motion_blur_is_an_edit_of_the_open_clip() {
    use MotionBlur::*;
    const BUTTONS: [&str; 3] = ["Save as new clip", "Replace original", "Reset"];
    let mut v = Viewer::new();
    v.key(Key::Space);
    v.frame(vec![]);
    v.click(v.find(icons::MOTION_BLUR).expect("button"));
    v.frame(vec![]);
    assert!(v.find("Use for all clips").is_none(), "it is off for all");
    v.click(v.find(icons::MOTION_BLUR).expect("button"));

    choose_blur(&mut v, "High");
    assert_eq!(blurs(&v), [High, Off, Off]);
    assert!(BUTTONS.iter().all(|button| v.find(button).is_some()));
    assert!(!crate::ui::has_unsaved_trim(&v.state), "nobody is asked about it");
    v.click(v.find("Reset").expect("reset button"));
    for _ in 0..4 {
        v.frame(vec![]);
    }
    assert_eq!(blurs(&v), [Off; 3]);
    assert!(BUTTONS.iter().all(|button| v.find(button).is_none()));

    choose_blur(&mut v, "Low");
    choose_blur(&mut v, "Use for all clips");
    assert_eq!(blurs(&v), [Low; 3]);
    assert!(v.find("Save as new clip").is_none(), "all are shown like that");
    choose_blur(&mut v, "Off");
    assert_eq!(blurs(&v), [Off, Low, Low]);
    assert!(v.find("Save as new clip").is_none(), "that is the clip as it is");
}

/// The recorder cannot do it, so the window makes the pictures first.
#[test]
fn saving_motion_blur_closes_and_makes_it() {
    for replace in [false, true] {
        let mut v = Viewer::new();
        v.key(Key::Space);
        v.frame(vec![]);
        choose_blur(&mut v, "Medium");
        v.click(v.find(if replace { "Replace original" } else { "Save as new clip" }).expect("button"));
        if replace {
            v.frame(vec![]);
            v.click(v.find("Replace").expect("the question"));
        }
        assert_eq!(v.open_id(), None);
        assert!(v.state.unfinished().save);
        assert!(v.state.sent().is_empty());
    }
}

/// On a PC that is too slow to play it the clip pauses, once, and only when somebody
/// turns it on.
#[test]
fn a_slow_pc_pauses_to_show_motion_blur() {
    let slow = |all: MotionBlur| {
        Viewer::with(|state| {
            state.player.open_with = ClipPlayer::open_nothing_slowly;
            state.snapshot.config.app.motion_blur = all;
        })
    };
    // The player answers from a thread of its own.
    let soon = |v: &mut Viewer| {
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(5));
            v.frame(vec![]);
        }
    };
    // While it plays the bar only comes when the pointer moves, and slides in.
    let choose = |v: &mut Viewer, level: &str| {
        for x in 0..5 {
            v.frame(vec![Event::PointerMoved(ON_VIDEO + Vec2::new(x as f32, 0.0))]);
        }
        choose_blur(v, level);
        soon(v);
    };
    let mut v = slow(MotionBlur::High);
    soon(&mut v);
    assert!(v.state.player.playing, "nobody chose it just now");

    let mut v = slow(MotionBlur::Off);
    choose(&mut v, "High");
    assert!(!v.state.player.playing, "the picture shows it");
    v.key(Key::Space);
    soon(&mut v);
    assert!(v.state.player.playing, "it only pauses once");
    choose(&mut v, "Off");
    assert!(v.state.player.playing);
    choose(&mut v, "Low");
    assert!(!v.state.player.playing, "it was turned on again");
}

#[test]
fn a_clip_that_has_motion_blur_stays_as_it_is() {
    let mut v = Viewer::new();
    v.state.snapshot.config.app.motion_blur = MotionBlur::Max;
    v.state.snapshot.library.clips[1].blurred = true;
    v.key(Key::Space);
    v.frame(vec![]);
    v.click(v.find(icons::MOTION_BLUR).expect("button"));
    v.frame(vec![]);
    assert!(v.find("This clip already has it.").is_some());
    assert!(v.find("Max").is_none(), "there is nothing to choose");
}

#[test]
fn dragging_the_line_seeks_and_holds_the_controls() {
    let mut v = Viewer::new();
    v.key(Key::Space);
    v.frame(vec![]);
    let flag = Id::new(("viewer_line_held", 2_i64));
    let dragged = |v: &Viewer| v.ctx.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false);
    let at = |frac: f32| Pos2::new(151.0 + 978.0 * frac, 622.0 - 48.0);
    v.frame(vec![Event::PointerMoved(at(0.2))]);
    v.frame(vec![button(at(0.2), true)]);
    v.frame(vec![Event::PointerMoved(at(0.5))]);
    assert!(dragged(&v));
    assert!((v.state.player.at_secs - 7.5).abs() < 0.05, "{}", v.state.player.at_secs);
    v.frame(vec![button(at(0.5), false)]);
    v.frame(vec![]);
    assert!(!dragged(&v));
    assert!(!v.state.player.playing);
}

#[test]
fn saving_sends_the_edit_and_closes() {
    let mut v = Viewer::new();
    v.trim();
    v.state.viewer.muted_tracks = vec![1, 5];
    for _ in 0..4 {
        v.frame(vec![]);
    }
    v.click(v.find("Save as new clip").expect("save button"));
    assert_eq!(v.open_id(), None);
    let sent = v.state.sent();
    let [Request::SaveEdit(edit)] = sent.as_slice() else { panic!("{sent:?}") };
    assert_eq!((edit.id, edit.starts_at, edit.ends_at, edit.overwrite), (2, 3.0, 15.0, false));
    assert_eq!((&edit.silent_tracks, &edit.volumes), (&vec![1, 5], &vec![(1, 0.0), (5, 0.0)]));
}

#[test]
fn the_editor_goes_on_with_the_trim() {
    let opened = |change: fn(&mut Viewer)| {
        let mut v = Viewer::new();
        change(&mut v);
        for _ in 0..4 {
            v.frame(vec![]);
        }
        v.click(v.find("Edit").expect("edit button"));
        assert_eq!((v.open_id(), v.state.viewer.ask_discard), (None, None));
        let parts = crate::ui::editor::parts_of(&v.state);
        let [part] = parts.as_slice() else { panic!("{} parts", parts.len()) };
        (part.start, part.end, part.sound(0), part.sound(1))
    };
    let trimmed = opened(|v| {
        v.trim();
        v.state.viewer.trim.to = 9.5;
        v.state.viewer.muted_tracks = vec![1];
    });
    assert_eq!(trimmed, (3.0, 9.5, Some(1.0), Some(0.0)));
    assert_eq!(opened(|_| {}), (0.0, 15.0, Some(1.0), Some(1.0)));
}

/// The menu of a right click does the same as the buttons.
#[test]
fn the_right_click_menu_knows_the_trim() {
    let chosen = |fullscreen: bool, entry: &str| {
        let mut v = Viewer::new();
        v.trim();
        v.state.viewer.fullscreen = fullscreen;
        crate::ui::pages::open_clip_menu(&v.ctx, &mut v.state, 2, ON_VIDEO);
        for _ in 0..4 {
            v.frame(vec![]);
        }
        v.click(v.find(entry).expect(entry));
        assert!(v.state.pages.clip_menu.is_none() && v.state.viewer.ask_discard.is_none());
        v
    };
    for fullscreen in [false, true] {
        let v = chosen(fullscreen, "Open in editor");
        assert_eq!(v.open_id(), None);
        let parts = crate::ui::editor::parts_of(&v.state);
        assert_eq!(parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(), [(3.0, 15.0)]);
        let v = chosen(fullscreen, "Delete");
        assert_eq!((v.open_id(), v.state.viewer.fullscreen), (Some(3), fullscreen), "on to the next one");
        assert_eq!(v.state.sent().len(), 1);
    }
}

#[test]
fn a_montage_keeps_to_the_trim() {
    let dir = crate::test_dir::TestDir::new("montage");
    let file = dir.join("a.mp4");
    std::fs::write(&file, "").unwrap();
    let kill = |secs: u32| rewarp::library::Mark { ms: secs * 1000, what: MarkKind::Moment(rewarp::auto_clip::Highlight::Kill) };
    let parts = |from: f32, to: f32| {
        let mut v = Viewer::new();
        let long = SavedClip { file: file.to_string_lossy().into_owned(), secs: 100.0, marks: vec![kill(10), kill(50), kill(90)], ..clip(2) };
        v.state.snapshot.library.clips[1] = long.clone();
        v.state.open_clip(&v.ctx, &long, v.now);
        (v.state.viewer.trim.from, v.state.viewer.trim.to, v.state.viewer.muted_tracks) = (from, to, vec![1]);
        crate::ui::editor::start_montage(&v.ctx, &mut v.state, vec![long]);
        let parts = crate::ui::editor::parts_of(&v.state);
        assert!(parts.iter().all(|p| p.sound(1) == Some(0.0)), "switched off in the viewer");
        parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>()
    };
    assert_eq!(parts(0.0, 100.0), [(5.0, 12.5), (45.0, 52.5), (85.0, 92.5)]);
    assert_eq!(parts(8.0, 86.0), [(8.0, 12.5), (45.0, 52.5), (85.0, 86.0)]);
    assert_eq!(parts(20.0, 30.0), [(20.0, 30.0)], "no kill in there");
}

#[test]
fn without_the_recorder_nothing_is_saved_or_lost() {
    let mut v = Viewer::new();
    v.trim();
    v.state.link.up = false;
    for _ in 0..4 {
        v.frame(vec![]);
    }
    v.click(v.find("Save as new clip").expect("save button"));
    assert_eq!(v.open_id(), Some(2));
    assert_eq!(v.state.viewer.trim.from, 3.0);
    assert!(v.state.sent().is_empty());
    assert!(v.state.banner.as_ref().unwrap().0.starts_with("Could not save"));
}

#[test]
fn reset_takes_the_edits_back() {
    let mut v = Viewer::new();
    v.trim();
    v.state.viewer.muted_tracks = vec![0];
    for _ in 0..4 {
        v.frame(vec![]);
    }
    v.click(v.find("Reset").expect("reset button"));
    assert_eq!((v.state.viewer.trim.from, v.state.viewer.trim.to), (0.0, 15.0));
    assert!(v.state.viewer.muted_tracks.is_empty());
}

#[test]
fn the_controls_hide_with_the_cursor_and_the_viewer_rests() {
    let mut v = Viewer::new();
    // It waits for nothing any more.
    let picture = egui::ColorImage::new([16, 9], Color32::GRAY);
    v.state.player.texture = Some(v.ctx.load_texture("picture", picture, Default::default()));
    v.frame(vec![Event::PointerMoved(ON_VIDEO)]);
    assert!(v.find(icons::PAUSE).is_some());
    for _ in 0..30 {
        v.frame(vec![]);
    }
    assert!(v.find(icons::PAUSE).is_none());
    assert_eq!(v.out.platform_output.cursor_icon, CursorIcon::None);
    // Threads that load something ask for one more picture when they are done,
    // which can take a while on a busy computer.
    let began = Instant::now();
    loop {
        let next = v.out.viewport_output.values().next().unwrap().repaint_delay;
        if next >= Duration::from_millis(20) {
            break;
        }
        assert!(began.elapsed() < Duration::from_secs(60), "still repainting: {next:?} {:?}", v.ctx.repaint_causes());
        thread::sleep(Duration::from_millis(10));
        v.frame(vec![]);
    }
}

#[test]
fn the_backdrop_is_asked_for_once_and_waits_shortly() {
    let mut v = Viewer::new();
    v.state.close_viewer();
    v.state.snapshot.config.video.eco = rewarp::config::EcoMode::Off;
    v.state.open_clip(&v.ctx, &clip(1), v.now);
    v.frame(vec![]);
    let commands = |v: &Viewer| v.out.viewport_output.values().next().unwrap().commands.clone();
    assert!(commands(&v).contains(&ViewportCommand::Screenshot));
    assert!(v.find("Compress").is_none());
    let image = Arc::new(egui::ColorImage::new([1280, 800], Color32::GRAY));
    v.frame(vec![Event::Screenshot { viewport_id: egui::ViewportId::ROOT, image }]);
    assert!(v.state.viewer.backdrop.is_some());
    v.frame(vec![]);
    assert!(v.find("Compress").is_some());
    assert!(!commands(&v).contains(&ViewportCommand::Screenshot));
}

#[test]
fn neighbours_keep_to_the_list_one_came_from() {
    let mut v = Viewer::new();
    let state = &mut v.state;
    state.snapshot.library.clips.push(clip(4));
    state.clips_rev += 1;
    let of = |s: &mut RewarpUiState, id, trashed| neighbours::neighbours(s, id, trashed);
    assert_eq!(of(state, 2, false), (Some(1), Some(3)));
    assert_eq!(of(state, 1, false), (None, Some(2)));
    assert_eq!(of(state, 99, false), (None, None));
    state.viewer.list = Some(vec![4, 2, 1]);
    assert_eq!(of(state, 2, false), (Some(4), Some(1)));
    // Not in the list: the whole library. Deleted ones are skipped.
    assert_eq!(of(state, 3, false), (Some(2), Some(4)));
    state.snapshot.library.clips.retain(|c| c.id != 1);
    assert_eq!(of(state, 2, false), (Some(4), None));
    state.snapshot.library.trash = vec![clip(8), clip(9)];
    state.pages.view = crate::ui::pages::LibraryView::Trash;
    state.clips_rev += 1;
    assert_eq!(of(state, 9, true), (Some(8), None));
}

#[test]
fn from_home_the_arrows_keep_to_the_newest_first() {
    let mut v = Viewer::new();
    let state = &mut v.state;
    state.snapshot.library.clips[2].secs = 99.0;
    state.browsing.sort = crate::state::ClipSort::Longest;
    state.clips_rev += 1;
    assert_eq!(neighbours::neighbours(state, 2, false), (Some(1), Some(3)));
    // In the library they follow what is chosen there.
    state.browsing.page = crate::state::MainPage::AllClips;
    assert_eq!(neighbours::neighbours(state, 1, false), (Some(3), Some(2)));
}

#[test]
fn fullscreen_arrows_take_their_own_clicks() {
    let mut v = Viewer::new();
    v.state.viewer.fullscreen = true;
    v.frame(vec![]);
    v.click(Pos2::new(1266.0, 400.0));
    assert_eq!(v.open_id(), Some(3));
    assert!(v.state.viewer.fullscreen);
    assert_eq!(v.toggles, 0);
    v.click(ON_VIDEO);
    assert_eq!(v.toggles, 1);
}

#[test]
fn an_upright_clip_keeps_its_controls_inside_the_picture() {
    let mut v = Viewer::new();
    let tall = SavedClip { width: 1080, height: 1920, ..clip(3) };
    v.state.snapshot.library.clips[2] = tall;
    v.state.clips_rev += 1;
    v.key(Key::ArrowRight);
    v.key(Key::Space);
    v.frame(vec![]);
    v.frame(vec![]);
    let picture = Rect::from_center_size(Pos2::new(640.0, 347.0), Vec2::new(310.0, 550.0));
    for icon in [icons::PLAY, icons::AUDIO, "1x"] {
        assert!(picture.contains(v.find(icon).expect(icon)), "{icon}");
    }
}
