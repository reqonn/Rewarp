use super::*;
use image::Rgba;

const GREY: Rgba<u8> = Rgba([100, 100, 100, 255]);
const RED: [u8; 3] = [255, 0, 0];

fn mark(kind: Kind, points: &[Point], width: f32) -> Mark {
    Mark::new(1, kind, points.to_vec(), RED, width)
}

fn drawn(m: &Mark) -> RgbaImage {
    let mut on = RgbaImage::from_pixel(200, 100, GREY);
    paint::draw(&mut on, m, (200, 100));
    on
}

fn is_red(on: &RgbaImage, x: u32, y: u32) -> bool {
    on.get_pixel(x, y).0 == [255, 0, 0, 255]
}

#[test]
fn lines_and_shapes_are_where_they_were_drawn() {
    let line = drawn(&mark(Kind::Line, &[[20.0, 50.0], [180.0, 50.0]], 6.0));
    assert!(is_red(&line, 100, 50) && !is_red(&line, 100, 60) && !is_red(&line, 5, 50));

    let corners = [[40.0, 20.0], [160.0, 80.0]];
    let square = drawn(&mark(Kind::Box, &corners, 4.0));
    assert!(is_red(&square, 40, 50) && is_red(&square, 100, 20) && square.get_pixel(100, 50) == &GREY);
    let oval = drawn(&mark(Kind::Oval, &corners, 4.0));
    assert!(is_red(&oval, 100, 20) && oval.get_pixel(41, 21) == &GREY && oval.get_pixel(100, 50) == &GREY);

    let arrow = drawn(&mark(Kind::Arrow, &[[20.0, 50.0], [180.0, 50.0]], 6.0));
    // Wider just behind the tip than along the line.
    assert!(is_red(&arrow, 160, 58) && !is_red(&arrow, 80, 58) && is_red(&arrow, 176, 50));
    assert!(!is_red(&arrow, 184, 50), "nothing beyond the tip");
}

#[test]
fn the_marker_lets_the_picture_shine_through_evenly() {
    // Back and forth over the same place: not darker there.
    let there_and_back = [[20.0, 50.0], [180.0, 50.0], [20.0, 50.0]];
    let on = drawn(&mark(Kind::Marker, &there_and_back, 20.0));
    let pixel = on.get_pixel(100, 50).0;
    assert!(pixel[0] > 150 && pixel[0] < 200 && pixel[1] > 40, "{pixel:?}");
    assert_eq!(pixel, on.get_pixel(60, 50).0);
}

#[test]
fn a_tap_is_a_dot_and_marks_may_leave_the_picture() {
    assert!(is_red(&drawn(&mark(Kind::Pen, &[[50.0, 50.0]], 10.0)), 50, 50));
    for kind in [Kind::Pen, Kind::Marker, Kind::Line, Kind::Arrow, Kind::Box, Kind::Oval, Kind::Blur, Kind::Text, Kind::Number, Kind::Emoji, Kind::Focus] {
        for points in [[[-500.0, -500.0], [900.0, 700.0]], [[-90.0, -90.0], [-50.0, -50.0]], [[7.0, 7.0], [7.0, 7.0]]] {
            drawn(&Mark { text: "Hi".into(), ..mark(kind, &points, 30.0) });
        }
    }
}

#[test]
fn a_blurred_area_has_blocks_of_one_colour() {
    let mut on = RgbaImage::from_fn(64, 64, |x, _| if x % 2 == 0 { Rgba([0, 0, 0, 255]) } else { Rgba([200, 200, 200, 255]) });
    paint::draw(&mut on, &mark(Kind::Blur, &[[48.0, 48.0], [16.0, 16.0]], 16.0), (64, 64));
    assert_eq!(on.get_pixel(20, 20), on.get_pixel(27, 30));
    assert_eq!(on.get_pixel(20, 20).0, [100, 100, 100, 255]);
    assert_ne!(on.get_pixel(2, 2), on.get_pixel(3, 2));
}

#[test]
fn everything_can_be_covered_or_filled() {
    let corners = [[40.0, 20.0], [160.0, 80.0]];
    for kind in [Kind::Box, Kind::Oval] {
        let on = drawn(&Mark { filled: true, ..mark(kind, &corners, 4.0) });
        assert!(is_red(&on, 100, 50) && is_red(&on, 60, 50) && on.get_pixel(20, 50) == &GREY);
    }
    assert!(is_red(&drawn(&Mark { cover: Cover::Solid, ..mark(Kind::Blur, &corners, 4.0) }), 41, 21));
    let mut lines = RgbaImage::from_fn(200, 100, |x, _| if x % 2 == 0 { Rgba([0, 0, 0, 255]) } else { Rgba([200, 200, 200, 255]) });
    paint::draw(&mut lines, &Mark { cover: Cover::Soft, ..mark(Kind::Blur, &corners, 8.0) }, (200, 100));
    assert!(lines.get_pixel(100, 50).0[0].abs_diff(lines.get_pixel(101, 50).0[0]) < 6);
    assert_eq!(lines.get_pixel(20, 50).0[0], 0);
}

#[test]
fn numbers_count_up() {
    let mut photo = Photo::new((200, 100));
    assert_eq!(photo.next_number(), 1);
    photo.marks.push(Mark { number: 1, ..mark(Kind::Number, &[[100.0, 50.0]], 60.0) });
    assert_eq!(photo.next_number(), 2);
    let on = drawn(&photo.marks[0]);
    assert!(is_red(&on, 80, 50) && on.get_pixel(60, 50) == &GREY);
    assert!(on.pixels().any(|p| p.0 == [255; 4]), "the number itself");
}

#[test]
fn text_is_centred_on_its_point() {
    let m = Mark { text: "Hello".into(), ..mark(Kind::Text, &[[100.0, 50.0]], 30.0) };
    let on = drawn(&m);
    let red: Vec<u32> = on.enumerate_pixels().filter(|(_, _, p)| p.0[0] > 220 && p.0[1] < 40).map(|(x, ..)| x).collect();
    let (first, last) = (*red.iter().min().unwrap(), *red.iter().max().unwrap());
    assert!((first + last).abs_diff(200) < 12, "{first} {last}");
    assert!(m.is_at([100.0, 50.0], 0.0, (200, 100)) && !m.is_at([5.0, 5.0], 0.0, (200, 100)));
}

#[test]
fn clicks_find_the_topmost_mark() {
    let mut photo = Photo::new((200, 100));
    photo.marks.push(mark(Kind::Box, &[[40.0, 20.0], [160.0, 80.0]], 4.0));
    photo.marks.push(Mark { id: 2, ..mark(Kind::Line, &[[40.0, 0.0], [40.0, 99.0]], 4.0) });
    assert_eq!(photo.mark_at([40.0, 50.0], 3.0), Some(2));
    assert_eq!(photo.mark_at([160.0, 50.0], 3.0), Some(1));
    assert_eq!(photo.mark_at([100.0, 50.0], 3.0), None, "inside a box is not on it");
}

#[test]
fn turning_takes_everything_along() {
    let mut photo = Photo::new((200, 100));
    photo.marks.push(mark(Kind::Line, &[[10.0, 20.0], [50.0, 20.0]], 4.0));
    photo.crop_to([10.0, 5.0, 110.0, 55.0]);
    let before = photo.clone();
    let file = RgbaImage::from_pixel(200, 100, GREY);
    let upright = finish(&photo, &file);
    photo.turn();
    assert_eq!((photo.size, photo.marks[0].points[0]), ((100, 200), [80.0, 10.0]));
    let on_its_side = finish(&photo, &base(&file, &photo));
    assert_eq!(on_its_side.dimensions(), (50, 100));
    assert_eq!(image::imageops::rotate90(&upright), on_its_side);
    (0..3).for_each(|_| photo.turn());
    assert_eq!(photo, before);
}

#[test]
fn turning_and_mirroring_agree_with_the_pixels() {
    // Every pixel is another one.
    let file = RgbaImage::from_fn(40, 20, |x, y| Rgba([x as u8 * 6, y as u8 * 12, 77, 255]));
    let mut photo = Photo::new((40, 20));
    photo.marks.push(mark(Kind::Box, &[[5.0, 4.0], [20.0, 12.0]], 2.0));
    let mut seen = finish(&photo, &file);
    for step in [0, 1, 0, 0, 1, 1, 0, 1, 0] {
        if step == 0 {
            photo.turn();
            seen = image::imageops::rotate90(&seen);
        } else {
            photo.flip();
            seen = image::imageops::flip_horizontal(&seen);
        }
        assert_eq!(finish(&photo, &base(&file, &photo)), seen);
    }
}

#[test]
fn redrawing_a_part_gives_the_same_as_everything() {
    let base = RgbaImage::from_fn(200, 100, |x, y| Rgba([x as u8, y as u8, (x * y) as u8, 255]));
    let mut before = Photo::new((200, 100));
    before.marks.push(mark(Kind::Blur, &[[20.0, 20.0], [90.0, 70.0]], 11.0));
    before.marks.push(Mark { id: 2, ..mark(Kind::Marker, &[[60.0, 40.0], [180.0, 45.0]], 14.0) });
    before.marks.push(Mark { id: 3, text: "Hey".into(), ..mark(Kind::Text, &[[120.0, 60.0]], 30.0) });
    let mut shown = finish(&before, &base);
    let mut now = before.clone();
    now.marks[1].shift([-10.0, 6.0]);
    for (from, to) in [(&before, &now), (&now, &before)] {
        let part = difference(from, to).unwrap();
        image::imageops::replace(&mut shown, &draw_part(to, &base, part), part[0].into(), part[1].into());
        assert!(shown == finish(to, &base));
    }
    assert_eq!(difference(&now, &now), None);
}

#[test]
fn a_line_looks_the_same_while_it_is_drawn() {
    let base = RgbaImage::from_fn(300, 200, |x, y| Rgba([x as u8, y as u8, 90, 255]));
    for kind in [Kind::Pen, Kind::Marker] {
        let mut m = mark(kind, &[], 9.0);
        let (mut ink, mut shown) = (Ink::new((300, 200)), base.clone());
        for i in 0..60 {
            let t = i as f32 * 0.17;
            m.points.push([20.0 + i as f32 * 4.0, 100.0 + t.sin() * 60.0]);
            if let (Some(part), _) = ink.follow(&m) {
                image::imageops::replace(&mut shown, &ink.over(&base, part, &m), part[0].into(), part[1].into());
            }
        }
        let mut photo = Photo::new((300, 200));
        photo.marks.push(m);
        let done = finish(&photo, &base);
        // Only the very end may still be missing.
        for (x, y, p) in done.enumerate_pixels().filter(|(x, ..)| *x < 235) {
            let seen = shown.get_pixel(x, y).0;
            assert!((0..3).all(|c| seen[c].abs_diff(p.0[c]) <= 2), "{kind:?} {x} {y} {seen:?} {p:?}");
        }
    }
}

#[test]
fn focus_darkens_only_what_is_beside() {
    let base = RgbaImage::from_pixel(200, 100, GREY);
    let mut photo = Photo::new((200, 100));
    photo.marks.push(mark(Kind::Focus, &[[20.0, 20.0], [80.0, 80.0]], 4.0));
    photo.marks.push(Mark { id: 2, ..mark(Kind::Focus, &[[120.0, 20.0], [180.0, 80.0]], 4.0) });
    let on = finish(&photo, &base);
    assert!(on.get_pixel(50, 50) == &GREY && on.get_pixel(150, 50) == &GREY);
    assert!(on.get_pixel(100, 50).0[0] < 50, "between them");
    let part = [90, 10, 60, 60];
    assert_eq!(draw_part(&photo, &base, part), image::imageops::crop_imm(&on, 90, 10, 60, 60).to_image());
}

#[test]
fn dashes_both_heads_and_round_corners() {
    let ends = [[20.0, 50.0], [180.0, 50.0]];
    let gaps = |on: &RgbaImage| (50..150).filter(|x| on.get_pixel(*x, 50) == &GREY).count();
    assert!((20..80).contains(&gaps(&drawn(&Mark { dashed: true, ..mark(Kind::Line, &ends, 6.0) }))));
    let both = drawn(&Mark { both: true, ..mark(Kind::Arrow, &ends, 6.0) });
    assert!(is_red(&both, 38, 57) && is_red(&both, 162, 57) && gaps(&both) == 0);
    let round = drawn(&Mark { round: true, ..mark(Kind::Box, &[[40.0, 20.0], [160.0, 80.0]], 4.0) });
    assert!(is_red(&round, 100, 20) && is_red(&round, 40, 50) && round.get_pixel(40, 20) == &GREY);
    let half = drawn(&Mark { solid: 0.5, ..mark(Kind::Line, &ends, 6.0) });
    assert!((170..190).contains(&half.get_pixel(100, 50).0[0]));
}

#[test]
fn a_backdrop_adds_room_and_keeps_the_picture() {
    let base = RgbaImage::from_pixel(200, 100, GREY);
    let mut photo = Photo::new((200, 100));
    photo.back.colors = Some(BACKDROPS[0]);
    let on = finish(&photo, &base);
    let room = photo.back.margin([200.0, 100.0]) as u32;
    assert_eq!(on.dimensions(), (200 + room * 2, 100 + room * 2));
    assert!(on.get_pixel(room + 100, room + 50) == &GREY && on.get_pixel(room, room) != &GREY);
    assert_eq!(on.get_pixel(0, 0).0[..3], BACKDROPS[0][0]);
    photo.back.colors = None;
    assert_eq!(finish(&photo, &base), base);
}

#[test]
fn cutting_stays_inside() {
    let mut photo = Photo::new((200, 100));
    photo.crop_to([-50.0, -50.0, 900.0, 900.0]);
    assert_eq!(photo.crop, None, "everything is no cut");
    photo.crop_to([190.4, 95.0, 190.4, 95.0]);
    assert_eq!(photo.crop, Some([190.0, 95.0, 191.0, 96.0]));
    assert_eq!(finish(&photo, &RgbaImage::new(200, 100)).dimensions(), (1, 1));
}

#[test]
fn steps_go_back_and_forth() {
    let mut h = History::new(Photo::new((200, 100)));
    h.change(|p| p.turn());
    h.change(|_| {});
    let start = h.now().clone();
    h.adjust(|p| p.crop_to([0.0, 0.0, 10.0, 10.0]));
    h.adjust(|p| p.crop_to([0.0, 0.0, 20.0, 20.0]));
    h.keep(start.clone());
    h.undo();
    assert_eq!(h.now(), &start);
    h.undo();
    assert!(!h.can_undo() && h.now().turns == 0, "nothing done is no step");
    h.redo();
    h.redo();
    assert!(!h.can_redo() && h.now().crop.is_some());
    h.undo();
    h.change(|p| p.turn());
    assert!(!h.can_redo());
}

#[test]
fn hand_drawn_lines_lose_their_corners() {
    let line = smooth(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
    assert_eq!((line[0], *line.last().unwrap()), ([0.0, 0.0], [10.0, 10.0]));
    assert!(!line.contains(&[10.0, 0.0]));
}

/// Dev aid: `REWARP_PICTURE=<png> REWARP_DUMP_DIR=<dir>` saves the picture with
/// one of everything on it.
#[test]
#[ignore = "needs REWARP_PICTURE and REWARP_DUMP_DIR"]
fn looks() {
    let base = image::open(std::env::var("REWARP_PICTURE").unwrap()).unwrap().into_rgba8();
    let mut photo = Photo::new(base.dimensions());
    let mut add = |kind, points: &[Point], width, color, text: &str| {
        photo.marks.push(Mark { color, text: text.into(), ..mark(kind, points, width) });
    };
    let wave: Vec<Point> = (0..40).map(|i| [500.0 + i as f32 * 8.0, 700.0 + (i as f32 * 0.5).sin() * 40.0]).collect();
    add(Kind::Marker, &[[60.0, 520.0], [420.0, 525.0]], 40.0, [255, 214, 10], "");
    add(Kind::Pen, &wave, 8.0, [255, 59, 48], "");
    add(Kind::Arrow, &[[900.0, 500.0], [1150.0, 330.0]], 10.0, [255, 59, 48], "");
    add(Kind::Box, &[[1180.0, 180.0], [1500.0, 380.0]], 7.0, [52, 199, 89], "");
    add(Kind::Oval, &[[620.0, 80.0], [860.0, 220.0]], 7.0, [10, 132, 255], "");
    add(Kind::Line, &[[60.0, 620.0], [420.0, 660.0]], 6.0, [255, 255, 255], "");
    add(Kind::Blur, &[[250.0, 680.0], [460.0, 760.0]], 16.0, RED, "");
    add(Kind::Text, &[[960.0, 620.0]], 60.0, [255, 255, 255], "Look here");
    let mut extra = |m: Mark| photo.marks.push(m);
    for (n, (letters, name)) in Letters::ALL.into_iter().enumerate() {
        extra(Mark { letters, text: name.into(), ..Mark::new(9, Kind::Text, vec![[900.0 + 160.0 * n as f32, 760.0]], [255, 214, 10], 34.0) });
    }
    for n in 1..=3 {
        extra(Mark { number: n * n * n, ..Mark::new(9, Kind::Number, vec![[640.0 + 90.0 * n as f32, 330.0]], [255, 59, 48], 56.0) });
    }
    extra(Mark { filled: true, ..Mark::new(9, Kind::Oval, vec![[60.0, 840.0], [240.0, 920.0]], [10, 132, 255], 4.0) });
    extra(Mark { cover: Cover::Soft, ..Mark::new(9, Kind::Blur, vec![[1510.0, 340.0], [1890.0, 460.0]], RED, 12.0) });
    extra(Mark { cover: Cover::Solid, ..Mark::new(9, Kind::Blur, vec![[1510.0, 650.0], [1890.0, 720.0]], [20, 20, 22], 12.0) });
    let start = std::time::Instant::now();
    let done = finish(&photo, &base);
    println!("drawn in {:?}", start.elapsed());
    done.save(std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join("photo_looks.png")).unwrap();
}
