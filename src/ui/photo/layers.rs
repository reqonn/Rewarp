//! The list of layers, the topmost first. What is drawn lands on the one that
//! is chosen; dragging lays one above or below others.

use egui::{Align2, Color32, CursorIcon, Id, Pos2, Rect, RichText, Rounding, ScrollArea, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::photo::{Kind, Mark, Sheet};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons};

use super::{held, pixels, PhotoEditor, Tool};
use crate::ui::tr_ui;

const ROW: f32 = 46.0;
/// Stands for the picture itself where layers are counted, they begin at 1.
const GROUND: u32 = 0;
/// The picture of a layer in small fits in here.
const SMALL: Vec2 = Vec2::new(56.0, 34.0);
/// Where that begins, and the name after it.
const LEFT: f32 = 36.0;
const NAME: f32 = LEFT + SMALL.x + 12.0;

pub(super) fn name(sheet: u32) -> String {
    format!("{} {sheet}", tr_ui("Layer"))
}

enum Wish {
    Choose(u32),
    Show(u32, bool),
    Remove(u32),
    /// Below the one that is there now.
    Lay(u32, usize),
}

impl PhotoEditor {
    /// The layer that is drawn on.
    pub(super) fn sheet(&self) -> u32 {
        let all = &self.h.now().sheets;
        all.iter().find(|s| s.id == self.sheet).or(all.last()).map_or(rewarp::photo::FIRST, |s| s.id)
    }

    pub(super) fn add_sheet(&mut self) {
        self.settle();
        self.sel = None;
        let mut new = self.sheet();
        self.h.change(|p| new = p.new_sheet(new));
        self.sheet = new;
    }

    /// Puts the selected mark on another layer, or on a new one.
    pub(super) fn move_to_sheet(&mut self, sheet: Option<u32>) {
        let Some((id, from)) = self.selected().map(|m| (m.id, m.sheet)) else { return };
        self.settle();
        let mut to = from;
        self.h.change(|p| {
            to = sheet.unwrap_or_else(|| p.new_sheet(from));
            p.to_sheet(id, to);
        });
        self.sheet = to;
    }

    /// The picture without its drawings, in small.
    fn small_ground(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        // Another one after each change of its colours, or when it is turned.
        let now = std::sync::Arc::as_ptr(&self.base) as u64;
        if let Some((_, _, texture)) = self.small.iter().find(|s| s.0 == GROUND && s.1 == now) {
            return Some(texture.clone());
        }
        let (w, h) = self.base.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let scale = (SMALL.x * 2.0 / w as f32).min(SMALL.y * 2.0 / h as f32).min(1.0);
        let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
        let picture = pixels(&image::imageops::thumbnail(&*self.base, side(w), side(h)));
        self.small.retain(|s| s.0 != GROUND);
        let texture = ctx.load_texture("photo_layer", picture, TextureOptions::LINEAR);
        self.small.push((GROUND, now, texture.clone()));
        Some(texture)
    }

    /// What is on a layer, in small. Drawn anew when something changed.
    fn small(&mut self, ctx: &egui::Context, sheet: u32) -> Option<TextureHandle> {
        let now = self.drawings;
        if let Some((_, _, texture)) = self.small.iter().find(|s| s.0 == sheet && s.1 == now) {
            return Some(texture.clone());
        }
        let photo = self.h.now();
        if self.shown.dimensions() != photo.size {
            return None;
        }
        let scale = (SMALL.x * 2.0 / photo.size.0 as f32).min(SMALL.y * 2.0 / photo.size.1 as f32).min(1.0);
        // A thin line would hardly be seen that small.
        let thicker = |m: &Mark| if m.kind.has_two_points() && m.kind != Kind::Blur || matches!(m.kind, Kind::Pen) { Mark { width: m.width.max(2.0 / scale), ..m.clone() } } else { m.clone() };
        let marks: Vec<Mark> = photo.marks.iter().filter(|m| m.sheet == sheet).map(thicker).collect();
        let picture = held::mixed(&rewarp::photo::layer(&marks, &self.shown, scale));
        self.small.retain(|s| s.0 != sheet && (s.0 == GROUND || photo.sheets.iter().any(|p| p.id == s.0)));
        let texture = ctx.load_texture("photo_layer", picture, TextureOptions::LINEAR);
        self.small.push((sheet, now, texture.clone()));
        Some(texture)
    }

    fn follow(&mut self, wish: Wish) {
        self.settle();
        // What is in hand would still count as chosen.
        self.sel = None;
        match wish {
            Wish::Choose(id) => self.sheet = id,
            Wish::Show(id, shown) => self.h.change(|p| p.sheets.iter_mut().filter(|s| s.id == id).for_each(|s| s.hidden = !shown)),
            Wish::Remove(id) => {
                let at = self.h.now().sheets.iter().position(|s| s.id == id).unwrap_or(0);
                self.h.change(|p| p.remove_sheet(id));
                if self.sheet == id {
                    let left = &self.h.now().sheets;
                    self.sheet = left[at.saturating_sub(1).min(left.len() - 1)].id;
                }
            }
            Wish::Lay(id, at) => {
                self.h.change(|p| p.move_sheet(id, at));
                self.sheet = id;
            }
        }
    }
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, r: Rect) {
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::SURFACE);
    let inner = r.shrink2(Vec2::new(space::SM, space::MD));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("photo_layers").max_rect(inner));
    let head = child.horizontal(|ui| {
        ui.add_space(space::SM);
        ui.label(RichText::new(tr_ui("Layers")).font(text::title()).color(color::TEXT));
    });
    let at = Rect::from_center_size(Pos2::new(inner.right() - 17.0, head.response.rect.center().y), Vec2::splat(28.0));
    let mut corner = child.new_child(egui::UiBuilder::new().id_salt("photo_layer_new").max_rect(at));
    if ui_kit::icon_button(&mut corner, icons::ADD, 28.0, 14.0, color::TEXT_MUTED).on_hover_text(tr_ui("New layer")).clicked() {
        e.add_sheet();
    }
    child.add_space(space::SM);
    let tall = inner.bottom() - child.cursor().top();
    ScrollArea::vertical().id_salt("photo_layer_list").max_height(tall).auto_shrink(false).drag_to_scroll(false).show(&mut child, |ui| rows(ui, e));
}

fn rows(ui: &mut Ui, e: &mut PhotoEditor) {
    let sheets = e.h.now().sheets.clone();
    let count = sheets.len();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (count + 1) as f32 * ROW), Sense::hover());
    let place = |n: usize| Rect::from_min_size(all.min + Vec2::new(0.0, n as f32 * ROW), Vec2::new(all.width(), ROW));
    let mut wish = None;
    for (n, sheet) in sheets.iter().rev().enumerate() {
        let r = place(n);
        let resp = ui.interact(r, Id::new(("photo_layer", sheet.id)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        let empty = e.h.now().is_empty_sheet(sheet.id);
        let small = e.small(ui.ctx(), sheet.id).filter(|_| !empty);
        if let Some(asked) = row(ui, r, *sheet, small.as_ref(), e.sheet() == sheet.id, empty, resp.dragged(), count == 1) {
            wish = Some(asked);
        } else if resp.clicked() {
            wish = Some(Wish::Choose(sheet.id));
        }
        if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_stopped()) {
            // Between which two it would come.
            let slot = ((at.y - all.top()) / ROW).round().clamp(0.0, count as f32) as usize;
            // On either side of itself it stays where it is.
            let moves = slot != n && slot != n + 1;
            if resp.drag_stopped() {
                wish = Some(if moves { Wish::Lay(sheet.id, count - slot) } else { Wish::Choose(sheet.id) });
            } else if moves {
                let y = all.top() + slot as f32 * ROW;
                ui.painter().rect_filled(Rect::from_x_y_ranges(r.x_range(), y - 1.0..=y + 1.0), Rounding::same(1.0), color::ACCENT_DEFAULT);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
        }
    }
    let r = place(count);
    let ground = ui.interact(r, Id::new("photo_layer_ground"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if ground.hovered() {
        ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), Rounding::same(radius::MD), color::HOVER);
    }
    let small = e.small_ground(ui.ctx());
    in_small(ui, r, small.as_ref(), 1.0);
    ui.painter().text(Pos2::new(r.left() + NAME, r.center().y), Align2::LEFT_CENTER, tr_ui(e.goal.ground()), text::body(), color::TEXT_MUTED);
    if ground.clicked() {
        e.choose(Tool::Move);
    }
    if let Some(wish) = wish {
        e.follow(wish);
    }
}

/// The small picture in a row.
fn in_small(ui: &Ui, r: Rect, picture: Option<&TextureHandle>, level: f32) {
    let place = Rect::from_min_size(Pos2::new(r.left() + LEFT, r.center().y - SMALL.y / 2.0), SMALL);
    ui.painter().rect_filled(place, Rounding::same(4.0), color::INSET);
    let Some(picture) = picture else { return };
    let size = picture.size_vec2();
    let size = size * (SMALL.x / size.x).min(SMALL.y / size.y);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    crate::art::paint_rounded_image(ui.painter(), picture.id(), Rect::from_center_size(place.center(), size), Rounding::same(3.0), whole, Color32::WHITE.gamma_multiply(level));
}

/// One layer, with an eye in front and a bin at its end.
#[allow(clippy::too_many_arguments)]
fn row(ui: &Ui, r: Rect, sheet: Sheet, small: Option<&TextureHandle>, on: bool, empty: bool, dragged: bool, only: bool) -> Option<Wish> {
    let over = ui.rect_contains_pointer(r) && !ui.input(|i| i.pointer.is_decidedly_dragging());
    if on || over || dragged {
        ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), Rounding::same(radius::MD), if on { color::GREY_BUTTON_HOVER } else { color::HOVER });
    }
    let button = |what: &str, x: f32, icon: &str, resting, tip: &str| {
        let at = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(28.0));
        let resp = ui.interact(at, Id::new(("photo_layer", what, sheet.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        icons::paint(ui.painter(), at.center(), icon, 15.0, if resp.hovered() { color::TEXT_BRIGHT } else { resting });
        resp.on_hover_text(tr_ui(tip)).clicked()
    };
    let (eye, tip) = if sheet.hidden { (icons::HIDDEN, "Show") } else { (icons::SHOWN, "Hide") };
    let eye = button("eye", r.left() + 18.0, eye, if sheet.hidden { color::TEXT_DIM } else { color::TEXT_MUTED }, tip);
    let ink = match (on, sheet.hidden) {
        (_, true) => color::TEXT_DIM,
        (true, _) => color::TEXT_BRIGHT,
        _ => color::TEXT,
    };
    in_small(ui, r, small, if sheet.hidden { 0.35 } else { 1.0 });
    let words = ui.painter().text(Pos2::new(r.left() + NAME, r.center().y), Align2::LEFT_CENTER, name(sheet.id), text::body(), ink);
    if empty {
        ui.painter().text(Pos2::new(words.right() + space::SM, r.center().y), Align2::LEFT_CENTER, tr_ui("empty"), text::caption(), color::TEXT_DIM);
    }
    let bin = over && !(only && empty) && button("bin", r.right() - 18.0, icons::TRASH, color::TEXT_DIM, "Remove");
    if bin {
        return Some(Wish::Remove(sheet.id));
    }
    eye.then_some(Wish::Show(sheet.id, sheet.hidden))
}
