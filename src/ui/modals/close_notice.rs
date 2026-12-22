use super::button_row;
use crate::state::RewarpUiState;
use crate::ui::{closing, tr_ui};
use eframe::egui::{self, Id, RichText, Ui};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{modal, Button, Toggle};

enum Choice {
    KeepOpen,
    Close,
    Cancel,
}

pub fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    if !state.show_close_recording_notice {
        return;
    }
    let recording = state.snapshot.recording_active;
    // The switch only counts once "Close window" is pressed, so until then it
    // is kept here and not in the settings.
    let switch_id = Id::new("close_notice_never_again");
    let mut never_again = ctx.data(|d| d.get_temp(switch_id)).unwrap_or(false);
    let (choice, dismissed) =
        modal(ctx, Id::new("close_notice"), 440.0, |ui| content(ui, recording, &mut never_again));

    if matches!(choice, Choice::KeepOpen) && !dismissed {
        ctx.data_mut(|d| *d.get_temp_mut_or_default(switch_id) = never_again);
        return;
    }
    state.show_close_recording_notice = false;
    ctx.data_mut(|d| d.remove::<bool>(switch_id));
    if matches!(choice, Choice::Close) {
        if never_again {
            state.snapshot.config.suppress_recording_close_prompt = true;
            state.push_config_update(now);
        }
        closing::close_window(ctx, state);
    }
}

fn content(ui: &mut Ui, recording: bool, never_again: &mut bool) -> Choice {
    let (title, body) = if recording {
        (
            tr_ui("Rewarp is still recording"),
            tr_ui("Closing the window keeps the recording going in the tray. Stop it with your hotkey or from the tray icon."),
        )
    } else {
        (
            tr_ui("Rewarp keeps running"),
            tr_ui("Closing the window keeps Rewarp in the tray, so your hotkeys still work. Open it again from the tray icon."),
        )
    };
    ui.spacing_mut().item_spacing = egui::vec2(space::SM, 0.0);
    ui.label(RichText::new(title).font(text::heading()).color(color::TEXT));
    ui.add_space(space::SM);
    ui.label(RichText::new(body).font(text::body()).color(color::TEXT_MUTED));
    ui.add_space(space::LG);
    ui.horizontal(|ui| {
        ui.add(Toggle::new(never_again, color::ACCENT_DEFAULT));
        let label = RichText::new(tr_ui("Don't show this again")).font(text::body());
        ui.label(label.color(color::TEXT_MUTED));
    });
    ui.add_space(space::LG);
    button_row(ui, |ui| {
        let close = ui.add(Button::primary(tr_ui("Close window"))).clicked();
        let cancel = ui.add(Button::secondary(tr_ui("Cancel"))).clicked();
        if close {
            Choice::Close
        } else if cancel {
            Choice::Cancel
        } else {
            Choice::KeepOpen
        }
    })
}
