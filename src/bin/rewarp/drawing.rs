//! Small pieces of painting that several pages share.

use std::f32::consts::{FRAC_PI_2, PI};

use egui::epaint::{Mesh, Vertex};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Rounding, Shape, TextureId};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::color;

/// The place of a thumbnail that is missing or still being read.
pub fn paint_missing_picture(painter: &Painter, rect: Rect, rounding: Rounding) {
    painter.rect_filled(rect, rounding, color::surface());
    icons::paint(
        painter,
        rect.center(),
        icons::PLAY,
        play_icon_size(rect),
        color::TEXT_DIM,
    );
}

fn play_icon_size(rect: Rect) -> f32 {
    1.4 * (rect.height() * 0.16).clamp(10.0, 20.0)
}

/// Stands in for the icon of a game. It looks the same for every game.
pub fn paint_unknown_game(painter: &Painter, rect: Rect, _game_name: &str, _accent: Color32) {
    let grey = Color32::from_rgb(150, 150, 158);
    let size = shorter_side(rect) * 0.95;
    icons::paint(painter, rect.center(), icons::GAMES, size, grey);
}

/// A picture with rounded, smooth corners. `uv` is stretched over `rect`.
pub fn paint_rounded(
    painter: &Painter,
    texture_id: TextureId,
    rect: Rect,
    rounding: Rounding,
    uv: Rect,
    tint: Color32,
) {
    let pixel = 1.0 / painter.ctx().pixels_per_point();
    if let Some(mesh) = rounded_mesh(texture_id, rect, rounding, uv, tint, pixel) {
        painter.add(Shape::mesh(mesh));
    }
}

fn shorter_side(rect: Rect) -> f32 {
    rect.width().min(rect.height())
}

/// Two outlines, half a pixel inside and half a pixel outside the real one.
/// The inside is filled; between the two the picture fades out, which gives
/// the smooth edge. `None` when there is nothing to see.
fn rounded_mesh(
    texture_id: TextureId,
    rect: Rect,
    rounding: Rounding,
    uv: Rect,
    tint: Color32,
    pixel: f32,
) -> Option<Mesh> {
    if !rect.is_positive() || !rect.is_finite() {
        return None;
    }
    let half_side = shorter_side(rect) / 2.0;
    // Clockwise from the top left, like `outline`.
    let radii = [rounding.nw, rounding.ne, rounding.se, rounding.sw]
        .map(|radius| radius.clamp(0.0, half_side));
    let steps = radii.map(|radius| corner_steps(radius / pixel));
    let (outward, inward) = (pixel / 2.0, (pixel / 2.0).min(half_side));

    let inner = outline(
        rect.shrink(inward),
        radii.map(|r| (r - inward).max(0.0)),
        steps,
    );
    // A sharp corner stays sharp.
    let grown = radii.map(|r| if r > 0.0 { r + outward } else { 0.0 });
    let outer = outline(rect.expand(outward), grown, steps);

    let vertex = |pos: Pos2, color: Color32| Vertex {
        pos,
        uv: texture_point(pos, rect, uv),
        color,
    };
    let mut mesh = Mesh::with_texture(texture_id);
    mesh.vertices.push(vertex(rect.center(), tint));
    for (&inside, &outside) in inner.iter().zip(&outer) {
        mesh.vertices.push(vertex(inside, tint));
        mesh.vertices.push(vertex(outside, Color32::TRANSPARENT));
    }
    let count = inner.len() as u32;
    for n in 0..count {
        let (inside, next_inside) = (1 + 2 * n, 1 + 2 * ((n + 1) % count));
        let (outside, next_outside) = (inside + 1, next_inside + 1);
        mesh.add_triangle(0, inside, next_inside);
        mesh.add_triangle(inside, outside, next_outside);
        mesh.add_triangle(inside, next_outside, next_inside);
    }
    Some(mesh)
}

/// Enough straight pieces that a corner is off by less than a tenth of a pixel.
fn corner_steps(radius_px: f32) -> usize {
    (1.8 * radius_px.sqrt()).ceil().min(64.0) as usize
}

/// The points around a rounded rectangle, clockwise from the left end of the
/// top left corner. A corner of n steps has n + 1 points.
fn outline(rect: Rect, radii: [f32; 4], steps: [usize; 4]) -> Vec<Pos2> {
    // Per corner: its position and the way to the middle of its circle.
    let corners = [
        (rect.left_top(), vec2(1.0, 1.0)),
        (rect.right_top(), vec2(-1.0, 1.0)),
        (rect.right_bottom(), vec2(-1.0, -1.0)),
        (rect.left_bottom(), vec2(1.0, -1.0)),
    ];
    let mut points = Vec::with_capacity(steps.iter().sum::<usize>() + 4);
    for (index, (corner, inwards)) in corners.into_iter().enumerate() {
        let middle = corner + inwards * radii[index];
        let first_angle = PI + FRAC_PI_2 * index as f32;
        for step in 0..=steps[index] {
            let part = step as f32 / steps[index].max(1) as f32;
            let (sin, cos) = (first_angle + FRAC_PI_2 * part).sin_cos();
            points.push(middle + vec2(cos, sin) * radii[index]);
        }
    }
    points
}

/// Where in the texture a point lies. The faded rim is a little outside the
/// rect and must not show what lies next to `uv` in the texture.
fn texture_point(pos: Pos2, rect: Rect, uv: Rect) -> Pos2 {
    let x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
    pos2(
        uv.min.x + x * (uv.max.x - uv.min.x),
        uv.min.y + y * (uv.max.y - uv.min.y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const UV: Rect = Rect {
        min: pos2(0.0, 0.0),
        max: pos2(1.0, 1.0),
    };

    fn mesh(rect: Rect, rounding: Rounding, pixel: f32) -> Option<Mesh> {
        rounded_mesh(
            TextureId::default(),
            rect,
            rounding,
            UV,
            Color32::WHITE,
            pixel,
        )
    }

    fn area(mesh: &Mesh) -> f32 {
        let triangles = mesh.indices.chunks(3).map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize].pos);
            let (ab, ac) = (b - a, c - a);
            (ab.x * ac.y - ab.y * ac.x) / 2.0
        });
        triangles
            .inspect(|area| assert!(*area > -1e-3, "a triangle overlaps"))
            .sum()
    }

    #[test]
    fn the_play_icon_follows_the_height() {
        let sized = |height| play_icon_size(Rect::from_min_size(Pos2::ZERO, vec2(50.0, height)));
        assert!((sized(100.0) - 22.4).abs() < 1e-4);
        assert_eq!((sized(10.0), sized(900.0)), (14.0, 28.0));
    }

    #[test]
    fn without_radius_it_is_a_plain_rectangle() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(40.0, 30.0));
        let mesh = mesh(rect, Rounding::ZERO, 1.0).unwrap();
        assert_eq!(mesh.vertices.len(), 9);
        assert!((area(&mesh) - 41.0 * 31.0).abs() < 0.01);
    }

    #[test]
    fn the_rim_is_one_physical_pixel_wide_all_around() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 60.0));
        let rounding = Rounding {
            nw: 4.0,
            ne: 12.0,
            sw: 30.0,
            se: 99.0,
        };
        for pixel in [1.0, 0.5] {
            let mesh = mesh(rect, rounding, pixel).unwrap();
            assert!(mesh.is_valid());
            area(&mesh);
            for pair in mesh.vertices[1..].chunks(2) {
                assert!((pair[0].pos.distance(pair[1].pos) - pixel).abs() < 1e-3);
                assert_eq!(pair[0].color, Color32::WHITE);
                assert_eq!(pair[1].color, Color32::TRANSPARENT);
                assert!(UV.contains(pair[1].uv));
            }
        }
    }

    #[test]
    fn a_full_radius_gives_a_circle() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(50.0, 50.0));
        let mesh = mesh(rect, Rounding::same(1000.0), 1.0).unwrap();
        for pair in mesh.vertices[1..].chunks(2) {
            assert!((pair[0].pos.distance(rect.center()) - 24.5).abs() < 1e-3);
        }
    }

    #[test]
    fn nothing_and_nearly_nothing() {
        assert!(mesh(
            Rect::from_min_size(Pos2::ZERO, vec2(0.0, 9.0)),
            Rounding::same(4.0),
            1.0
        )
        .is_none());
        let sliver = Rect::from_min_size(Pos2::ZERO, vec2(0.2, 9.0));
        let mesh = mesh(sliver, Rounding::same(4.0), 1.0).unwrap();
        assert!(mesh
            .vertices
            .iter()
            .all(|v| v.pos.is_finite() && v.uv.is_finite()));
    }
}
