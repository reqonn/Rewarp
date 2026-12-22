//! Bringing in clips other recorders made.

mod add_folder;
mod list;
#[cfg(test)]
mod tests;

use super::tr_ui;
use crate::state::RewarpUiState;
use add_folder::{AddFolder, Added};
use eframe::egui::{self, pos2, vec2, Align, Align2, Id, Layout, RichText, Sense, Ui};
use rewarp::ipc::IpcRequest;
use rewarp::library::ExternalClipSource;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{modal, Button, Toggle};

const NOTHING_IN_FOLDER: &str = "No .mp4 or .mkv clips found in that folder";

enum Action {
    None,
    Import,
    AddFolder,
    Cancel,
}

pub fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    if !state.show_import_modal {
        return;
    }
    let add_folder = AddFolder::of(ctx);
    // The answer of the search replaces the list, so a folder waits for it.
    let added = state.external_scan_done.then(|| add_folder.take_result()).flatten();
    match added {
        Some(Added::Source(source)) => add_source(state, source),
        // The toast translates it, and sorts messages by their English start.
        Some(Added::NoClips) => state.status_banner = Some((NOTHING_IN_FOLDER.to_owned(), now)),
        Some(Added::Cancelled) | None => {}
    }

    let adding = add_folder.is_open();
    let (action, dismissed) =
        modal(ctx, Id::new("import_clips"), 580.0, |ui| content(ui, state, adding));
    match action {
        Action::AddFolder => add_folder.start(ctx),
        Action::Import => {
            let folders = ticked(state).map(|s| s.folder.to_string_lossy().into_owned()).collect();
            let move_files = state.external_move_files;
            state.send_async(IpcRequest::ImportExternalClips { folders, move_files });
            state.show_import_modal = false;
        }
        Action::Cancel => state.show_import_modal = false,
        Action::None => {}
    }
    if dismissed {
        state.show_import_modal = false;
    }
}

fn ticked(state: &RewarpUiState) -> impl Iterator<Item = &ExternalClipSource> {
    let ticks = state.external_selected.iter().copied();
    state.external_sources.iter().zip(ticks).filter_map(|(source, on)| on.then_some(source))
}

fn add_source(state: &mut RewarpUiState, source: ExternalClipSource) {
    // Windows does not tell capital letters apart.
    let known = state.external_sources.iter().any(|s| {
        s.folder.as_os_str().eq_ignore_ascii_case(source.folder.as_os_str())
            || s.folder == source.folder
    });
    if !known {
        state.external_selected.resize(state.external_sources.len(), false);
        state.external_sources.push(source);
        state.external_selected.push(true);
    }
}

fn content(ui: &mut Ui, state: &mut RewarpUiState, adding: bool) -> Action {
    ui.spacing_mut().item_spacing = vec2(space::SM, 0.0);
    ui.label(RichText::new(tr_ui("Import clips")).font(text::heading()).color(color::TEXT));
    ui.add_space(6.0);
    let hint = RichText::new(tr_ui("Pick the folders to bring into your library."));
    ui.label(hint.font(text::body()).color(color::TEXT_MUTED));
    ui.add_space(space::LG);
    if !state.external_scan_done {
        message_box(ui, tr_ui("Looking for clips…"), None);
    } else if state.external_sources.is_empty() {
        let checked = tr_ui("Checked Medal, ShadowPlay, OBS, SteelSeries, Outplayed and Game Bar.");
        message_box(ui, tr_ui("No clips from other apps found"), Some(checked));
    } else {
        list::show(ui, state);
    }
    ui.add_space(space::LG);
    bottom_row(ui, state, adding)
}

fn message_box(ui: &mut Ui, title: &str, below: Option<&str>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, radius::MD, color::INSET);
    let shift = if below.is_some() { 10.0 } else { 0.0 };
    let middle = rect.center();
    let line = |y: f32, text: &str, font, ink| {
        painter.text(pos2(middle.x, y), Align2::CENTER_CENTER, text, font, ink);
    };
    line(middle.y - shift, title, text::label(), color::TEXT);
    if let Some(below) = below {
        line(middle.y + shift, below, text::caption(), color::TEXT_MUTED);
    }
}

fn bottom_row(ui: &mut Ui, state: &mut RewarpUiState, adding: bool) -> Action {
    let count: usize = ticked(state).map(|s| s.clip_count).sum();
    ui.horizontal(|ui| {
        ui.add(Toggle::new(&mut state.external_move_files, color::ACCENT_DEFAULT));
        let label = RichText::new(tr_ui("Move instead of copy")).font(text::body());
        ui.label(label.color(color::TEXT_MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut action = Action::None;
            let label = import_label(count);
            if ui.add(Button::primary(&label).enabled(count > 0)).clicked() {
                action = Action::Import;
            }
            let label = if adding { tr_ui("Adding…") } else { tr_ui("Add folder…") };
            if ui.add(Button::secondary(label).enabled(!adding)).clicked() {
                action = Action::AddFolder;
            }
            if ui.add(Button::ghost(tr_ui("Cancel"))).clicked() {
                action = Action::Cancel;
            }
            action
        })
        .inner
    })
    .inner
}

fn import_label(count: usize) -> String {
    match count {
        0 => tr_ui("Import").to_owned(),
        n => format!("{} ({n})", tr_ui("Import")),
    }
}
