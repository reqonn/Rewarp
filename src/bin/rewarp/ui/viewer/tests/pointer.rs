//! Pointer, menus, saving, drawing.

use super::*;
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
    v.click(Pos2::new(144.0 + 27.0, 622.0 - 24.0));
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

#[test]
fn dragging_the_line_seeks_and_holds_the_controls() {
    let mut v = Viewer::new();
    v.key(Key::Space);
    v.frame(vec![]);
    let flag = Id::new(("player_scrub_drag", 2_i64));
    let dragged = |v: &Viewer| v.ctx.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false);
    let at = |frac: f32| Pos2::new(144.0 + 992.0 * frac, 622.0 - 48.0);
    v.frame(vec![Event::PointerMoved(at(0.2))]);
    v.frame(vec![button(at(0.2), true)]);
    v.frame(vec![Event::PointerMoved(at(0.5))]);
    assert!(dragged(&v));
    assert!((v.state.player.pos_secs - 7.5).abs() < 0.05, "{}", v.state.player.pos_secs);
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
    assert_eq!((edit.id, edit.start_secs, edit.end_secs, edit.overwrite), (2, 3.0, 15.0, false));
    assert_eq!((&edit.muted_audio_tracks, &edit.track_volumes), (&vec![1, 5], &vec![(1, 0.0), (5, 0.0)]));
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
    v.frame(vec![Event::PointerMoved(ON_VIDEO)]);
    assert!(v.find(icons::PAUSE).is_some());
    for _ in 0..30 {
        v.frame(vec![]);
    }
    assert!(v.find(icons::PAUSE).is_none());
    assert_eq!(v.out.platform_output.cursor_icon, CursorIcon::None);
    let delay = |v: &Viewer| v.out.viewport_output.values().next().unwrap().repaint_delay;
    // Threads that load something ask for one more picture when they are done.
    for _ in 0..200 {
        if delay(&v) >= std::time::Duration::from_millis(20) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        v.frame(vec![]);
    }
    let delay = delay(&v);
    assert!(delay >= std::time::Duration::from_millis(20), "still repainting: {delay:?} {:?}", v.ctx.repaint_causes());
}

#[test]
fn the_backdrop_is_asked_for_once_and_waits_shortly() {
    let mut v = Viewer::new();
    v.state.close_clip_modal();
    v.state.snapshot.config.video.eco = rewarp::config::EcoMode::Off;
    v.state.open_clip_modal_with_ctx(&v.ctx, &clip(1), v.now);
    v.frame(vec![]);
    let commands = |v: &Viewer| v.out.viewport_output.values().next().unwrap().commands.clone();
    assert!(commands(&v).contains(&ViewportCommand::Screenshot));
    assert!(v.find("Compress").is_none());
    let image = Arc::new(egui::ColorImage::new([128, 80], Color32::GRAY));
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
    state.browsing.sort = crate::state::SortOrder::Longest;
    state.clips_rev += 1;
    assert_eq!(neighbours::neighbours(state, 2, false), (Some(1), Some(3)));
    // In the library they follow what is chosen there.
    state.browsing.page = crate::state::NavTab::AllClips;
    assert_eq!(neighbours::neighbours(state, 1, false), (Some(3), Some(2)));
}

#[test]
fn a_broken_clip_says_so() {
    let mut v = Viewer::new();
    v.state.player.decoder = None;
    v.frame(vec![]);
    assert!(v.find("This clip could not be opened").is_some());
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
    let tall = ClipRecord { width: 1080, height: 1920, ..clip(3) };
    v.state.snapshot.library.clips[2] = tall;
    v.state.clips_rev += 1;
    v.key(Key::ArrowRight);
    v.key(Key::Space);
    v.frame(vec![]);
    v.frame(vec![]);
    let picture = Rect::from_center_size(Pos2::new(640.0, 343.0), Vec2::new(314.0, 558.0));
    for icon in [icons::PLAY, icons::AUDIO, "1x"] {
        assert!(picture.contains(v.find(icon).expect(icon)), "{icon}");
    }
}
