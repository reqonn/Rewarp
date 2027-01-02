use super::*;
use egui::{Event, PointerButton, RawInput};
use image::Rgba;
use rewarp::photo::emoji;

const SCREEN: Vec2 = Vec2::new(1280.0, 800.0);

struct Run {
    ctx: egui::Context,
    state: RewarpUiState,
    time: f64,
}

impl Run {
    fn new(size: (u32, u32)) -> Self {
        let ctx = crate::ui::tests::context();
        let mut state = RewarpUiState::for_tests();
        let mut editor = PhotoEditor::with("C:\\nowhere\\Quake.png".into(), files::Files::new(&ctx));
        editor.take_file(RgbaImage::from_pixel(size.0, size.1, Rgba([90, 90, 90, 255])));
        state.photo = Some(Box::new(editor));
        let mut run = Self { ctx, state, time: 0.0 };
        run.frame(vec![]);
        run.frame(vec![]);
        run
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), time: Some(self.time), events, ..Default::default() };
        let (state, now) = (&mut self.state, self.time);
        let _ = self.ctx.run(input, |ctx| {
            render(ctx, state, now);
        });
    }

    fn editor(&mut self) -> &mut PhotoEditor {
        self.state.photo.as_mut().expect("still open")
    }

    /// From one point of the picture (0 to 1) to another.
    fn drag(&mut self, from: [f32; 2], to: [f32; 2]) {
        let place = self.place();
        let at = |p: [f32; 2]| place.min + place.size() * Vec2::new(p[0], p[1]);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![Event::PointerMoved(at(from))]);
        self.frame(vec![button(at(from), true)]);
        for n in 1..=4 {
            let k = n as f32 / 4.0;
            self.frame(vec![Event::PointerMoved(at([from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k]))]);
        }
        self.frame(vec![button(at(to), false)]);
        self.frame(vec![]);
    }

    /// Where the picture is on screen.
    fn place(&mut self) -> Rect {
        let e = self.editor();
        let all = Rect::from_min_size(Pos2::ZERO, SCREEN);
        let room = canvas::room(bars::places(Rect::from_min_max(Pos2::new(0.0, TOP_H), all.max)).stage);
        let (w, h) = e.h.now().size;
        let part = if e.tool == Tool::Crop { [0.0, 0.0, w as f32, h as f32] } else { e.h.now().visible() };
        canvas::Map::new(part, room, e.view, 1.0).rect
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
    }
}

#[test]
fn every_tool_draws_what_it_says_and_can_be_undone() {
    let mut run = Run::new((1600, 900));
    let kinds = [Kind::Pen, Kind::Marker, Kind::Arrow, Kind::Line, Kind::Box, Kind::Oval, Kind::Blur];
    for (n, kind) in kinds.into_iter().enumerate() {
        run.editor().choose(Tool::Draw(kind));
        run.drag([0.2, 0.2], [0.6, 0.6]);
        let marks = &run.editor().h.now().marks;
        assert_eq!((marks.len(), marks[n].kind), (n + 1, kind));
        let [l, t, r, b] = marks[n].area();
        assert!((l - 320.0).abs() < 6.0 && (t - 180.0).abs() < 6.0 && (r - 960.0).abs() < 6.0 && (b - 540.0).abs() < 6.0, "{kind:?} {:?}", [l, t, r, b]);
    }
    assert!(run.editor().is_changed());
    for left in (0..kinds.len()).rev() {
        run.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(run.editor().h.now().marks.len(), left);
    }
    assert!(!run.editor().is_changed());
}

#[test]
fn a_mark_is_moved_and_removed() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Line));
    run.drag([0.2, 0.5], [0.6, 0.5]);
    run.editor().choose(Tool::Move);
    run.drag([0.4, 0.5], [0.4, 0.7]);
    let y = run.editor().h.now().marks[0].points[0][1];
    assert!((y - 630.0).abs() < 6.0, "{y}");
    run.key(Key::Z, Modifiers::COMMAND);
    let y = run.editor().h.now().marks[0].points[0][1];
    assert!((y - 450.0).abs() < 6.0, "one step back: {y}");
    run.drag([0.4, 0.5], [0.4, 0.5]);
    assert!(run.editor().sel.is_some());
    run.key(Key::Delete, Modifiers::NONE);
    assert!(run.editor().h.now().marks.is_empty());
}

#[test]
fn text_is_typed_where_one_clicks() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Text));
    run.drag([0.5, 0.5], [0.5, 0.5]);
    run.frame(vec![]);
    // Letters that are also keys for tools.
    run.frame(vec![Event::Text("Cap".into())]);
    run.frame(vec![]);
    assert_eq!(run.editor().tool, Tool::Draw(Kind::Text));
    assert_eq!(run.editor().h.now().marks[0].text, "Cap");
    run.key(Key::Enter, Modifiers::NONE);
    assert!(run.editor().typing.is_none());
    run.key(Key::Z, Modifiers::COMMAND);
    assert!(run.editor().h.now().marks.is_empty(), "typing is one step");
    // Without words nothing stays.
    run.drag([0.3, 0.3], [0.3, 0.3]);
    run.editor().choose(Tool::Move);
    assert!(run.editor().h.now().marks.is_empty() && !run.editor().h.can_undo());
}

#[test]
fn cutting_and_turning() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Crop);
    run.drag([0.3, 0.3], [0.7, 0.6]);
    let area = run.editor().cut.area;
    assert!((area[0] - 480.0).abs() < 8.0 && (area[3] - 540.0).abs() < 8.0, "drawn in the middle: {area:?}");
    run.editor().choose(Tool::Crop);
    run.drag([0.0, 0.0], [0.25, 0.5]);
    run.key(Key::Enter, Modifiers::NONE);
    let crop = run.editor().h.now().crop.expect("cut");
    assert!((crop[0] - 400.0).abs() < 8.0 && (crop[1] - 450.0).abs() < 8.0 && crop[2..] == [1600.0, 900.0], "{crop:?}");
    assert_eq!(run.editor().tool, Tool::Move);
    run.editor().turn();
    run.frame(vec![]);
    assert_eq!(run.editor().h.now().size, (900, 1600));
    // What is drawn lands on what is seen.
    run.editor().choose(Tool::Draw(Kind::Box));
    run.drag([0.1, 0.1], [0.9, 0.9]);
    let (area, seen) = (run.editor().h.now().marks[0].area(), run.editor().h.now().visible());
    assert!(area[0] > seen[0] && area[1] > seen[1] && area[2] < seen[2] && area[3] < seen[3]);
}

#[test]
fn unsaved_changes_are_not_lost_by_accident() {
    let mut run = Run::new((1600, 900));
    run.drag([0.2, 0.2], [0.4, 0.4]);
    run.key(Key::Escape, Modifiers::NONE);
    assert!(run.editor().ask);
    // Without changes it closes at once.
    let mut run = Run::new((1600, 900));
    run.key(Key::Escape, Modifiers::NONE);
    assert!(run.state.photo.is_none());
}

#[test]
fn nothing_is_drawn_that_would_not_be_saved() {
    let mut run = Run::new((1600, 900));
    run.drag([0.2, 0.2], [0.4, 0.4]);
    run.editor().saving = true;
    let before = run.editor().h.now().clone();
    run.drag([0.5, 0.5], [0.7, 0.7]);
    run.key(Key::Z, Modifiers::COMMAND);
    run.key(Key::Escape, Modifiers::NONE);
    assert!(run.editor().h.now() == &before && !run.editor().ask);
    // It did not work: one can go on.
    run.editor().saving = false;
    run.frame(vec![]);
    run.drag([0.5, 0.5], [0.7, 0.7]);
    assert_eq!(run.editor().h.now().marks.len(), 2);
}

#[test]
fn sliders_and_thickness_agree() {
    for kind in [Kind::Pen, Kind::Marker, Kind::Text, Kind::Blur] {
        for level in [0.0, 0.3, 1.0] {
            for long in [200.0, 1920.0, 7680.0] {
                assert!((level_of(kind, width_of(kind, level, long), long) - level).abs() < 0.01);
            }
        }
    }
}

#[test]
fn a_copy_leaves_the_original_alone() {
    let dir = std::env::temp_dir().join(format!("rewarp-photo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Quake.png");
    RgbaImage::new(4, 4).save(&file).unwrap();
    let before = std::fs::read(&file).unwrap();
    let red = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
    let (one, two) = (files::write(&red, &file, true).unwrap(), files::write(&red, &file, true).unwrap());
    assert!(one != two && one != file);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(image::open(&one).unwrap().into_rgba8(), red);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "nothing unfinished is left");
    // Written over, it can still be taken back.
    assert_eq!(files::write(&red, &file, false).unwrap(), file);
    assert_eq!(image::open(&file).unwrap().into_rgba8(), red);
    assert_eq!(std::fs::read(rewarp::screenshot::original::place(&file)).unwrap(), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_was_drawn_is_there_in_the_same_frame() {
    let mut run = Run::new((1600, 900));
    run.drag([0.2, 0.2], [0.4, 0.4]);
    let e = run.editor();
    assert_eq!(e.drawn.as_ref(), Some(e.h.now()));
    assert!(e.shown == rewarp::photo::finish(e.h.now(), &e.base));
    // Also after the picture itself changed below it.
    e.flip();
    e.h.change(|p| p.look.light = 0.4);
    run.frame(vec![]);
    run.key(Key::Z, Modifiers::COMMAND);
    let e = run.editor();
    assert!(e.shown == rewarp::photo::finish(e.h.now(), &e.base));
}

#[test]
fn handles_pull_a_mark_into_shape() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Box));
    run.drag([0.2, 0.2], [0.4, 0.4]);
    // Its lower right corner, still with the same tool.
    run.drag([0.4, 0.4], [0.6, 0.7]);
    let marks = run.editor().h.now().marks.clone();
    assert_eq!(marks.len(), 1);
    let [l, t, r, b] = marks[0].area();
    assert!((l - 320.0).abs() < 6.0 && (t - 180.0).abs() < 6.0 && (r - 960.0).abs() < 8.0 && (b - 630.0).abs() < 8.0, "{:?}", [l, t, r, b]);
    run.key(Key::Z, Modifiers::COMMAND);
    assert!((run.editor().h.now().marks[0].area()[2] - 640.0).abs() < 6.0, "one step back");
}

#[test]
fn a_given_up_line_leaves_nothing_behind() {
    let mut run = Run::new((1600, 900));
    run.frame(vec![]);
    let e = run.editor();
    e.live = Some(e.next_mark(Kind::Pen, (0..20).map(|n| [n as f32 * 20.0, 300.0]).collect()));
    e.ink = Some(Ink::new((1600, 900)));
    e.follow_ink();
    assert!(!e.tail.is_empty());
    e.settle();
    run.frame(vec![]);
    let e = run.editor();
    assert!(e.ink.is_none() && e.h.now().marks.is_empty() && e.drawn.as_ref() == Some(e.h.now()));
}

#[test]
fn emojis_are_put_down_and_pulled_larger() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Text));
    let ctx = run.ctx.clone();
    run.editor().take_emoji(&ctx, emoji::ALL[0]);
    run.frame(vec![]);
    let mark = run.editor().h.now().marks[0].clone();
    assert_eq!(mark.text, emoji::ALL[0]);
    // Its lower right corner.
    let half = mark.width / 2.0;
    run.drag([0.5 + half / 1600.0, 0.5 + half / 900.0], [0.5 + half / 800.0, 0.5 + half / 450.0]);
    let now = run.editor().h.now().marks.clone();
    assert_eq!(now.len(), 1);
    assert!((now[0].width / mark.width - 1.5).abs() < 0.1, "{} {}", now[0].width, mark.width);
}

#[test]
fn emojis_go_into_the_text_or_stand_alone() {
    let mut run = Run::new((1600, 900));
    let ctx = run.ctx.clone();
    run.editor().choose(Tool::Draw(Kind::Text));
    run.drag([0.5, 0.3], [0.5, 0.3]);
    run.frame(vec![]);
    run.frame(vec![Event::Text("gg".into())]);
    run.editor().take_emoji(&ctx, "🔥");
    run.frame(vec![]);
    run.frame(vec![]);
    run.frame(vec![Event::Text("!".into())]);
    let marks = run.editor().h.now().marks.clone();
    assert_eq!((marks.len(), marks[0].text.as_str()), (1, "gg🔥!"), "one goes on typing behind it");
    run.key(Key::Enter, Modifiers::NONE);
    // By itself, and a second one beside it.
    run.editor().sel = None;
    run.editor().take_emoji(&ctx, "👀");
    run.editor().take_emoji(&ctx, "👀");
    run.frame(vec![]);
    let marks = run.editor().h.now().marks.clone();
    assert_eq!((marks.len(), marks[1].points[0]), (3, [800.0, 450.0]));
    assert!(marks[2].points[0][0] > 800.0);
    // A click elsewhere lets go of it, and only the next one begins a text.
    run.drag([0.1, 0.9], [0.1, 0.9]);
    assert!(run.editor().sel.is_none() && run.editor().typing.is_none());
    // It is moved with the tool for text.
    run.drag([0.5, 0.5], [0.3, 0.7]);
    let at = run.editor().h.now().marks[1].points[0];
    assert!((at[0] - 480.0).abs() < 6.0 && (at[1] - 630.0).abs() < 6.0, "{at:?}");
    let e = run.editor();
    assert!(e.shown == photo::finish(e.h.now(), &e.base));
}

#[test]
fn what_is_pulled_is_stretched_and_not_drawn_at_every_step() {
    for (kind, words) in [(Kind::Text, "What a game 🔥"), (Kind::Emoji, "🔥"), (Kind::Number, "")] {
        let mut run = Run::new((1600, 900));
        let e = run.editor();
        let mark = Mark { width: 80.0, text: words.into(), ..e.new_mark(kind, vec![[600.0, 400.0]]) };
        e.sel = Some(mark.id);
        e.tool = Tool::Move;
        e.h.change(|p| p.add(mark));
        run.frame(vec![]);
        let widen = |run: &mut Run, width: f32| {
            run.editor().tuning.get_or_insert_with(|| Photo::new((1600, 900)));
            let id = run.editor().sel.unwrap();
            run.editor().h.adjust(|p| p.mark(id).unwrap().resize(width));
            let now = run.time + 0.05;
            run.time = now;
            let button = Event::PointerButton { pos: Pos2::new(2.0, 700.0), button: PointerButton::Middle, pressed: true, modifiers: Modifiers::NONE };
            run.frame(vec![button]);
            run.editor().over.as_ref().map(|o| o.width_drawn()).expect("in hand")
        };
        assert_eq!(widen(&mut run, 82.0), 82.0);
        assert_eq!(widen(&mut run, 90.0), 82.0, "{kind:?} only stretched");
        assert_eq!(widen(&mut run, 110.0), 82.0);
        assert_eq!(widen(&mut run, 170.0), 170.0, "{kind:?} clear again");
    }
}

#[test]
fn numbers_erasing_and_copies() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Number));
    for x in [0.2, 0.5, 0.8] {
        run.drag([x, 0.5], [x, 0.5]);
    }
    let numbers: Vec<u32> = run.editor().h.now().marks.iter().map(|m| m.number).collect();
    assert_eq!(numbers, [1, 2, 3]);
    run.key(Key::D, Modifiers::COMMAND);
    assert_eq!(run.editor().h.now().marks.len(), 4);
    run.key(Key::Z, Modifiers::COMMAND);
    run.editor().choose(Tool::Erase);
    run.editor().eraser.whole = true;
    run.drag([0.1, 0.5], [0.6, 0.5]);
    assert_eq!(run.editor().h.now().marks.len(), 1, "only the last is left");
    run.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(run.editor().h.now().marks.len(), 3, "erasing is one step");
}

#[test]
fn the_wheel_zooms_at_the_pointer_and_dragging_moves() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Move);
    run.frame(vec![]);
    let before = run.place();
    let at = before.min + before.size() * 0.25;
    run.frame(vec![Event::PointerMoved(at)]);
    let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, 4.0), modifiers: Modifiers::NONE };
    run.frame(vec![wheel]);
    (0..20).for_each(|_| run.frame(vec![]));
    let after = run.place();
    assert!(after.width() > before.width() * 1.2);
    let same = after.min + after.size() * 0.25;
    // Up and down there is still room, so there it stays in the middle.
    assert!((same.x - at.x).abs() < 3.0, "{same:?} {at:?}");
    run.drag([0.25, 0.25], [0.35, 0.25]);
    assert!(run.place().left() > after.left() + 20.0);
    // To real size and back.
    run.key(Key::Num1, Modifiers::COMMAND);
    assert!((run.editor().view.percent() - 1.0).abs() < 0.01);
    run.key(Key::Num0, Modifiers::COMMAND);
    assert!(run.place().center().distance(before.center()) < 1.5);
}

#[test]
fn a_colour_is_taken_from_the_picture() {
    let mut run = Run::new((1600, 900));
    run.editor().picking = true;
    run.drag([0.5, 0.5], [0.5, 0.5]);
    assert_eq!(run.editor().color, [90, 90, 90]);
    assert!(!run.editor().picking && run.editor().h.now().marks.is_empty());
}

#[test]
fn a_slider_that_is_pulled_over_the_picture_leaves_it_alone() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Look);
    run.frame(vec![]);
    let before = run.place();
    // The first slider, then far to the left, over the picture.
    let panel = bars::places(Rect::from_min_max(Pos2::new(0.0, TOP_H), Pos2::ZERO + SCREEN)).panel;
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let from = (0..40).map(|n| Pos2::new(panel.center().x + 20.0, panel.top() + 40.0 + n as f32 * 4.0)).find(|p| {
        run.frame(vec![Event::PointerMoved(*p)]);
        run.frame(vec![button(*p, true)]);
        run.frame(vec![button(*p, false)]);
        !run.editor().h.now().look.is_plain()
    });
    let from = from.expect("a slider");
    run.frame(vec![button(from, true)]);
    for n in 1..=8 {
        run.frame(vec![Event::PointerMoved(from - Vec2::new(n as f32 * 80.0, 0.0))]);
    }
    assert!(run.editor().preview.is_some(), "only a small one follows");
    run.frame(vec![button(from - Vec2::new(640.0, 0.0), false)]);
    run.frame(vec![]);
    assert_eq!(run.place(), before);
    let e = run.editor();
    assert!(e.preview.is_none() && e.shown == rewarp::photo::finish(e.h.now(), &e.base));
}

#[test]
fn every_tool_keeps_its_own_style() {
    let mut run = Run::new((1600, 900));
    let e = run.editor();
    e.style_mut(Kind::Line).dashed = true;
    e.style_mut(Kind::Line).thick = 0.9;
    let made = |e: &PhotoEditor, kind| e.next_mark(kind, vec![[0.0; 2]]);
    assert!(made(e, Kind::Line).dashed);
    for kind in [Kind::Pen, Kind::Marker, Kind::Arrow, Kind::Box] {
        assert!(!made(e, kind).dashed && made(e, kind).width < made(e, Kind::Line).width, "{kind:?}");
    }
    assert_eq!((made(e, Kind::Pen).color, made(e, Kind::Marker).color), ([255; 3], colors::YELLOW));
    e.choose(Tool::Draw(Kind::Marker));
    e.take_color([1, 2, 3]);
    assert_eq!((made(e, Kind::Pen).color, made(e, Kind::Marker).color), ([255; 3], [1, 2, 3]));
}

#[test]
fn pictures_are_laid_on_top_and_moved() {
    let mut run = Run::new((1600, 900));
    run.editor().add_image(RgbaImage::from_pixel(400, 200, Rgba([200, 0, 0, 255])), None);
    run.frame(vec![]);
    assert_eq!(run.editor().h.now().marks[0].bounds((1600, 900)), [600.0, 350.0, 1000.0, 550.0]);
    // With its own tool still in hand.
    run.drag([0.5, 0.5], [0.25, 0.5]);
    let [l, _, r, _] = run.editor().h.now().marks[0].bounds((1600, 900));
    assert!((l - 200.0).abs() < 6.0 && (r - 600.0).abs() < 6.0, "{l} {r}");
    // Larger by a corner, with the other one where it was.
    let [_, _, _, b] = run.editor().h.now().marks[0].bounds((1600, 900));
    run.drag([r / 1600.0, b / 900.0], [(r + 200.0) / 1600.0, (b + 100.0) / 900.0]);
    let after = run.editor().h.now().marks[0].bounds((1600, 900));
    assert!((after[0] - l).abs() < 2.0 && (after[2] - r - 200.0).abs() < 8.0, "{after:?}");
    let e = run.editor();
    assert!(e.shown == rewarp::photo::finish(e.h.now(), &e.base));
    run.key(Key::Z, Modifiers::COMMAND);
    run.key(Key::Z, Modifiers::COMMAND);
    run.key(Key::Z, Modifiers::COMMAND);
    assert!(!run.editor().is_changed());
}

#[test]
fn what_is_moved_is_out_of_the_picture_until_it_is_let_go() {
    let mut run = Run::new((1600, 900));
    let e = run.editor();
    let line = |y: f32| vec![[200.0, y], [1400.0, y]];
    let (one, two) = (e.new_mark(Kind::Line, line(300.0)), e.new_mark(Kind::Line, line(600.0)));
    e.h.change(|p| p.marks.extend([one.clone(), two]));
    e.choose(Tool::Move);
    run.frame(vec![]);
    let place = run.place();
    let at = |y: f32| place.min + place.size() * Vec2::new(0.5, y);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    run.frame(vec![Event::PointerMoved(at(300.0 / 900.0))]);
    run.frame(vec![button(at(300.0 / 900.0), true)]);
    run.frame(vec![Event::PointerMoved(at(0.5))]);
    let e = run.editor();
    assert_eq!(e.held().map(|m| m.id), Some(one.id));
    assert!(e.drawn.as_ref().unwrap().marks.is_empty(), "the one above it is laid over it");
    let drawings = e.drawings;
    for n in 0..5 {
        run.frame(vec![Event::PointerMoved(at(0.5 + n as f32 * 0.02))]);
    }
    assert_eq!(run.editor().drawings, drawings, "nothing is drawn anew on the way");
    run.frame(vec![button(at(0.58), false)]);
    let e = run.editor();
    assert!(e.held().is_none() && e.shown == rewarp::photo::finish(e.h.now(), &e.base));
}

#[test]
fn the_picture_stays_in_the_middle_until_one_looks_closer() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Move);
    let before = run.place();
    run.drag([0.5, 0.5], [0.9, 0.7]);
    assert_eq!(run.place(), before);
}

#[test]
fn what_is_drawn_lands_on_the_chosen_layer() {
    let mut run = Run::new((1600, 900));
    let order = |run: &mut Run| run.editor().h.now().marks.iter().map(|m| (m.sheet, m.kind)).collect::<Vec<_>>();
    run.editor().choose(Tool::Draw(Kind::Pen));
    run.drag([0.2, 0.2], [0.6, 0.6]);
    run.editor().add_sheet();
    assert_eq!(run.editor().sheet(), 2);
    assert!(run.editor().h.now().sheets.len() == 2);
    run.editor().choose(Tool::Draw(Kind::Marker));
    run.drag([0.2, 0.6], [0.6, 0.2]);
    // Below again: over the first line, under what is on the other layer.
    run.editor().sheet = 1;
    for kind in [Kind::Pen, Kind::Box, Kind::Number] {
        run.editor().choose(Tool::Draw(kind));
        run.drag([0.3, 0.2], [0.4, 0.7]);
        run.frame(vec![]);
        let e = run.editor();
        assert!(e.above.is_none(), "{kind:?}");
        let done = photo::finish(e.h.now(), &e.base);
        let other = e.shown.enumerate_pixels().zip(done.pixels()).filter(|((_, _, a), b)| (0..4).any(|c| a.0[c].abs_diff(b.0[c]) > 2)).map(|((x, y, a), b)| (x, y, a.0, b.0)).collect::<Vec<_>>();
        assert!(other.is_empty(), "{kind:?} {} {:?}", other.len(), &other[..other.len().min(5)]);
        assert_eq!(e.sheet(), 1);
    }
    assert_eq!(order(&mut run), [(1, Kind::Pen), (1, Kind::Pen), (1, Kind::Box), (1, Kind::Number), (2, Kind::Marker)]);
    // A layer that is hidden is neither seen nor taken in hand.
    run.editor().settle();
    run.editor().sel = None;
    run.editor().h.change(|p| p.sheets[0].hidden = true);
    run.frame(vec![]);
    let e = run.editor();
    assert_eq!((e.drawn.as_ref().unwrap().marks.len(), e.shown.get_pixel(320, 180).0), (1, [90, 90, 90, 255]));
    assert!(e.h.now().mark_at([320.0, 180.0], 5.0).is_none());
}

#[test]
fn layers_are_chosen_moved_and_removed() {
    let mut run = Run::new((1600, 900));
    let e = run.editor();
    for sheet in 1..=3 {
        if sheet > 1 {
            e.add_sheet();
        }
        let mark = e.new_mark(Kind::Line, vec![[100.0, 100.0], [500.0, 400.0]]);
        e.h.change(|p| p.add(mark));
    }
    run.frame(vec![]);
    let list = bars::places(Rect::from_min_max(Pos2::new(0.0, TOP_H), Pos2::ZERO + SCREEN)).layers.expect("room for them");
    let order = |run: &mut Run| run.editor().h.now().marks.iter().map(|m| m.sheet).collect::<Vec<_>>();
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    run.editor().sheet = 1;
    // Where the topmost one is.
    let first = (30..90).map(|y| list.min + Vec2::new(130.0, y as f32)).find(|p| {
        run.frame(vec![Event::PointerMoved(*p)]);
        run.frame(vec![button(*p, true)]);
        run.frame(vec![button(*p, false)]);
        run.editor().sheet() == 3
    });
    let first = first.expect("a row");
    assert_eq!(run.editor().tool, Tool::Draw(Kind::Pen), "one goes on drawing");
    // Down below all others.
    run.frame(vec![button(first, true)]);
    for n in 1..=8 {
        run.frame(vec![Event::PointerMoved(first + Vec2::new(0.0, n as f32 * 17.0))]);
    }
    run.frame(vec![button(first + Vec2::new(0.0, 136.0), false)]);
    assert_eq!(order(&mut run), [3, 1, 2]);
    // A double click names it; what is typed is no shortcut for a tool.
    for _ in 0..12 {
        run.frame(vec![]);
    }
    for pressed in [true, false, true, false] {
        run.frame(vec![button(first, pressed)]);
    }
    run.frame(vec![]);
    run.frame(vec![Event::Text("Top".into())]);
    run.key(Key::T, Modifiers::NONE);
    run.key(Key::Enter, Modifiers::NONE);
    let e = run.editor();
    assert_eq!((layers::name(e.h.now(), 2), e.tool), ("Top".to_owned(), Tool::Draw(Kind::Pen)));
    let e = run.editor();
    assert!(e.shown == photo::finish(e.h.now(), &e.base));
    // The bin at the end of the topmost row.
    let bin = Pos2::new(list.right() - 26.0, first.y + 14.0);
    run.frame(vec![Event::PointerMoved(bin)]);
    run.frame(vec![]);
    run.frame(vec![button(bin, true)]);
    run.frame(vec![button(bin, false)]);
    assert_eq!(order(&mut run), [3, 1]);
    // An empty one more is nothing to save.
    let before = run.editor().h.now().clone();
    run.editor().add_sheet();
    assert!(run.editor().h.now().looks_like(&before));
}

#[test]
fn the_eraser_only_takes_what_it_goes_over() {
    let mut run = Run::new((1600, 900));
    run.editor().choose(Tool::Draw(Kind::Line));
    run.drag([0.1, 0.5], [0.9, 0.5]);
    run.editor().add_sheet();
    run.editor().choose(Tool::Draw(Kind::Line));
    run.drag([0.1, 0.6], [0.9, 0.6]);
    run.editor().sheet = 1;
    run.editor().choose(Tool::Erase);
    let red = |run: &mut Run, x: u32, y: u32| run.editor().shown.get_pixel(x, y).0 != [90, 90, 90, 255];
    run.drag([0.5, 0.4], [0.5, 0.7]);
    let e = run.editor();
    assert!(e.rubber.is_none() && e.shown == photo::finish(e.h.now(), &e.base));
    assert!(!red(&mut run, 800, 450) && red(&mut run, 400, 450) && red(&mut run, 1200, 450));
    assert!(red(&mut run, 800, 540), "another layer is left alone");
    // Moved, the gap goes along.
    run.editor().choose(Tool::Move);
    run.drag([0.3, 0.5], [0.3, 0.3]);
    assert!(!red(&mut run, 800, 270) && red(&mut run, 400, 270));
    run.key(Key::Z, Modifiers::COMMAND);
    run.key(Key::Z, Modifiers::COMMAND);
    assert!(red(&mut run, 800, 450), "one stroke is one step");
    // All of it rubbed out is all of it gone.
    run.editor().choose(Tool::Erase);
    run.drag([0.05, 0.5], [0.95, 0.5]);
    assert_eq!(run.editor().h.now().marks.len(), 1);
    // Where nothing is, nothing happens.
    let before = run.editor().h.now().clone();
    run.drag([0.2, 0.1], [0.3, 0.1]);
    assert!(run.editor().h.now() == &before);
    let e = run.editor();
    assert!(e.shown == photo::finish(e.h.now(), &e.base));
}

#[test]
fn the_zoom_bar_does_not_draw() {
    let mut run = Run::new((1600, 900));
    let stage = bars::places(Rect::from_min_max(Pos2::new(0.0, TOP_H), Pos2::ZERO + SCREEN)).stage;
    let plus = zoom::place(stage).right_center() - Vec2::new(18.0, 0.0);
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let before = run.editor().view.percent();
    run.frame(vec![Event::PointerMoved(plus)]);
    run.frame(vec![button(plus, true)]);
    run.frame(vec![button(plus, false)]);
    run.frame(vec![]);
    let e = run.editor();
    assert!(e.view.percent() > before * 1.2 && e.h.now().marks.is_empty() && e.live.is_none());
}

/// How long one picture of the window takes while something is pulled larger.
#[test]
#[ignore = "measures"]
fn how_long_pulling_takes() {
    let ms = |from: std::time::Instant| from.elapsed().as_secs_f64() * 1000.0;
    for size in [(1920, 1080), (3840, 2160)] {
        for kind in [Kind::Emoji, Kind::Text, Kind::Number, Kind::Box, Kind::Blur] {
            let mut run = Run::new(size);
            let e = run.editor();
            let (w, h) = (size.0 as f32, size.1 as f32);
            let points = if kind.has_two_points() { vec![[w * 0.3, h * 0.3], [w * 0.5, h * 0.5]] } else { vec![[w * 0.5, h * 0.5]] };
            let mut mark = e.new_mark(kind, points);
            if !kind.has_two_points() {
                mark.width = w * if kind == Kind::Text { 0.05 } else { 0.1 };
            }
            if kind == Kind::Text {
                mark.text = "What a game".into();
            }
            e.choose(if kind == Kind::Emoji { Tool::Move } else { Tool::Draw(kind) });
            if kind == Kind::Emoji {
                mark.text = "🔥".into();
            }
            e.sel = Some(mark.id);
            let [_, _, r, b] = mark.bounds(size);
            e.h.change(|p| p.add(mark));
            run.frame(vec![]);
            let place = run.place();
            let at = |k: f32| place.min + Vec2::new(r + k * w * 0.25, b + k * h * 0.25) * place.width() / w;
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            run.frame(vec![Event::PointerMoved(at(0.0))]);
            run.frame(vec![button(at(0.0), true)]);
            let mut all: Vec<f64> = (1..=60)
                .map(|n| {
                    let from = std::time::Instant::now();
                    run.frame(vec![Event::PointerMoved(at(n as f32 / 60.0))]);
                    ms(from)
                })
                .collect();
            let from = std::time::Instant::now();
            run.frame(vec![button(at(1.0), false)]);
            let end = ms(from);
            all.sort_by(f64::total_cmp);
            println!("{size:?} {kind:?}: middle {:.1} ms, worst {:.1} ms, letting go {end:.1} ms", all[30], all[59]);
        }
    }
    let from = std::time::Instant::now();
    for name in emoji::ALL {
        emoji::picture(name, 28).unwrap();
    }
    println!("all emojis {:.1} ms", ms(from));
    let mut run = Run::new((1920, 1080));
    let from = std::time::Instant::now();
    run.frame(vec![]);
    println!("a frame at rest {:.1} ms", ms(from));
}

/// How long it takes until a picture is there.
#[test]
#[ignore = "measures"]
fn how_long_opening_takes() {
    let dir = std::env::temp_dir().join(format!("rewarp-photo-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let file = dir.join("Quake.png");
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7 ^ y * 3) as u8, (x / 5 + y) as u8, (x * y / 900) as u8, 255])).save(&file).unwrap();
        let from = std::time::Instant::now();
        let mut run = Run::new((8, 8));
        println!("({w}, {h}) window {:.1}", from.elapsed().as_secs_f64() * 1000.0);
        let from = std::time::Instant::now();
        let ctx = run.ctx.clone();
        run.state.photo = Some(Box::new(PhotoEditor::open_file(&ctx, file.clone())));
        while run.state.photo.as_ref().is_some_and(|e| e.file.is_none()) {
            let one = std::time::Instant::now();
            run.frame(vec![]);
            let took = one.elapsed().as_secs_f64() * 1000.0;
            if took > 5.0 {
                println!("  one frame {took:.1}");
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        println!("({w}, {h}) there after {:.1} ms", from.elapsed().as_secs_f64() * 1000.0);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A large picture with twenty layers and something of everything on them.
fn full(size: (u32, u32)) -> Run {
    let mut run = Run::new(size);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let e = run.editor();
    let kinds = [Kind::Text, Kind::Emoji, Kind::Pen, Kind::Box, Kind::Arrow, Kind::Number, Kind::Marker, Kind::Oval, Kind::Image, Kind::Line];
    let piece = photo::Piece::new(RgbaImage::from_fn(1200, 800, |x, y| Rgba([x as u8, y as u8, 120, 255])));
    let mut marks = Vec::new();
    for n in 0..200_usize {
        let kind = kinds[n % kinds.len()];
        let at = [w * (0.08 + 0.84 * ((n * 37 % 100) as f32 / 100.0)), h * (0.08 + 0.84 * ((n * 61 % 100) as f32 / 100.0))];
        let far = |x: f32, y: f32| [at[0] + w * x, at[1] + h * y];
        let points = match kind {
            Kind::Pen | Kind::Marker => (0..60).map(|k| k as f32 / 60.0).map(|k| far(0.2 * k, 0.08 * (k * 9.0).sin())).collect(),
            _ if kind.has_two_points() => vec![at, far(0.14, 0.12)],
            _ => vec![at],
        };
        let mut mark = e.new_mark(kind, points);
        mark.sheet = 1 + (n / 10) as u32;
        match kind {
            Kind::Text => mark.text = format!("What a game {n} 🔥"),
            Kind::Emoji => mark.text = emoji::ALL[n % emoji::ALL.len()].into(),
            Kind::Image => (mark.piece, mark.width) = (Some(piece.clone()), w * 0.15),
            _ => {}
        }
        marks.push(mark);
    }
    e.h.change(|p| {
        for n in 1..20 {
            p.new_sheet(n);
        }
        marks.into_iter().for_each(|m| p.add(m));
    });
    run.frame(vec![]);
    run.frame(vec![]);
    run
}

/// How long everything takes when there is a lot on the picture.
#[test]
#[ignore = "measures"]
fn how_long_a_full_picture_takes() {
    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for size in [(1920, 1080), (3840, 2160)] {
        let from = std::time::Instant::now();
        let mut run = full(size);
        println!("{size:?} opened in {:.0} ms", from.elapsed().as_secs_f64() * 1000.0);
        let timed = |name: &str, run: &mut Run, steps: Vec<Vec<Event>>| {
            let mut all: Vec<f64> = Vec::new();
            for events in steps {
                let from = std::time::Instant::now();
                run.frame(events);
                all.push(from.elapsed().as_secs_f64() * 1000.0);
            }
            let (first, last) = (all[1], all[all.len() - 1]);
            let mut way = all[2..all.len() - 1].to_vec();
            way.sort_by(f64::total_cmp);
            println!("{size:?} {name}: begin {first:.1}, each {:.2}, worst {:.1}, end {last:.1} ms", way[way.len() / 2], way[way.len() - 1]);
        };
        let place = run.place();
        let drag = |a: Pos2, b: Pos2| {
            let mut out = vec![vec![Event::PointerMoved(a)], vec![button(a, true)]];
            out.extend((1..=30).map(|n| vec![Event::PointerMoved(a + (b - a) * (n as f32 / 30.0))]));
            out.push(vec![button(b, false)]);
            out
        };
        let on_screen = |p: Point| place.min + Vec2::new(p[0], p[1]) * (place.width() / size.0 as f32);
        // One far below, one in the middle and the topmost.
        for (name, n) in [("lowest", 5_usize), ("middle", 100), ("top", 191)] {
            for pull in [false, true] {
                let mark = run.editor().h.now().marks[n].clone();
                run.editor().choose(Tool::Move);
                run.editor().sel = Some(mark.id);
                run.frame(vec![]);
                let b = mark.bounds(size);
                let what = format!("{name} {:?} {}", mark.kind, if pull { "resized" } else { "moved" });
                if pull {
                    let a = on_screen([b[2], b[3]]);
                    timed(&what, &mut run, drag(a, a + Vec2::new(60.0, 60.0)));
                } else {
                    // Held by hand: another one may lie over it.
                    let before = run.editor().h.now().clone();
                    run.editor().tuning = Some(before);
                    let id = mark.id;
                    let mut all = Vec::new();
                    for _ in 0..20 {
                        run.editor().h.adjust(|p| p.mark(id).unwrap().shift([3.0, 2.0]));
                        let from = std::time::Instant::now();
                        run.frame(vec![button(Pos2::new(2.0, 790.0), true)]);
                        all.push(from.elapsed().as_secs_f64() * 1000.0);
                    }
                    let from = std::time::Instant::now();
                    run.frame(vec![button(Pos2::new(2.0, 790.0), false)]);
                    let end = from.elapsed().as_secs_f64() * 1000.0;
                    println!("{size:?} {what}: begin {:.1}, each {:.2}, end {end:.1} ms", all[0], all[10]);
                }
            }
        }
        for (kind, name) in [(Kind::Pen, "pen"), (Kind::Box, "box")] {
            run.editor().choose(Tool::Draw(kind));
            run.editor().sheet = 3;
            timed(name, &mut run, drag(on_screen([size.0 as f32 * 0.1, size.1 as f32 * 0.1]), on_screen([size.0 as f32 * 0.8, size.1 as f32 * 0.7])));
        }
        run.editor().choose(Tool::Erase);
        run.editor().sheet = 3;
        timed("eraser", &mut run, drag(on_screen([size.0 as f32 * 0.1, size.1 as f32 * 0.4]), on_screen([size.0 as f32 * 0.8, size.1 as f32 * 0.4])));
        let once = |name: &str, run: &mut Run, how: &mut dyn FnMut(&mut PhotoEditor)| {
            how(run.editor());
            let from = std::time::Instant::now();
            run.frame(vec![]);
            println!("{size:?} {name}: {:.1} ms", from.elapsed().as_secs_f64() * 1000.0);
        };
        once("layer hidden", &mut run, &mut |e| e.h.change(|p| p.sheets[4].hidden = true));
        once("undo", &mut run, &mut |e| e.step(true));
        once("layer moved", &mut run, &mut |e| e.h.change(|p| p.move_sheet(5, 15)));
        once("turned", &mut run, &mut |e| e.turn());
        let e = run.editor();
        let (now, part) = (e.h.now().clone(), [0, 0, e.base.width(), e.base.height()]);
        let step = |name: &str, job: &mut dyn FnMut()| {
            let from = std::time::Instant::now();
            job();
            println!("{size:?}   {name}: {:.1} ms", from.elapsed().as_secs_f64() * 1000.0);
        };
        step("all drawn", &mut || drop(photo::draw_part(&now, &e.base, part)));
        step("cut", &mut || drop(photo::cut(&e.base, part)));
        step("for the card", &mut || drop(pixels(&e.shown)));
        once("at rest", &mut run, &mut |_| {});
    }
}

/// Clicks on the x, which is at the same place in every window. What the window
/// is told in return comes with the next frame, as from Windows. `None`: it was
/// not told to close.
fn after_the_x(run: &mut Run, mut draw: impl FnMut(&egui::Context, &mut RewarpUiState)) -> Option<Vec<egui::ViewportCommand>> {
    let x = Pos2::new(SCREEN.x - 26.0, TOP_H / 2.0);
    let button = |pressed| Event::PointerButton { pos: x, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let mut told = Vec::new();
    for events in [vec![], vec![Event::PointerMoved(x)], vec![button(true)], vec![button(false)], vec![]] {
        run.time += 0.05;
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), time: Some(run.time), events, ..Default::default() };
        let closes = told.contains(&egui::ViewportCommand::Close);
        let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        window.events.extend(closes.then_some(egui::ViewportEvent::Close));
        let output = run.ctx.run(input, |ctx| draw(ctx, &mut run.state));
        told = output.viewport_output.values().flat_map(|v| v.commands.clone()).collect();
        if closes {
            return Some(told);
        }
    }
    None
}

#[test]
fn the_x_closes_the_photo_window_while_replay_is_on() {
    let mut run = Run::new((1600, 900));
    run.state.link.up = true;
    run.state.snapshot.capture.wanted = true;
    let told = after_the_x(&mut run, crate::ui::render_photo_window).expect("the x does something");
    assert!(!told.contains(&egui::ViewportCommand::CancelClose));
    assert!(!run.state.frame.close_notice, "nothing shows it in this window");

    // What was drawn is not lost.
    run.editor().choose(Tool::Draw(Kind::Line));
    run.drag([0.2, 0.5], [0.6, 0.5]);
    let told = after_the_x(&mut run, crate::ui::render_photo_window).expect("the x does something");
    assert!(told.contains(&egui::ViewportCommand::CancelClose) && run.editor().ask);
}

#[test]
fn the_x_of_the_app_still_says_that_replay_goes_on() {
    let mut run = Run::new((1600, 900));
    run.state.photo = None;
    run.state.link.up = true;
    run.state.snapshot.capture.wanted = true;
    after_the_x(&mut run, crate::ui::draw_window);
    assert!(run.state.frame.close_notice);
}
