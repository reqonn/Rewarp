use super::*;

const fn rect(left: i32, top: i32, width: i32, height: i32) -> PxRect {
    PxRect { left, top, width, height }
}

fn monitor(bounds: PxRect, scale: f32, primary: bool) -> Monitor {
    let taskbar = (48.0 * scale) as i32;
    let work = PxRect { height: bounds.height - taskbar, ..bounds };
    Monitor { bounds, work, scale, primary }
}

/// A 4K main screen at 150% and a full HD one at 100% on its left.
fn two() -> [Monitor; 2] {
    [monitor(rect(0, 0, 3840, 2160), 1.5, true), monitor(rect(-1920, 300, 1920, 1080), 1.0, false)]
}

fn exact(size: (i32, i32), corner: (i32, i32), monitors: &[Monitor]) -> Option<PxRect> {
    StartPlace::restore(Some(size), Some(corner), monitors).exact
}

#[test]
fn nothing_saved() {
    assert_eq!(StartPlace::restore(None, None, &two()), StartPlace::DEFAULT);
    assert_eq!(StartPlace::restore(None, None, &[]), StartPlace::DEFAULT);
}

#[test]
fn size_keeps_its_pixels_at_every_scale() {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let screens = [monitor(rect(0, 0, 3840, 2160), scale, true)];
        let place = StartPlace::restore(Some((2000, 1300)), None, &screens);
        assert_eq!((place.size[0] * scale).round(), 2000.0);
        assert_eq!((place.size[1] * scale).round(), 1300.0);
        assert_eq!(place.exact, None);
    }
}

#[test]
fn restoring_again_and_again_changes_nothing() {
    let mut place = rect(700, 200, 1800, 1200);
    for _ in 0..5 {
        place = exact((place.width, place.height), (place.left, place.top), &two()).unwrap();
    }
    assert_eq!(place, rect(700, 200, 1800, 1200));
}

#[test]
fn second_screen_with_another_scale() {
    // Smaller than the least size at 150%, but fine at 100%.
    assert_eq!(exact((900, 600), (-1500, 400), &two()), Some(rect(-1500, 400, 900, 600)));
}

#[test]
fn partly_outside_stays() {
    for (left, top) in [(3000, 100), (-900, 100), (100, 1900), (3700, 0)] {
        let want = rect(left, top, 1500, 1000);
        let single = &two()[..1];
        assert_eq!(exact((1500, 1000), (left, top), single), Some(want), "{left} {top}");
    }
}

#[test]
fn unreachable_places_move_to_the_nearest_screen() {
    let single = &two()[..1];
    let moved = |corner| exact((1500, 1000), corner, single).unwrap();
    // The second screen was unplugged.
    assert_eq!(moved((-1700, 400)), rect(0, 400, 1500, 1000));
    // Title bar above the screen, and behind the taskbar.
    assert_eq!(moved((100, -500)), rect(100, 0, 1500, 1000));
    assert_eq!(moved((100, 2100)), rect(100, 1088, 1500, 1000));
    assert_eq!(moved((9000, 9000)), rect(2340, 1088, 1500, 1000));
    assert_eq!(moved((i32::MAX, i32::MIN)), rect(2340, 0, 1500, 1000));
}

#[test]
fn a_gap_between_screens_counts_as_outside() {
    // Above the lower, left screen, and left of the main one.
    assert_eq!(exact((900, 600), (-1900, 0), &two()), Some(rect(-1900, 300, 900, 600)));
}

#[test]
fn moved_window_fits_a_smaller_screen() {
    let small = [monitor(rect(0, 0, 1366, 768), 1.0, true)];
    assert_eq!(exact((1000, 1000), (3000, 0), &small), Some(rect(366, 0, 1000, 720)));
}

#[test]
fn sizes_that_are_not_real() {
    // Saved while maximized by an older version, on either screen.
    let full = |size, corner| StartPlace::restore(Some(size), Some(corner), &two());
    assert_eq!(full((3840, 2100), (0, 0)), StartPlace::DEFAULT);
    assert_eq!(full((3840, 2110), (0, 0)), StartPlace::DEFAULT);
    assert_eq!(full((1920, 1032), (-1920, 300)), StartPlace::DEFAULT);
    assert_eq!(full((300, 200), (0, 0)), StartPlace::DEFAULT);
    // Only one side too small.
    assert_eq!(exact((900, 200), (-1500, 400), &two()), Some(rect(-1500, 400, 900, 540)));
}

#[test]
fn saved_corner_without_a_size() {
    let place = StartPlace::restore(None, Some((100, 100)), &two());
    assert_eq!(place.exact, Some(rect(100, 100, 1920, 1200)));
    assert_eq!(place.size, DEFAULT_SIZE);
}

#[test]
fn same_config_fields() {
    let mut config = AppConfig::default();
    remember(&mut config, rect(-1500, 400, 900, 600));
    let place = StartPlace::from_config(&config, &two());
    assert_eq!(place.exact, Some(rect(-1500, 400, 900, 600)));
}

#[test]
fn screens_of_this_pc_make_sense() {
    for m in present_monitors() {
        assert!(m.scale >= 1.0 && m.bounds.width > 0 && m.work.height <= m.bounds.height);
    }
}

#[test]
fn a_window_goes_to_the_middle_of_the_screen_in_use() {
    for (at, n) in [((-500, 300), None), ((10, 10), Some(true))] {
        let screens = two();
        let place = StartPlace::in_the_middle([1180.0, 760.0], at, &screens).exact.unwrap();
        let home = screens.iter().find(|m| (m.bounds.left..m.bounds.right()).contains(&at.0) && (m.bounds.top..m.bounds.bottom()).contains(&at.1));
        let home = home.or(screens.iter().find(|m| m.primary)).unwrap().work;
        assert!(((place.left - home.left) - (home.right() - place.right())).abs() <= 1, "{at:?} {n:?}");
        assert!(((place.top - home.top) - (home.bottom() - place.bottom())).abs() <= 1);
    }
    assert_eq!(StartPlace::in_the_middle([1180.0, 760.0], (0, 0), &[]).exact, None);
}
