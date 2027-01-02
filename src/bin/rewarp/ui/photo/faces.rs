//! The emojis to choose from. One goes into the text that is being written; when
//! there is none, it is put on the picture by itself.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{Color32, ColorImage, CursorIcon, Id, Pos2, Rect, Rounding, Sense, TextureOptions, Ui, Vec2};
use rewarp::photo::{emoji, Kind};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, space};

use super::side::WORDS;
use super::PhotoEditor;
use crate::ui::tr_ui;

const COLUMNS: usize = 6;
/// How large they are shown.
pub(super) const SIDE: f32 = 26.0;

/// Not on the window's thread: the first one takes a moment.
pub(super) fn draw(side: u32) -> Vec<ColorImage> {
    let one = |name: &&str| emoji::picture(name, side).map(|p| ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.rgba));
    emoji::ALL.iter().map(|name| one(name).unwrap_or_default()).collect()
}

/// Some of them, and a button for all.
pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor) {
    let shown = if e.all_faces { emoji::ALL.len() } else { COLUMNS - 1 };
    let cell = Vec2::new(ui.available_width() / COLUMNS as f32, 36.0);
    let rows = (shown + 1).div_ceil(COLUMNS);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell.y * rows as f32), Sense::hover());
    let button = |ui: &Ui, n: usize| {
        let r = Rect::from_min_size(all.min + Vec2::new((n % COLUMNS) as f32 * cell.x, (n / COLUMNS) as f32 * cell.y), cell).shrink(1.0);
        let resp = ui.interact(r, Id::new(("photo_emoji", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), color::hover());
        }
        (r, resp)
    };
    // The button for all is always at the end of the first row.
    let place = |n: usize| if n < COLUMNS - 1 { n } else { n + 1 };
    for (n, name) in emoji::ALL.iter().enumerate().take(shown) {
        let (r, resp) = button(ui, place(n));
        if let Some(face) = e.faces.get(n) {
            let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            ui.painter().image(face.id(), Rect::from_center_size(r.center(), Vec2::splat(SIDE)), whole, Color32::WHITE);
        }
        if resp.clicked() {
            e.take_emoji(ui.ctx(), name);
        }
    }
    let (r, resp) = button(ui, COLUMNS - 1);
    let icon = if e.all_faces { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN };
    icons::paint(ui.painter(), r.center(), icon, 14.0, if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED });
    if resp.on_hover_text(tr_ui(if e.all_faces { "Show fewer" } else { "Show all" })).clicked() {
        e.all_faces = !e.all_faces;
    }
    ui.add_space(space::LG);
}

impl PhotoEditor {
    pub(super) fn take_faces(&mut self, ctx: &egui::Context, faces: Vec<ColorImage>) {
        self.faces = faces.into_iter().map(|f| ctx.load_texture("emoji", f, TextureOptions::LINEAR)).collect();
    }

    pub(super) fn take_emoji(&mut self, ctx: &egui::Context, name: &str) {
        let written = self.selected().filter(|m| m.kind == Kind::Text).map(|m| m.text.chars().count());
        if let Some(long) = written {
            // Where the cursor is, or in place of what is marked.
            let id = Id::new(WORDS);
            let mut state = TextEditState::load(ctx, id).unwrap_or_default();
            let marked = state.cursor.char_range().filter(|_| self.typing.is_some());
            let [from, to] = marked.map_or([long; 2], |r| r.sorted().map(|c| c.index.min(long)));
            self.alter(|m| {
                m.text = m.text.chars().take(from).chain(name.chars()).chain(m.text.chars().skip(to)).collect();
            });
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(from + name.chars().count()))));
            state.store(ctx, id);
            return;
        }
        self.settle();
        let part = self.h.now().visible();
        let mut mark = self.new_mark(Kind::Emoji, vec![self.view.middle(part, ctx.pixels_per_point())]);
        name.clone_into(&mut mark.text);
        // Not right on top of the one before.
        let by = mark.width * 0.6;
        while self.h.now().marks.iter().any(|m| m.kind == Kind::Emoji && m.points == mark.points) && mark.points[0][0] + by < part[2] {
            mark.shift([by, 0.0]);
        }
        self.sel = Some(mark.id);
        self.h.change(|p| p.add(mark));
    }
}
