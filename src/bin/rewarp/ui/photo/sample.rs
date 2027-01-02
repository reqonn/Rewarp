//! A small picture of how the mark in hand will look, in the thickness it has on
//! screen. It is drawn by the same code as the real one.

use egui::{Color32, ColorImage, Pos2, Rect, Rounding, Sense, TextureOptions, Ui, Vec2};
use image::{Rgba, RgbaImage};
use rewarp::photo::{self, Cover, Kind, Mark, Photo, Point};
use rewarp::ui_kit::replace_picture;
use rewarp::ui_kit::theme::radius;

use super::PhotoEditor;

const TALL: f32 = 88.0;
const DARK: [u8; 4] = [10, 10, 11, 255];
const LIGHT: [u8; 4] = [214, 214, 219, 255];

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, mark: &Mark) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TALL), Sense::hover());
    let ppp = ui.ctx().pixels_per_point();
    let size = [r.width(), r.height()].map(|v| (v * ppp).round().max(8.0) as u32);
    let like = in_small(mark, size, e.view.percent());
    if e.sample.as_ref().is_none_or(|(old, was, _)| *old != like || *was != size) {
        let picture = draw(&like, size);
        let picture = ColorImage::from_rgba_unmultiplied(size.map(|n| n as usize), picture.as_raw());
        match &mut e.sample {
            Some((old, was, texture)) => {
                replace_picture(texture, picture, TextureOptions::LINEAR);
                (*old, *was) = (like, size);
            }
            None => e.sample = Some((like, size, ui.ctx().load_texture("photo_sample", picture, TextureOptions::LINEAR))),
        }
    }
    if let Some((_, _, texture)) = &e.sample {
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        crate::drawing::paint_rounded(ui.painter(), texture.id(), r, Rounding::same(radius::MD), whole, Color32::WHITE);
    }
}

/// The same mark across a picture of this size.
fn in_small(mark: &Mark, [w, h]: [u32; 2], scale: f32) -> Mark {
    let at = |x: f32, y: f32| [x * w as f32, y * h as f32];
    let points: Vec<Point> = match mark.kind {
        Kind::Pen | Kind::Marker => (0..=24).map(|n| n as f32 / 24.0).map(|k| at(0.16 + 0.68 * k, 0.5 - 0.2 * (k * std::f32::consts::TAU).sin())).collect(),
        Kind::Line | Kind::Arrow => vec![at(0.18, 0.72), at(0.82, 0.28)],
        Kind::Text | Kind::Number | Kind::Emoji => vec![at(0.5, 0.5)],
        _ => vec![at(0.2, 0.22), at(0.8, 0.78)],
    };
    let most = h as f32 * match mark.kind {
        Kind::Text => 0.5,
        Kind::Number => 0.75,
        Kind::Blur => 0.4,
        Kind::Arrow => 0.16,
        _ => 0.6,
    };
    let text = if mark.kind == Kind::Text { "Abc".to_owned() } else { mark.text.clone() };
    Mark { id: 0, points: points.into(), width: (mark.width * scale).clamp(1.0, most), text, number: mark.number.max(1), sheet: photo::FIRST, rubs: Vec::new(), ..mark.clone() }
}

fn draw(mark: &Mark, [w, h]: [u32; 2]) -> RgbaImage {
    let [r, g, b] = mark.color.map(f32::from);
    // Something dark needs a light ground.
    let is_dark = r * 0.3 + g * 0.59 + b * 0.11 < 70.0;
    let covers = mark.kind == Kind::Blur;
    let ground = if is_dark && !covers { LIGHT } else { DARK };
    let mut photo = Photo::new((w, h));
    if covers && mark.cover != Cover::Solid || mark.solid < 1.0 {
        // Something for it to hide, or to shine through.
        let ink = if ground == LIGHT { [120; 3] } else { [150; 3] };
        let words = Mark::new(1, Kind::Text, vec![[w as f32 / 2.0, h as f32 / 2.0]], ink, h as f32 * 0.42);
        photo.marks.push(Mark { text: "Rewarp".into(), ..words });
    }
    photo.marks.push(mark.clone());
    photo::finish(&photo, &RgbaImage::from_pixel(w, h, Rgba(ground)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_the_colour_and_grows_with_the_thickness() {
        for kind in [Kind::Pen, Kind::Marker, Kind::Line, Kind::Arrow, Kind::Box, Kind::Oval, Kind::Text, Kind::Number] {
            let coloured = |width: f32| {
                let mark = Mark { solid: 1.0, ..Mark::new(5, kind, vec![[0.0; 2]], [255, 0, 0], width) };
                let small = in_small(&mark, [220, 88], 0.5);
                draw(&small, [220, 88]).pixels().filter(|p| p.0[0] > 180 && p.0[1] < 90).count()
            };
            assert!(coloured(44.0) > coloured(24.0) && coloured(24.0) > 10, "{kind:?}");
        }
    }
}
