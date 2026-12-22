//! The blurred still picture of the app behind the viewer.

use super::*;
use egui::ColorImage;
use std::time::Duration;

pub(super) const WAIT_SECS: f64 = 0.035;
/// Later than this after opening, a request would flash the app behind.
const ASK_WITHIN_SECS: f64 = 0.5;

#[derive(Debug, PartialEq)]
pub(super) enum Picture {
    /// Draw nothing yet: the screenshot must not show the viewer.
    Awaited,
    Settled,
}

pub(super) fn prepare(state: &mut RewarpUiState, f: &ViewerFrame) -> Picture {
    if state.viewer.fullscreen || state.viewer.backdrop.is_some() || state.is_eco_active() {
        return Picture::Settled;
    }
    let Some(asked_at) = state.viewer.backdrop_asked_at else {
        if f.now_secs - state.viewer.opened_at > ASK_WITHIN_SECS {
            return Picture::Settled;
        }
        state.viewer.backdrop_asked_at = Some(f.now_secs);
        f.ctx.send_viewport_cmd(ViewportCommand::Screenshot);
        f.ctx.request_repaint();
        return Picture::Awaited;
    };

    let waiting = f.now_secs - asked_at < WAIT_SECS;
    if let Some(shot) = shot_of_app(f.ctx) {
        if let Some(soft) = soft_copy(&shot) {
            state.viewer.backdrop = Some(f.ctx.load_texture("viewer_backdrop", soft, TextureOptions::LINEAR));
            // A late picture must not start a running opening again.
            if waiting {
                state.viewer.opened_at = f.now_secs;
            }
        }
        return Picture::Settled;
    }
    if waiting {
        f.ctx.request_repaint_after(Duration::from_millis(4));
        return Picture::Awaited;
    }
    Picture::Settled
}

fn shot_of_app(ctx: &egui::Context) -> Option<std::sync::Arc<ColorImage>> {
    ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    })
}

/// The app's picture, softened, once it has arrived.
pub(super) fn taken(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let shot = shot_of_app(ctx)?;
    let soft = soft_copy(&shot)?;
    Some(ctx.load_texture("still_backdrop", soft, TextureOptions::LINEAR))
}

/// A quarter of the size, slightly blurred. Too small a picture gives none.
fn soft_copy(shot: &ColorImage) -> Option<ColorImage> {
    let [w, h] = shot.size;
    let (sw, sh) = (w / 4, h / 4);
    if sw < 8 || sh < 8 {
        return None;
    }
    let mut small = image::RgbImage::new(sw as u32, sh as u32);
    for (x, y, out) in small.enumerate_pixels_mut() {
        let first = y as usize * 4 * w + x as usize * 4;
        // Four of the sixteen pixels are plenty with the blur after it.
        let picks = [first, first + 2, first + 2 * w, first + 2 * w + 2].map(|i| shot.pixels[i]);
        let mean = |channel: fn(&Color32) -> u8| {
            let sum: u32 = picks.iter().map(|p| u32::from(channel(p))).sum();
            (sum / 4) as u8
        };
        *out = image::Rgb([mean(Color32::r), mean(Color32::g), mean(Color32::b)]);
    }
    let soft = image::imageops::fast_blur(&small, 1.5);
    Some(ColorImage::from_rgb([sw, sh], soft.as_raw()))
}

pub(super) fn paint_backdrop(ui: &mut Ui, state: &RewarpUiState, l: &ModalLayout) {
    paint(ui, state.viewer.backdrop.as_ref(), l.screen, l.opened);
}

/// `opened`: how far the opening is, 0 to 1.
pub(super) fn paint(ui: &Ui, picture: Option<&egui::TextureHandle>, screen: Rect, opened: f32) {
    let painter = ui.painter();
    let veil = |alpha: f32| Color32::from_rgba_unmultiplied(6, 8, 13, (alpha * opened) as u8);
    let Some(tex) = picture else {
        painter.rect_filled(screen, 0.0, veil(218.0));
        return;
    };
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.image(tex.id(), screen, uv, white_a((255.0 * opened) as u8));
    painter.rect_filled(screen, 0.0, veil(150.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_is_a_quarter_and_keeps_its_colour() {
        let shot = ColorImage::new([64, 40], Color32::from_rgb(100, 50, 200));
        let soft = soft_copy(&shot).unwrap();
        assert_eq!(soft.size, [16, 10]);
        let p = soft.pixels[5 * 16 + 8];
        assert!(p.r().abs_diff(100) <= 1 && p.g().abs_diff(50) <= 1 && p.b().abs_diff(200) <= 1, "{p:?}");
        assert!(soft_copy(&ColorImage::new([20, 400], Color32::RED)).is_none());
    }
}
