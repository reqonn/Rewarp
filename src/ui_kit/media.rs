//! Bits shared by everything that shows a video: the progress line (library
//! previews and the clip player look the same) and flat icon buttons.

use egui::{
    Color32, Context, CursorIcon, ImageData, Painter, Pos2, Rect, Response, Rounding, Sense, TextureHandle, TextureOptions, Ui, Vec2,
};

use super::icons;
use super::theme::{color, radius};

/// Thickness of the progress line at rest and while the pointer is on it.
const LINE_REST: f32 = 3.0;
const LINE_ACTIVE: f32 = 5.0;
const KNOB_R: f32 = 6.0;

/// Puts a new picture into a texture. One of the same size goes into the memory
/// the graphics card has for it already: getting new memory for every picture
/// of a video is slow, and the driver may be late to free the old.
pub fn replace_picture(texture: &mut TextureHandle, picture: impl Into<ImageData>, options: TextureOptions) {
    let picture = picture.into();
    if texture.size() == picture.size() {
        texture.set_partial([0, 0], picture, options);
    } else {
        texture.set(picture, options);
    }
}

/// [`replace_picture`], or a new texture for the first one.
pub fn show_picture(ctx: &Context, texture: &mut Option<TextureHandle>, name: &str, picture: impl Into<ImageData>, options: TextureOptions) {
    match texture {
        Some(texture) => replace_picture(texture, picture, options),
        None => *texture = Some(ctx.load_texture(name, picture, options)),
    }
}

/// Thickness of [`progress_line`] for this `active`.
pub fn line_height(active: f32) -> f32 {
    LINE_REST + (LINE_ACTIVE - LINE_REST) * active
}

/// Edge-to-edge progress line centred on `y`: lime for the played part, see-
/// through white for the rest. `active` (0 to 1) is how hovered it is: the
/// line thickens and a white knob grows at the playhead.
pub fn progress_line(p: &Painter, left: f32, right: f32, y: f32, frac: f32, active: f32) {
    let h = line_height(active);
    let track = Rect::from_min_max(Pos2::new(left, y - h / 2.0), Pos2::new(right, y + h / 2.0));
    let x = left + (right - left) * frac.clamp(0.0, 1.0);
    p.rect_filled(track, Rounding::ZERO, Color32::from_white_alpha(60));
    p.rect_filled(Rect::from_min_max(track.min, Pos2::new(x, track.bottom())), Rounding::ZERO, color::accent());
    if active > 0.01 {
        p.circle_filled(Pos2::new(x, y), KNOB_R * active, Color32::WHITE);
    }
}

/// Flat square icon button: no fill at rest, `hover_fill` under the pointer.
pub fn icon_button(ui: &mut Ui, icon: &str, size: f32, icon_size: f32, fg: Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let fg = if resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(radius::SM), color::HOVER_VEIL);
        if fg == color::text_muted() { color::TEXT } else { fg }
    } else {
        fg
    };
    icons::paint(ui.painter(), r.center(), icon, icon_size, fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The one "x" of the app: closes, clears or dismisses. Bare at rest, a
/// rounded back under the pointer.
pub fn close_button(ui: &mut Ui, size: f32) -> Response {
    icon_button(ui, icons::CLOSE, size, if size < 26.0 { 11.0 } else { 13.0 }, color::text_muted())
}

/// [`close_button`] at a fixed place.
pub fn close_button_at(ui: &mut Ui, at: Pos2, size: f32) -> Response {
    let r = Rect::from_center_size(at, Vec2::splat(size));
    close_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(r)), size)
}

/// Small white level slider (volume). `value` is 0 to 1. Returns `true`
/// while it changes.
pub fn level_slider(ui: &mut Ui, value: &mut f32, size: Vec2) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - KNOB_R * 2.0, 3.0));
    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            *value = ((p.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            changed = true;
        }
    }
    let x = track.left() + track.width() * value.clamp(0.0, 1.0);
    let p = ui.painter();
    p.rect_filled(track, Rounding::same(1.5), Color32::from_white_alpha(70));
    p.rect_filled(Rect::from_min_max(track.min, Pos2::new(x, track.bottom())), Rounding::same(1.5), Color32::WHITE);
    let r = if resp.hovered() || resp.dragged() { KNOB_R } else { KNOB_R - 1.0 };
    p.circle_filled(Pos2::new(x, track.center().y), r, Color32::WHITE);
    resp.on_hover_cursor(CursorIcon::PointingHand);
    changed
}
