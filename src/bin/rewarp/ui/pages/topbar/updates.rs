//! The bell and its pop-out.

use rewarp::library::StorageWarning;

use super::*;

pub(super) fn bell_button(ui: &mut Ui, state: &mut RewarpUiState) -> Rect {
    let has_update = matches!(state.settings.update, UpdateStatus::Available(_));
    let open = state.pages.updates_open;
    let (rect, resp) = icon_chip(ui, icons::NOTIFICATIONS, if open { color::TEXT } else { color::TEXT_MUTED }, open);
    let warning = state.snapshot.library.warning;
    if has_update || warning.is_some() {
        let at = rect.center() + Vec2::new(7.0, -7.0);
        // A gap around it, so it reads as a dot and not as part of the bell.
        ui.painter().circle_filled(at, 5.5, if open || resp.hovered() { color::surface() } else { color::side() });
        ui.painter().circle_filled(at, 3.5, if has_update { color::DANGER } else { color::WARNING });
    }
    let tip = match warning {
        _ if has_update => "A new version is ready to install.",
        Some(w) => w.title(),
        None => "Updates and activity",
    };
    if resp.on_hover_text(tr_ui(tip)).clicked() {
        let was = state.pages.updates_open;
        close_all(state);
        state.pages.updates_open = !was;
        state.pages.recorder_open = false;
        state.pages.clips_open = false;
    }
    rect
}

fn storage_warning(ui: &mut Ui, state: &mut RewarpUiState, warning: StorageWarning) {
    egui::Frame::none()
        .fill(color::inset())
        .rounding(Rounding::same(radius::SM))
        .inner_margin(egui::Margin::same(space::MD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr_ui(warning.title())).font(text::label()).color(color::WARNING));
            ui.label(RichText::new(tr_ui(warning.advice())).font(text::caption()).color(color::TEXT_MUTED));
            ui.add_space(space::XS);
            if ui.add(Button::secondary(tr_ui("Open Storage settings")).small()).clicked() {
                state.pages.updates_open = false;
                state.open_settings(SettingsCategory::Storage, 0);
            }
        });
    ui.add_space(space::XS);
}

pub(super) fn updates_popout(ctx: &egui::Context, state: &mut RewarpUiState, anchor: Rect) {
    let id = Id::new("page_updates_popout");
    let close = widgets::popout(ctx, id, anchor, 360.0, |ui| {
        if let Some(warning) = state.snapshot.library.warning {
            storage_warning(ui, state, warning);
        }
        popout_heading(ui, "Updates");
        let current = rewarp::updater::CURRENT_VERSION;
        let (title, sub) = match &state.settings.update {
            UpdateStatus::Available(info) => (format!("{} {}", tr_ui("Rewarp"), info.version), tr_ui("A new version is ready to install.").to_owned()),
            UpdateStatus::Downloading(info) => {
                let about = state.update_waits_for().unwrap_or("Rewarp restarts when it's done.");
                (format!("{} {}", tr_ui("Installing"), info.version), tr_ui(about).to_owned())
            }
            UpdateStatus::Checking => (tr_ui("Checking for updates…").to_owned(), format!("{} {current}", tr_ui("You have"))),
            UpdateStatus::Error(info, e) => (format!("{} {}", tr_ui("Couldn't install"), info.version), e.clone()),
            UpdateStatus::CheckFailed(e) => (tr_ui("Couldn't check for updates").to_owned(), e.clone()),
            _ if rewarp::store::is_store_app() => (format!("Rewarp {current}"), tr_ui("Updates come from the Microsoft Store.").to_owned()),
            _ => (tr_ui("You're up to date").to_owned(), format!("Rewarp {current}")),
        };
        egui::Frame::none()
            .fill(color::inset())
            .rounding(Rounding::same(radius::SM))
            .inner_margin(egui::Margin::same(space::MD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(title).font(text::label()).color(color::TEXT));
                ui.label(RichText::new(sub).font(text::caption()).color(color::TEXT_MUTED));
                ui.add_space(space::XS);
                match state.settings.update.clone() {
                    UpdateStatus::Available(info) | UpdateStatus::Error(info, _) => {
                        if ui.add(Button::accent(tr_ui("Install update")).small()).clicked() {
                            state.start_update_install(info);
                        }
                    }
                    UpdateStatus::Checking | UpdateStatus::Downloading(_) => {}
                    _ => {
                        ui.horizontal(|ui| {
                            if rewarp::store::is_store_app() {
                                if ui.add(Button::secondary(tr_ui("Open Store")).small()).clicked() {
                                    rewarp::store::open_store_page();
                                }
                            } else if ui.add(Button::secondary(tr_ui("Check now")).small()).clicked() {
                                state.trigger_update_check(true);
                            }
                            if ui.add(Button::ghost(tr_ui("What's new")).small()).clicked() {
                                state.pages.whats_new = Some(crate::ui::pages::whats_new::WhatsNew::all());
                                state.pages.updates_open = false;
                            }
                        });
                    }
                }
            });
        ui.add_space(space::XS);
        popout_heading(ui, "Recent activity");
        let now = rewarp::win_ffi::unix_now_secs();
        let events: Vec<_> = state.snapshot.recorder.events.iter().take(5).cloned().collect();
        if events.is_empty() {
            ui.label(RichText::new(tr_ui("Nothing yet. Saved clips and exports show up here.")).font(text::caption()).color(color::TEXT_DIM));
        }
        for e in events {
            ui.horizontal(|ui| {
                let msg = widgets::fit(ui, &e.message, text::body(), ui.available_width() - 70.0);
                ui.label(RichText::new(msg).font(text::body()).color(color::TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(crate::state::RewarpUiState::format_relative_unix(e.unix_secs.min(now))).font(text::caption()).color(color::TEXT_DIM));
                });
            });
        }
    });
    if close {
        state.pages.updates_open = false;
    }
}
