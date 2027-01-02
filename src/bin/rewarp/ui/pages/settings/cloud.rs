//! The Cloud storage page: the guide to connect one, or which one is connected,
//! what goes there by itself and what is on its way.

use egui::{Sense, Ui, Vec2};
use rewarp::ui_kit::theme::size;
use rewarp::ui_kit::{paint_tick, Button, Toggle};

use super::commit;
use super::kit::{card, divider, row};
use crate::state::RewarpUiState;
use crate::ui::pages::cloud::{name_of, on_page};
use crate::ui::{file_size_text, tr};

pub(super) fn page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    if !state.snapshot.config.cloud.is_connected() {
        on_page(ui, state, now);
        return;
    }
    on_their_way(ui, state);
    card(ui, "", |ui| {
        let cloud = &state.snapshot.config.cloud;
        row(ui, &name_of(cloud), &what_is_there(&cloud.bucket, state.uploads.there()), |ui| {
            if ui.add(Button::secondary(tr("Disconnect"))).clicked() {
                state.pages.cloud.ask_to_disconnect();
            }
            if ui.add(Button::secondary(tr("Change"))).clicked() {
                state.pages.cloud.connect(&state.snapshot.config.cloud);
            }
        });
    });
    card(ui, "", |ui| {
        row(ui, "Automatic upload", tr("Uploads new clips while Rewarp is open and no game is running."), |ui| {
            let from = &mut state.snapshot.config.cloud.new_clips_from;
            let mut on = *from > 0;
            if ui.add(Toggle::new(&mut on)).changed() {
                *from = if on { rewarp::win32::unix_time() } else { 0 };
                commit(state, now);
            }
        });
        divider(ui);
        let address = state.snapshot.config.cloud.public_address.clone();
        let about = if address.is_empty() { tr("Links work for 7 days until this is set up.") } else { &address };
        row(ui, "Links that never expire", about, |ui| {
            if !address.is_empty() && ui.add(Button::secondary(tr("Remove"))).clicked() {
                state.snapshot.config.cloud.public_address.clear();
                commit(state, now);
            }
            if ui.add(Button::secondary(tr(if address.is_empty() { "Set up" } else { "Change" }))).clicked() {
                state.pages.cloud.set_up_links(&state.snapshot.config.cloud);
            }
        });
    });
}

/// "Bucket: my-clips · 12 clips · 1.4 GB"
fn what_is_there(bucket: &str, (clips, bytes): (usize, u64)) -> String {
    let bucket = format!("{}: {bucket}", tr("Bucket"));
    match clips {
        0 => bucket,
        1 => format!("{bucket}  \u{b7}  {}  \u{b7}  {}", tr("1 clip"), file_size_text(bytes)),
        _ => format!("{bucket}  \u{b7}  {clips} {}  \u{b7}  {}", tr("clips"), file_size_text(bytes)),
    }
}

fn on_their_way(ui: &mut Ui, state: &RewarpUiState) {
    let (clips, percent) = state.uploads.on_their_way();
    if clips == 0 {
        return;
    }
    let left = if clips == 1 { tr("1 clip left").to_owned() } else { format!("{clips} {}", tr("clips left")) };
    let about = match percent {
        Some(percent) => format!("{left}  \u{b7}  {percent}%"),
        None => format!("{left}  \u{b7}  {}", tr("Waits until no game is running.")),
    };
    card(ui, "", |ui| {
        row(ui, "Uploading", &about, |ui| {
            if ui.add(Button::secondary(tr("Stop"))).clicked() {
                state.uploads.stop_everything();
            }
        });
    });
}

/// In the first-run setup.
pub(super) fn setup_row(ui: &mut Ui, state: &mut RewarpUiState) {
    let cloud = &state.snapshot.config.cloud;
    if cloud.is_connected() {
        row(ui, "Cloud storage", &format!("{}  \u{b7}  {}", name_of(cloud), cloud.bucket), |ui| {
            let (at, _) = ui.allocate_exact_size(Vec2::splat(size::ICON), Sense::hover());
            paint_tick(ui.painter(), at.center(), true);
        });
        return;
    }
    row(ui, "Cloud storage", tr("Optional. Upload clips to your own storage, like Cloudflare R2."), |ui| {
        if ui.add(Button::secondary(tr("Set up"))).clicked() {
            state.pages.cloud.connect(&state.snapshot.config.cloud);
        }
    });
}
