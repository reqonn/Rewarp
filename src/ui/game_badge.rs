use crate::art;
use crate::state::RewarpUiState;
use eframe::egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Rounding, Shape, Stroke, Ui};

const DESKTOP_GREY: Color32 = Color32::from_rgb(186, 196, 214);
const WHOLE_PICTURE: Rect = Rect { min: Pos2::ZERO, max: pos2(1.0, 1.0) };

/// The icon of a game, the desktop or Rewarp itself, in the middle of `rect`.
pub fn paint_game_badge(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    rect: Rect,
    game_name: &str,
    accent: Color32,
) {
    let painter = ui.painter();
    let side = rect.width().min(rect.height());
    if side <= 0.0 {
        return;
    }
    if game_name.eq_ignore_ascii_case("Desktop") {
        paint_monitor(painter, Rect::from_center_size(rect.center(), vec2(side, side)));
        return;
    }
    let logo = state.pictures.app_icon.as_ref();
    if let Some(logo) = logo.filter(|_| game_name.eq_ignore_ascii_case("Rewarp")) {
        let place = Rect::from_center_size(rect.center(), vec2(side, side));
        paint_picture(painter, logo.id(), place, 0.22);
        return;
    }
    let (place, pixels) = on_whole_pixels(rect, ui.ctx().pixels_per_point());
    match state.get_or_fetch_game_icon(ui.ctx(), game_name, pixels) {
        Some(icon) => paint_picture(painter, icon.id(), place, 0.10),
        None => art::paint_game_badge_initial(painter, rect, game_name, accent),
    }
}

fn paint_picture(painter: &Painter, picture: eframe::egui::TextureId, place: Rect, corner: f32) {
    let rounding = Rounding::same(place.width() * corner);
    art::paint_rounded_image(painter, picture, place, rounding, WHOLE_PICTURE, Color32::WHITE);
}

/// The largest square in the middle that covers whole physical pixels, and its
/// side in pixels. An icon of just that size stays sharp.
fn on_whole_pixels(rect: Rect, scale: f32) -> (Rect, usize) {
    let side = (rect.width().min(rect.height()) * scale + 0.01).floor().max(1.0);
    let corner = rect.center().to_vec2() * scale - vec2(side, side) / 2.0;
    let min = pos2(corner.x.round(), corner.y.round()) / scale;
    (Rect::from_min_size(min, vec2(side, side) / scale), side as usize)
}

fn paint_monitor(painter: &Painter, square: Rect) {
    let at = |x: f32, y: f32| square.min + vec2(x, y) * square.width();
    let part = |x0, y0, x1, y1| Rect::from_min_max(at(x0, y0), at(x1, y1));
    let side = square.width();
    painter.rect_filled(part(0.06, 0.12, 0.94, 0.62), side * 0.07, DESKTOP_GREY);
    painter.rect_filled(part(0.06, 0.66, 0.94, 0.73), side * 0.03, DESKTOP_GREY);
    let foot = vec![at(0.42, 0.73), at(0.58, 0.73), at(0.68, 0.88), at(0.32, 0.88)];
    painter.add(Shape::convex_polygon(foot, DESKTOP_GREY, Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_get_whole_pixels() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let rect = Rect::from_min_size(pos2(10.3, 7.7), vec2(24.0, 40.0));
            let (place, pixels) = on_whole_pixels(rect, scale);
            assert_eq!(pixels as f32, (24.0 * scale).floor());
            let left = place.left() * scale;
            assert!((left - left.round()).abs() < 1e-3);
            assert!(place.center().distance(rect.center()) * scale <= 1.0);
        }
    }
}
