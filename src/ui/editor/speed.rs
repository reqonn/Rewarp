//! How long the editor takes for one picture of the window when a lot is on the
//! timeline: `cargo test --release --bin rewarp a_full_timeline -- --ignored --nocapture`

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use rewarp::editor::{Hides, Media, Project};

use super::*;

struct Run {
    ctx: egui::Context,
    state: RewarpUiState,
    time: f64,
}

impl Run {
    fn frame(&mut self, events: Vec<Event>) -> f64 {
        self.time += 0.016;
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1040.0));
        let input = RawInput { screen_rect: Some(screen), time: Some(self.time), events, ..Default::default() };
        let (state, now) = (&mut self.state, self.time);
        let from = std::time::Instant::now();
        let out = self.ctx.run(input, |ctx| {
            render(ctx, state, now);
        });
        let shapes = self.ctx.tessellate(out.shapes, 1.0);
        std::hint::black_box(shapes);
        from.elapsed().as_secs_f64() * 1000.0
    }

    fn e(&mut self) -> &mut Editor {
        self.state.editor.as_mut().expect("open")
    }

    /// Changes something at every step while the mouse is held.
    fn held(&mut self, name: &str, mut step: impl FnMut(&mut Editor, usize)) {
        let button = |pressed| Event::PointerButton { pos: Pos2::new(3.0, 3.0), button: PointerButton::Middle, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![button(true)]);
        let mut all: Vec<f64> = (0..60)
            .map(|n| {
                step(self.e(), n);
                self.frame(vec![])
            })
            .collect();
        let end = self.frame(vec![button(false)]).max(self.frame(vec![]));
        let first = all[0];
        all.sort_by(f64::total_cmp);
        println!("{name}: begin {first:.1}, each {:.2}, 95% {:.2}, worst {:.1}, end {end:.1} ms", all[30], all[57], all[59]);
    }
}

fn full(dir: &std::path::Path) -> Run {
    std::fs::create_dir_all(dir).unwrap();
    let stills: Vec<Media> = (0..10_u32)
        .map(|n| {
            let file = dir.join(format!("{n}.png"));
            image::RgbaImage::from_fn(1920, 1080, |x, y| image::Rgba([(x / 8 + n * 20) as u8, (y / 5) as u8, 120, 255])).save(&file).unwrap();
            Media::picture(file.to_string_lossy().into_owned(), format!("Picture {n}"), 1920, 1080)
        })
        .collect();
    let mut p = Project::new(stills[0].clone());
    for n in 1..100 {
        p.add_media(stills[n % 10].clone(), n);
    }
    for lane in 1..=10 {
        for n in 0..40 {
            let id = p.add_layer(stills[(n + lane) % 10].clone(), n as f64 * 6.0, lane);
            let part = p.any_mut(id).unwrap();
            (part.zoom, part.pos) = (0.3, (0.1 + lane as f32 * 0.08, 0.2 + lane as f32 * 0.06));
            if lane == 10 {
                part.hides = Some(Hides { soft: true, much: 0.02 });
            }
        }
    }
    for n in 0..60 {
        let id = p.add_title(&format!("What a round {n} 🔥"), n as f64 * 0.1);
        let t = p.titles.iter_mut().find(|t| t.id == id).unwrap();
        (t.secs, t.pos) = (30.0, (0.2 + (n % 7) as f32 * 0.1, 0.1 + (n % 11) as f32 * 0.07));
        t.size = 0.1;
    }
    for n in 0..60 {
        p.add_music(dir.join("none.mp3").to_string_lossy().into_owned(), format!("Sound {n}"), 20.0, n as f64 * 5.0);
    }
    let ctx = crate::ui::tests::context();
    let mut state = RewarpUiState::for_tests();
    let clip = stand_in(&stills[0]);
    let mut e = Editor::open(&ctx, "speed-test".into(), &clip, "Test".into(), p, None);
    e.preview.seek(8.0);
    state.editor = Some(Box::new(e));
    let mut run = Run { ctx, state, time: 1.0 };
    let first = run.frame(vec![]);
    let from = std::time::Instant::now();
    let mut most = 0.0_f64;
    while from.elapsed().as_millis() < 2500 {
        most = most.max(run.frame(vec![]));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    println!("opened: first {first:.1}, worst {most:.1} ms");
    run
}

#[test]
#[ignore = "measures"]
fn how_long_a_full_timeline_takes() {
    let dir = std::env::temp_dir().join(format!("rewarp-speed-{}", std::process::id()));
    let mut run = full(&dir);
    let mut rest: Vec<f64> = (0..60).map(|_| run.frame(vec![])).collect();
    rest.sort_by(f64::total_cmp);
    println!("at rest: each {:.2}, worst {:.2} ms", rest[30], rest[59]);
    let title = run.e().h.now().titles[30].id;
    let layer = run.e().h.now().layers.iter().find(|l| l.lane == 5 && l.shows(8.0)).unwrap().part.id;
    let blur = run.e().h.now().layers.iter().find(|l| l.lane == 10 && l.shows(8.0)).unwrap().part.id;
    run.e().sel = Some(title);
    let text = |e: &mut Editor, f: &dyn Fn(&mut rewarp::editor::Title)| e.h.edit("title", |p| p.titles.iter_mut().filter(|t| t.id == title).for_each(f));
    run.held("text resized", |e, n| text(e, &|t| t.size = 0.1 + n as f32 * 0.003));
    run.held("text moved", |e, n| text(e, &|t| t.pos.0 = 0.2 + n as f32 * 0.005));
    run.held("text coloured", |e, n| text(e, &|t| t.color = [n as u8 * 4, 90, 200]));
    run.held("text typed", |e, n| text(e, &|t| t.text = "What a round this was".chars().cycle().take(5 + n).collect()));
    let part = |e: &mut Editor, id: u64, f: &dyn Fn(&mut Part)| e.h.edit("part", |p| f(p.any_mut(id).unwrap()));
    run.e().sel = Some(layer);
    run.held("picture resized", |e, n| part(e, layer, &|p| p.zoom = 0.3 + n as f32 * 0.01));
    run.held("picture turned", |e, n| part(e, layer, &|p| p.turn = n as f32));
    run.held("picture brightened", |e, n| part(e, layer, &|p| p.look.light = n as f32 / 80.0));
    run.e().sel = Some(blur);
    run.held("blur resized", |e, n| part(e, blur, &|p| p.zoom = 0.3 + n as f32 * 0.01));
    run.held("moved on the timeline", |e, n| e.h.edit("place", |p| p.layers.iter_mut().filter(|l| l.part.id == layer).for_each(|l| l.at = 6.0 + n as f64 * 0.02)));
    run.held("playhead pulled", |e, n| e.preview.seek(8.0 + n as f64 * 0.7));
    run.held("undone", |e, _| e.h.undo());
    drop(run);
    let _ = std::fs::remove_dir_all(&dir);
}
