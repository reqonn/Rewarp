//! The bell and its pop-out.

use rewarp::ui_kit::place;
use rewarp::library::StorageWarning;

use super::*;

pub(super) fn bell_button(ui: &mut Ui, state: &mut RewarpUiState) -> Rect {
    let has_update = matches!(state.settings.update, UpdateStep::Ready(_));
    let open = state.pages.updates_open;
    let (rect, resp) = icon_chip(ui, icons::NOTIFICATIONS, if open { color::TEXT } else { color::text_muted() }, open);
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
    if resp.on_hover_text(tr(tip)).clicked() {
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
            place::fill_width(ui);
            ui.label(RichText::new(tr(warning.title())).font(text::label()).color(color::WARNING));
            ui.label(RichText::new(tr(warning.advice())).font(text::caption()).color(color::text_muted()));
            ui.add_space(space::XS);
            if ui.add(Button::secondary(tr("Open Storage settings")).small()).clicked() {
                state.pages.updates_open = false;
                state.open_settings(SettingsTab::Storage, 0);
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
        let current = rewarp::updater::THIS_VERSION;
        let (title, sub) = match &state.settings.update {
            UpdateStep::Ready(info) => (format!("{} {}", tr("Rewarp"), info.version), tr("A new version is ready to install.").to_owned()),
            UpdateStep::Loading(info) => {
                let about = state.update_waits_for().unwrap_or("Rewarp restarts when it's done.");
                (format!("{} {}", tr("Installing"), info.version), tr(about).to_owned())
            }
            UpdateStep::Asking => (tr("Checking for updates…").to_owned(), format!("{} {current}", tr("You have"))),
            UpdateStep::Failed(info, e) => (format!("{} {}", tr("Couldn't install"), info.version), e.clone()),
            UpdateStep::NoAnswer(e) => (tr("Couldn't check for updates").to_owned(), e.clone()),
            _ if rewarp::store::is_store_app() => (format!("Rewarp {current}"), tr("Updates come from the Microsoft Store.").to_owned()),
            _ => (tr("You're up to date").to_owned(), format!("Rewarp {current}")),
        };
        egui::Frame::none()
            .fill(color::inset())
            .rounding(Rounding::same(radius::SM))
            .inner_margin(egui::Margin::same(space::MD))
            .show(ui, |ui| {
                place::fill_width(ui);
                ui.label(RichText::new(title).font(text::label()).color(color::TEXT));
                ui.label(RichText::new(sub).font(text::caption()).color(color::text_muted()));
                ui.add_space(space::XS);
                match state.settings.update.clone() {
                    UpdateStep::Ready(info) | UpdateStep::Failed(info, _) => {
                        if ui.add(Button::accent(tr("Install update")).small()).clicked() {
                            state.get_update(info);
                        }
                    }
                    UpdateStep::Asking | UpdateStep::Loading(_) => {}
                    _ => {
                        ui.horizontal(|ui| {
                            if rewarp::store::is_store_app() {
                                if ui.add(Button::secondary(tr("Open Store")).small()).clicked() {
                                    rewarp::store::open_store_page();
                                }
                            } else if ui.add(Button::secondary(tr("Check now")).small()).clicked() {
                                state.look_for_update(true);
                            }
                            if ui.add(Button::ghost(tr("What's new")).small()).clicked() {
                                state.pages.whats_new = Some(crate::ui::pages::whats_new::WhatsNew::all());
                                state.pages.updates_open = false;
                            }
                        });
                    }
                }
            });
        ui.add_space(space::XS);
        popout_heading(ui, "Recent activity");
        let now = rewarp::win32::unix_time();
        let events: Vec<_> = state.snapshot.recorder.events.iter().take(5).cloned().collect();
        if events.is_empty() {
            ui.label(RichText::new(tr("Nothing yet. Saved clips and exports show up here.")).font(text::caption()).color(color::text_dim()));
        }
        for e in events {
            ui.horizontal(|ui| {
                let msg = widgets::fit(ui, &e.message, text::body(), ui.available_width() - 70.0);
                ui.label(RichText::new(msg).font(text::body()).color(color::TEXT));
                place::at_right(ui, |ui| {
                    ui.label(RichText::new(crate::state::RewarpUiState::ago_text(e.unix_secs.min(now))).font(text::caption()).color(color::text_dim()));
                });
            });
        }
    });
    if close {
        state.pages.updates_open = false;
    }
}
