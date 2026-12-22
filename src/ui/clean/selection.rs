//! Bar that slides up from the bottom while clips are selected (Clean).
//! Same card style as the pop-outs: dark fill, faint edge, 8 px corners.

use egui::{Align2, Color32, CursorIcon, Id, Order, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::ipc::{ClipChange, Request};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, space, text};

use super::widgets::{self, menu_heading, menu_item, ItemKind};
use super::folders;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const BAR_H: f32 = 56.0;

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64, blocked: bool) {
    let active = state.should_show_bulk_action_bar(blocked);
    let count = state.marked.ids.len();
    let mut menu_at: Option<Pos2> = None;
    let rect = bar(ctx, "clips", 600.0, active, count, ["clip selected", "clips selected"], |row| {
        if bar_button(row, icons::FOLDER, "Move to folder", false).clicked() {
            menu_at = row.ctx().pointer_interact_pos();
        }
        // Remembered while the bar fades out, so the label does not flip to
        // "Unfavorite" for a frame when the selection is cleared.
        let fav_key = Id::new("clean_sel_all_fav");
        let all_fav = if active {
            let v = !state.marked.ids.is_empty()
                && state.marked.ids.iter().all(|id| state.snapshot.library.clips.iter().any(|c| c.id == *id && c.favorite));
            row.ctx().data_mut(|d| d.insert_temp(fav_key, v));
            v
        } else {
            row.ctx().data(|d| d.get_temp::<bool>(fav_key)).unwrap_or(false)
        };
        if bar_button(row, icons::FAVORITE, if all_fav { "Unfavorite" } else { "Favorite" }, false)
            .on_hover_text(tr_ui("Shortcut: F"))
            .clicked()
        {
            for id in state.marked.ids.clone() {
                let fav = state.snapshot.library.clips.iter().any(|c| c.id == id && c.favorite);
                if fav == all_fav {
                    state.dispatch_ipc(Request::Clip { id, change: ClipChange::Star }, now_secs);
                }
            }
        }
        if bar_button(row, icons::EXPORT, "Export", false)
            .on_hover_text(tr_ui("Copy the selected clips to a folder"))
            .clicked()
        {
            export_selected(state);
        }
        if bar_button(row, icons::TRASH, "Delete", true)
            .on_hover_text(tr_ui("Moves to the Trash. Shortcut: Delete"))
            .clicked()
        {
            for id in state.marked.ids.clone() {
                if let Some(c) = state.snapshot.library.clips.iter().find(|c| c.id == id).cloned() {
                    state.snapshot.library.trash.insert(0, c);
                }
                state.dispatch_ipc(Request::Clip { id, change: ClipChange::ToTrash }, now_secs);
            }
            state.marked.clear();
        }
        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if rewarp::ui_kit::close_button(ui, 32.0).on_hover_text(tr_ui("Clear selection (Esc)")).clicked() {
                state.marked.clear();
            }
        });
    });
    ctx.data_mut(|d| d.insert_temp(Id::new("bulk_bar_rect"), rect));
    if rect == Rect::NOTHING {
        return;
    }
    if let Some(p) = menu_at {
        ctx.data_mut(|d| d.insert_temp(Id::new("clean_sel_menu_at"), p));
    }
    if let Some(p) = ctx.data(|d| d.get_temp::<Pos2>(Id::new("clean_sel_menu_at"))) {
        let mid = Id::new("clean_sel_folder_menu");
        let names = folders::folder_list(state);
        let mut pick: Option<Option<String>> = None;
        let mut new_folder = false;
        let rows = names.len() as f32 + 2.0;
        let close = widgets::popup_menu(ctx, mid, Pos2::new(p.x - 20.0, rect.top() - 24.0 - 28.0 - 11.0 - rows * 36.0), 240.0, |ui| {
            menu_heading(ui, "Move to");
            // "Library" takes the clips out of every folder.
            if menu_item(ui, "Library", ItemKind::Normal, None) {
                pick = Some(None);
            }
            for n in &names {
                if menu_item(ui, &folders::display(n), ItemKind::Normal, None) {
                    pick = Some(Some(n.clone()));
                }
            }
            widgets::menu_divider(ui);
            if menu_item(ui, "New folder…", ItemKind::Normal, None) {
                new_folder = true;
            }
        });
        let ids = state.marked.ids.clone();
        if let Some(f) = &pick {
            folders::move_clips(state, &ids, f.as_deref(), now_secs);
            if f.is_none() {
                state.banner = Some((tr_ui("Moved back to your library").to_owned(), now_secs));
            }
            state.marked.clear();
        }
        if new_folder {
            state.clean.pending_move = ids;
            folders::create_now(ctx, state, now_secs);
            state.marked.clear();
        }
        if pick.is_some() || new_folder || close {
            widgets::forget_menu(ctx, mid);
            ctx.data_mut(|d| d.remove::<Pos2>(Id::new("clean_sel_menu_at")));
        }
    }
}

/// A bar that slides up while `active`: how many are chosen (`words` for one and
/// for more), and buttons. Returns where it is, or `NOTHING`.
pub(super) fn bar(ctx: &egui::Context, name: &str, width: f32, active: bool, count: usize, words: [&'static str; 2], buttons: impl FnOnce(&mut Ui)) -> Rect {
    let id = Id::new(("selection_bar", name));
    let t = ctx.animate_bool_with_time(id, active, 0.16);
    if t <= 0.001 {
        return Rect::NOTHING;
    }
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    // It fades out with the last number, not with none.
    let count = if active { count } else { ctx.data(|d| d.get_temp::<usize>(id)).unwrap_or(0) };
    ctx.data_mut(|d| d.insert_temp(id, count));

    let screen = ctx.screen_rect();
    let w = width.min(screen.width() - 32.0);
    let y = screen.bottom() - 24.0 - BAR_H + (1.0 - ease) * 24.0;
    let rect = Rect::from_min_size(Pos2::new(screen.center().x - w / 2.0, y), Vec2::new(w, BAR_H));
    egui::Area::new(id.with("area"))
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.set_opacity(ease);
            let p = ui.painter();
            p.add(
                egui::epaint::Shadow {
                    offset: Vec2::new(0.0, 10.0),
                    blur: 30.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(150),
                }
                .as_shape(rect, Rounding::same(radius::MD)),
            );
            p.rect_filled(rect, Rounding::same(radius::MD), color::POPOVER);
            p.rect_stroke(rect, Rounding::same(radius::MD), Stroke::new(1.0_f32, color::LINE));

            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect.shrink2(Vec2::new(space::MD, 0.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            row.spacing_mut().item_spacing.x = space::XS;

            // Count badge + label, both centred on the bar's middle line.
            let lbl = tr_ui(words[usize::from(count != 1)]);
            let g = row.painter().layout_no_wrap(lbl.to_owned(), text::label(), color::TEXT);
            let (lr, _) = row.allocate_exact_size(Vec2::new(24.0 + space::SM + g.size().x, 36.0), Sense::hover());
            let badge = Pos2::new(lr.left() + 12.0, lr.center().y);
            row.painter().circle_filled(badge, 12.0, color::ACCENT_DEFAULT);
            row.painter().text(badge, Align2::CENTER_CENTER, count.to_string(), text::label(), color::ON_PRIMARY);
            row.painter().galley(Pos2::new(lr.left() + 24.0 + space::SM, lr.center().y - g.size().y / 2.0), g, color::TEXT);
            row.add_space(space::MD);

            buttons(&mut row);
        });
    rect
}

pub(super) fn bar_button(ui: &mut Ui, icon: &str, label: &str, danger: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(tr_ui(label).to_owned(), text::label(), color::TEXT);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 40.0, 36.0), Sense::click());
    let hov = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.10);
    let base = if danger { color::DANGER_BG } else { Color32::TRANSPARENT };
    let hover = if danger { color::DANGER_BG_HOVER } else { color::HOVER_VEIL };
    if hov > 0.0 || danger {
        ui.painter().rect_filled(rect, Rounding::same(radius::SM), widgets::lerp(base, hover, hov));
    }
    let fg = if danger { color::DANGER } else { color::TEXT };
    icons::paint(ui.painter(), Pos2::new(rect.left() + 17.0, rect.center().y), icon, 15.0, fg);
    ui.painter().galley(Pos2::new(rect.left() + 30.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Copies the selected clip files into a folder the user picks.
fn export_selected(state: &mut RewarpUiState) {
    let files: Vec<String> = state
        .marked.ids
        .iter()
        .filter_map(|id| state.snapshot.library.clips.iter().find(|c| c.id == *id).map(|c| c.file.clone()))
        .collect();
    if files.is_empty() || state.waiting.export.is_some() {
        return;
    }
    let Some(dest) = rewarp::win_ffi::pick_export_folder_dialog() else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    state.waiting.export = Some(rx);
    std::thread::spawn(move || {
        let dest = std::path::PathBuf::from(dest);
        let (mut ok, mut fail) = (0_usize, 0_usize);
        for f in files {
            let src = std::path::PathBuf::from(f);
            match src.file_name() {
                Some(name) if std::fs::copy(&src, dest.join(name)).is_ok() => ok += 1,
                _ => fail += 1,
            }
        }
        let _ = tx.send((ok, fail));
    });
}
