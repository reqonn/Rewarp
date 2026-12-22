//! Areas made unreadable on a video that goes on moving. The preview and the
//! finished file work them out from the same few points of what lies below.

use super::canvas::soften;
use super::model::Hides;

/// The colours of an area, few enough that nothing can be read out of them.
pub struct Cells {
    pub cols: usize,
    pub rows: usize,
    pub colors: Vec<[f32; 3]>,
}

/// `size`: of the area, in pixels of a picture that is `tall`. `look` gives the
/// colour at a place in the area, 0 to 1 across and down.
pub fn cells(size: (f32, f32), tall: f32, how: &Hides, look: impl Fn(f32, f32) -> [f32; 3] + Sync) -> Cells {
    const POINTS: usize = 5;
    // Blurring small dots afterwards spreads each over about this many.
    const SPREAD: f32 = 3.4;
    let each = (how.much * tall / if how.soft { SPREAD } else { 1.0 }).max(2.0);
    let count = |long: f32| ((long / each).ceil() as usize).clamp(1, 200);
    let (cols, rows) = (count(size.0), count(size.1));
    let mut colors = vec![[0.0_f32; 3]; cols * rows];
    crate::threads::on_rows(&mut colors, cols, cols * rows * POINTS * POINTS * 2, |first, some| {
        for (n, out) in some.iter_mut().enumerate() {
            let (row, col) = (first + n / cols, n % cols);
            let mut sum = [0.0_f32; 3];
            for n in 0..POINTS * POINTS {
                let at = |cell: usize, k: usize, all: usize| (cell as f32 + (k as f32 + 0.5) / POINTS as f32) / all as f32;
                let c = look(at(col, n % POINTS, cols), at(row, n / POINTS, rows));
                (0..3).for_each(|i| sum[i] += c[i]);
            }
            *out = sum.map(|v| v / (POINTS * POINTS) as f32);
        }
    });
    if how.soft {
        soften(&mut colors, cols, rows);
    }
    Cells { cols, rows, colors }
}

impl Cells {
    /// The colour at a place in the area, in squares or going over smoothly.
    fn at(&self, u: f32, v: f32, soft: bool) -> [f32; 3] {
        let cell = |x: usize, y: usize| self.colors[y.min(self.rows - 1) * self.cols + x.min(self.cols - 1)];
        let (x, y) = (u * self.cols as f32, v * self.rows as f32);
        if !soft {
            return cell(x as usize, y as usize);
        }
        let (x, y) = ((x - 0.5).max(0.0), (y - 0.5).max(0.0));
        let (ix, iy, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
        let four = [cell(ix, iy), cell(ix + 1, iy), cell(ix, iy + 1), cell(ix + 1, iy + 1)];
        std::array::from_fn(|i| {
            let [a, b, c, d] = four.map(|c| c[i]);
            (a + (b - a) * fx) * (1.0 - fy) + (c + (d - c) * fx) * fy
        })
    }
}

/// Hides an area of an NV12 picture: `to` as shares of it (left, top, width,
/// height), turned around its middle.
pub(super) fn on_nv12(nv12: &mut [u8], (fw, fh): (usize, usize), to: [f32; 4], turn: f32, how: &Hides, level: f32) {
    let (w, h) = (to[2] * fw as f32, to[3] * fh as f32);
    let middle = ((to[0] + to[2] / 2.0) * fw as f32, (to[1] + to[3] / 2.0) * fh as f32);
    let (sin, cos) = turn.to_radians().sin_cos();
    let uv_at = |x: usize, y: usize| fw * fh + y / 2 * fw + (x & !1);
    let cells = cells((w, h), fh as f32, how, |u, v| {
        let (dx, dy) = ((u - 0.5) * w, (v - 0.5) * h);
        let side = |v: f32, most: usize| (v.max(0.0) as usize).min(most - 1);
        let (x, y) = (side(middle.0 + dx * cos - dy * sin, fw), side(middle.1 + dx * sin + dy * cos, fh));
        let o = uv_at(x, y);
        [nv12[y * fw + x], nv12[o], nv12[o + 1]].map(f32::from)
    });
    // The upright area around the turned one.
    let (rx, ry) = ((w * cos.abs() + h * sin.abs()) / 2.0, (w * sin.abs() + h * cos.abs()) / 2.0);
    let side = |v: f32, most: usize| (v.max(0.0) as usize).min(most);
    let (x0, x1) = (side((middle.0 - rx).floor(), fw), side((middle.0 + rx).ceil(), fw));
    let (y0, y1) = (side((middle.1 - ry).floor(), fh), side((middle.1 + ry).ceil(), fh));
    let mix = |o: &mut u8, v: f32| *o = (f32::from(*o) * (1.0 - level) + v * level + 0.5) as u8;
    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (x as f32 + 0.5 - middle.0, y as f32 + 0.5 - middle.1);
            let (u, v) = ((dx * cos + dy * sin) / w + 0.5, (dy * cos - dx * sin) / h + 0.5);
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                continue;
            }
            let c = cells.at(u, v, how.soft);
            mix(&mut nv12[y * fw + x], c[0]);
            if x % 2 == 0 && y % 2 == 0 {
                let o = uv_at(x, y);
                mix(&mut nv12[o], c[1]);
                mix(&mut nv12[o + 1], c[2]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Black and white stripes, four pixels each.
    fn stripes() -> Vec<u8> {
        let mut nv12 = vec![128_u8; 320 * 180 * 3 / 2];
        (0..320 * 180).for_each(|i| nv12[i] = if i % 320 / 4 % 2 == 0 { 16 } else { 235 });
        nv12
    }

    #[test]
    fn stripes_cannot_be_seen_any_more_and_the_rest_is_whole() {
        for (soft, turn) in [(false, 0.0), (true, 0.0), (false, 30.0)] {
            let mut nv12 = stripes();
            on_nv12(&mut nv12, (320, 180), [0.25, 0.25, 0.5, 0.5], turn, &Hides { soft, much: 0.1 }, 1.0);
            let middle: Vec<u8> = (150..170).map(|x| nv12[90 * 320 + x]).collect();
            assert!(middle.iter().all(|v| (90..165).contains(v)), "{soft} {turn} {middle:?}");
            assert_eq!(nv12[..320], stripes()[..320]);
        }
        let mut half = stripes();
        on_nv12(&mut half, (320, 180), [0.25, 0.25, 0.5, 0.5], 0.0, &Hides { soft: false, much: 0.1 }, 0.0);
        assert!(half == stripes(), "faded out");
    }
}
