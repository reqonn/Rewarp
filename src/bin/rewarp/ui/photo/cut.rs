//! The frame for cutting the picture.

use egui::{Color32, CursorIcon, Pos2, Rect, Shape, Stroke, Ui, Vec2};
use rewarp::photo::{Area, Point};
use rewarp::ui_kit::theme::{color, text};

use super::canvas::Map;

/// The frame for cutting.
#[derive(Default)]
pub(in crate::ui) struct Cut {
    pub(in crate::ui) area: Area,
    /// Width by height it is held to; 0 for none.
    pub(in crate::ui) shape: f32,
    /// The area as it was last drawn by hand. Every shape is made from that, so
    /// going through them never makes it smaller.
    hand: Option<Area>,
    /// Which sides are dragged (-1, 0 or 1 across and down), from where, and
    /// the area before. All sides together move it.
    grab: Option<([i8; 2], Point, Area)>,
}

impl Cut {
    pub(in crate::ui) fn begin(&mut self, area: Area) {
        *self = Self { area, ..Self::default() };
    }

    /// The largest area of this shape in the picture, or one as large as what was
    /// drawn by hand, around the same place.
    pub(in crate::ui) fn hold(&mut self, shape: f32, size: Point) {
        self.shape = shape;
        let [l, t, r, b] = self.hand.unwrap_or([0.0, 0.0, size[0], size[1]]);
        if shape <= 0.0 {
            self.area = [l, t, r, b];
            return;
        }
        let wide = if self.hand.is_some() { ((r - l) * (b - t) * shape).sqrt() } else { f32::MAX };
        let wide = wide.min(size[0]).min(size[1] * shape);
        let long = [wide, wide / shape];
        let middle = [(l + r) / 2.0, (t + b) / 2.0];
        let [x, y] = [0, 1].map(|i| (middle[i] - long[i] / 2.0).clamp(0.0, (size[i] - long[i]).max(0.0)));
        self.area = [x, y, x + long[0], y + long[1]];
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui) fn drag(&mut self, ui: &Ui, painter: &egui::Painter, map: Map, size: Point, pressed: Option<Pos2>, held: Option<Pos2>, over: bool) {
        let frame = map.area(self.area);
        // Around everything it cannot be moved: there a new one is drawn.
        let whole = self.area == [0.0, 0.0, size[0], size[1]] && self.grab.is_none();
        let side_at = |p: Pos2| {
            const NEAR: f32 = 12.0;
            let side = |v: f32, low: f32, high: f32| {
                if (v - low).abs() <= NEAR {
                    Some(-1)
                } else if (v - high).abs() <= NEAR {
                    Some(1)
                } else {
                    (v > low && v < high).then_some(0)
                }
            };
            let side = [side(p.x, frame.left(), frame.right())?, side(p.y, frame.top(), frame.bottom())?];
            (!whole || side != [0, 0]).then_some(side)
        };
        if let Some(p) = pressed {
            // Beside the frame a new one is drawn.
            let side = side_at(p).unwrap_or([1, 1]);
            let point = map.to_picture(p);
            if side_at(p).is_none() {
                let [x, y] = [point[0].clamp(0.0, size[0]), point[1].clamp(0.0, size[1])];
                self.area = [x, y, x, y];
            }
            self.grab = Some((side, point, self.area));
        }
        if let (Some((side, from, before)), Some(p)) = (self.grab, held) {
            let to = map.to_picture(p);
            self.area = dragged(before, side, [to[0] - from[0], to[1] - from[1]], size, self.shape);
        } else if self.grab.take().is_some() {
            self.hand = Some(self.area);
            if (self.area[2] - self.area[0]).min(self.area[3] - self.area[1]) < 8.0 {
                // A click is no area.
                self.hand = None;
                self.hold(self.shape, size);
            }
        }
        let hot = self.grab.map(|g| g.0).or_else(|| ui.input(|i| i.pointer.hover_pos()).filter(|_| over).and_then(side_at));
        if hot.is_none() && over {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(side) = hot {
            ui.ctx().set_cursor_icon(match side {
                [0, 0] => CursorIcon::Move,
                [0, _] => CursorIcon::ResizeVertical,
                [_, 0] => CursorIcon::ResizeHorizontal,
                [x, y] if x == y => CursorIcon::ResizeNwSe,
                _ => CursorIcon::ResizeNeSw,
            });
        }
        self.paint(painter, map);
    }

    fn paint(&self, p: &egui::Painter, map: Map) {
        let (all, r) = (map.rect, map.area(self.area));
        let dark = Color32::from_black_alpha(150);
        for beside in [
            Rect::from_min_max(all.min, Pos2::new(all.right(), r.top())),
            Rect::from_min_max(Pos2::new(all.left(), r.bottom()), all.max),
            Rect::from_min_max(Pos2::new(all.left(), r.top()), Pos2::new(r.left(), r.bottom())),
            Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(all.right(), r.bottom())),
        ] {
            if beside.is_positive() {
                p.rect_filled(beside, 0.0, dark);
            }
        }
        if self.grab.is_some() {
            let thin = Stroke::new(1.0_f32, Color32::from_white_alpha(60));
            for part in [1.0 / 3.0, 2.0 / 3.0] {
                p.vline(r.left() + r.width() * part, r.y_range(), thin);
                p.hline(r.x_range(), r.top() + r.height() * part, thin);
            }
        }
        p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_white_alpha(170)));
        // Thick corners and middles to take hold of.
        let arm = 16.0_f32.min(r.width() / 3.0).min(r.height() / 3.0).max(2.0);
        let thick = Stroke::new(3.0_f32, Color32::WHITE);
        for (corner, x, y) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.right_bottom(), -1.0, -1.0), (r.left_bottom(), 1.0, -1.0)] {
            p.add(Shape::line(vec![corner + Vec2::new(arm * x, 0.0), corner, corner + Vec2::new(0.0, arm * y)], thick));
        }
        for (middle, along) in [(r.center_top(), Vec2::X), (r.center_bottom(), Vec2::X), (r.left_center(), Vec2::Y), (r.right_center(), Vec2::Y)] {
            p.line_segment([middle - along * arm / 2.0, middle + along * arm / 2.0], thick);
        }
        let size = format!("{:.0} × {:.0}", self.area[2] - self.area[0], self.area[3] - self.area[1]);
        let galley = p.layout_no_wrap(size, text::caption(), color::TEXT);
        let tag = Rect::from_min_size(r.left_top() + Vec2::splat(8.0), galley.size() + Vec2::new(14.0, 8.0));
        p.rect_filled(tag, 6.0, Color32::from_black_alpha(180));
        p.galley(tag.min + Vec2::new(7.0, 4.0), galley, color::TEXT);
    }
}

/// The area with some sides moved, inside the picture. Sides may pass each
/// other.
fn dragged(area: Area, mut side: [i8; 2], by: Point, size: Point, shape: f32) -> Area {
    let mut out = area;
    let moved = side == [0, 0];
    for i in 0..2 {
        let (low, high) = (area[i], area[i + 2]);
        let (a, b) = match side[i] {
            _ if moved => {
                // Rounding can put it a hair outside, where nothing is left to move.
                let by = by[i].clamp(-low, (size[i] - high).max(-low));
                (low + by, high + by)
            }
            ..0 => (low + by[i], high),
            1.. => (low, high + by[i]),
            0 => (low, high),
        };
        if a > b {
            side[i] = -side[i];
        }
        out[i] = a.min(b).clamp(0.0, size[i]);
        out[i + 2] = a.max(b).clamp(0.0, size[i]);
    }
    if shape > 0.0 && !moved { shaped(out, side, shape, size) } else { out }
}

/// The area with the wanted shape. The sides that are not dragged stay.
fn shaped(a: Area, side: [i8; 2], shape: f32, size: Point) -> Area {
    let (mut w, mut h) = (a[2] - a[0], a[3] - a[1]);
    if side[0] == 0 || (side[1] != 0 && w / shape < h) {
        w = h * shape;
    } else {
        h = w / shape;
    }
    // Smaller when that does not fit into the picture.
    let fits = (size[0] / w.max(1.0)).min(size[1] / h.max(1.0)).min(1.0);
    (w, h) = (w * fits, h * fits);
    let begin = |side: i8, low: f32, high: f32, long: f32, most: f32| {
        let at = match side {
            ..0 => high - long,
            1.. => low,
            0 => (low + high - long) / 2.0,
        };
        at.clamp(0.0, (most - long).max(0.0))
    };
    let (x, y) = (begin(side[0], a[0], a[2], w, size[0]), begin(side[1], a[1], a[3], h, size[1]));
    [x, y, (x + w).min(size[0]), (y + h).min(size[1])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_dragged_by_its_sides() {
        let (area, size) = ([10.0, 10.0, 50.0, 40.0], [100.0, 80.0]);
        assert_eq!(dragged(area, [-1, 0], [5.0, 9.0], size, 0.0), [15.0, 10.0, 50.0, 40.0]);
        assert_eq!(dragged(area, [1, 1], [500.0, 5.0], size, 0.0), [10.0, 10.0, 100.0, 45.0]);
        assert_eq!(dragged(area, [-1, -1], [60.0, 0.0], size, 0.0), [50.0, 10.0, 70.0, 40.0], "past the other side");
        assert_eq!(dragged(area, [0, 0], [500.0, -500.0], size, 0.0), [60.0, 0.0, 100.0, 30.0]);
    }

    #[test]
    fn a_frame_as_large_as_the_picture_can_be_moved() {
        for size in [[2560.0, 1600.0], [1280.0, 800.0], [1920.0, 800.0], [3840.0, 1600.0], [2256.0, 1504.0], [333.0, 77.0]] {
            for shape in [4.0 / 3.0, 16.0 / 9.0, 4.0 / 5.0, 21.0 / 9.0, 9.0 / 16.0, 1.0] {
                let mut cut = Cut::default();
                cut.begin([0.0, 0.0, size[0], size[1]]);
                cut.hold(shape, size);
                for by in [[0.0, 0.0], [3.0, 3.0], [-900.0, 900.0]] {
                    let a = dragged(cut.area, [0, 0], by, size, shape);
                    assert!(a[0] >= 0.0 && a[1] >= 0.0 && a[2] <= size[0] && a[3] <= size[1], "{size:?} {shape} {a:?}");
                }
            }
        }
        // However it came to that.
        assert_eq!(dragged([0.0, 0.0, 10.0, 10.001], [0, 0], [5.0, 5.0], [10.0, 10.0], 0.0), [0.0, 0.0, 10.0, 10.0]);
    }

    #[test]
    fn a_shape_is_kept_inside_the_picture() {
        let size = [160.0, 90.0];
        for side in [[1, 1], [-1, -1], [1, -1], [1, 0], [0, 1], [-1, 0]] {
            for by in [[7.0, 3.0], [-9.0, 30.0], [500.0, 500.0], [-500.0, -500.0]] {
                let a = dragged([40.0, 20.0, 100.0, 60.0], side, by, size, 16.0 / 9.0);
                let (w, h) = (a[2] - a[0], a[3] - a[1]);
                assert!((w - h * 16.0 / 9.0).abs() < 0.1, "{side:?} {by:?} {a:?}");
                assert!(a[0] >= 0.0 && a[1] >= 0.0 && a[2] <= size[0] + 0.01 && a[3] <= size[1] + 0.01, "{a:?}");
            }
        }
        let mut cut = Cut::default();
        cut.begin([0.0, 0.0, 160.0, 90.0]);
        cut.hold(1.0, size);
        assert_eq!(cut.area, [35.0, 0.0, 125.0, 90.0]);
        cut.hold(0.0, size);
        assert_eq!(cut.area, [0.0, 0.0, 160.0, 90.0]);
    }

    #[test]
    fn going_through_the_shapes_never_shrinks_it() {
        let size = [1920.0, 1080.0];
        let large = |a: Area| (a[2] - a[0]) * (a[3] - a[1]);
        let mut cut = Cut::default();
        cut.begin([0.0, 0.0, 1920.0, 1080.0]);
        for _ in 0..3 {
            for shape in [1.0, 9.0 / 16.0, 4.0 / 3.0, 16.0 / 9.0] {
                cut.hold(shape, size);
                assert!((cut.area[3] - cut.area[1] - 1080.0).abs() < 0.1, "as high as the picture: {:?}", cut.area);
            }
        }
        // One drawn by hand keeps its place and stays about as large.
        cut.hand = Some([200.0, 200.0, 600.0, 500.0]);
        for shape in [1.0, 9.0 / 16.0, 16.0 / 9.0, 1.0] {
            cut.hold(shape, size);
            assert!((large(cut.area) - 120_000.0).abs() < 50.0);
            assert!(((cut.area[0] + cut.area[2]) / 2.0 - 400.0).abs() < 0.1);
        }
        cut.hold(0.0, size);
        assert_eq!(cut.area, [200.0, 200.0, 600.0, 500.0]);
    }
}
