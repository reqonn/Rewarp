//! How large the video gets, from the size of what is recorded and the settings.

use super::*;

pub(super) fn even(size: (u32, u32)) -> (u32, u32) {
    (size.0 & !1, size.1 & !1)
}

pub(super) fn usable(size: (u32, u32)) -> bool {
    size.0 >= MIN_SOURCE.0 && size.1 >= MIN_SOURCE.1
}

/// The best guess at the source's size before its first picture.
pub(super) fn source_size(native: bool, source: &Source, own: Option<(u32, u32)>, preset: (u32, u32)) -> (u32, u32) {
    let hint = source.size_hint.filter(|_| native);
    let screen = || source.window.filter(|_| native).and_then(monitor_size_of);
    [hint, own]
        .into_iter()
        .flatten()
        .find(|size| usable(*size))
        .or_else(|| screen().filter(|size| usable(*size)))
        .unwrap_or(preset)
}

pub(super) fn video_size(native: bool, upscale: bool, preset: (u32, u32), source: (u32, u32)) -> (u32, u32) {
    if native {
        source
    } else if upscale {
        preset
    } else {
        fit(preset, source)
    }
}

pub(super) fn size_of_area([left, top, right, bottom]: [u32; 4]) -> (u32, u32) {
    (right.saturating_sub(left), bottom.saturating_sub(top))
}

/// A part of the screen keeps its shape: no larger than the chosen
/// resolution, and large enough for every encoder.
pub(super) fn area_video_size(native: bool, preset: (u32, u32), area: (u32, u32)) -> (u32, u32) {
    const SMALLEST: f64 = 256.0;
    let (w, h) = (f64::from(area.0.max(1)), f64::from(area.1.max(1)));
    let down = if native { 1.0 } else { (f64::from(preset.0) / w).min(f64::from(preset.1) / h).min(1.0) };
    let up = (SMALLEST / (w * down).min(h * down)).max(1.0);
    // Whatever is very long and thin stays below what encoders take.
    let scale = (down * up).min(4096.0 / w.max(h));
    let size = |n: f64| (((n * scale).round() as u32) & !1).max(146);
    (size(w), size(h))
}

/// Wide sources (3:2, 16:10, 21:9) keep their shape. Narrower ones such as 4:3
/// get that of the preset: many play them stretched over a 16:9 screen.
pub(super) fn keeps_shape(source: (u32, u32)) -> bool {
    const NARROWEST: f64 = 1.49;
    let shape = f64::from(source.0) / f64::from(source.1.max(1));
    // 1366x768 and the like count as 16:9.
    shape >= NARROWEST && !same_shape(source, (16, 9), 0.01)
}

pub(super) fn same_shape(a: (u32, u32), b: (u32, u32), tolerance: f64) -> bool {
    let shape = |(w, h): (u32, u32)| f64::from(w.max(1)) / f64::from(h.max(1));
    (shape(a) / shape(b) - 1.0).abs() <= tolerance
}

/// Whether a video of the size `now` will not do for a source that wants
/// `wanted`. Below "Native" only another shape counts, not another size.
pub(super) fn needs_new_video(native: bool, now: (u32, u32), wanted: (u32, u32)) -> bool {
    if native { now != wanted } else { !same_shape(now, wanted, 0.02) }
}

/// The largest size within `preset` that does not enlarge the source.
pub(super) fn fit(preset: (u32, u32), source: (u32, u32)) -> (u32, u32) {
    if source.1 > 0 && keeps_shape(source) {
        let (w, h) = (f64::from(source.0), f64::from(source.1));
        let most = (f64::from(preset.0) / w).min(f64::from(preset.1) / h);
        // Some encoders take nothing smaller than 146.
        let scale = most.min(1.0).max(146.0 / w.min(h)).min(most);
        let size = |n: f64| (((n * scale).round() as u32) & !1).max(146);
        return (size(w), size(h));
    }
    // From here on in the shape of the preset.
    if source.0 == 0 || source.1 == 0 || (preset.0 <= source.0 && preset.1 <= source.1) {
        return preset;
    }
    let [pw, ph, sw, sh] = [preset.0, preset.1, source.0, source.1].map(u64::from);
    let (width, height) =
        if sw * ph <= sh * pw { (sw, ph * sw / pw.max(1)) } else { (pw * sh / ph.max(1), sh) };
    let (width, height) = even((width as u32, height as u32));
    (width.max(2), height.max(2))
}
