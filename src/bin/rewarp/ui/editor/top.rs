//! The editor's bar: back, the name of the edit, and saving.

use egui::{Align2, Margin, Pos2, Rect, RichText, TextEdit, Ui, Vec2};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::Button;

use super::{drag_window, save, Editor};
use crate::state::RewarpUiState;
use crate::ui::pages::page_bar;
use crate::ui::tr_ui;

pub(super) fn render(ui: &mut Ui, e: &mut Editor, state: &mut RewarpUiState, r: Rect) -> bool {
    let (mut left, close) = page_bar::left(ui, state, r, "Back (your edit is kept)");
    let name_w = 210.0_f32.min(r.width() * 0.22);
    let row_h = left.fonts(|f| f.row_height(&text::title()));
    let (cell, _) = left.allocate_exact_size(Vec2::new(name_w, 32.0), egui::Sense::hover());
    let at = Rect::from_center_size(cell.center(), Vec2::new(name_w, row_h));
    let name_id = egui::Id::new("editor_name");
    let empty = if left.memory(|m| m.has_focus(name_id)) { "" } else { tr_ui("Untitled") };
    let named = left.new_child(egui::UiBuilder::new().max_rect(at)).add(
        TextEdit::singleline(&mut e.name)
            .id(name_id)
            .frame(false)
            .margin(Margin::ZERO)
            .font(text::title())
            .text_color(color::TEXT)
            .hint_text(RichText::new(empty).color(color::TEXT_MUTED))
            .desired_width(name_w),
    );
    if named.changed() {
        // Kept with the edit.
        e.saved_rev = 0;
        e.changed_at = left.input(|i| i.time);
    }
    let left_end = left.cursor().left();

    let mut s = page_bar::right(ui, state, r, left_end);
    let free_to_save = state.editor_save.is_none() && !e.h.now().is_empty();
    let b = s.add(Button::accent(tr_ui("Save as new clip")).enabled(free_to_save));
    if b.clicked() && free_to_save {
        save::save(&ui.ctx().clone(), e, state);
    }
    let free = Rect::from_min_max(Pos2::new(left_end + space::SM, r.top() + 6.0), Pos2::new(b.rect.left() - space::SM, r.bottom()));
    if free.width() > 210.0 {
        let hint = tr_ui("Your original clip stays as it is");
        ui.painter().text(Pos2::new(free.right() - space::SM, r.center().y), Align2::RIGHT_CENTER, hint, text::caption(), color::TEXT_DIM);
    }
    drag_window(ui, state, free);
    close
}
