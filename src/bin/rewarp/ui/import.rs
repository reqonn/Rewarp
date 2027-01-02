//! Bringing in clips other recorders made.

mod add_folder;
mod list;
#[cfg(test)]
mod tests;

use super::tr;
use crate::state::RewarpUiState;
use add_folder::{AddFolder, Added};
use eframe::egui::{self, pos2, vec2, Align2, Id, RichText, Ui};
use rewarp::ipc::Request;
use rewarp::library::FoundFolder;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{modal, Button, Toggle};

const NOTHING_IN_FOLDER: &str = "That folder has no videos Rewarp can use";

enum Action {
    None,
    Import,
    AddFolder,
    Cancel,
}

pub fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    if !state.import.open {
        return;
    }
    let add_folder = AddFolder::of(ctx);
    // The answer of the search replaces the list, so a folder waits for it.
    let added = state.import.looked.then(|| add_folder.take_result()).flatten();
    match added {
        Some(Added::Source(source)) => add_source(state, source),
        Some(Added::NoClips) => state.banner = Some((NOTHING_IN_FOLDER.to_owned(), now)),
        Some(Added::Cancelled) | None => {}
    }

    let adding = add_folder.is_open();
    let (action, dismissed) =
        modal(ctx, Id::new("import_clips"), 580.0, |ui| content(ui, state, adding));
    match action {
        Action::AddFolder => add_folder.start(ctx),
        Action::Import => {
            let folders = ticked(state).map(|s| s.path.to_string_lossy().into_owned()).collect();
            let move_files = state.import.move_files;
            state.send_aside(Request::Import { folders, move_files });
            state.import.open = false;
        }
        Action::Cancel => state.import.open = false,
        Action::None => {}
    }
    if dismissed {
        state.import.open = false;
    }
}

fn ticked(state: &RewarpUiState) -> impl Iterator<Item = &FoundFolder> {
    let ticks = state.import.ticked.iter().copied();
    state.import.found.iter().zip(ticks).filter_map(|(source, on)| on.then_some(source))
}

fn add_source(state: &mut RewarpUiState, source: FoundFolder) {
    // Windows does not tell capital letters apart.
    let known = state.import.found.iter().any(|s| {
        s.path.as_os_str().eq_ignore_ascii_case(source.path.as_os_str()) || s.path == source.path
    });
    if !known {
        state.import.ticked.resize(state.import.found.len(), false);
        state.import.found.push(source);
        state.import.ticked.push(true);
    }
}

fn content(ui: &mut Ui, state: &mut RewarpUiState, adding: bool) -> Action {
    ui.spacing_mut().item_spacing = vec2(space::SM, 0.0);
    ui.label(RichText::new(tr("Import clips")).font(text::heading()).color(color::TEXT));
    ui.add_space(6.0);
    let hint = RichText::new(tr("Pick the folders to bring into your library."));
    ui.label(hint.font(text::body()).color(color::text_muted()));
    ui.add_space(space::LG);
    if !state.import.looked {
        message_box(ui, tr("Looking for clips…"), None);
    } else if state.import.found.is_empty() {
        let checked = tr("Looked for clips of Medal, ShadowPlay, OBS, SteelSeries, Outplayed and Game Bar.");
        message_box(ui, tr("No clips from other apps found"), Some(checked));
    } else {
        list::show(ui, state);
    }
    ui.add_space(space::LG);
    bottom_row(ui, state, adding)
}

fn message_box(ui: &mut Ui, title: &str, below: Option<&str>) {
    let rect = place::strip(ui, 92.0);
    let painter = ui.painter();
    painter.rect_filled(rect, radius::MD, color::inset());
    let shift = if below.is_some() { 10.0 } else { 0.0 };
    let middle = rect.center();
    let line = |y: f32, text: &str, font, ink| {
        painter.text(pos2(middle.x, y), Align2::CENTER_CENTER, text, font, ink);
    };
    line(middle.y - shift, title, text::label(), color::TEXT);
    if let Some(below) = below {
        line(middle.y + shift, below, text::caption(), color::text_muted());
    }
}

fn bottom_row(ui: &mut Ui, state: &mut RewarpUiState, adding: bool) -> Action {
    let count: usize = ticked(state).map(|s| s.clips.len()).sum();
    ui.horizontal(|ui| {
        ui.add(Toggle::new(&mut state.import.move_files));
        let label = RichText::new(tr("Move instead of copy")).font(text::body());
        ui.label(label.color(color::text_muted()));
        place::at_right(ui, |ui| {
            let mut action = Action::None;
            let label = import_label(count);
            if ui.add(Button::primary(&label).enabled(count > 0)).clicked() {
                action = Action::Import;
            }
            let label = if adding { tr("Adding…") } else { tr("Add folder…") };
            if ui.add(Button::secondary(label).enabled(!adding)).clicked() {
                action = Action::AddFolder;
            }
            if ui.add(Button::ghost(tr("Cancel"))).clicked() {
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
        0 => tr("Import").to_owned(),
        n => format!("{} ({n})", tr("Import")),
    }
}
