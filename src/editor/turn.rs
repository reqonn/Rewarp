//! Puts a picture into an NV12 frame anywhere, at any angle and partly see-
//! through, with smooth edges. Pictures that simply fill the frame do not come
//! through here.

use super::model::Placed;

/// Draws `pic` (w x h) into `out` where `to` says, turned around its middle.
pub(super) fn blend(pic: &[u8], (w, h): (usize, usize), out: &mut [u8], (fw, fh): (usize, usize), to: &Placed, level: f32) {
    let (pic_y, pic_uv) = pic.split_at(w * h);
    let (out_y, out_uv) = out.split_at_mut(fw * fh);
    plane::<1>(pic_y, (w, h), out_y, (fw, fh), to, level);
    plane::<2>(pic_uv, (w / 2, h / 2), out_uv, (fw / 2, fh / 2), to, level);
}

/// The pixels along one side of a frame that something reaches: `middle`, and
/// how far to both sides of it. One more on each side, for rounding.
fn reached(middle: f32, half: f32, most: usize) -> std::ops::Range<usize> {
    let side = |v: f32| (v.max(0.0) as usize).min(most);
    side(middle - half - 1.0)..side(middle + half + 2.0)
}

/// One plane with `N` values per pixel, only where the picture lies.
fn plane<const N: usize>(pic: &[u8], (w, h): (usize, usize), out: &mut [u8], (fw, fh): (usize, usize), to: &Placed, level: f32) {
    let (sin, cos) = to.turn.to_radians().sin_cos();
    let [x, y, tw, th] = to.to;
    let (mx, my) = ((x + tw / 2.0) * fw as f32, (y + th / 2.0) * fh as f32);
    // Pixels of the picture per pixel of the frame.
    let (kx, ky) = (w as f32 / (tw * fw as f32), h as f32 / (th * fh as f32));
    // The upright area around the turned picture, with its soft edge.
    let (hw, hh) = (tw * fw as f32 / 2.0 + 0.5, th * fh as f32 / 2.0 + 0.5);
    let columns = reached(mx, hw * cos.abs() + hh * sin.abs(), fw);
    let rows = reached(my, hw * sin.abs() + hh * cos.abs(), fh);
    if columns.is_empty() || rows.is_empty() {
        return;
    }
    // Mixing one pixel is worth a few steps.
    let steps = columns.len() * rows.len() * N * 6;
    crate::threads::on_rows(&mut out[rows.start * fw * N..rows.end * fw * N], fw * N, steps, |first, some| {
        for (r, line) in some.chunks_exact_mut(fw * N).enumerate() {
            let dy = (rows.start + first + r) as f32 + 0.5 - my;
            for (c, px) in line.as_chunks_mut::<N>().0.iter_mut().enumerate().take(columns.end).skip(columns.start) {
                let dx = c as f32 + 0.5 - mx;
                // Distance from the middle along the picture's own sides.
                let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
                let inside = (tw * fw as f32 / 2.0 - u.abs() + 0.5).min(th * fh as f32 / 2.0 - v.abs() + 0.5);
                if inside <= 0.0 {
                    continue;
                }
                let sx = (u * kx + w as f32 / 2.0 - 0.5).clamp(0.0, w as f32 - 1.0);
                let sy = (v * ky + h as f32 / 2.0 - 0.5).clamp(0.0, h as f32 - 1.0);
                let (ix, iy) = ((sx as usize).min(w.saturating_sub(2)), (sy as usize).min(h.saturating_sub(2)));
                let (fx, fy) = (sx - ix as f32, sy - iy as f32);
                let a = inside.min(1.0) * level;
                for (i, o) in px.iter_mut().enumerate() {
                    let at = |x: usize, y: usize| f32::from(pic[(y * w + x) * N + i]);
                    let top = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
                    let low = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
                    let new = top * (1.0 - fy) + low * fy;
                    *o = (f32::from(*o) * (1.0 - a) + new * a + 0.5) as u8;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_moves_the_corners() {
        // 64x64, bright in the top left quarter.
        let (w, h) = (64, 64);
        let mut pic = vec![128_u8; w * h * 3 / 2];
        for y in 0..h {
            for x in 0..w {
                pic[y * w + x] = if x < 32 && y < 32 { 200 } else { 50 };
            }
        }
        let mut out = vec![16_u8; w * h * 3 / 2];
        let to = Placed { from: [0.0, 0.0, 1.0, 1.0], to: [0.0, 0.0, 1.0, 1.0], turn: 90.0 };
        blend(&pic, (w, h), &mut out, (w, h), &to, 1.0);
        assert_eq!((out[10 * w + 10], out[10 * w + 50], out[50 * w + 50]), (50, 200, 50));
        // Half size, 45 degrees: the frame's corners stay as they were.
        let mut out = vec![16_u8; w * h * 3 / 2];
        blend(&pic, (w, h), &mut out, (w, h), &Placed { to: [0.25, 0.25, 0.5, 0.5], turn: 45.0, ..to }, 1.0);
        assert_eq!((out[0], out[17 * w + 17]), (16, 16));
        assert_eq!(out[20 * w + 32], 200);
    }

    #[test]
    fn all_of_a_picture_is_drawn_wherever_it_lies() {
        let (fw, fh, w, h) = (160_usize, 90_usize, 32_usize, 32_usize);
        let pic = vec![200_u8; w * h * 3 / 2];
        for (x, y) in [(0.3, 0.4), (-0.1, -0.1), (0.9, 0.85), (2.0, 0.2)] {
            for turn in [0.0, 30.0, 90.0, -135.0] {
                let mut out = vec![16_u8; fw * fh * 3 / 2];
                let to = Placed { from: [0.0, 0.0, 1.0, 1.0], to: [x, y, 0.2, 0.2], turn };
                blend(&pic, (w, h), &mut out, (fw, fh), &to, 1.0);
                let (sin, cos) = turn.to_radians().sin_cos();
                let middle = ((x + 0.1) * fw as f32, (y + 0.1) * fh as f32);
                for (i, v) in out[..fw * fh].iter().enumerate() {
                    let (dx, dy) = ((i % fw) as f32 + 0.5 - middle.0, (i / fw) as f32 + 0.5 - middle.1);
                    let (u, v_) = (dx * cos + dy * sin, dy * cos - dx * sin);
                    let inside = (16.0 - u.abs()).min(9.0 - v_.abs());
                    // Right at the edge it is somewhere between.
                    assert!(if inside > 0.6 { *v == 200 } else { inside > -0.6 || *v == 16 }, "{x} {y} {turn}: {i} is {v}");
                }
            }
        }
    }
}
