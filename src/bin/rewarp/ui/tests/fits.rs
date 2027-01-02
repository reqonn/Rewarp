//! Whether everything has its place: no text is cut off at the side or lies on
//! another one, in the smallest window too.

use super::rest::{with_clips, Open, PLACES};
use super::*;
use crate::state::SettingsTab;

const SIZES: [Vec2; 3] = [Vec2::new(820.0, 540.0), Vec2::new(960.0, 600.0), Vec2::new(1280.0, 800.0)];

/// A text, and what was painted over parts of it later.
struct Seen {
    place: Rect,
    words: String,
    covers: Vec<Rect>,
}

/// What is wrong with a picture.
fn wrong(output: &FullOutput, screen: Rect) -> Vec<String> {
    fn look(shape: &Shape, clip: Rect, seen: &mut Vec<Seen>, found: &mut Vec<String>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| look(shape, clip, seen, found)),
            Shape::Rect(r) if r.fill.a() > 100 => {
                let cover = r.rect.intersect(clip);
                seen.iter_mut().filter(|text| text.place.intersects(cover)).for_each(|text| text.covers.push(cover));
            }
            Shape::Text(text) if text.opacity_factor > 0.1 && !text.galley.text().trim().is_empty() => {
                let place = text.visual_bounding_rect();
                if !place.is_positive() || !clip.contains(place.center()) {
                    return;
                }
                let words = text.galley.text().to_owned();
                // The times over a timeline go on beyond its end.
                let is_time = words.chars().all(|c| c.is_ascii_digit() || c == ':');
                if !is_time && (place.left() < clip.left() - 1.0 || place.right() > clip.right() + 1.0) {
                    found.push(format!("cut off: {words:?}"));
                }
                for under in seen.iter().filter(|under| under.words != words) {
                    let both = place.intersect(under.place);
                    let covered = under.covers.iter().any(|cover| cover.expand(1.0).contains_rect(both));
                    if both.width() > 2.0 && both.height() > 4.0 && !covered {
                        found.push(format!("{words:?} lies on {:?}", under.words));
                    }
                }
                seen.push(Seen { place, words, covers: Vec::new() });
            }
            _ => {}
        }
    }
    let (mut seen, mut found) = (Vec::new(), Vec::new());
    for shape in &output.shapes {
        look(&shape.shape, shape.clip_rect.intersect(screen), &mut seen, &mut found);
    }
    found
}

/// Every place in a window of this size.
fn places(size: Vec2) -> Vec<String> {
    let mut all: Vec<(String, Box<dyn Fn(&egui::Context, &mut RewarpUiState)>)> = Vec::new();
    for (name, open) in PLACES {
        let open: Open = *open;
        all.push(((*name).to_owned(), Box::new(open)));
    }
    for page in SettingsTab::ALL {
        for tab in 0..3 {
            all.push((format!("{page:?} {tab}"), Box::new(move |_, s| {
                // The longest text a codec can have.
                s.snapshot.hardware.need_extension = vec![rewarp::config::VideoCodec::Hevc];
                s.open_settings(page, tab);
            })));
        }
    }
    for step in 0..6 {
        all.push((format!("step {step}"), Box::new(move |_, s| (s.first_run.again, s.first_run.step) = (true, step))));
    }
    let screen = Rect::from_min_size(Pos2::ZERO, size);
    let mut found = Vec::new();
    for (name, open) in all {
        let (ctx, mut state) = (context(), with_clips());
        let draw = |state: &mut RewarpUiState| ctx.run(RawInput { screen_rect: Some(screen), ..Default::default() }, |ctx| draw_window(ctx, state));
        draw(&mut state);
        open(&ctx, &mut state);
        // Windows find their size and place, and things fade in.
        for _ in 0..25 {
            draw(&mut state);
        }
        let mut here = wrong(&draw(&mut state), screen);
        here.dedup();
        found.extend(here.into_iter().map(|what| format!("{name}, {}: {what}", size.x)));
    }
    found
}

#[test]
fn every_text_has_its_place() {
    let found = std::thread::scope(|s| {
        let parts = SIZES.map(|size| s.spawn(move || places(size)));
        parts.into_iter().flat_map(|part| part.join().unwrap()).collect::<Vec<_>>()
    });
    assert!(found.is_empty(), "{} things:\n{}", found.len(), found.join("\n"));
}
