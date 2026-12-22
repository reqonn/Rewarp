//! The row of folders, and dragging clips into them.

use egui::TextEdit;

use super::*;

/// Clip ids being dragged onto a folder.
#[derive(Clone)]
pub(in crate::ui) struct DraggedClips(pub(super) Vec<i64>);

/// A folder being dragged to another place among its neighbours.
pub(in crate::ui) struct DraggedFolder(pub(super) String);

// ---------------------------------------------------------------------------
// Folders

pub(in crate::ui) fn folder_strip(ui: &mut Ui, state: &mut RewarpUiState, parent: Option<&str>, now_secs: f64) {
    let names = folders::children(state, parent);
    let can_add = parent.is_none_or(|p| folders::depth(p) < folders::MAX_DEPTH);
    ui.label(RichText::new(tr_ui("Folders")).font(text::title()).color(color::TEXT));
    ui.add_space(space::MD);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(space::MD, space::MD);
        for name in &names {
            if state.clean.rename_folder.as_ref().is_some_and(|(old, _)| old == name) {
                name_tile(ui, state, now_secs);
            } else {
                folder_tile(ui, state, name, now_secs);
            }
        }
        if can_add {
            new_folder_tile(ui, state, now_secs);
        }
    });
}

pub(in crate::ui) fn folder_tile(ui: &mut Ui, state: &mut RewarpUiState, name: &str, now_secs: f64) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(TILE_W, TILE_H), Sense::hover());
    let resp = ui.interact(rect, Id::new(("clean_folder_tile", name)), Sense::click_and_drag());
    if resp.drag_started_by(egui::PointerButton::Primary) {
        resp.dnd_set_drag_payload(DraggedFolder(name.to_owned()));
    }
    let held = egui::DragAndDrop::payload::<DraggedFolder>(ui.ctx());
    let moving = held.as_ref().is_some_and(|h| h.0 == name);
    let dropping = resp.dnd_hover_payload::<DraggedClips>().is_some();
    let hover_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered() || dropping, 0.12);
    let fill = widgets::lerp(color::SURFACE, color::HOVER, hover_t);
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), fill);
    if dropping {
        ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::HOVER);
    }
    icons::paint(ui.painter(), Pos2::new(rect.left() + 24.0, rect.center().y), icons::FOLDER, 20.0, color::TEXT_MUTED);
    let x = rect.left() + 46.0;
    let label = widgets::fit(ui, folders::leaf(name), text::label(), rect.right() - x - 10.0);
    if let Some(held) = held {
        place_folder(ui, state, &held.0, name, rect, now_secs);
    }
    if moving {
        carried_folder(ui, &label);
    }
    // Empty folders show just their name; others say what is inside.
    let n = folders::clip_count_in(state, name);
    let subs = folders::children(state, Some(name)).len();
    let name_y = if n == 0 && subs == 0 { rect.center().y } else { rect.center().y - 8.0 };
    ui.painter().text(Pos2::new(x, name_y), Align2::LEFT_CENTER, label, text::label(), color::TEXT);
    if n > 0 || subs > 0 {
        let mut parts = Vec::new();
        if subs > 0 {
            parts.push(format!("{subs} {}", tr_ui(if subs == 1 { "folder" } else { "folders" })));
        }
        if n > 0 {
            parts.push(format!("{n} {}", tr_ui(if n == 1 { "clip" } else { "clips" })));
        }
        let sub = parts.join("  \u{b7}  ");
        ui.painter().text(Pos2::new(x, rect.center().y + 9.0), Align2::LEFT_CENTER, sub, text::caption(), color::TEXT_DIM);
    }

    if state.clean.folder_menu.as_ref().is_some_and(|(open, _)| open == name) {
        widgets::chosen_edge(ui.painter(), rect);
    }

    if let Some(payload) = resp.dnd_release_payload::<DraggedClips>() {
        folders::move_clips(state, &payload.0, Some(name), now_secs);
        state.marked.clear();
    }
    if resp.double_clicked() {
        state.clean.rename_folder = Some((name.to_owned(), folders::leaf(name).to_owned()));
    } else if resp.clicked() {
        state.clean.view = LibraryView::Folder(name.to_owned());
        state.marked.clear();
    }
    if resp.secondary_clicked() {
        state.clean.panel_menu = None;
        widgets::forget_menu(ui.ctx(), Id::new("clean_folder_menu"));
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            state.clean.folder_menu = Some((name.to_owned(), p));
        }
    }
    if resp.hovered() && !moving {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

/// While folder `held` is over the tile of `name`: a line shows the side it
/// goes to, and letting go puts it there.
pub(in crate::ui) fn place_folder(ui: &Ui, state: &mut RewarpUiState, held: &str, name: &str, tile: Rect, now_secs: f64) {
    let around = tile.expand(space::MD / 2.0);
    let Some(p) = ui.ctx().pointer_interact_pos().filter(|p| held != name && around.contains(*p)) else { return };
    let after = p.x > tile.center().x;
    let x = if after { around.right() } else { around.left() };
    ui.painter().rect_filled(Rect::from_x_y_ranges(x - 1.5..=x + 1.5, tile.y_range()), Rounding::same(1.5), color::ACCENT_DEFAULT);
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        folders::reorder(state, held, name, after, now_secs);
    }
}

/// The folder under the pointer while it is dragged.
pub(in crate::ui) fn carried_folder(ui: &Ui, label: &str) {
    let Some(p) = ui.ctx().pointer_interact_pos() else { return };
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("clean_folder_ghost")));
    let r = Rect::from_min_size(p - Vec2::new(24.0, TILE_H / 2.0), Vec2::new(TILE_W, TILE_H));
    painter.rect_filled(r, Rounding::same(radius::MD), color::HOVER);
    icons::paint(&painter, Pos2::new(r.left() + 24.0, r.center().y), icons::FOLDER, 20.0, color::TEXT_MUTED);
    painter.text(Pos2::new(r.left() + 46.0, r.center().y), Align2::LEFT_CENTER, label, text::label(), color::TEXT);
}

pub(in crate::ui) fn new_folder_tile(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(TILE_W, TILE_H), Sense::hover());
    let resp = ui.interact(rect, Id::new("clean_new_folder_tile"), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), widgets::lerp(color::BG, color::SURFACE, hover_t));
    ui.painter().rect_stroke(rect.shrink(0.5), Rounding::same(radius::MD), Stroke::new(1.0_f32, color::LINE_SOFT));
    let fg = widgets::lerp(color::TEXT_DIM, color::TEXT, hover_t);
    icons::paint(ui.painter(), Pos2::new(rect.left() + 24.0, rect.center().y), icons::ADD, 14.0, fg);
    let label = tr_ui("New folder");
    ui.painter().text(Pos2::new(rect.left() + 46.0, rect.center().y), Align2::LEFT_CENTER, label, text::label(), fg);
    if resp
        .on_hover_text(tr_ui("Or right-click empty space"))
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
    {
        folders::create_now(ui.ctx(), state, now_secs);
    }
}

/// Tile with a text field, for naming a folder (new ones open here too).
pub(in crate::ui) fn name_tile(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let id = Id::new(folders::NAME_EDIT);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(TILE_W, TILE_H), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::RAISED);
    icons::paint(ui.painter(), Pos2::new(rect.left() + 24.0, rect.center().y), icons::FOLDER, 20.0, color::TEXT_MUTED);
    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 46.0, rect.center().y - 10.0),
        Pos2::new(rect.right() - 10.0, rect.center().y + 10.0),
    );
    let buf = match state.clean.rename_folder.as_mut() {
        Some((_, b)) => b,
        None => return,
    };
    let chars = buf.chars().count();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
    let resp = child.add(
        TextEdit::singleline(buf)
            .id(id)
            .frame(false)
            .font(text::label())
            .text_color(color::TEXT)
            .desired_width(edit_rect.width()),
    );
    let first_frame = ui.ctx().data_mut(|d| {
        let k = id.with("init");
        let first = d.get_temp::<bool>(k).is_none();
        d.insert_temp(k, true);
        first
    });
    if first_frame {
        resp.request_focus();
        if let Some(mut st) = TextEdit::load_state(ui.ctx(), id) {
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(chars));
            st.cursor.set_char_range(Some(all));
            st.store(ui.ctx(), id);
        }
    }
    let enter = ui.input(|i| i.key_pressed(Key::Enter));
    let esc = ui.input(|i| i.key_pressed(Key::Escape));
    if !((resp.lost_focus() && !first_frame) || enter || esc) {
        return;
    }
    ui.ctx().data_mut(|d| d.remove::<bool>(id.with("init")));
    if let Some((old, new)) = state.clean.rename_folder.take() {
        if !esc {
            folders::rename(state, &old, &new, now_secs);
        }
    }
}
