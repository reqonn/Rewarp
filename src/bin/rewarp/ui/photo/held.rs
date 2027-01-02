//! The one thing that is being drawn, moved or changed. While that goes on it is
//! not in the picture but lies over it, so nothing else has to be drawn anew.

use egui::{Color32, ColorImage, Pos2, Rect, Rounding, TextureHandle, TextureOptions, Ui};
use rewarp::photo::{self, Area, Cover, Kind, Mark, Piece};

use super::canvas::Map;
use super::{look_of, pixels, PhotoEditor};

/// What it looks like, as long as that stays the same.
pub(super) struct Drawn {
    like: Mark,
    scale: f32,
    /// The picture below it, for what covers something.
    below: u64,
    texture: TextureHandle,
    /// Around its first point, in pixels of the picture.
    area: Area,
    shape: Shape,
}

/// What lies above it in the picture, or nothing.
pub(super) struct Above {
    pub(super) of: u64,
    texture: Option<TextureHandle>,
}

/// How wide a mark is and in how many lines it is written.
#[derive(Clone, Copy)]
struct Shape {
    wide: f32,
    lines: usize,
}

impl Shape {
    fn of(m: &Mark, size: (u32, u32)) -> Self {
        let [l, _, r, _] = m.bounds(size);
        let lines = if m.kind == Kind::Text { photo::text_size(m, size).map_or(0, |t| t.1) } else { 0 };
        Self { wide: (r - l).max(1.0), lines }
    }
}

impl Drawn {
    #[cfg(test)]
    pub(super) fn width_drawn(&self) -> f32 {
        self.like.width
    }

    /// By how much this has to be stretched to look like `now`, which differs
    /// only in its size. Drawing it anew at every step would be slow.
    fn stretched(&self, now: &Mark, scale: f32, shape: Shape) -> Option<f32> {
        const LEAST: f32 = 0.3;
        const MOST: f32 = 1.6;
        let old = &self.like;
        let by = shape.wide / self.shape.wide;
        let fits = matches!(now.kind, Kind::Text | Kind::Number | Kind::Emoji)
            && old.width != now.width
            && self.scale == scale
            && shape.lines == self.shape.lines
            && old.rubs.len() == now.rubs.len()
            && (LEAST..=MOST).contains(&by)
            && *old == Mark { width: old.width, rubs: old.rubs.clone(), ..now.clone() };
        fits.then_some(by)
    }
}

impl PhotoEditor {
    /// Which mark is not in the picture right now.
    pub(super) fn held(&self) -> Option<&Mark> {
        if let Some(live) = &self.live {
            return Some(live).filter(|m| m.kind.has_two_points() && !m.is_nothing());
        }
        let moved = |before: &photo::Photo| before.marks != self.h.now().marks;
        let busy = self.typing.is_some()
            || self.tuning.is_some()
            || self.grab.as_ref().is_some_and(|(_, before)| moved(before))
            || self.stretch.as_ref().is_some_and(|(_, before)| moved(before));
        self.selected().filter(|_| busy)
    }

    /// The mark whose place in the picture is open, and where that is. All from
    /// there on is drawn over the picture.
    pub(super) fn in_hand(&self) -> Option<(u64, usize)> {
        let now = self.h.now();
        if let Some(live) = &self.live {
            let at = now.end_of(live.sheet);
            // A line of the pen is drawn into the picture, if nothing is above.
            let counts = if live.kind.has_two_points() { !live.is_nothing() } else { now.marks[at..].iter().any(|m| now.is_seen(m)) };
            return counts.then_some((live.id, at));
        }
        let held = self.held()?.id;
        Some((held, now.marks.iter().position(|m| m.id == held)?))
    }

    /// To be called while everything is still in the picture.
    pub(super) fn look_above(&mut self, ctx: &egui::Context) {
        let hand = self.in_hand();
        if self.above.as_ref().map(|a| a.of) == hand.map(|h| h.0) {
            return;
        }
        self.above = hand.map(|(of, at)| {
            let now = self.h.now();
            let above: Vec<&Mark> = now.marks[at..].iter().filter(|m| m.id != of && now.is_seen(m)).collect();
            let texture = (!above.is_empty() && self.shown.dimensions() == self.h.now().size).then(|| {
                let layer = photo::layer(above, &self.shown, self.view.percent().min(1.0));
                ctx.load_texture("photo_above", mixed(&layer), TextureOptions::LINEAR)
            });
            Above { of, texture }
        });
    }

    fn texture_of(&mut self, ctx: &egui::Context, piece: &Piece) -> TextureHandle {
        if let Some((_, texture)) = self.pieces.iter().find(|(id, _)| *id == piece.id) {
            return texture.clone();
        }
        // One turned or removed is not needed any more.
        let marks = &self.h.now().marks;
        self.pieces.retain(|(id, _)| marks.iter().any(|m| m.piece.as_ref().is_some_and(|p| p.id == *id)));
        let most = ctx.input(|i| i.max_texture_side) as u32;
        let texture = ctx.load_texture("photo_piece", super::fitted(&piece.pixels, most), look_of(false));
        self.pieces.push((piece.id, texture.clone()));
        texture
    }
}

/// Colours that are mixed with their opacity already.
pub(super) fn mixed(picture: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_premultiplied([picture.width() as usize, picture.height() as usize], picture.as_raw())
}

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

pub(super) fn paint(ui: &Ui, p: &egui::Painter, e: &mut PhotoEditor, map: Map) {
    let Some(mark) = e.held().cloned() else {
        e.over = None;
        return;
    };
    let size = e.h.now().size;
    if let (Kind::Image, Some(piece)) = (mark.kind, &mark.piece) {
        let texture = e.texture_of(ui.ctx(), piece);
        let r = map.area(mark.bounds(size));
        let round = if mark.round { photo::corner_of(r.width(), r.height()) } else { 0.0 };
        crate::drawing::paint_rounded(p, texture.id(), r, Rounding::same(round), WHOLE, Color32::WHITE.gamma_multiply(mark.solid));
    } else if let Some(at) = mark.points.first() {
        let covers = mark.kind == Kind::Blur && mark.cover != Cover::Solid;
        let (mut like, scale, below) = if mark.kind == Kind::Blur {
            (mark.clone(), 1.0, if covers { e.drawings } else { 0 })
        } else {
            (mark.clone(), (map.scale * ui.ctx().pixels_per_point()).min(1.0), 0)
        };
        if mark.kind != Kind::Blur {
            like.shift([-at[0], -at[1]]);
            // Where it is makes no difference, not even in the last digit.
            like.points.iter_mut().flatten().for_each(|v| *v = (*v * 16.0).round() / 16.0);
        }
        let shape = Shape::of(&like, size);
        let same = |o: &Drawn| o.like == like && o.scale == scale && o.below == below;
        let by = e.over.as_ref().and_then(|o| if same(o) { Some(1.0) } else { o.stretched(&like, scale, shape) });
        if by.is_none() {
            draw(ui.ctx(), e, like, scale, below, shape);
        }
        let by = by.unwrap_or(1.0);
        if let Some(over) = &e.over {
            let a = over.area.map(|v| v * by);
            let r = map.area([at[0] + a[0], at[1] + a[1], at[0] + a[2], at[1] + a[3]]);
            p.image(over.texture.id(), r, WHOLE, Color32::WHITE);
        }
    }
}

/// All that lies over what is in hand.
pub(super) fn paint_above(p: &egui::Painter, e: &PhotoEditor, map: Map) {
    let size = e.h.now().size;
    if let Some(above) = e.above.as_ref().and_then(|a| a.texture.as_ref()) {
        p.image(above.id(), map.area([0.0, 0.0, size.0 as f32, size.1 as f32]), WHOLE, Color32::WHITE);
    }
}

fn draw(ctx: &egui::Context, e: &mut PhotoEditor, like: Mark, scale: f32, below: u64, shape: Shape) {
    let (picture, area) = if like.kind == Kind::Blur {
        let Some((part, picture)) = photo::covered(&e.shown, &like) else {
            e.over = None;
            return;
        };
        let [l, t] = [part[0] as f32 - like.points[0][0], part[1] as f32 - like.points[0][1]];
        (pixels(&picture), [l, t, l + part[2] as f32, t + part[3] as f32])
    } else {
        let Some(s) = photo::sprite(&like, e.h.now().size, scale) else {
            e.over = None;
            return;
        };
        let [w, h] = [s.picture.width() as f32 / s.scale, s.picture.height() as f32 / s.scale];
        (mixed(&s.picture), [s.at[0], s.at[1], s.at[0] + w, s.at[1] + h])
    };
    match &mut e.over {
        Some(over) => {
            rewarp::ui_kit::replace_picture(&mut over.texture, picture, TextureOptions::LINEAR);
            (over.like, over.scale, over.below, over.area, over.shape) = (like, scale, below, area, shape);
        }
        None => {
            let texture = ctx.load_texture("photo_over", picture, TextureOptions::LINEAR);
            e.over = Some(Drawn { like, scale, below, texture, area, shape });
        }
    }
}
