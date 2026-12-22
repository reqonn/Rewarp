//! Changes the colours of a picture: in the finished file on NV12, in the
//! preview on RGB. Both do the same sum, so they look alike.

use egui::Color32;

use super::model::Look;

/// The sum, worked out once per picture.
struct Sum {
    /// Contrast around the middle, and what is added to the brightness (0-255).
    k: f32,
    add: f32,
    /// Strength of the colours, and what is added to them (TV-range chroma).
    sat: f32,
    u: f32,
    v: f32,
}

fn sum(l: &Look) -> Sum {
    Sum {
        k: 1.0 + l.contrast * 0.6,
        add: l.light * 60.0,
        sat: (1.0 + l.color).max(0.0),
        u: -14.0 * l.warmth,
        v: 11.0 * l.warmth,
    }
}

/// Packed NV12 (BT.709, TV range), `w` x `h`.
pub(super) fn on_nv12(d: &mut [u8], w: usize, h: usize, l: &Look) {
    if l.is_plain() {
        return;
    }
    let s = sum(l);
    let table = |f: &dyn Fn(f32) -> f32| -> Vec<u8> { (0..256).map(|v| f(v as f32).round().clamp(0.0, 255.0) as u8).collect() };
    // 219 steps of brightness stand for 255.
    let y = table(&|v| ((v - 126.0) * s.k + 126.0 + s.add * 219.0 / 255.0).clamp(16.0, 235.0));
    let u = table(&|v| (v - 128.0) * s.sat + 128.0 + s.u);
    let v = table(&|v| (v - 128.0) * s.sat + 128.0 + s.v);
    let (luma, chroma) = d.split_at_mut(w * h);
    luma.iter_mut().for_each(|p| *p = y[*p as usize]);
    for c in chroma.as_chunks_mut::<2>().0 {
        *c = [u[c[0] as usize], v[c[1] as usize]];
    }
}

/// The same on a picture of the preview, on a few threads.
pub fn on_rgb(d: &mut [Color32], l: &Look) {
    if l.is_plain() || d.is_empty() {
        return;
    }
    let s = sum(l);
    on_threads(d, |p| {
        let [r, g, b] = s.of([p.r(), p.g(), p.b()]);
        *p = Color32::from_rgb(r, g, b);
    });
}

/// The same on red, green, blue and opacity, one byte each.
pub fn on_rgba(d: &mut [u8], l: &Look) {
    if !l.is_plain() {
        let s = sum(l);
        on_threads(d.as_chunks_mut::<4>().0, |p| {
            let [r, g, b] = s.of([p[0], p[1], p[2]]);
            *p = [r, g, b, p[3]];
        });
    }
}

impl Sum {
    fn of(&self, c: [u8; 3]) -> [u8; 3] {
        let warm = [1.793 * self.v, -0.213 * self.u - 0.533 * self.v, 2.112 * self.u];
        let c = c.map(f32::from);
        let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let new = (y - 128.0) * self.k + 128.0 + self.add;
        std::array::from_fn(|i| (new + (c[i] - y) * self.sat + warm[i] + 0.5).clamp(0.0, 255.0) as u8)
    }
}

fn on_threads<T: Send>(d: &mut [T], change: impl Fn(&mut T) + Sync) {
    if d.is_empty() {
        return;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
    std::thread::scope(|t| {
        for part in d.chunks_mut(d.len().div_ceil(threads)) {
            let change = &change;
            t.spawn(move || part.iter_mut().for_each(change));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_changes_nothing_and_grey_has_no_colour() {
        let mut a = [Color32::from_rgb(200, 40, 90); 8];
        on_rgb(&mut a, &Look::default());
        assert_eq!(a[0], Color32::from_rgb(200, 40, 90));
        on_rgb(&mut a, &Look { color: -1.0, ..Look::default() });
        assert!(a[0].r() == a[0].g() && a[0].g() == a[0].b());
        let mut d = vec![100, 100, 100, 100, 90, 180];
        on_nv12(&mut d, 2, 2, &Look { color: -1.0, light: 0.5, ..Look::default() });
        assert!(d[0] > 110 && d[4..] == [128, 128]);
    }
}
