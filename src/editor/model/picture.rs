//! Where the pictures sit in the frame.

use super::*;
use crate::motion_blur::Exposure;

/// So many pictures the shutter is open for at most.
const LONGEST: f64 = 4.0;
/// Over so many pictures to each side uneven movement is made even.
const EVEN: f64 = 3.0;

impl Project {
    /// Width of the finished picture by its height.
    pub fn aspect(&self) -> f32 {
        let (w, h) = self.canvas();
        w as f32 / h as f32
    }

    // --- picture ---------------------------------------------------------

    /// Size of the finished video before any scaling, both even.
    pub fn canvas(&self) -> (u32, u32) {
        // The first video decides; a picture only when there is nothing else.
        let first = self.all_parts().find(|p| !self.media[p.media].still).or_else(|| self.all_parts().next());
        let (w, h) = first.map_or((1920, 1080), |p| {
            let m = &self.media[p.media];
            (m.width.max(16), m.height.max(16))
        });
        let short = w.min(h);
        let long = |a: u32, b: u32| short * a / b;
        let (w, h) = match self.shape {
            Shape::Original => (w, h),
            Shape::Wide => (long(16, 9), short),
            Shape::Tall => (short, long(16, 9)),
            Shape::Square => (short, short),
            Shape::Portrait => (short, long(5, 4)),
        };
        (w & !1, h & !1)
    }

    /// Size of a part's picture as shares of a frame, before its own zoom.
    pub fn base_size(&self, p: &Part, shape: f32) -> (f32, f32) {
        let m = &self.media[p.media];
        let own = m.width.max(1) as f32 / m.height.max(1) as f32;
        let wider = own > shape;
        // What lies on top of something is never cut to fill.
        let fill = self.edges == Edges::Fill && (self.parts.is_empty() || self.layer(p.id).is_none());
        let (w, h) = if fill == wider { (own / shape, 1.0) } else { (1.0, shape / own) };
        // Nearly the same shape: no hairline bars.
        let near = (own / shape - 1.0).abs() < 0.01;
        if near { (1.0, 1.0) } else { (w, h) }
    }

    /// The zooms at which a part shows whole, and fills the frame.
    pub fn fit_and_fill(&self, p: &Part) -> (f32, f32) {
        let (w, h) = self.base_size(p, self.aspect());
        let [_, _, pw, ph] = p.piece();
        let (w, h) = (w * pw, h * ph);
        (1.0 / w.max(h), 1.0 / w.min(h))
    }

    /// Back in the middle: as large as fits, or filling the frame if all are.
    /// What was drawn or hides something goes back to its own place.
    pub fn settled(&self, p: &Part, drawn: bool) -> Part {
        let mut out = p.clone();
        out.reset_picture();
        if p.crop.is_some() && !drawn {
            let (fit, fill) = self.fit_and_fill(p);
            let fills = self.edges == Edges::Fill && self.layer(p.id).is_none();
            (out.zoom, out.pos) = (if fills { fill } else { fit }.clamp(ZOOM.0, ZOOM.1), middle());
        }
        out
    }

    /// Shows only a piece of a picture. On the main track that then fits the
    /// frame; on one above it stays where it was.
    pub fn crop(&mut self, id: u64, piece: Option<[f32; 4]>) {
        let shape = self.aspect();
        let Some(old) = self.any(id).cloned() else { return };
        let mut new = Part { crop: piece, ..old.clone() };
        if self.layer(id).is_none() {
            new = Part { turn: old.turn, ..self.settled(&new, false) };
        } else {
            let (w, h) = self.base_size(&old, shape);
            let (from, to) = (old.home(), new.home());
            let by = ((to.0 - from.0) * w * old.zoom * shape, (to.1 - from.1) * h * old.zoom);
            let (sin, cos) = old.turn.to_radians().sin_cos();
            new.pos = (old.pos.0 + (by.0 * cos - by.1 * sin) / shape, old.pos.1 + by.0 * sin + by.1 * cos);
        }
        if let Some(p) = self.any_mut(id) {
            *p = new;
        }
    }

    /// What shows of a part's picture in a frame, neither cut nor turned.
    pub fn whole(&self, p: &Part, shape: f32) -> [f32; 4] {
        let (w, h) = self.base_size(p, shape);
        let zoom = p.zoom.clamp(ZOOM.0, ZOOM.1);
        let [_, _, pw, ph] = p.piece();
        let (w, h) = (w * pw * zoom, h * ph * zoom);
        // A bit of it always stays in the frame.
        let keep = |at: f32, size: f32| at.clamp(0.05 - size / 2.0, 0.95 + size / 2.0);
        [keep(p.pos.0, w) - w / 2.0, keep(p.pos.1, h) - h / 2.0, w, h]
    }

    /// Where a part goes in a picture of the given shape (width / height).
    pub fn place(&self, p: &Part, shape: f32) -> Placed {
        let [x, y, w, h] = self.whole(p, shape);
        let turn = p.turn;
        if turn != 0.0 {
            return Placed { from: p.piece(), to: [x, y, w, h], turn };
        }
        // What reaches beyond the frame is cut off.
        let axis = |at: f32, size: f32| {
            let (a, b) = (at.max(0.0), (at + size).min(1.0));
            ((a - at) / size, (b - a) / size, a, b - a)
        };
        let (fx, fw, tx, tw) = axis(x, w);
        let (fy, fh, ty, th) = axis(y, h);
        let [px, py, pw, ph] = p.piece();
        Placed { from: [px + fx * pw, py + fy * ph, fw * pw, fh * ph], to: [tx, ty, tw, th], turn }
    }

    /// The highest frame rate among the clips used.
    pub fn top_fps(&self) -> u32 {
        self.all_parts().map(|p| self.media[p.media].fps).max().unwrap_or(60).clamp(10, 240)
    }

    pub fn has_blur(&self) -> bool {
        self.all_parts().any(|p| !self.shutter(p, self.top_fps()).is_none())
    }

    /// Whether the videos do not all have the same motion blur.
    pub fn blurs_differ(&self) -> bool {
        let mut all = self.all_parts().filter(|p| !self.media[p.media].still).map(|p| p.blur);
        let first = all.next();
        all.any(|blur| Some(blur) != first)
    }

    /// What the shutter lets in for each picture of a part, in seconds of its
    /// file. `fps`: of the video that is made of it.
    pub fn shutter(&self, part: &Part, fps: u32) -> Exposure {
        let m = &self.media[part.media];
        if m.still || part.blur.is_nan() || part.blur <= 0.0 {
            return Exposure::NONE;
        }
        // Slowed down, each picture of the file is shown several times, and the
        // blur still reaches to the next one. With more than 60 pictures a second
        // it is as long as with 60, so it looks even smoother and not sharper.
        let own = 1.0 / f64::from(if m.fps == 0 { 60 } else { m.fps });
        let shown = f64::from(part.speed) / f64::from(fps.clamp(1, 60));
        let usual = own.max(shown);
        let (from, to) = self.uncut_around(part);
        Exposure { open: f64::from(part.blur.min(1.0)) * LONGEST * usual, even: EVEN * usual, usual, from, to }
    }

    /// Part `i` goes on where the one before it ends, in the same way: it was
    /// split off and not changed.
    pub(crate) fn reads_on(&self, i: usize) -> bool {
        let like = |a: &Part, b: &Part| (a.speed, a.blur) == (b.speed, b.blur);
        self.joined(i) && like(&self.parts[i - 1], &self.parts[i])
    }

    /// From where to where the file of a part plays without a cut.
    fn uncut_around(&self, part: &Part) -> (f64, f64) {
        let Some(i) = self.parts.iter().position(|p| p.id == part.id) else { return (part.start, part.end) };
        let first = (1..=i).rev().take_while(|n| self.reads_on(*n)).last().map_or(i, |n| n - 1);
        let last = (i + 1..self.parts.len()).take_while(|n| self.reads_on(*n)).last().unwrap_or(i);
        (self.parts[first].start, self.parts[last].end)
    }
}
