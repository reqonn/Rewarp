//! The list of all that lies on the picture, the topmost first. A click takes
//! one in hand, dragging lays it above or below others.

use egui::{Align2, CursorIcon, Id, Pos2, Rect, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};
use rewarp::photo::{Kind, Mark};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::icons;

use super::bars::TOOLS;
use super::{PhotoEditor, Tool};
use crate::ui::clean::widgets;
use crate::ui::tr_ui;

const ROW: f32 = 32.0;

fn icon(kind: Kind) -> &'static str {
    if kind == Kind::Oval {
        return icons::CIRCLE;
    }
    TOOLS.iter().find(|t| t.tool == Tool::Draw(kind)).map_or(icons::SQUARE, |t| t.icon)
}

fn name(mark: &Mark) -> String {
    match mark.kind {
        Kind::Text if !mark.text.trim().is_empty() => mark.text.clone(),
        Kind::Number => format!("{} {}", tr_ui("Number"), mark.number),
        Kind::Box => tr_ui("Box").to_owned(),
        Kind::Oval => tr_ui("Circle").to_owned(),
        kind => TOOLS.iter().find(|t| t.tool == Tool::Draw(kind)).map_or("", |t| tr_ui(t.name)).to_owned(),
    }
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, r: Rect) {
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::SURFACE);
    let inner = r.shrink2(Vec2::new(space::SM, space::MD));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("photo_layers").max_rect(inner));
    child.horizontal(|ui| {
        ui.add_space(space::SM);
        ui.label(RichText::new(tr_ui("Layers")).font(text::title()).color(color::TEXT));
    });
    child.add_space(space::SM);
    let tall = inner.bottom() - child.cursor().top();
    ScrollArea::vertical().id_salt("photo_layer_list").max_height(tall).auto_shrink(false).drag_to_scroll(false).show(&mut child, |ui| rows(ui, e));
}

fn rows(ui: &mut Ui, e: &mut PhotoEditor) {
    let count = e.h.now().marks.len();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (count + 1) as f32 * ROW), Sense::hover());
    let place = |n: usize| Rect::from_min_size(all.min + Vec2::new(0.0, n as f32 * ROW), Vec2::new(all.width(), ROW));
    let seen = ui.clip_rect();
    // Only those one can see; a long drawing has many.
    let first = ((seen.top() - all.top()) / ROW).floor().max(0.0) as usize;
    let last = (((seen.bottom() - all.top()) / ROW).ceil().max(0.0) as usize).min(count);
    let (mut take, mut remove, mut lay) = (None, None, None);
    for n in first..last {
        let mark = &e.h.now().marks[count - 1 - n];
        let (id, r) = (mark.id, place(n));
        let resp = ui.interact(r, Id::new(("photo_layer", id)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        let over = resp.contains_pointer() && !ui.input(|i| i.pointer.is_decidedly_dragging());
        let on = e.sel == Some(id);
        row(ui, r, icon(mark.kind), &name(mark), on, over || resp.dragged());
        if over {
            let at = Rect::from_center_size(Pos2::new(r.right() - 18.0, r.center().y), Vec2::splat(26.0));
            let bin = ui.interact(at, Id::new(("photo_layer_bin", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            icons::paint(ui.painter(), at.center(), icons::TRASH, 14.0, if bin.hovered() { color::TEXT_BRIGHT } else { color::TEXT_DIM });
            if bin.on_hover_text(tr_ui("Remove")).clicked() {
                remove = Some(id);
            }
        }
        if resp.clicked() {
            take = Some(id);
        }
        if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_stopped()) {
            // Between which two it would come.
            let slot = ((at.y - all.top()) / ROW).round().clamp(0.0, count as f32) as usize;
            if resp.drag_stopped() {
                lay = Some((id, count - slot));
            } else {
                let y = all.top() + slot as f32 * ROW;
                ui.painter().rect_filled(Rect::from_x_y_ranges(r.x_range(), y - 1.0..=y + 1.0), Rounding::same(1.0), color::ACCENT_DEFAULT);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
        }
    }
    let r = place(count);
    let ground = ui.interact(r, Id::new("photo_layer_ground"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    row(ui, r, icons::IMAGE, tr_ui("Picture"), false, ground.hovered());
    if ground.clicked() {
        e.choose(Tool::Move);
        e.sel = None;
    }
    if let Some(id) = remove {
        e.settle();
        e.sel = Some(id);
        e.remove_selected();
    } else if let Some((id, at)) = lay {
        e.settle();
        let from = e.h.now().marks.iter().position(|m| m.id == id);
        // On either side of itself it stays where it is.
        if from.is_some_and(|from| at != from && at != from + 1) {
            e.h.change(|p| p.place(id, at));
        }
        e.sel = Some(id);
    } else if let Some(id) = take {
        e.choose(Tool::Move);
        e.sel = Some(id);
    }
}

fn row(ui: &Ui, r: Rect, icon: &str, name: &str, on: bool, over: bool) {
    if on || over {
        ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), Rounding::same(radius::MD), if on { color::GREY_BUTTON_HOVER } else { color::HOVER });
    }
    icons::paint(ui.painter(), Pos2::new(r.left() + 18.0, r.center().y), icon, 15.0, if on { color::TEXT_BRIGHT } else { color::TEXT_MUTED });
    let left = r.left() + 36.0;
    let words = widgets::fit(ui, name, text::body(), r.right() - left - 34.0);
    ui.painter().text(Pos2::new(left, r.center().y), Align2::LEFT_CENTER, words, text::body(), if on { color::TEXT_BRIGHT } else { color::TEXT });
}
