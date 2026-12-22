//! The folders that were found, and a look at the files in one of them.

use crate::state::RewarpUiState;
use crate::ui::{fit_text_width, tr_ui};
use eframe::egui::{
    pos2, vec2, Align2, Color32, FontId, Id, Layout, Painter, Rect, Response, ScrollArea, Sense,
    Ui, UiBuilder,
};
use rewarp::library::ExternalClipSource;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{paint_tick, Button};

const LIST_HEIGHT: f32 = 280.0;
const ROW_GAP: f32 = 6.0;
const ROW_HEIGHT: f32 = 56.0;
const TEXT_LEFT: f32 = 44.0;
const BUTTON_SIZE: eframe::egui::Vec2 = vec2(72.0, 28.0);
const FILE_HEIGHT: f32 = 20.0;
const MOST_FILES: usize = 25;

pub fn show(ui: &mut Ui, state: &mut RewarpUiState) {
    let sources = &state.external_sources;
    let ticks = &mut state.external_selected;
    ticks.resize(sources.len(), false);
    let open = &mut state.external_preview_idx;
    ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        for (n, (source, tick)) in sources.iter().zip(ticks).enumerate() {
            match row(ui, n, source, *tick, *open == Some(n)) {
                Clicked::Nothing => {}
                Clicked::Row => *tick = !*tick,
                Clicked::Preview => *open = if *open == Some(n) { None } else { Some(n) },
            }
            if *open == Some(n) {
                preview(ui, source);
            }
        }
    });
}

enum Clicked {
    Nothing,
    Row,
    Preview,
}

fn row(ui: &mut Ui, n: usize, source: &ExternalClipSource, on: bool, open: bool) -> Clicked {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return Clicked::Nothing;
    }
    let response = ui.interact(rect, Id::new("import_row").with(n), Sense::click());
    // Also lit while the pointer is on the button inside of it.
    let back = match (response.contains_pointer(), on) {
        (true, _) => color::HOVER,
        (false, true) => color::RAISED,
        (false, false) => color::SURFACE,
    };
    let painter = ui.painter();
    painter.rect_filled(rect, radius::MD, back);
    paint_tick(painter, pos2(rect.left() + 22.0, rect.center().y), on);

    let button_center = pos2(rect.right() - 44.0, rect.center().y);
    let button = Rect::from_center_size(button_center, BUTTON_SIZE);
    let amount = painter.text(
        pos2(button.left() - space::MD, rect.center().y),
        Align2::RIGHT_CENTER,
        amount_text(source.clip_count, source.total_bytes),
        text::caption(),
        color::TEXT_MUTED,
    );
    let left = rect.left() + TEXT_LEFT;
    let room = amount.left() - space::MD - left;
    let folder = source.folder.to_string_lossy();
    fitted(painter, left, rect.top() + 19.0, &source.app_name, text::label(), color::TEXT, room);
    fitted(painter, left, rect.top() + 38.0, &folder, text::caption(), color::TEXT_DIM, room);

    let label = if open { tr_ui("Hide") } else { tr_ui("Preview") };
    if small_button(ui, button, label).clicked() {
        Clicked::Preview
    } else if response.clicked() {
        Clicked::Row
    } else {
        Clicked::Nothing
    }
}

/// In a child of its own, because the row has already taken its space.
fn small_button(ui: &mut Ui, place: Rect, label: &str) -> Response {
    let layout = Layout::centered_and_justified(eframe::egui::Direction::LeftToRight);
    ui.new_child(UiBuilder::new().max_rect(place).layout(layout)).add(Button::ghost(label).small())
}

fn preview(ui: &mut Ui, source: &ExternalClipSource) {
    let shown = source.clips.len().min(MOST_FILES);
    let more = source.clip_count.max(source.clips.len()) - shown;
    let lines = shown + usize::from(more > 0);
    let height = lines as f32 * FILE_HEIGHT + 2.0 * space::SM;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, radius::MD, color::INSET);

    let (left, right) = (rect.left() + space::MD, rect.right() - space::MD);
    let line = |n: usize| rect.top() + space::SM + (n as f32 + 0.5) * FILE_HEIGHT;
    for (n, clip) in source.clips.iter().take(shown).enumerate() {
        let y = line(n);
        let seen =
            Rect::from_x_y_ranges(left..=right, y - FILE_HEIGHT / 2.0..=y + FILE_HEIGHT / 2.0);
        if !ui.is_rect_visible(seen) {
            continue;
        }
        let details = if clip.target_game.is_empty() {
            size_text(clip.size_bytes)
        } else {
            format!("{} · {}", clip.target_game, size_text(clip.size_bytes))
        };
        let details = fit_text_width(painter, &details, text::caption(), (right - left) / 2.0);
        let at = pos2(right, y);
        let ink = color::TEXT_MUTED;
        let drawn = painter.text(at, Align2::RIGHT_CENTER, details, text::caption(), ink);
        let room = drawn.left() - space::MD - left;
        fitted(painter, left, y, &clip.file_name, text::caption(), color::TEXT, room);
    }
    if more > 0 {
        let label = format!("+ {more} {}", tr_ui("more"));
        fitted(painter, left, line(shown), &label, text::caption(), color::TEXT_DIM, right - left);
    }
}

fn fitted(painter: &Painter, x: f32, y: f32, text: &str, font: FontId, ink: Color32, room: f32) {
    let short = fit_text_width(painter, text, font.clone(), room);
    painter.text(pos2(x, y), Align2::LEFT_CENTER, short, font, ink);
}

pub(super) fn amount_text(clips: usize, bytes: u64) -> String {
    let word = if clips == 1 { tr_ui("clip") } else { tr_ui("clips") };
    format!("{clips} {word} · {}", size_text(bytes))
}

pub(super) fn size_text(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = (bytes as f64 / MB).round().max(1.0);
    if mb < 1024.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", bytes as f64 / MB / 1024.0)
    }
}
