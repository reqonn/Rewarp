//! Where pictures and playheads land.

use super::*;

const WIDE: f32 = 16.0 / 9.0;

pub(super) fn is_16_9(shape: f32, tolerance: f32) -> bool {
    (shape / WIDE - 1.0).abs() <= tolerance
}

/// `rect` with its edges on whole physical pixels.
pub(super) fn snap_rect(rect: Rect, ppp: f32) -> Rect {
    let snap = |p: Pos2| Pos2::new((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
    Rect::from_min_max(snap(rect.min), snap(rect.max))
}

/// Width by height of a picture on screen. Upright and square ones keep their
/// shape when the others are stretched.
pub(super) fn shown_shape(own: f32, stretch_16_9: bool) -> f32 {
    if stretch_16_9 && own > 1.2 && !is_16_9(own, 0.01) { WIDE } else { own }
}

/// The place for a picture of `tw` x `th` pixels: as large as fits, centred.
pub(super) fn fit_picture(avail: Rect, tw: usize, th: usize, ppp: f32, stretch_16_9: bool) -> Rect {
    let avail = snap_rect(avail, ppp);
    if tw == 0 || th == 0 {
        return avail;
    }
    let picture = Vec2::new(tw as f32, th as f32);
    let own = picture.x / picture.y;
    let shape = shown_shape(own, stretch_16_9);
    let stretched = shape != own;

    let room = avail.size() * ppp;
    let mut size = if room.x / shape <= room.y {
        Vec2::new(room.x, (room.x / shape).round())
    } else {
        Vec2::new((room.y * shape).round(), room.y)
    };
    let near = |a: f32, b: f32| (a / b - 1.0).abs() <= 0.02;
    if !stretched && near(size.x, picture.x) && near(size.y, picture.y) {
        // Unscaled pixels are sharper than an exact fit.
        size = picture;
    }
    let min = (avail.min.to_vec2() * ppp + (room - size) / 2.0).round();
    Rect::from_min_size((min / ppp).to_pos2(), size / ppp)
}

/// The nearest of `places` when `t` is within 7 points of it on screen, else `t`.
pub(super) fn snap(t: f32, places: impl IntoIterator<Item = f32>, px_per_sec: f32) -> f32 {
    let away = |place: &f32| (t - place).abs() * px_per_sec;
    let near = places.into_iter().filter(|place| px_per_sec > 0.0 && away(place) <= 7.0);
    near.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap_or(t)
}
