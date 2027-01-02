//! The About page: version, updates, help, where to find us and who made it.

use egui::Ui;
use rewarp::ui_kit::Button;
use rewarp::updater::{open_url, THIS_VERSION, HOME_PAGE_URL};

use super::kit::{card, divider, row};
use crate::state::{RewarpUiState, UpdateStep};
use crate::ui::pages::whats_new::WhatsNew;
use crate::ui::tr;

const DISCORD: &str = "https://discord.gg/jTRsPrsqxh";

pub(super) fn updates(ui: &mut Ui, state: &mut RewarpUiState) {
    if rewarp::store::is_store_app() {
        return updates_of_the_store(ui, state);
    }
    card(ui, "Updates", |ui| {
        let status = match &state.settings.update {
            UpdateStep::Idle => tr("See if a newer version is out.").to_owned(),
            UpdateStep::Checking => tr("Checking GitHub releases…").to_owned(),
            UpdateStep::UpToDate => tr("You're up to date.").to_owned(),
            UpdateStep::Available(info) => format!("{} {}", info.tag, tr("is available.")),
            UpdateStep::Downloading(info) => match state.update_waits_for() {
                Some(why) => tr(why).to_owned(),
                None => format!("{} {}…", tr("Downloading"), info.tag),
            },
            UpdateStep::Error(_, err) => format!("{} {err}", tr("Update failed:")),
            UpdateStep::CheckFailed(err) => err.clone(),
        };
        let busy = matches!(state.settings.update, UpdateStep::Checking | UpdateStep::Downloading(_));
        let offer = match &state.settings.update {
            UpdateStep::Available(info) | UpdateStep::Error(info, _) => Some(info.clone()),
            _ => None,
        };
        let title = format!("Rewarp v{THIS_VERSION}");
        row(ui, &title, &status, |ui| {
            let label = if matches!(state.settings.update, UpdateStep::Checking) { "Checking…" } else { "Check now" };
            let btn = Button::secondary(tr(label));
            if ui.add_enabled(!busy, btn).clicked() {
                state.look_for_update(true);
            }
        });
        if let Some(info) = offer {
            divider(ui);
            let label = format!("{} {}", tr("Update to"), info.tag);
            row(ui, &label, tr("Downloads the installer and restarts Rewarp."), |ui| {
                if ui.add(Button::primary(tr("Update now"))).clicked() {
                    state.get_update(info.clone());
                }
            });
        }
        divider(ui);
        whats_new_row(ui, state);
    });
}

fn updates_of_the_store(ui: &mut Ui, state: &mut RewarpUiState) {
    card(ui, "Updates", |ui| {
        row(ui, &format!("Rewarp v{THIS_VERSION}"), tr("Updates come from the Microsoft Store."), |ui| {
            if ui.add(Button::secondary(tr("Open Store"))).clicked() {
                rewarp::store::open_store_page();
            }
        });
        divider(ui);
        whats_new_row(ui, state);
    });
}

fn whats_new_row(ui: &mut Ui, state: &mut RewarpUiState) {
    row(ui, "What's new", tr("The latest changes."), |ui| {
        if ui.add(Button::secondary(tr("Open"))).clicked() {
            state.pages.whats_new = Some(WhatsNew::all());
        }
    });
}

pub(super) fn help(ui: &mut Ui, state: &mut RewarpUiState) {
    card(ui, "Help", |ui| {
        row(ui, "Report a problem", tr("Tell us what went wrong. Your logs go with it."), |ui| {
            if ui.add(Button::secondary(tr("Report"))).clicked() {
                state.pages.send_logs = Some(crate::ui::pages::send_logs::SendLogs::asked());
            }
        });
        divider(ui);
        row(ui, "Logs", tr("Kept on this PC for 7 days."), |ui| {
            if ui.add(Button::secondary(tr("Open folder"))).clicked() {
                rewarp::win32::reveal_in_explorer(&rewarp::log::log_path().to_string_lossy());
            }
        });
    });
}

pub(super) fn links(ui: &mut Ui) {
    card(ui, "Community", |ui| {
        link(ui, "Discord", "Get help, share clips and ideas.", "Join", DISCORD);
        divider(ui);
        link(ui, "Like Rewarp?", "A star helps others find it.", "Star on GitHub", HOME_PAGE_URL);
    });
}

/// With the credit the license asks for, see NOTICE.md.
pub(super) fn credits(ui: &mut Ui) {
    let page = |file: &str| format!("{HOME_PAGE_URL}/blob/main/{file}");
    card(ui, "Credits", |ui| {
        link(ui, "Made by reqonn", "Inspired by Rewind by BioBuch.", "Source code", HOME_PAGE_URL);
        divider(ui);
        link(ui, "License", "Free software under the GPL v3, without warranty.", "Open", &page("NOTICE.md"));
        divider(ui);
        link(ui, "Privacy", "Your clips stay on your PC unless you upload them.", "Open", &page("docs/PRIVACY.md"));
    });
}

fn link(ui: &mut Ui, title: &str, about: &str, button: &str, url: &str) {
    row(ui, title, tr(about), |ui| {
        if ui.add(Button::secondary(tr(button))).clicked() {
            open_url(url);
        }
    });
}
