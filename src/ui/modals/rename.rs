use super::button_row;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;
use eframe::egui::{self, Frame, Id, Key, Margin, RichText, Rounding, TextEdit, Ui};
use rewarp::ipc::{ClipChange, Request};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{modal, Button};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    KeepOpen,
    Save,
    Cancel,
}

pub fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let Some((id, mut title)) = state.rename_modal_clip.take() else { return };
    let just_opened = std::mem::take(&mut state.rename_modal_just_opened);
    if just_opened {
        let game = state.any_clip(id).map_or("", |clip| clip.game.as_str());
        if rewarp::library::is_auto_title(&title, game) {
            title.clear();
        }
    }

    let (choice, dismissed) =
        modal(ctx, Id::new("rename_clip"), 420.0, |ui| content(ui, &mut title, just_opened));
    match choice {
        Choice::Save => {
            let title = title.trim();
            if !title.is_empty() {
                let title = title.to_owned();
                state.dispatch_ipc(Request::Clip { id, change: ClipChange::Title(title) }, now);
            }
        }
        Choice::KeepOpen if !dismissed => state.rename_modal_clip = Some((id, title)),
        Choice::KeepOpen | Choice::Cancel => {}
    }
}

fn content(ui: &mut Ui, title: &mut String, just_opened: bool) -> Choice {
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.label(RichText::new(tr_ui("Rename clip")).font(text::heading()).color(color::TEXT));
    ui.add_space(space::LG);
    let field = Frame::none()
        .fill(color::INSET)
        .rounding(Rounding::same(radius::MD))
        .inner_margin(Margin::symmetric(space::MD, 9.0))
        .show(ui, |ui| {
            let hint = RichText::new(tr_ui("Untitled")).color(color::TEXT_DIM);
            ui.add(
                TextEdit::singleline(title)
                    .id(Id::new("rename_clip_field"))
                    .font(text::body())
                    .text_color(color::TEXT)
                    .hint_text(hint)
                    .frame(false)
                    .margin(Margin::ZERO)
                    .desired_width(f32::INFINITY),
            )
        })
        .inner;
    if just_opened {
        field.request_focus();
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    ui.add_space(space::LG);
    let (save, cancel) = button_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let save = ui.add(Button::primary(tr_ui("Save"))).clicked();
        (save, ui.add(Button::secondary(tr_ui("Cancel"))).clicked())
    });
    if save || entered {
        Choice::Save
    } else if cancel {
        Choice::Cancel
    } else {
        Choice::KeepOpen
    }
}
