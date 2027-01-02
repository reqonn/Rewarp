//! Cutting a clip or picture of a video to a piece of it, with the frame of
//! the photo editor.

use egui::{Id, Rect, Sense, Ui, Vec2};
use rewarp::editor::Part;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::space;
use rewarp::ui_kit::Button;

use super::{parts, stage, Editor};
use crate::ui::photo::{Cut, Map, SHAPES};
use crate::ui::tr;

pub(super) struct Cropping {
    id: u64,
    /// In pixels of the picture.
    cut: Cut,
    size: [f32; 2],
}

impl Editor {
    pub(super) fn begin_crop(&mut self, part: &Part) {
        let p = self.h.now();
        let Some(m) = p.media.get(part.media) else { return };
        let size = [m.width.max(1) as f32, m.height.max(1) as f32];
        let [x, y, w, h] = part.piece();
        let mut cut = Cut::default();
        cut.begin([x * size[0], y * size[1], (x + w) * size[0], (y + h) * size[1]]);
        // It has to be seen.
        let (at, len) = (p.begins(part.id).unwrap_or(0.0), part.len());
        self.preview.pause();
        if !(at..at + len).contains(&self.preview.pos()) {
            self.preview.seek(at);
        }
        self.sel = Some(part.id);
        self.cropping = Some(Cropping { id: part.id, cut, size });
    }

    /// The part that is being cut. It ends when something else is selected.
    pub(super) fn cropped(&mut self) -> Option<u64> {
        let id = self.cropping.as_ref()?.id;
        if self.sel != Some(id) || self.preview.playing() || self.h.now().any(id).is_none() {
            self.cropping = None;
            return None;
        }
        Some(id)
    }

    pub(super) fn end_crop(&mut self, take: bool) {
        let Some(c) = self.cropping.take().filter(|_| take) else { return };
        let ([l, t, r, b], [w, h]) = (c.cut.area, c.size);
        let piece = [l / w, t / h, (r - l) / w, (b - t) / h];
        let all = piece[2] > 0.999 && piece[3] > 0.999;
        self.h.edit("crop", |p| p.crop(c.id, (!all).then_some(piece)));
        self.h.settle();
    }
}

/// All of the picture, with the frame on it.
pub(super) fn show(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let project = e.h.now().clone();
    let Some(part) = e.cropped().and_then(|id| project.any(id)) else { return };
    let texture = stage::texture(ui.ctx(), e, &project, part, stage::slot_of(&project, part));
    let Some(c) = &mut e.cropping else { return };
    let resp = ui.interact(r, Id::new("editor_crop"), Sense::click_and_drag());
    // As large as there is room, also a small one.
    let room = r.shrink(28.0);
    let fits = (room.width() / c.size[0]).min(room.height() / c.size[1]);
    let map = Map::new([0.0, 0.0, c.size[0], c.size[1]], Rect::from_center_size(room.center(), Vec2::from(c.size) * fits), Default::default(), fits.min(1.0).recip().min(1.0));
    let painter = ui.painter().with_clip_rect(r);
    if let Some(texture) = texture {
        painter.image(texture.id(), map.rect, place::WHOLE, egui::Color32::WHITE);
    }
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let over = resp.contains_pointer();
    let pressed = over && ui.input(|i| i.pointer.primary_pressed());
    let held = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    c.cut.drag(ui, &painter, map, c.size, pointer.filter(|_| pressed), pointer.filter(|_| held), over);
}

/// What the right side shows meanwhile.
pub(super) fn panel(ui: &mut Ui, e: &mut Editor) {
    let Some(c) = &mut e.cropping else { return };
    parts::group(ui, "Crop", |ui| {
        let shapes = SHAPES.map(|(name, shape)| (shape, name));
        if let Some(shape) = parts::pills(ui, "crop_shape", &shapes, Some(c.cut.shape), 3) {
            c.cut.hold(shape, c.size);
        }
    });
    ui.add_space(space::MD);
    if ui.add(Button::accent(tr("Crop")).full_width()).clicked() {
        e.end_crop(true);
    }
    ui.add_space(space::SM);
    if ui.add(Button::secondary(tr("Cancel")).full_width()).clicked() {
        e.end_crop(false);
    }
}
