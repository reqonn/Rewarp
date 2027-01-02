use crate::config::VideoCodec;
use super::model::*;

fn media(path: &str, secs: f64) -> Media {
    Media {
        path: path.to_owned(),
        name: path.to_owned(),
        secs,
        width: 1920,
        height: 1080,
        fps: 60,
        still: false,
        upright: false,
        clip: None,
        blur: 0.0,
    }
}

fn project() -> Project {
    let mut p = Project::new(media("a", 10.0));
    p.add_media(media("b", 6.0), 1);
    p
}

#[test]
fn split_keeps_the_length_and_joins() {
    let mut p = project();
    let id = p.split(4.0).unwrap();
    assert_eq!(p.parts.len(), 3);
    assert!((p.total() - 16.0).abs() < 1e-9);
    assert!(p.joined(1) && !p.joined(2));
    assert_eq!(p.part_at(4.5).unwrap().0, p.part(id).unwrap());
    // Too close to a cut.
    assert!(p.split(4.02).is_none());
}

#[test]
fn the_scissors_cut_what_is_selected_or_everything() {
    let mut p = project();
    let main = p.parts[0].id;
    let clip = Media { path: "over.mp4".into(), ..p.media[0].clone() };
    let above = p.add_layer(clip, 1.0, 1);
    let title = p.add_title("hi", 3.0);
    p.titles[0].secs = 4.0;
    assert_eq!(p.to_split(&[], 4.0), [main, above, title]);
    assert_eq!(p.to_split(&[title, above], 4.0), [title, above]);
    assert_eq!(p.to_split(&[title], 1.5), [main, above], "what is selected is elsewhere");
    let total = p.total();
    let ids = p.to_split(&[], 4.0);
    let new: Vec<u64> = ids.into_iter().filter_map(|id| p.split_one(id, 4.0)).collect();
    assert_eq!((new.len(), p.titles.len(), p.layers.len(), p.total()), (3, 2, 2, total));
    assert_eq!((p.titles[0].secs, p.titles[1].at, p.titles[1].secs), (1.0, 4.0, 3.0));
    p.mute_all(&new);
    assert!(p.any(new[0]).unwrap().volume == 0.0 && p.any(main).unwrap().volume > 0.0);
    p.mute_all(&new);
    assert!(p.any(new[1]).unwrap().volume == 1.0);
}

#[test]
fn delete_pulls_titles_along_and_may_empty_the_edit() {
    let mut p = project();
    let b = p.split(4.0).unwrap();
    let t = p.add_title("hi", 12.0);
    assert!(p.delete(b));
    assert!((p.total() - 10.0).abs() < 1e-9);
    assert!((p.titles[0].at - 6.0).abs() < 1e-9);
    assert!(p.delete(t) && p.titles.is_empty());
    let id = p.parts[0].id;
    assert!(p.delete(id));
    assert!(p.delete(p.parts[0].id) && p.parts.is_empty());
}

#[test]
fn speed_changes_the_length_and_the_source_time() {
    let mut p = project();
    p.parts[0].speed = 2.0;
    assert!((p.total() - 11.0).abs() < 1e-9);
    assert_eq!(p.source_at(2.0), Some((0, 4.0)));
    assert_eq!(p.source_at(6.0), Some((1, 1.0)));
    // At the end the last picture stays.
    assert_eq!(p.source_at(11.0).unwrap().0, 1);
    p.split(1.0);
    assert!((p.parts[0].end - 2.0).abs() < 1e-9);
}

#[test]
fn trim_to_the_playhead() {
    let mut p = project();
    assert!(p.trim_to(3.0, true, None));
    assert!((p.parts[0].start - 3.0).abs() < 1e-9 && (p.total() - 13.0).abs() < 1e-9);
    assert!(p.trim_to(2.0, false, None));
    assert!((p.parts[0].end - 5.0).abs() < 1e-9 && (p.total() - 8.0).abs() < 1e-9);
    assert!(!p.trim_to(0.05, false, None), "nothing may get shorter than the minimum");
}

#[test]
fn only_what_was_meant_is_trimmed() {
    let mut p = project();
    let (one, two) = (p.add_title("one", 2.0), p.add_title("two", 2.5));
    let main = p.parts.clone();
    for id in [one, two] {
        assert!(p.trim_to(4.0, true, Some(id)));
    }
    assert_eq!(p.parts, main, "the clip below stays whole");
    assert_eq!((p.titles[0].at, p.titles[0].secs, p.titles[1].at, p.titles[1].secs), (4.0, 1.0, 4.0, 1.5));
    assert!(p.trim_to(4.5, false, Some(two)) && p.titles[1].secs == 0.5);
    assert!(!p.trim_to(9.0, true, Some(one)) && p.parts == main, "it is not there");
}

#[test]
fn several_are_deleted_at_once() {
    let mut p = project();
    let c = p.add_media(media("c", 4.0), 2);
    let above = p.add_layer(media("d", 2.0), 17.0, 1);
    let title = p.add_title("hi", 3.0);
    let (a, b) = (p.parts[0].id, p.parts[1].id);
    // The playhead is one second into the last clip, and stays there.
    assert_eq!(p.clone().delete_all(&[title, a, b], 17.0), Some(1.0));
    assert_eq!(p.clone().delete_all(&[title, above], 17.0), None);
    p.delete_all(&[title, a, b], 17.0);
    assert_eq!((p.parts.len(), p.parts[0].id, p.titles.len(), p.layers[0].at), (1, c, 0, 1.0));
}

#[test]
fn layers_stay_with_their_moment() {
    let mut p = Project::new(media("a", 60.0));
    let main = p.parts[0].id;
    p.add_media(media("b", 60.0), 1);
    let over = [0.0, 20.0, 80.0].map(|at| p.add_layer(media("c", 2.0), at, 1));
    let at = |p: &Project| over.map(|id| p.layer(id).unwrap().at);
    let mut h = History::new(p.clone());
    for speed in [4.0, 0.5, 2.0] {
        h.edit_anew("speed", |p| p.set_speed(main, speed));
    }
    assert_eq!(at(h.now()), [0.0, 10.0, 50.0], "going back and forth leaves nothing behind");
    h.undo();
    assert!(h.now() == &p && !h.can_undo(), "one step");
    // What lies over the end of the main track moves along whole.
    let mut p = Project::new(media("a", 10.0));
    p.add_layer(media("c", 12.0), 8.0, 1);
    p.add_title("late", 19.0);
    p.add_media(media("b", 10.0), 0);
    assert_eq!((p.layers[0].at, p.titles[0].at), (18.0, 29.0));
}

#[test]
fn what_hides_lies_over_something_or_is_not_there() {
    let mut p = Project::new(media("a", 5.0));
    let blur = p.add_layer(media("blur", 10.0), 2.0, 1);
    let above = p.add_layer(media("b", 10.0), 2.0, 2);
    p.any_mut(blur).unwrap().hides = Some(Hides { soft: true, much: 0.05 });
    let over = |p: &Project, t: f64| p.layers_over(t).iter().map(|l| l.part.id).collect::<Vec<_>>();
    assert_eq!(over(&p, 3.0), [blur, above]);
    // Past the main track the lowest picture is above it.
    assert!(over(&p, 8.0).is_empty() && p.bottom_at(8.0).unwrap().0.id == above);
    p.delete(above);
    assert!(over(&p, 8.0).is_empty() && p.bottom_at(8.0).is_none());
}

#[test]
fn a_drawing_in_other_colours_is_clear_elsewhere() {
    let dir = crate::test_dir::TestDir::new("drawing-look");
    let save = |name: &str, picture: image::RgbaImage| {
        let path = dir.join(name);
        picture.save(&path).unwrap();
        Media::picture(path.to_string_lossy().into_owned(), name.into(), picture.width(), picture.height())
    };
    let mut project = Project::new(save("below.png", image::RgbaImage::from_pixel(320, 180, image::Rgba([90, 90, 90, 255]))));
    let half = image::RgbaImage::from_fn(320, 180, |x, _| if x < 160 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0; 4]) });
    let id = project.add_layer(save("half.png", half), 0.0, 1);
    project.any_mut(id).unwrap().look = Look { color: -1.0, light: 0.5, ..Look::default() };
    let shown = super::render::frame(&project, 1.0).unwrap();
    let (left, right) = (shown.get_pixel(60, 90).0, shown.get_pixel(260, 90).0);
    assert!(left[0].abs_diff(left[1]) < 10 && left[0].abs_diff(left[2]) < 10, "no colour left: {left:?}");
    assert!(right.iter().take(3).all(|c| c.abs_diff(90) < 8), "{right:?}");
}

#[test]
fn edges_stay_inside_the_file() {
    let mut p = project();
    let id = p.parts[1].id;
    p.set_edge(id, true, -3.0);
    p.set_edge(id, false, 99.0);
    assert_eq!((p.parts[1].start, p.parts[1].end), (0.0, 6.0));
    p.set_edge(id, true, 50.0);
    assert!(p.parts[1].len() >= MIN_LEN - 1e-9);
}

#[test]
fn undo_takes_a_drag_as_one_step() {
    let mut h = History::new(project());
    for i in 1..5 {
        h.edit("volume", |p| p.parts[0].volume = i as f32 / 10.0);
    }
    h.settle();
    h.edit("volume", |p| p.parts[0].volume = 0.9);
    h.undo();
    assert_eq!(h.now().parts[0].volume, 0.4);
    h.undo();
    assert_eq!(h.now().parts[0].volume, 1.0);
    assert!(!h.can_undo());
    h.redo();
    assert_eq!(h.now().parts[0].volume, 0.4);
    h.edit("nothing", |_| ());
    assert!(h.can_redo(), "an edit that changes nothing keeps redo");
}

#[test]
fn pictures_are_placed_inside_the_frame() {
    let mut p = project();
    assert_eq!(p.place(&p.parts[0], 16.0 / 9.0), Placed {
        from: [0.0, 0.0, 1.0, 1.0],
        to: [0.0, 0.0, 1.0, 1.0],
        turn: 0.0,
    });
    p.shape = Shape::Tall;
    assert_eq!(p.canvas(), (1080, 1920));
    let shape = 1080.0 / 1920.0;
    p.edges = Edges::Fill;
    let a = p.place(&p.parts[0], shape);
    assert_eq!(a.to, [0.0, 0.0, 1.0, 1.0]);
    assert!((a.from[2] - 0.3164).abs() < 0.001 && (a.from[0] - 0.3418).abs() < 0.001);
    p.edges = Edges::Blur;
    let b = p.place(&p.parts[0], shape);
    assert!((b.to[3] - 0.3164).abs() < 0.001 && (b.to[1] - 0.3418).abs() < 0.001 && b.from == [0.0, 0.0, 1.0, 1.0]);
    p.parts[0].zoom = 2.0;
    p.parts[0].pos = (0.0, 0.5);
    let c = p.place(&p.parts[0], shape);
    assert!((c.from[0] - 0.5).abs() < 0.001 && (c.from[2] - 0.5).abs() < 0.001 && (c.to[3] - 0.6328).abs() < 0.001);
    // Smaller and off to the side: the rest is cut at the frame.
    (p.parts[0].zoom, p.parts[0].pos) = (0.5, (0.0, 0.5));
    let d = p.place(&p.parts[0], shape);
    assert!((d.to[0], d.from[0]) == (0.0, 0.5) && (d.to[2] - 0.25).abs() < 0.001);
    // However far away, a bit stays.
    p.parts[0].pos = (90.0, -90.0);
    let e = p.place(&p.parts[0], shape);
    assert!(e.to[2] > 0.01 && e.to[3] > 0.01);
}

#[test]
fn old_drafts_keep_their_view() {
    let mut p = project();
    p.parts[0].zoom = 2.0;
    let here = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    p.media.iter_mut().for_each(|m| m.path = here.clone());
    let mut v = serde_json::to_value(&p).unwrap();
    let part = v["parts"][0].as_object_mut().unwrap();
    part.remove("pos");
    part.remove("turn");
    part.insert("focus".into(), serde_json::json!([1.0, 0.5]));
    let (p, lost) = serde_json::from_value::<Project>(v).unwrap().repair().unwrap();
    assert!(!lost);
    let a = p.place(&p.parts[0], 16.0 / 9.0);
    assert!((a.from[0] - 0.5).abs() < 0.001 && (a.from[1] - 0.25).abs() < 0.001, "{a:?}");
}

/// Somebody may have turned it by hand.
#[test]
fn photos_in_old_drafts_lie_as_they_did() {
    let dir = crate::test_dir::TestDir::new("old-photo");
    let file = dir.join("photo.jpg");
    std::fs::write(&file, crate::picture_file::photo(6)).unwrap();
    let now = super::media::picture(&file, "photo").unwrap();
    assert_eq!((now.width, now.height), (32, 64));
    let mut old = serde_json::to_value(Project::new(Media { width: 64, height: 32, ..now.clone() })).unwrap();
    old["media"][0].as_object_mut().unwrap().remove("upright").unwrap();
    let old: Project = serde_json::from_value(old).unwrap();
    let red = |p: &Project, x: f32, y: f32| {
        let shown = super::render::frame(p, 1.0).unwrap();
        shown.get_pixel((shown.width() as f32 * x) as u32, (shown.height() as f32 * y) as u32).0[0] > 125
    };
    assert!(red(&old, 0.1, 0.5) && !red(&old, 0.9, 0.5));
    let new = Project::new(now);
    assert!(red(&new, 0.5, 0.1) && !red(&new, 0.5, 0.9));
}

#[test]
fn imported_videos_wait_until_used() {
    let mut p = Project::new(media("a", 10.0));
    let c = p.import(media("c", 3.0));
    assert!(c == p.import(media("c", 3.0)) && p.parts.len() == 1 && !p.uses(c));
    p.add_media(media("b", 6.0), 1);
    assert!(!p.forget_media(0), "still shown");
    assert!(p.forget_media(c));
    assert_eq!(p.media[p.parts[1].media].path, "b");
}

#[test]
fn a_renamed_clip_is_found_again() {
    let here = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let mut old = media("C:/gone/old name.mp4", 10.0);
    old.clip = Some(7);
    let mut p = Project::new(old);
    let id = p.parts[0].id;
    p.detach_sound(id, &[], None).unwrap();
    assert!(p.clone().repair().is_none());
    p.find_moved(|_, m| (m.clip == Some(7)).then(|| here.clone()));
    let (p, lost) = p.repair().unwrap();
    assert!(!lost && p.media[0].path == here && p.music[0].path == here);
}

#[test]
fn sound_comes_off_a_part() {
    let mut p = project();
    let id = p.parts[1].id;
    p.set_speed(id, 2.0);
    let s = p.detach_sound(id, &[], None).unwrap();
    let m = p.music.iter().find(|m| m.id == s).unwrap();
    assert_eq!((m.at, m.secs, m.speed, m.most()), (10.0, 3.0, 2.0, 3.0));
    assert!(!p.parts[1].has_sound(0));
    assert!(p.detach_sound(id, &[], None).is_none(), "nothing left to take off");
}

#[test]
fn each_sound_track_comes_off_as_its_own_piece() {
    let names = ["Game", "Voice", "Mic"].map(str::to_owned);
    let mut p = project();
    let id = p.parts[0].id;
    p.any_mut(id).unwrap().set_sound(1, Some(0.5));
    // One of them alone: the others stay with the picture.
    let voice = p.detach_sound(id, &names, Some(1)).unwrap();
    assert_eq!((p.parts[0].sound(0), p.parts[0].sound(1), p.parts[0].sound(2)), (Some(1.0), None, Some(1.0)));
    let m = p.music.iter().find(|m| m.id == voice).unwrap();
    assert_eq!((m.name.as_str(), m.volume, p.sounds_of(&m.sounds)), ("Voice", 0.5, vec![(0, 0.0), (2, 0.0)]));
    // Then the rest; nothing comes off twice.
    p.detach_sound(id, &names, None).unwrap();
    assert_eq!(p.music.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Voice", "Game", "Mic"]);
    assert!(!p.parts[0].has_sound(3) && p.detach_sound(id, &names, None).is_none());
}

#[test]
fn titles_draw_in_every_style() {
    for style in [TitleStyle::Clean, TitleStyle::Bold, TitleStyle::Boxed, TitleStyle::Meme] {
        let t = Title {
            id: 1,
            text: "Ace\nclutch".into(),
            at: 0.0,
            secs: 3.0,
            pos: (0.5, 0.5),
            size: 0.08,
            style,
            color: [255, 255, 255],
            turn: 0.0,
            lettering: None,
        };
        let p = super::titles::draw(&t, 16.0 / 9.0, 1080).unwrap();
        assert_eq!(p.rgba.len(), (p.width * p.height * 4) as usize);
        assert!(p.rgba.chunks(4).any(|c| c[3] > 250 && c[0] > 250));
        assert!(p.width > 150 && p.height > 150 && p.height < 400, "{}x{}", p.width, p.height);
    }
}

#[test]
fn emojis_in_a_title_have_their_colours() {
    let title = |text: &str, style| Title {
        id: 1,
        text: text.into(),
        at: 0.0,
        secs: 3.0,
        pos: (0.5, 0.5),
        size: 0.08,
        style,
        color: [255; 3],
        turn: 0.0,
        lettering: None,
    };
    for style in [TitleStyle::Plain, TitleStyle::Clean, TitleStyle::Bold, TitleStyle::Boxed, TitleStyle::Neon, TitleStyle::Meme] {
        let draw = |text: &str| super::titles::draw(&title(text, style), 16.0 / 9.0, 1080).unwrap();
        let coloured = |p: &super::titles::Picture| p.rgba.chunks(4).filter(|c| c[3] > 200 && c[0] > 200 && c[2] < 90).count();
        let (without, with, alone) = (draw("Ace"), draw("Ace 🔥"), draw("🔥❤️"));
        assert_eq!(coloured(&without), 0, "{style:?}");
        assert!(coloured(&with) > 300 && coloured(&alone) > 600 && with.width > without.width + 80, "{style:?}");
        assert_eq!(with.height, without.height);
        let (size, lines) = super::titles::measure(&title("Ace 🔥\ngg", style), 16.0 / 9.0, 1080).unwrap();
        let p = draw("Ace 🔥\ngg");
        assert_eq!((size, lines), ([p.width, p.height], 2));
    }
}

#[test]
fn long_titles_break_and_stay_drawable() {
    let t = Title {
        id: 1,
        text: "wide words ".repeat(60) + &"W".repeat(300),
        at: 0.0,
        secs: 3.0,
        pos: (0.5, 0.5),
        size: 0.4,
        style: TitleStyle::Plain,
        color: [255; 3],
        turn: 0.0,
        lettering: None,
    };
    for (aspect, h) in [(16.0 / 9.0, 2160), (9.0 / 16.0, 1920), (32.0 / 9.0, 1440)] {
        let p = super::titles::draw(&t, aspect, h).unwrap();
        assert!(p.width < 8192 && p.height < 8192, "{}x{}", p.width, p.height);
    }
}

/// `cargo test --release --lib title_speed -- --ignored --nocapture`
#[test]
#[ignore]
fn title_speed() {
    for style in [TitleStyle::Plain, TitleStyle::Clean, TitleStyle::Bold, TitleStyle::Meme, TitleStyle::Boxed, TitleStyle::Neon, TitleStyle::Hollow] {
        let t = Title {
            id: 1,
            text: "What a round\nthat was".into(),
            at: 0.0,
            secs: 3.0,
            pos: (0.5, 0.5),
            size: 0.2,
            style,
            color: [255; 3],
            turn: 0.0,
            lettering: None,
        };
        let now = std::time::Instant::now();
        let p = super::titles::draw(&t, 16.0 / 9.0, 1080).unwrap();
        let sum: u64 = p.rgba.iter().map(|b| u64::from(*b)).sum();
        println!("{style:?}: {}x{} in {:?}, {sum}", p.width, p.height, now.elapsed());
    }
}

#[test]
fn titles_stay_with_their_moment() {
    let m = |n: &str| Media {
        path: n.into(),
        name: n.into(),
        secs: 60.0,
        width: 1920,
        height: 1080,
        fps: 60,
        still: false,
        upright: false,
        clip: None,
        blur: 0.0,
    };
    let mut p = Project::new(m("a"));
    p.add_title("x", 50.0);
    let id = p.parts[0].id;
    p.set_speed(id, 2.0);
    assert!((p.titles[0].at - 25.0).abs() < 1e-6);
    p.add_media(m("b"), 0);
    assert!((p.titles[0].at - 85.0).abs() < 1e-6);
    p.duplicate(p.parts[0].id);
    assert!((p.titles[0].at - 145.0).abs() < 1e-6);
}

#[test]
fn the_lowest_picture_makes_the_background() {
    let mut p = project();
    let (a, b) = (p.parts[0].id, p.parts[1].id);
    p.lift(b, 8.0, 1);
    assert_eq!(p.bottom_at(9.0).unwrap().0.id, a);
    assert_eq!(p.bottom_at(12.0).map(|(q, at)| (q.id, at)), Some((b, 8.0)));
    assert!(!p.alone(b));
    assert!(p.delete(a) && p.alone(b));
    // Alone it fills the frame like a clip on the main track.
    p.edges = Edges::Fill;
    let (w, h) = p.base_size(&p.layers[0].part, 0.5);
    assert!(w >= 1.0 && h >= 1.0);
}

#[test]
fn parts_go_up_to_other_tracks_and_back() {
    let mut p = project();
    let (a, b) = (p.parts[0].id, p.parts[1].id);
    p.lift(b, 4.0, 1);
    assert_eq!((p.parts.len(), p.lanes(), p.total()), (1, 1, 10.0));
    assert_eq!(p.layers_at(5.0).len(), 1);
    // The same track is taken there: the copy goes one further up.
    let c = p.add_layer(media("c", 3.0), 8.0, 1);
    assert_eq!((p.layer(c).unwrap().lane, p.total()), (2, 11.0));
    assert!(p.part_at(10.5).is_none() && p.part_at(9.0).is_some());
    let d = p.split_one(b, 6.0).unwrap();
    assert_eq!((p.layer(d).unwrap().at, p.any(d).unwrap().start), (6.0, 2.0));
    // The left edge of a layer moves its beginning, not its end.
    p.set_edge(d, true, 3.0);
    assert_eq!((p.layer(d).unwrap().at, p.layer(d).unwrap().end()), (7.0, 10.0));
    p.lower(d, 0);
    assert_eq!((p.parts[0].id, p.parts[1].id), (d, a));
    assert!(p.delete(a) && p.delete(d) && p.delete(b));
    assert!(p.delete(c) && p.is_empty() && p.total() == 0.0);
    p.add_title("Alone", 0.0);
    assert_eq!(p.total(), 3.0);
    // A sound track of one part only.
    let mut p = project();
    p.parts[0].set_sound(1, None);
    p.set_track(0, 0.5);
    assert_eq!((p.parts[0].sound(1), p.sounds_of(&p.parts[0].sounds)), (None, vec![(0, 0.5), (1, 0.0)]));
    assert_eq!(p.sounds_of(&p.parts[1].sounds), vec![(0, 0.5)]);
}

#[test]
fn what_lies_over_a_part_stays_when_it_goes_up() {
    let mut p = project();
    let (b, from) = (p.parts[1].id, p.start_of(1));
    let len = p.parts[1].len();
    let last = p.add_media(media("c", 5.0), 2);
    let over = [0.5, 1.0].map(|t| p.add_title("over b", from + t));
    let later = p.add_title("over c", from + len + 1.0);
    p.lift(b, from, 1);
    let at = |id: u64| p.titles.iter().find(|t| t.id == id).unwrap().at;
    assert_eq!(over.map(at), [from + 0.5, from + 1.0]);
    assert_eq!((at(later), p.start_of(1), p.parts[1].id), (from + 1.0, from, last));
    // The last one leaves nothing behind it, but is still there itself.
    let mut p = project();
    let title = p.add_title("over b", from + 1.0);
    p.lift(p.parts[1].id, from, 1);
    assert_eq!(p.titles.iter().find(|t| t.id == title).unwrap().at, from + 1.0);
}

#[test]
fn the_soft_background_shows_through_a_clear_picture() {
    let dir = crate::test_dir::TestDir::new("clear-below");
    let path = dir.join("logo.png");
    let half = |x: u32| if x < 160 { [240, 240, 240, 255] } else { [0, 0, 0, 0] };
    image::RgbaImage::from_fn(320, 180, |x, _| image::Rgba(half(x))).save(&path).unwrap();
    let mut project = Project::new(Media::picture(path.to_string_lossy().into_owned(), "logo".into(), 320, 180));
    project.edges = Edges::Blur;
    project.parts[0].zoom = 0.8;
    let shown = super::render::frame(&project, 0.5).unwrap();
    assert!(shown.get_pixel(100, 90).0[0] > 225, "{:?}", shown.get_pixel(100, 90));
    // Just right of its middle: clear there, and the background is still light.
    assert!(shown.get_pixel(166, 90).0[0] > 40, "{:?}", shown.get_pixel(166, 90));
}

/// All text styles and fonts as one picture: `REWARP_TITLES=<png>`.
#[test]
#[ignore]
fn title_sheet() {
    let mut sheet = image::RgbaImage::from_pixel(1500, 1000, image::Rgba([70, 90, 110, 255]));
    let styles = [TitleStyle::Plain, TitleStyle::Clean, TitleStyle::Bold, TitleStyle::Hollow, TitleStyle::Boxed, TitleStyle::Marker, TitleStyle::Neon, TitleStyle::Meme];
    let mut all: Vec<(TitleStyle, Option<Lettering>, &str)> = styles.into_iter().map(|s| (s, None, "Your text")).collect();
    all.extend(Lettering::ALL.map(|l| (TitleStyle::Bold, Some(l), l.name())));
    for (i, (style, lettering, text)) in all.into_iter().enumerate() {
        let t = Title {
            id: 1,
            text: text.into(),
            at: 0.0,
            secs: 3.0,
            pos: (0.5, 0.5),
            size: 0.09,
            style,
            color: if style == TitleStyle::Neon { [77, 208, 255] } else { [255; 3] },
            turn: 0.0,
            lettering,
        };
        let d = super::titles::draw(&t, 16.0 / 9.0, 1080).unwrap();
        assert_eq!(super::titles::measure(&t, 16.0 / 9.0, 1080).unwrap().0, [d.width, d.height]);
        let img = image::RgbaImage::from_raw(d.width, d.height, d.rgba).unwrap();
        image::imageops::overlay(&mut sheet, &img, 10 + (i as i64 % 3) * 490, 5 + (i as i64 / 3) * 165);
    }
    sheet.save(std::env::var("REWARP_TITLES").unwrap()).unwrap();
}

/// How big an untouched clip gets when saved: `REWARP_EDIT_CLIP=<mp4> cargo
/// test editor_sizes -- --ignored --nocapture`.
#[test]
#[ignore]
fn editor_sizes() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let path = std::path::PathBuf::from(std::env::var("REWARP_EDIT_CLIP").expect("REWARP_EDIT_CLIP"));
    println!("original: {:.1} MB", std::fs::metadata(&path).unwrap().len() as f64 / 1e6);
    let p = Project::new(super::media::video(&path, "clip").unwrap());
    let out = std::env::temp_dir().join("rewarp-edit-size.mp4");
    for codec in [VideoCodec::H264, VideoCodec::Hevc] {
        for quality in [18, 20, 22, 24] {
            let o = super::render::Options { codec, quality, ..Default::default() };
            let bytes = super::render::render(&p, &out, o, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap().bytes;
            println!("{codec:?} {quality}: {:.1} MB", bytes as f64 / 1e6);
        }
    }
    let _ = std::fs::remove_file(out);
}

/// Renders a real edit: `REWARP_EDIT_CLIP=<mp4> cargo test editor_renders -- --ignored`.
#[test]
#[ignore]
fn editor_renders() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let path = std::path::PathBuf::from(std::env::var("REWARP_EDIT_CLIP").expect("REWARP_EDIT_CLIP"));
    let m = super::media::video(&path, "clip").unwrap();
    println!("{m:?}");
    let secs = m.secs;
    let mut p = Project::new(m.clone());
    p.split(secs * 0.3);
    p.split(secs * 0.6);
    p.parts[1].speed = 2.0;
    p.parts[2].fade_out = 0.5;
    p.move_part(p.parts[2].id, 0);
    p.add_title("Nice one", 0.5);
    p.add_title("Turned", 0.2);
    (p.titles[1].turn, p.titles[1].pos) = (-30.0, (0.2, 0.2));
    if let Ok(pic) = std::env::var("REWARP_EDIT_PICTURE") {
        let over = p.add_layer(m.clone(), 1.0, 1);
        let l = p.any_mut(over).unwrap();
        (l.zoom, l.pos, l.end, l.fade_in, l.look.color) = (0.35, (0.8, 0.25), 6.0, 1.0, -1.0);
        let pic = super::media::picture(std::path::Path::new(&pic), "pic").unwrap();
        let i = p.add_media(pic, 1);
        p.any_mut(i).unwrap().end = 2.0;
    }
    for (name, shape, edges) in [("wide", Shape::Original, Edges::Blur), ("turned", Shape::Original, Edges::Blur), ("tall", Shape::Tall, Edges::Blur), ("fill", Shape::Square, Edges::Fill)] {
        p.shape = shape;
        p.edges = edges;
        if name == "turned" {
            (p.parts[0].turn, p.parts[0].zoom, p.parts[0].pos) = (20.0, 0.6, (0.6, 0.5));
            p.detach_sound(p.parts[0].id, &[], None).unwrap();
        } else {
            p.parts[0].reset_picture();
        }
        let out = std::env::temp_dir().join(format!("rewarp-edit-{name}.mp4"));
        let began = std::time::Instant::now();
        let bytes = super::render::render(&p, &out, Default::default(), &AtomicU32::new(0), &AtomicBool::new(false)).unwrap().bytes;
        let took = began.elapsed().as_secs_f32();
        let made = super::media::video(&out, "out").unwrap();
        println!("{name}: {:.1} MB in {took:.1} s, {}x{} {:.2} s (planned {:.2})", bytes as f64 / 1e6, made.width, made.height, made.secs, p.total());
        let img = crate::player::decode_poster(&out, 1280, 1.5).unwrap();
        let rgb = img.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
        let _ = image::RgbImage::from_raw(img.size[0] as u32, img.size[1] as u32, rgb).unwrap().save(out.with_extension("jpg"));
        assert!((made.secs - p.total()).abs() < 0.1);
        assert_eq!((made.width, made.height), p.canvas());
    }
}

/// It used to be saved without any sound.
#[test]
fn a_video_never_lacks_sound_that_cannot_be_read() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let dir = crate::test_dir::TestDir::new("edit-unread");
    let (path, out) = (dir.join("a.mp4"), dir.join("out.mp4"));
    if crate::test_card::film_with_tone(&path, 20).is_none() {
        return;
    }
    let save = |p: &Project| super::render::render(p, &out, Default::default(), &AtomicU32::new(0), &AtomicBool::new(false));
    let mut p = Project::new(super::media::video(&path, "Ace").unwrap());
    save(&p).unwrap();
    std::fs::remove_file(&out).unwrap();
    crate::test_card::spoil_sound(&path);
    assert_eq!(save(&p).unwrap_err(), "the sound of \"Ace\" cannot be read");
    assert!(!out.exists());
    // Reports are made of the log.
    let logged = |p: &Project| super::render::make(p, &out, Default::default(), &AtomicU32::new(0), &AtomicBool::new(false)).unwrap_err().logged;
    assert_eq!(logged(&p), "the sound of <name> cannot be read");
    // With its sound off there is nothing to miss.
    p.parts[0].mute(true);
    save(&p).unwrap();
}

/// A fade only went on with each new picture of the clip.
#[test]
fn fades_and_titles_are_smooth_over_slow_motion() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let dir = crate::test_dir::TestDir::new("edit-slow");
    let (path, out) = (dir.join("a.mp4"), dir.join("out.mp4"));
    if crate::test_card::film(&path, (320, 192), 15, |_, _, _| 200).is_none() {
        return;
    }
    let mut p = Project::new(super::media::video(&path, "clip").unwrap());
    p.parts[0].speed = 0.25;
    let pictures = |p: &Project| {
        super::render::render(p, &out, Default::default(), &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        crate::clip_file::probe_mp4_frame_times(&out).len()
    };
    assert_eq!(pictures(&p), 15, "nothing moves but the clip");
    p.parts[0].fade_in = 1.0;
    assert_eq!(pictures(&p), 60, "two seconds, 30 a second");
    p.parts[0].fade_in = 0.0;
    p.add_title("Slow", 0.5);
    assert_eq!(pictures(&p), 60);
}

/// Encoders take less for H.264 than for HEVC, and any card may lack HEVC.
#[test]
fn a_wide_video_gets_smaller_for_h264() {
    let wide = Project::new(Media { width: 5120, height: 1440, ..media("a", 1.0) });
    let size = |codec| super::render::out_size(&wide, &super::render::Options { codec, ..Default::default() });
    assert_eq!((size(VideoCodec::Hevc), size(VideoCodec::H264)), ((5120, 1440), (4096, 1152)));
}

#[test]
fn a_montage_holds_only_its_stretches() {
    let videos = vec![
        (media("a", 10.0), vec![(1.0, 3.0), (6.0, 99.0), (9.99, 10.0)]),
        (media("b", 6.0), vec![(0.0, f64::INFINITY)]),
        (media("unused", 6.0), Vec::new()),
    ];
    let p = Project::of_stretches(videos).unwrap();
    let parts: Vec<_> = p.parts.iter().map(|part| (part.media, part.start, part.end)).collect();
    assert_eq!(parts, [(0, 1.0, 3.0), (0, 6.0, 10.0), (1, 0.0, 6.0)]);
    assert_eq!(p.media.len(), 2);
    assert!(Project::of_stretches(Vec::new()).is_none());
}

#[test]
fn a_drawing_lies_over_the_video_and_is_clear_elsewhere() {
    use crate::photo::{drawing, Kind, Mark, Photo as Drawn};
    let dir = crate::test_dir::TestDir::new("drawing");
    let save = |name: &str, picture: image::RgbaImage| {
        let path = dir.join(name);
        picture.save(&path).unwrap();
        Media::picture(path.to_string_lossy().into_owned(), name.into(), picture.width(), picture.height())
    };
    let below = save("below.png", image::RgbaImage::from_pixel(320, 180, image::Rgba([230, 230, 230, 255])));
    let mut marks = Drawn::new((320, 180));
    let mut bar = Mark::new(1, Kind::Box, vec![[100.0, 50.0], [220.0, 130.0]], [255, 0, 0], 4.0);
    (bar.filled, bar.solid) = (true, 0.5);
    marks.marks.push(bar);
    let above = drawing(&marks);
    let (middle, corner) = (above.get_pixel(160, 90).0, above.get_pixel(5, 5).0);
    assert!(middle[0] > 250 && middle[1] < 5 && (middle[3] as i32 - 128).abs() < 4, "the full colour, half clear: {middle:?}");
    assert_eq!(corner[3], 0);
    let above = save("above.png", above);
    let mut project = Project::new(below);
    let id = project.add_layer(above, 1.0, 1);
    let look = |p: &Project, t: f64| super::render::frame(p, t).unwrap();
    let near = |is: [u8; 4], want: [i32; 3]| (0..3).all(|c| (i32::from(is[c]) - want[c]).abs() < 14);
    let shown = look(&project, 2.0);
    assert_eq!(shown.dimensions(), (320, 180));
    assert!(near(shown.get_pixel(5, 5).0, [230; 3]), "{:?}", shown.get_pixel(5, 5));
    assert!(near(shown.get_pixel(160, 90).0, [243, 115, 115]), "{:?}", shown.get_pixel(160, 90));
    assert!(near(look(&project, 0.5).get_pixel(160, 90).0, [230; 3]), "not before its time");
    // Smaller and moved to the left.
    let part = project.any_mut(id).unwrap();
    (part.zoom, part.pos) = (0.5, (0.25, 0.5));
    let shown = look(&project, 2.0);
    assert!(near(shown.get_pixel(80, 90).0, [243, 115, 115]) && near(shown.get_pixel(200, 90).0, [230; 3]));
}

#[test]
fn a_piece_of_a_picture_stays_or_fits() {
    let mut p = Project::new(Media { secs: 60.0, still: false, ..Media::picture("a.mp4".into(), "a".into(), 1600, 900) });
    let main = p.parts[0].id;
    let above = p.add_layer(Media::picture("b.png".into(), "b".into(), 1600, 900), 1.0, 1);
    let shape = p.aspect();
    let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.001);
    p.crop(above, Some([0.5, 0.0, 0.25, 0.5]));
    assert!(near(p.whole(p.any(above).unwrap(), shape), [0.5, 0.0, 0.25, 0.5]), "where it was");
    // Half as large, then the other piece of it.
    p.any_mut(above).unwrap().zoom = 0.5;
    p.crop(above, Some([0.75, 0.0, 0.25, 0.5]));
    let now = p.whole(p.any(above).unwrap(), shape);
    assert!(near(now, [0.6875, 0.125, 0.125, 0.25]), "{now:?}");
    let back = p.settled(p.any(above).unwrap(), true);
    assert_eq!((back.zoom, back.pos), (1.0, (0.875, 0.25)));
    // On the main track it fits the frame, and only that piece is taken.
    p.crop(main, Some([0.25, 0.25, 0.5, 0.5]));
    let placed = p.place(p.any(main).unwrap(), shape);
    assert!(near(placed.to, [0.0, 0.0, 1.0, 1.0]) && near(placed.from, [0.25, 0.25, 0.5, 0.5]), "{placed:?}");
    p.crop(main, None);
    let part = p.any(main).unwrap();
    assert_eq!((part.zoom, part.pos, part.crop), (1.0, (0.5, 0.5), None));
}

#[test]
fn an_area_is_hidden_in_the_finished_picture() {
    let dir = crate::test_dir::TestDir::new("hidden");
    let save = |name: &str, picture: image::RgbaImage| {
        let path = dir.join(name);
        picture.save(&path).unwrap();
        Media::picture(path.to_string_lossy().into_owned(), name.into(), picture.width(), picture.height())
    };
    let stripes = image::RgbaImage::from_fn(320, 180, |x, _| image::Rgba(if x / 4 % 2 == 0 { [0, 0, 0, 255] } else { [255; 4] }));
    let mut project = Project::new(save("stripes.png", stripes));
    let id = project.add_layer(save("blur.png", image::RgbaImage::new(320, 180)), 0.0, 1);
    let part = project.any_mut(id).unwrap();
    (part.crop, part.hides) = (Some([0.25, 0.25, 0.5, 0.5]), Some(Hides { soft: true, much: 0.08 }));
    part.reset_picture();
    let shown = super::render::frame(&project, 1.0).unwrap();
    let row = |y: u32, from: u32| (from..from + 16).map(|x| shown.get_pixel(x, y).0[0]).collect::<Vec<_>>();
    assert!(row(90, 150).iter().all(|v| (70..190).contains(v)), "{:?}", row(90, 150));
    assert!(row(10, 150).iter().any(|v| *v < 40) && row(10, 150).iter().any(|v| *v > 215));
}

#[test]
fn a_picture_can_be_pulled_to_both_sides() {
    let picture = || Media::picture("a.png".into(), "a".into(), 320, 180);
    let mut p = Project::new(Media { secs: 60.0, still: false, ..picture() });
    let id = p.add_layer(Media { path: "b.png".into(), ..picture() }, 20.0, 1);
    let shown = |p: &Project| p.layers.iter().find(|l| l.part.id == id).map(|l| (l.at, l.end())).unwrap();
    let start = p.any(id).unwrap().start;
    p.set_edge(id, true, start - 8.0);
    assert_eq!(shown(&p), (12.0, 25.0), "longer to the left");
    p.set_edge(id, true, start + 3.0);
    assert_eq!(shown(&p), (23.0, 25.0), "and shorter");
    p.set_edge(id, false, start + 30.0);
    assert_eq!(shown(&p), (23.0, 50.0));
    // One from an older project.
    let old = p.any_mut(id).unwrap();
    (old.start, old.end) = (0.0, 5.0);
    p.free_stills();
    p.free_stills();
    let part = p.any(id).unwrap();
    assert!(part.start > 100.0 && (part.len() - 5.0).abs() < 1e-9);
}

#[test]
fn a_drawing_can_be_there_for_a_single_frame() {
    let still = |name: &str| Media::picture(name.into(), name.into(), 320, 180);
    for fps in [30, 60, 144] {
        let mut p = Project::new(Media { secs: 60.0, still: false, fps, ..still("a") });
        let id = p.add_layer(still("b"), 2.0, 1);
        for t in [0.0, 1.0 / 3.0, 2.017, 7.7777, 33.333] {
            let head = p.show_in_one_frame(id, t);
            let seen: Vec<u32> = (0..60 * fps).filter(|n| !p.layers_at(f64::from(*n) / f64::from(fps)).is_empty()).collect();
            assert_eq!(seen, [(t * f64::from(fps)).round() as u32], "{fps} {t}");
            assert!(!p.layers_at(head).is_empty());
        }
        p.show_for(id, None);
        assert_eq!((p.layers[0].at, p.layers[0].end()), (0.0, 60.0));
        p.show_for(id, Some(3.0));
        assert!((p.layers[0].end() - 3.0).abs() < 1e-9);
    }
}

/// Pictures out of a real clip:
/// `REWARP_CLIP=<mp4> REWARP_DUMP_DIR=<folder> REWARP_AT=1,2.5 cargo test --release --lib frames_of_a_clip -- --ignored`
#[test]
#[ignore = "needs REWARP_CLIP and REWARP_DUMP_DIR"]
fn frames_of_a_clip() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let (clip, folder) = (var("REWARP_CLIP"), var("REWARP_DUMP_DIR"));
    let video = super::media::video(std::path::Path::new(&clip), "clip").unwrap();
    let project = Project::new(video);
    for at in var("REWARP_AT").split(',') {
        let picture = super::render::frame(&project, at.parse().unwrap()).unwrap();
        picture.save(std::path::Path::new(&folder).join(format!("frame_{at}.png"))).unwrap();
    }
}

#[test]
fn no_light_comes_from_what_was_cut_away() {
    let mut p = project();
    p.parts[0].blur = 1.0;
    let within = |p: &Project, i: usize| {
        let light = p.shutter(&p.parts[i], 60);
        (light.from, light.to)
    };
    let (start, end) = (p.parts[0].start, p.parts[0].end);
    assert_eq!(within(&p, 0), (start, end));
    p.parts[0].speed = 4.0;
    assert_eq!(within(&p, 0), (start, end));
    // Split and not changed, it goes on as if it was one.
    let (second, third) = (p.split(0.8).unwrap(), p.split(1.6).unwrap());
    assert_eq!([0, 1, 2].map(|i| within(&p, i)), [(start, end); 3]);
    // Where it goes on in another way it does not go on for the blur.
    let middle = (p.any(second).unwrap().start, p.any(second).unwrap().end);
    p.any_mut(third).unwrap().speed = 2.0;
    assert_eq!([0, 1, 2].map(|i| within(&p, i)), [(start, middle.1), (start, middle.1), (middle.1, end)]);
    p.any_mut(third).unwrap().speed = 4.0;
    p.parts.remove(1);
    assert_eq!([0, 1].map(|i| within(&p, i)), [(start, middle.0), (middle.1, end)]);
}

#[test]
fn the_shutter_is_open_for_up_to_four_pictures() {
    let mut p = project();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(p.shutter(&p.parts[0], 60).is_none(), "off at first");
    p.parts[0].blur = 0.5;
    assert!(near(p.shutter(&p.parts[0], 60).open, 2.0 / 60.0));
    // Sped up, more of the file goes by from one picture to the next.
    p.parts[0].speed = 4.0;
    assert!(near(p.shutter(&p.parts[0], 60).open, 8.0 / 60.0));
    // Slowed down it still reaches to the next picture there is.
    p.parts[0].speed = 0.25;
    assert!(near(p.shutter(&p.parts[0], 60).open, 2.0 / 60.0));
    assert!(near(p.shutter(&p.parts[0], 30).open, 2.0 / 60.0), "a fourth of two pictures is less than one");
    // With twice as many pictures it is as long, over twice as many of them.
    p.media[0].fps = 120;
    assert!(near(p.shutter(&p.parts[0], 120).open, 2.0 / 120.0));
    p.parts[0].speed = 1.0;
    assert!(near(p.shutter(&p.parts[0], 120).open, 2.0 / 60.0));
    p.media[0].fps = 60;
    // A change of it is heard of by the preview.
    let mut other = p.clone();
    other.parts[0].blur = 0.25;
    assert!(p.same_playback(&p.clone()) && !p.same_playback(&other));
    // Drafts of older versions have none.
    let mut old = serde_json::to_value(&p).unwrap();
    old["parts"][0].as_object_mut().unwrap().remove("blur").unwrap();
    let old: Project = serde_json::from_value(old).unwrap();
    assert_eq!(old.parts[0].blur, 0.0);
}
