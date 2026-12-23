//! Scales and converts video pictures on the processor, for the times the
//! graphics card cannot do it.
//!
//! Everything comes out as tightly packed NV12: one byte of brightness (luma)
//! per pixel, then one U and V pair (chroma) for every 2x2 block. Decoder
//! buffers are messier: rows have padding, there can be spare rows between the
//! two planes, and a buffer can be cut short. `Plane` hides all of that, so the
//! code that does the maths only ever sees whole rows of visible pixels.

use std::ops::Range;

const BLACK_LUMA: u8 = 16;
const BLACK_CHROMA: u8 = 128;

/// A picture as a decoder left it in memory.
pub struct Picture<'a> {
    pub bytes: &'a [u8],
    /// Bytes from the start of one row to the start of the next.
    pub stride: usize,
    /// Rows the first plane has in memory, padding included. 0 when unknown.
    pub rows: usize,
    /// Visible width and height.
    pub size: (usize, usize),
}

/// The visible part of one plane.
struct Plane<'a> {
    bytes: &'a [u8],
    stride: usize,
    rows: usize,
    /// Stands in for rows the buffer does not have. Its length is the length
    /// of a visible row in bytes.
    black: Vec<u8>,
}

impl Plane<'_> {
    fn row(&self, y: usize) -> &[u8] {
        let start = y.saturating_mul(self.stride);
        self.bytes
            .get(start..)
            .and_then(|rest| rest.get(..self.black.len()))
            .unwrap_or(&self.black)
    }
}

/// Scales NV12 to `to`, written tightly packed into `out`.
pub fn resize_nv12(from: &Picture, to: (usize, usize), out: &mut [u8]) {
    let (width, height) = to;
    let (luma, chroma) = planes(from, 1);
    let (luma_out, chroma_out) = out.split_at_mut((width * height).min(out.len()));
    if from.size == to {
        convert_rows(&luma, width, luma_out, <[u8]>::copy_from_slice);
        convert_rows(&chroma, width, chroma_out, <[u8]>::copy_from_slice);
    } else {
        shrink_or_repeat::<1>(&luma, (width, height), luma_out);
        shrink_or_repeat::<2>(&chroma, (width / 2, height / 2), chroma_out);
    }
}

/// Turns 10-bit P010 into 8-bit NV12 of the same size.
pub fn nv12_from_p010(from: &Picture, out: &mut Vec<u8>) {
    // Little endian with the value in the top bits: the second byte of each
    // sample is exactly the 8 bits to keep.
    fn keep_high_bytes(to: &mut [u8], from: &[u8]) {
        for (to, sample) in to.iter_mut().zip(from.as_chunks::<2>().0) {
            *to = sample[1];
        }
    }
    let width = from.size.0;
    let (luma, chroma) = planes(from, 2);
    let (luma_out, chroma_out) = fit_nv12(out, from.size);
    convert_rows(&luma, width, luma_out, keep_high_bytes);
    convert_rows(&chroma, width, chroma_out, keep_high_bytes);
}

/// Turns BGRA into NV12 of the same size (BT.709, limited range).
pub fn nv12_from_bgra(from: &Picture, out: &mut Vec<u8>) {
    let (width, height) = from.size;
    let row_bytes = width * 4;
    let pixels = Plane {
        bytes: from.bytes,
        stride: stride_in_bytes(from.stride, row_bytes, 4),
        rows: height,
        black: vec![0; row_bytes],
    };
    let (luma_out, chroma_out) = fit_nv12(out, from.size);
    convert_rows(&pixels, width, luma_out, bgra_to_luma);
    for (y, to) in chroma_out.chunks_exact_mut(width.max(1)).enumerate() {
        bgra_to_chroma(to, pixels.row(y * 2), pixels.row(y * 2 + 1));
    }
}

/// Finds the luma and chroma planes of a two-plane picture.
fn planes<'a>(from: &Picture<'a>, sample_bytes: usize) -> (Plane<'a>, Plane<'a>) {
    let (width, height) = from.size;
    let row_bytes = width * sample_bytes;
    let stride = stride_in_bytes(from.stride, row_bytes, sample_bytes);
    let chroma_start = stride.saturating_mul(luma_rows(from, stride));
    let plane = |bytes, rows, black| Plane {
        bytes,
        stride,
        rows,
        black: vec![black; row_bytes],
    };
    let chroma = from.bytes.get(chroma_start..).unwrap_or_default();
    (
        plane(from.bytes, height, BLACK_LUMA),
        plane(chroma, height / 2, BLACK_CHROMA),
    )
}

/// Rows of luma in memory, which decides where chroma starts.
fn luma_rows(from: &Picture, stride: usize) -> usize {
    let (length, height) = (from.bytes.len(), from.size.1);
    let luma_bytes = stride.saturating_mul(from.rows);
    if from.rows >= height && luma_bytes.saturating_add(luma_bytes / 2) <= length {
        return from.rows;
    }
    // Unknown or impossible: luma is two thirds of the whole buffer.
    let guess = length * 2 / stride.max(1).saturating_mul(3);
    (guess & !1).max(height)
}

/// Some callers count the stride in pixels. It then looks shorter than a row.
fn stride_in_bytes(stride: usize, row_bytes: usize, pixel_bytes: usize) -> usize {
    if stride < row_bytes {
        (stride * pixel_bytes).max(row_bytes)
    } else {
        stride
    }
}

/// Sizes `out` for an NV12 picture and splits it into luma and chroma.
fn fit_nv12(out: &mut Vec<u8>, (width, height): (usize, usize)) -> (&mut [u8], &mut [u8]) {
    let luma_bytes = width * height;
    out.resize(luma_bytes + width * (height / 2), 0);
    out.split_at_mut(luma_bytes)
}

/// Runs `convert(output row, source row)` over a plane that keeps its size.
fn convert_rows(from: &Plane, width: usize, out: &mut [u8], convert: impl Fn(&mut [u8], &[u8])) {
    if width == 0 {
        return;
    }
    for (y, to) in out.chunks_exact_mut(width).take(from.rows).enumerate() {
        convert(to, from.row(y));
    }
}

/// Box filter for a plane with `N` interleaved channels. `to` is in pixels.
fn shrink_or_repeat<const N: usize>(from: &Plane, to: (usize, usize), out: &mut [u8]) {
    let (width, height) = (from.black.len() / N, from.rows);
    if width == 0 || height == 0 || to.0 == 0 {
        return;
    }
    let columns: Vec<_> = (0..to.0).map(|x| covered(x, width, to.0)).collect();
    let mut sums = vec![0u32; width * N];
    for (y, to_row) in out.chunks_exact_mut(to.0 * N).take(to.1).enumerate() {
        // Adding whole rows first keeps the hot loop simple enough for the
        // compiler to do many pixels at once.
        let rows = covered(y, height, to.1);
        let row_count = rows.len();
        sums.fill(0);
        for row in rows {
            for (sum, &value) in sums.iter_mut().zip(from.row(row)) {
                *sum += u32::from(value);
            }
        }
        for (pixel, columns) in to_row.as_chunks_mut::<N>().0.iter_mut().zip(&columns) {
            let area = (row_count * columns.len()) as u32;
            let mut totals = [area / 2; N]; // half the divisor, to round
            for cell in sums[columns.start * N..columns.end * N].as_chunks::<N>().0 {
                for (total, sum) in totals.iter_mut().zip(cell) {
                    *total += sum;
                }
            }
            for (value, total) in pixel.iter_mut().zip(totals) {
                *value = (total / area) as u8;
            }
        }
    }
}

/// Scales NV12 to a larger size, smoothly. Slower than `resize_nv12`: for a
/// picture that is drawn once.
pub fn enlarge_nv12(from: &Picture, to: (usize, usize), out: &mut [u8]) {
    let (width, height) = to;
    let (luma, chroma) = planes(from, 1);
    let (luma_out, chroma_out) = out.split_at_mut((width * height).min(out.len()));
    enlarge::<1>(&luma, (width, height), luma_out);
    enlarge::<2>(&chroma, (width / 2, height / 2), chroma_out);
}

/// Every output pixel is a mix of the four around its place in the source.
fn enlarge<const N: usize>(from: &Plane, to: (usize, usize), out: &mut [u8]) {
    let (width, height) = (from.black.len() / N, from.rows);
    if width == 0 || height == 0 || to.0 == 0 {
        return;
    }
    let between = |at: usize, source: usize, output: usize| {
        let place = ((at as f32 + 0.5) * source as f32 / output as f32 - 0.5).clamp(0.0, (source - 1) as f32);
        let first = place as usize;
        (first, (first + 1).min(source - 1), place.fract())
    };
    let columns: Vec<_> = (0..to.0).map(|x| between(x, width, to.0)).collect();
    for (y, to_row) in out.chunks_exact_mut(to.0 * N).take(to.1).enumerate() {
        let (upper, lower, down) = between(y, height, to.1);
        let (upper, lower) = (from.row(upper), from.row(lower));
        for (pixel, &(left, right, along)) in to_row.as_chunks_mut::<N>().0.iter_mut().zip(&columns) {
            for (c, value) in pixel.iter_mut().enumerate() {
                let mix = |row: &[u8]| f32::from(row[left * N + c]) * (1.0 - along) + f32::from(row[right * N + c]) * along;
                *value = (mix(upper) * (1.0 - down) + mix(lower) * down + 0.5) as u8;
            }
        }
    }
}

/// Source positions behind output position `at`, never none.
fn covered(at: usize, source: usize, output: usize) -> Range<usize> {
    let start = at * source / output;
    start..((at + 1) * source / output).max(start + 1)
}

// BT.709 weights for limited range, times 65536, in the order B, G, R. The
// chroma rows add up to zero so that grey stays exactly grey.
const Y_WEIGHTS: [i32; 3] = [4064, 40254, 11966];
const U_WEIGHTS: [i32; 3] = [28785, -22189, -6596];
const V_WEIGHTS: [i32; 3] = [-2640, -26145, 28785];

/// Weighs a colour that is `1 << (shift - 16)` pixels added up, and rounds.
fn weigh(bgr: [i32; 3], weights: [i32; 3], shift: u32, offset: u8) -> u8 {
    let sum = bgr[0] * weights[0] + bgr[1] * weights[1] + bgr[2] * weights[2];
    (((sum + (1 << (shift - 1))) >> shift) + i32::from(offset)) as u8
}

fn bgra_to_luma(to: &mut [u8], from: &[u8]) {
    for (to, pixel) in to.iter_mut().zip(from.as_chunks::<4>().0) {
        let bgr = [pixel[0], pixel[1], pixel[2]].map(i32::from);
        *to = weigh(bgr, Y_WEIGHTS, 16, BLACK_LUMA);
    }
}

fn bgra_to_chroma(to: &mut [u8], upper: &[u8], lower: &[u8]) {
    let blocks = upper
        .as_chunks::<8>()
        .0
        .iter()
        .zip(lower.as_chunks::<8>().0);
    for (to, (up, low)) in to.as_chunks_mut::<2>().0.iter_mut().zip(blocks) {
        let add = |c: usize| {
            [up[c], up[c + 4], low[c], low[c + 4]]
                .map(i32::from)
                .iter()
                .sum()
        };
        let bgr = [add(0), add(1), add(2)];
        // Two more bits of shift divide the four added pixels by four.
        to[0] = weigh(bgr, U_WEIGHTS, 18, BLACK_CHROMA);
        to[1] = weigh(bgr, V_WEIGHTS, 18, BLACK_CHROMA);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(bytes: &[u8], stride: usize, rows: usize, size: (usize, usize)) -> Picture<'_> {
        Picture {
            bytes,
            stride,
            rows,
            size,
        }
    }

    fn resized(from: &Picture, to: (usize, usize)) -> Vec<u8> {
        let mut out = vec![7; to.0 * to.1 * 3 / 2];
        resize_nv12(from, to, &mut out);
        out
    }

    #[test]
    fn spare_rows_do_not_shift_chroma() {
        let (stride, size) = (1536, (1440, 1080));
        // 255 marks padding, which must never show up.
        let mut bytes = vec![255; stride * 1088 * 3 / 2];
        for row in bytes.chunks_mut(stride).take(1080) {
            row[..1440].fill(50);
        }
        for row in bytes[stride * 1088..].chunks_mut(stride).take(540) {
            row[..1440]
                .chunks_mut(2)
                .for_each(|uv| uv.copy_from_slice(&[90, 200]));
        }
        // Known, unknown, too small and impossibly large row counts.
        for rows in [1088, 0, 100, 5000, usize::MAX] {
            for to in [size, (1920, 1080), (720, 540)] {
                let out = resized(&picture(&bytes, stride, rows, size), to);
                let (luma, chroma) = out.split_at(to.0 * to.1);
                assert!(luma.iter().all(|&v| v == 50));
                assert!(chroma.chunks(2).all(|uv| uv == [90, 200]));
            }
        }
    }

    #[test]
    fn halving_averages_and_rounds() {
        #[rustfmt::skip]
        let bytes = [
            10, 20, 1, 1,
            30, 40, 1, 3,
            0, 0, 255, 255,
            0, 1, 255, 255,
            10, 100, 20, 200,
            30, 100, 41, 201,
        ];
        let out = resized(&picture(&bytes, 4, 4, (4, 4)), (2, 2));
        assert_eq!(out, [25, 2, 0, 255, 25, 150]);
    }

    #[test]
    fn a_picture_file_is_enlarged_smoothly() {
        let bytes = [0, 100, 0, 100, 50, 60];
        let mut out = vec![0; 24];
        enlarge_nv12(&picture(&bytes, 2, 2, (2, 2)), (4, 4), &mut out);
        assert_eq!(out[..4], [0, 25, 75, 100]);
        assert_eq!(out[12..16], [0, 25, 75, 100]);
        assert_eq!(out[16..], [50, 60, 50, 60, 50, 60, 50, 60]);
    }

    #[test]
    fn enlarging_repeats() {
        let bytes = [1, 2, 3, 4, 50, 60];
        let out = resized(&picture(&bytes, 2, 2, (2, 2)), (4, 4));
        let luma = [1, 1, 2, 2, 1, 1, 2, 2, 3, 3, 4, 4, 3, 3, 4, 4];
        assert_eq!(out[..16], luma);
        assert_eq!(out[16..], [50, 60, 50, 60, 50, 60, 50, 60]);
    }

    #[test]
    fn p010_keeps_top_bits_with_either_stride() {
        // 10-bit samples, padded to 4 a row.
        let samples = [64, 940, 0, 0, 1023, 515, 0, 0, 512, 960, 0, 0u16];
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|v| (v << 6).to_le_bytes())
            .collect();
        let mut out = vec![9; 100];
        nv12_from_p010(&picture(&bytes, 8, 2, (2, 2)), &mut out);
        assert_eq!(out, [16, 235, 255, 128, 128, 240]);
        // Width 4, stride given as 4 pixels.
        nv12_from_p010(&picture(&bytes, 4, 2, (4, 2)), &mut out);
        assert_eq!(out, [16, 235, 0, 0, 255, 128, 0, 0, 128, 240, 0, 0]);
    }

    #[test]
    fn bgra_matches_bt709() {
        let known = [
            ([255, 255, 255, 255], [235, 128, 128]),
            ([0, 0, 0, 255], [16, 128, 128]),
            ([0, 0, 255, 255], [63, 102, 240]),
            ([0, 255, 0, 255], [173, 42, 26]),
            ([255, 0, 0, 255], [32, 240, 118]),
        ];
        for (pixel, [y, u, v]) in known {
            let mut out = Vec::new();
            nv12_from_bgra(&picture(&pixel.repeat(4), 8, 2, (2, 2)), &mut out);
            let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 1;
            assert_eq!(out.len(), 6);
            assert!(
                out.iter().zip(&[y, y, y, y, u, v]).all(near),
                "{pixel:?}: {out:?}"
            );
        }
    }

    #[test]
    fn bgra_chroma_is_the_block_average() {
        let (white, blue) = ([255u8, 255, 255, 255], [255u8, 0, 0, 255]);
        let bytes = [white, blue, blue, white].concat();
        let mut out = Vec::new();
        nv12_from_bgra(&picture(&bytes, 8, 2, (2, 2)), &mut out);
        assert_eq!(out, [235, 32, 32, 235, 184, 123]);
    }

    #[test]
    fn bgra_stride_in_pixels() {
        let row = |v: u8| [[v; 16], [99; 16]].concat(); // 4 visible, 4 padding
        let bytes = [row(255), row(0)].concat();
        let (mut in_bytes, mut again) = (Vec::new(), Vec::new());
        nv12_from_bgra(&picture(&bytes, 32, 2, (4, 2)), &mut in_bytes);
        nv12_from_bgra(&picture(&bytes, 8, 2, (4, 2)), &mut again);
        assert_eq!(
            in_bytes,
            [235, 235, 235, 235, 16, 16, 16, 16, 128, 128, 128, 128]
        );
        assert_eq!(in_bytes, again);
    }

    #[test]
    fn missing_rows_are_black() {
        let bytes = [200; 6]; // one and a half rows of 4
        let half = [[200; 4], [16; 4], [16; 4], [16; 4], [128; 4], [128; 4]].concat();
        assert_eq!(resized(&picture(&bytes, 4, 4, (4, 4)), (4, 4)), half);
        let small = resized(&picture(&bytes, 4, 4, (4, 4)), (2, 2));
        assert_eq!(small, [108, 108, 16, 16, 128, 128]);

        let black = [[16; 16].as_slice(), &[128; 8]].concat();
        let mut out = Vec::new();
        nv12_from_p010(&picture(&[], 8, 4, (4, 4)), &mut out);
        assert_eq!(out, black);
        nv12_from_bgra(&picture(&[1, 2, 3], 16, 0, (4, 4)), &mut out);
        assert_eq!(out, black);
    }

    #[test]
    fn odd_shapes_never_panic() {
        let bytes = [77; 300];
        let sides = [0, 1, 2, 3, 6];
        for (w, h) in sides.iter().flat_map(|&w| sides.map(|h| (w, h))) {
            for (length, stride) in [(0, 0), (5, 1), (40, 6), (300, 9), (300, usize::MAX)] {
                let from = picture(&bytes[..length], stride, h, (w, h));
                let mut out = Vec::new();
                nv12_from_p010(&from, &mut out);
                nv12_from_bgra(&from, &mut out);
                for to in sides.iter().flat_map(|&w| sides.map(|h| (w, h))) {
                    resize_nv12(&from, to, &mut [0; 54]);
                    resize_nv12(&from, to, &mut [0; 3]);
                }
            }
        }
    }
}
