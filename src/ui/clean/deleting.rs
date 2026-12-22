//! Clips and screenshots on their way to the Trash. Favorites only go after a
//! question, with a box to tick: a star means that something is to be kept.

use std::path::PathBuf;

use egui::{CursorIcon, Id, Pos2, RichText, Sense, Ui, Vec2};
use rewarp::ipc::{ClipChange, Request};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{modal, paint_tick, Button};

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

enum What {
    Clips(Vec<i64>),
    /// The one in the viewer, and those that can be shown after it.
    Viewed(i64, Vec<i64>),
    Screenshots(Vec<PathBuf>),
}

pub struct Asking {
    what: What,
    favorites: usize,
    others: usize,
    /// The box is ticked.
    sure: bool,
}

fn is_favorite(state: &RewarpUiState, id: i64) -> bool {
    state.snapshot.library.clips.iter().any(|c| c.id == id && c.favorite)
}

pub(in crate::ui) fn clips(state: &mut RewarpUiState, ids: Vec<i64>, now: f64) {
    let favorites = ids.iter().filter(|id| is_favorite(state, **id)).count();
    let others = ids.len() - favorites;
    start(state, Asking { what: What::Clips(ids), favorites, others, sure: false }, now);
}

/// True when it is gone already, and the viewer goes on by itself.
pub(in crate::ui) fn viewed(state: &mut RewarpUiState, id: i64, after: Vec<i64>, now: f64) -> bool {
    let favorite = is_favorite(state, id);
    if favorite {
        state.clean.deleting = Some(Asking { what: What::Viewed(id, after), favorites: 1, others: 0, sure: false });
    } else {
        to_trash(state, &[id], now);
    }
    !favorite
}

pub(super) fn screenshots(state: &mut RewarpUiState, paths: Vec<PathBuf>, now: f64) {
    let favorites = state.clean.screenshots.favorites_in(&paths);
    let others = paths.len() - favorites;
    start(state, Asking { what: What::Screenshots(paths), favorites, others, sure: false }, now);
}

fn start(state: &mut RewarpUiState, asking: Asking, now: f64) {
    if asking.favorites == 0 {
        go(None, state, asking, now);
    } else {
        state.clean.deleting = Some(asking);
    }
}

fn to_trash(state: &mut RewarpUiState, ids: &[i64], now: f64) {
    for &id in ids {
        if let Some(c) = state.snapshot.library.clips.iter().find(|c| c.id == id).cloned() {
            state.snapshot.library.trash.insert(0, c);
        }
        state.dispatch_ipc(Request::Clip { id, change: ClipChange::ToTrash }, now);
    }
}

/// Without the tick the favorites stay.
fn go(ctx: Option<&egui::Context>, state: &mut RewarpUiState, asking: Asking, now: f64) {
    match asking.what {
        What::Clips(mut ids) => {
            ids.retain(|id| asking.sure || !is_favorite(state, *id));
            to_trash(state, &ids, now);
            state.marked.clear();
        }
        What::Viewed(id, after) => {
            to_trash(state, &[id], now);
            if let Some(ctx) = ctx {
                crate::ui::viewer::go_on_after(ctx, state, after, now);
            }
        }
        What::Screenshots(paths) => state.clean.screenshots.delete(&paths, asking.sure),
    }
}

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let Some(mut asking) = state.clean.deleting.take() else { return };
    let (n, all) = (asking.favorites, asking.favorites + asking.others);
    let (title, words) = match (n, all) {
        (1, 1) => (tr_ui("Delete this favorite?"), tr_ui("You starred it. It goes to the Trash.").to_owned()),
        (n, all) if n == all => (tr_ui("Delete your favorites?"), format!("{n} {}", tr_ui("favorites go to the Trash."))),
        (n, all) => (tr_ui("Some of these are favorites"), format!("{n} {} {all}. {}", tr_ui("of"), tr_ui("The others go to the Trash."))),
    };
    let label = if n == 1 { tr_ui("Also delete the favorite").to_owned() } else { format!("{} ({n})", tr_ui("Also delete the favorites")) };
    let (pressed, dismissed) = modal(ctx, Id::new("delete_favorites"), 420.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(title).font(text::heading()).color(color::TEXT));
        ui.add_space(space::SM);
        ui.label(RichText::new(words).font(text::body()).color(color::TEXT_MUTED));
        ui.add_space(space::LG);
        tick(ui, &label, &mut asking.sure);
        ui.add_space(space::LG);
        let can = asking.sure || asking.others > 0;
        rewarp::ui_kit::button::right_aligned_row(ui, vec![Button::secondary(tr_ui("Cancel")), Button::danger(tr_ui("Delete")).enabled(can)])
    });
    match pressed {
        Some(1) => go(Some(ctx), state, asking, now),
        None if !dismissed => state.clean.deleting = Some(asking),
        _ => {}
    }
}

/// A box with words. A click anywhere on it counts.
fn tick(ui: &mut Ui, label: &str, on: &mut bool) {
    let g = ui.painter().layout_no_wrap(label.to_owned(), text::label(), color::TEXT);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(26.0 + g.size().x, 28.0), Sense::click());
    paint_tick(ui.painter(), Pos2::new(r.left() + 9.0, r.center().y), *on);
    let at = Pos2::new(r.left() + 26.0, r.center().y - g.size().y / 2.0);
    ui.painter().galley(at, g, color::TEXT);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *on = !*on;
    }
}
