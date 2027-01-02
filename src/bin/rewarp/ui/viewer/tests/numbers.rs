//! Sizes, places and texts.

use super::*;
use crate::ui::viewer::action_row::{Step, Widths};
use crate::ui::viewer::controls::BarPlan;
use crate::ui::viewer::layout::Places;
use rewarp::library::MarkKind;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
}

fn places(w: f32, h: f32, clip: (f32, f32), trashed: bool) -> Places {
    Places::new(rect(0.0, 60.0, w, h), Vec2::new(clip.0, clip.1), 1.0, !trashed, 1.6)
}

#[test]
fn a_full_hd_clip_in_the_usual_window() {
    let p = places(1280.0, 800.0, (1920.0, 1080.0), false);
    assert_eq!(p.dock, rect(0.0, 634.0, 1280.0, 800.0));
    assert_eq!(p.trim, Some(rect(24.0, 648.0, 1256.0, 740.0)));
    assert_eq!(p.row, rect(24.0, 752.0, 1256.0, 786.0));
    assert_eq!(p.video, rect(151.0, 72.0, 1129.0, 622.0));
}

#[test]
fn a_small_clip_is_not_blown_up() {
    let p = places(1280.0, 800.0, (320.0, 180.0), false);
    assert_eq!(p.video.size(), Vec2::new(512.0, 288.0));
    assert_eq!(p.video.center(), Pos2::new(640.0, 347.0));
}

#[test]
fn the_trash_has_a_low_dock() {
    let p = places(1280.0, 800.0, (1920.0, 1080.0), true);
    assert_eq!((p.dock.height(), p.trim), (62.0, None));
}

#[test]
fn small_windows_and_upright_clips_stay_in_place() {
    for (w, h) in [(820.0, 540.0), (820.0, 1400.0), (2560.0, 540.0)] {
        for clip in [(1920.0, 1080.0), (1080.0, 1920.0), (1080.0, 1080.0), (5120.0, 1440.0)] {
            let p = places(w, h, clip, false);
            assert!(p.video.top() >= 72.0 && p.video.bottom() <= p.dock.top() - 11.5, "{w}x{h} {clip:?}: {p:?}");
            assert!(p.video.left() >= 51.5, "{w}x{h} {clip:?}: {p:?}");
            let shape = p.video.width() / p.video.height();
            assert!((shape / (clip.0 / clip.1) - 1.0).abs() < 0.01, "{clip:?} became {shape}");
        }
    }
    // Smaller than the app allows: nothing turns inside out.
    let p = places(200.0, 100.0, (1920.0, 1080.0), false);
    assert!(p.video.is_positive() && p.video.top() == 72.0);
}

#[test]
fn pictures_fit_on_whole_pixels() {
    let fit = |w, h, tw, th, stretch| fit_picture(rect(0.0, 0.0, w, h), tw, th, 1.0, stretch);
    assert_eq!(fit(960.0, 600.0, 1920, 1080, false), rect(0.0, 30.0, 960.0, 570.0));
    assert_eq!(fit(1600.0, 900.0, 1440, 1080, false), rect(200.0, 0.0, 1400.0, 900.0));
    assert_eq!(fit(1600.0, 900.0, 1440, 1080, true), rect(0.0, 0.0, 1600.0, 900.0));
    let upright = fit(1600.0, 900.0, 1080, 1920, true);
    assert_eq!(upright.size(), Vec2::new(506.0, 900.0));
    assert_eq!(fit(1000.0, 565.0, 1000, 562, false).size(), Vec2::new(1000.0, 562.0));
    assert_eq!(fit(100.4, 50.2, 0, 0, false), rect(0.0, 0.0, 100.0, 50.0));
}

#[test]
fn a_matching_picture_is_not_scaled_at_any_display_scale() {
    let avail = rect(10.0, 10.0, 10.0 + 1285.0 / 1.5, 10.0 + 723.0 / 1.5);
    let r = fit_picture(avail, 1280, 720, 1.5, true);
    assert!((r.size() * 1.5 - Vec2::new(1280.0, 720.0)).length() < 0.01);
    let left = r.left() * 1.5;
    assert!((left - left.round()).abs() < 0.001);
}

#[test]
fn times_snap_to_what_is_within_seven_pixels() {
    assert_eq!(snap(5.0, [5.05], 100.0), 5.05);
    assert_eq!(snap(5.0, [5.1], 100.0), 5.0);
    assert_eq!(snap(5.0, [5.05], 0.0), 5.0);
    assert_eq!(snap(5.0, [4.94, 5.02, 5.06], 100.0), 5.02, "the nearest one");
    assert_eq!(snap(5.0, [], 100.0), 5.0);
}

#[test]
fn a_click_near_a_bookmark_lands_on_it() {
    let line = rect(0.0, 10.0, 100.0, 10.0);
    let target = |x, marks: &[f32]| {
        let marks: Vec<progress::Place> = marks.iter().map(|t| (*t, MarkKind::ClipSaved)).collect();
        let (t, what) = progress::seek_target(x, line, 2.0, 10.0, &marks);
        assert_eq!(what == MarkKind::ClipSaved, marks.iter().any(|mark| mark.0 == t), "it says what is there");
        t
    };
    assert_eq!(target(50.0, &[]), 7.0);
    assert_eq!(target(50.0, &[7.5, 6.8]), 6.8);
    assert_eq!(target(50.0, &[8.0]), 7.0);
    assert_eq!(target(-20.0, &[]), 2.0);
}

#[test]
fn sizes_and_speeds_read_well() {
    assert_eq!(file_size_text(43_725_619), "41.7 MB");
    assert_eq!(file_size_text(0), "0.0 MB");
    assert_eq!(file_size_text(1536 * 1_048_576), "1.5 GB");
    let rates = [16_000, 150_000, 5_000, 16_250, 1_005, 900].map(format_kbps);
    assert_eq!(rates, ["16,000 kbps", "150,000 kbps", "5,000 kbps", "16,250 kbps", "1,005 kbps", "900 kbps"]);
    let labels = [0.5, 0.25, 2.0, 1.0, 1.25].map(speed::speed_label);
    assert_eq!(labels, ["0.5x", "0.25x", "2x", "1x", "1.25x"]);
}

#[test]
fn details_leave_out_an_unknown_frame_rate() {
    let mut c = clip(1);
    let now = c.made_at + 19 * 3600;
    assert_eq!(bar::details_text(&c, now), "Valorant  ·  19h ago  ·  1080p 60fps  ·  41.7 MB");
    c.fps = 0;
    assert_eq!(bar::details_text(&c, now), "Valorant  ·  19h ago  ·  1080p  ·  41.7 MB");
}

#[test]
fn a_title_is_sent_only_when_it_is_new() {
    let c = clip(1);
    assert_eq!(title::new_title(&c, "  "), None);
    assert_eq!(title::new_title(&c, " Ace 1 "), None);
    assert_eq!(title::new_title(&c, " Clutch "), Some("Clutch".into()));
}

#[test]
fn buttons_lose_their_words_in_two_steps() {
    let w = Widths {
        copy: 80.0,
        edit: 80.0,
        compress: 160.0,
        reset: 60.0,
        replace: 130.0,
        save: 130.0,
        delete: 90.0,
        icon: 40.0,
    };
    // 730 of buttons and 64 of gaps; 624 with the two short ones.
    assert_eq!(w.step(794.0), Step::Words);
    assert_eq!(w.step(793.0), Step::ShortEnds);
    assert_eq!(w.step(624.0), Step::ShortEnds);
    assert_eq!(w.step(623.0), Step::Icons);
}

#[test]
fn the_bar_beside_upright_clips_keeps_what_matters() {
    let all = BarPlan::new(600.0, 70.0, 36.0);
    assert!(all.fullscreen && all.sound && all.speed && all.motion_blur && all.time && all.slider);
    let narrow = BarPlan::new(168.0, 70.0, 36.0);
    assert!(narrow.fullscreen && narrow.sound && narrow.speed && !narrow.motion_blur && !narrow.time && !narrow.slider);
    let tiny = BarPlan::new(60.0, 70.0, 36.0);
    assert!(!tiny.fullscreen && !tiny.sound);
}

#[test]
fn the_loading_arc_grows_and_shrinks() {
    let part = |now| status::arc_at(now).1 / std::f32::consts::TAU;
    assert!((part(0.0) - 0.03).abs() < 1e-4);
    assert!((part(0.725) - 0.63).abs() < 1e-4);
    assert!((part(1.45) - 0.03).abs() < 1e-3);
}
