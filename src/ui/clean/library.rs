//! Library pages (all clips, a folder, Favorites, Trash), the clip grid, the
//! clip right-click menu, and Home.

pub(in crate::ui) use rewarp::library::{is_auto_title, is_unknown_game};
use std::rc::Rc;

use egui::{
    Align, Align2, Color32, CursorIcon, Id, Key, Layout, Pos2, Rect, RichText, Rounding, Sense,
    Stroke, Ui, Vec2,
};
use rewarp::ipc::{ClipChange, Request};
use rewarp::library::ClipRecord;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

use super::widgets::{self, menu_divider, menu_heading, menu_item, menu_submenu, ItemKind};
use super::{folders, screenshots, LibraryView, Section};
use crate::state::{RewarpUiState, SortOrder};
use crate::ui::tr_ui;

mod card;
mod details;
mod folders_row;
mod list;
mod menus;
mod toolbar;

pub(in crate::ui) use {card::*, details::*, folders_row::*, list::*, menus::*, toolbar::*};

pub(super) const CARD_GAP: f32 = 16.0;
/// Height of the info panel under a card's thumbnail (title + one line).
pub(super) const INFO_H: f32 = 68.0;
pub(super) const TILE_W: f32 = 196.0;
pub(super) const TILE_H: f32 = 56.0;

// ---------------------------------------------------------------------------
// Library page

pub(super) fn render_page(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    if state.clean.view == LibraryView::Trash {
        super::trash::page(ui, state, now_secs);
        return;
    }
    let list = visible_clips(state);
    let view = state.clean.view.clone();
    let starred = view == LibraryView::Favorites;
    if starred {
        screenshots::starred::before(ui, state, now_secs);
    }
    let pictures = if starred { state.clean.screenshots.starred() } else { 0 };
    let mut hit = false;

    // Clicks on empty page space land here; widgets added later win their own.
    let page_bg = ui.interact(ui.max_rect(), Id::new("clean_page_bg"), Sense::click());

    widgets::above_scroll(ui, |ui| header(ui, state, &view, list.len()));
    ui.add_space(space::LG);

    let section = if starred { sections(ui, state, &[(Section::Clips, list.len()), (Section::Screenshots, pictures)]) } else { Section::All };
    let (some_clips, pictures) = (!list.is_empty() && section.shows(Section::Clips), if section.shows(Section::Screenshots) { pictures } else { 0 });

    let show_folders = matches!(view, LibraryView::All | LibraryView::Folder(_)) && state.browsing.search.trim().is_empty();
    let strip_parent = match &view {
        LibraryView::Folder(p) => Some(p.clone()),
        _ => None,
    };
    // Inside a folder, the strip only shows when there are subfolders or one
    // can still be made here.
    let show_folders = show_folders
        && (strip_parent.as_deref().is_none_or(|p| folders::depth(p) < folders::MAX_DEPTH)
            || !folders::children(state, strip_parent.as_deref()).is_empty());
    widgets::page_scroll(ui, ("clean_library_scroll", view_key(&view), section), |ui| {
            if show_folders {
                folder_strip(ui, state, strip_parent.as_deref(), now_secs);
                ui.add_space(space::XL);
                if !list.is_empty() {
                    ui.label(RichText::new(tr_ui("Clips")).font(text::title()).color(color::TEXT));
                    ui.add_space(space::MD);
                }
            }
            if list.is_empty() && pictures == 0 {
                empty_state(ui, state, &view);
            } else if some_clips {
                if pictures > 0 {
                    ui.label(RichText::new(tr_ui("Clips")).font(text::title()).color(color::TEXT));
                    ui.add_space(space::MD);
                }
                clip_grid(ui, state, &list, Source::Library, None, now_secs);
            }
            if pictures > 0 {
                if some_clips {
                    ui.add_space(space::MD);
                }
                hit = screenshots::starred::section(ui, state, some_clips);
            }
            ui.add_space(space::XXL);
        });

    if page_bg.secondary_clicked() {
        state.clean.folder_menu = None;
        widgets::forget_menu(ui.ctx(), Id::new("clean_panel_menu"));
        state.clean.panel_menu = ui.ctx().pointer_interact_pos();
    }
    page_menus(ui.ctx(), state, now_secs);
    if starred {
        screenshots::starred::after(ui, state, hit, now_secs);
    }
}

fn empty_state(ui: &mut Ui, state: &RewarpUiState, view: &LibraryView) {
    let (title, body) = if !state.browsing.search.trim().is_empty() {
        ("No clips match your search", "Try a different word, or clear the search.")
    } else if state.clean.game_filter.is_some() {
        ("No clips for this game here", "Pick All games to see everything.")
    } else {
        match view {
            LibraryView::Favorites => ("No favorites yet", "Star a clip or a screenshot to find it here."),
            LibraryView::Folder(_) => (
                "This folder is empty",
                "Drag clips onto the folder, or right-click a clip and choose Move to folder.",
            ),
            _ => ("Nothing here yet", "Play a game and press your clip key. Clips show up here."),
        }
    };
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        icons::paint(ui.painter(), ui.cursor().center_top() + Vec2::new(0.0, 20.0), icons::CLIPS, 36.0, color::TEXT_DIM);
        ui.add_space(50.0);
        ui.label(RichText::new(tr_ui(title)).font(text::title()).color(color::TEXT));
        ui.add_space(space::XS);
        ui.label(RichText::new(tr_ui(body)).font(text::body()).color(color::TEXT_MUTED));
        if matches!(view, LibraryView::All) && state.browsing.search.trim().is_empty() && state.clean.game_filter.is_none() {
            ui.add_space(space::MD);
            let key = rewarp::win_ffi::hotkey_display_label(&state.snapshot.config.keys.save_clip);
            let w = widgets::keycap_width(ui, &key);
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
            widgets::keycap(ui, Pos2::new(r.left(), r.center().y), &key);
        }
    });
}

// ---------------------------------------------------------------------------
// Clip grid

/// Grid of clip cards, virtualised: only visible rows are laid out.
/// `one_row` shows a single row with that many places (used on Home).
pub(super) fn clip_grid(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    list: &[usize],
    src: Source,
    one_row: Option<usize>,
    now_secs: f64,
) {
    let list = &list[..one_row.map_or(list.len(), |l| l.min(list.len()))];
    let avail = ui.available_width();
    // 4 per row (8 in compact), fewer only when the window is too narrow.
    let wanted = if state.clean.compact { 8 } else { 4 };
    let min_card = if state.clean.compact { 120.0 } else { 200.0 };
    let fit = ((avail + CARD_GAP) / (min_card + CARD_GAP)).floor().max(2.0) as usize;
    let cols = one_row.unwrap_or(wanted.min(fit));
    let card_w = (avail - CARD_GAP * (cols - 1) as f32) / cols as f32;
    let thumb_h = (card_w * 9.0 / 16.0).round();
    let row_h = thumb_h + INFO_H + CARD_GAP;
    let rows = list.len().div_ceil(cols);

    let start_y = ui.cursor().top();
    let clip_r = ui.clip_rect();
    let first = (((clip_r.top() - start_y) / row_h).floor().max(0.0) as usize).min(rows);
    let last = (((clip_r.bottom() - start_y) / row_h).ceil().max(0.0) as usize).min(rows);

    // While a name is typed, Ctrl and Shift belong to the text.
    let typing = ui.ctx().wants_keyboard_input() || state.clean.title_edit.is_some();
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command && !typing, i.modifiers.shift && !typing));
    let selecting = !state.marked.ids.is_empty();
    let mut any_card_clicked = false;

    if src == Source::Library && state.viewer.clip.is_none() && !typing && one_row.is_none() {
        if ui.input(|i| i.key_pressed(Key::Escape)) && selecting {
            state.marked.clear();
        } else if ui.input(|i| i.modifiers.command && i.key_pressed(Key::A)) {
            state.marked.ids = list.iter().map(|&i| state.snapshot.library.clips[i].id).collect();
        } else if selecting && ui.input(|i| i.key_pressed(Key::Delete)) {
            // Delete: selected clips to the Trash.
            super::deleting::clips(state, state.marked.ids.clone(), now_secs);
        } else if selecting && ui.input(|i| i.key_pressed(Key::F) && !i.modifiers.any()) {
            // F: favourite the selection (or unfavourite if all already are).
            let ids = state.marked.ids.clone();
            let all_fav = ids.iter().all(|id| state.snapshot.library.clips.iter().any(|c| c.id == *id && c.favorite));
            for id in ids {
                let fav = state.snapshot.library.clips.iter().any(|c| c.id == id && c.favorite);
                if fav == all_fav {
                    state.dispatch_ipc(Request::Clip { id, change: ClipChange::Star }, now_secs);
                }
            }
        } else if state.marked.ids.len() == 1 && ui.input(|i| i.key_pressed(Key::Enter)) {
            // Enter: open the one selected clip.
            let id = state.marked.ids[0];
            if let Some(c) = state.snapshot.library.clips.iter().find(|c| c.id == id).cloned() {
                state.marked.clear();
                open_from_list(ui.ctx(), state, &c, src, list, now_secs);
            }
        }
    }

    ui.allocate_space(Vec2::new(avail, first as f32 * row_h));
    for row in first..last {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for col in 0..cols {
                let pos = row * cols + col;
                let Some(&ci) = list.get(pos) else { break };
                let Some(clip) = clips_of(state, src).get(ci).cloned() else { break };
                if clip_card(ui, state, &clip, src, card_w, thumb_h, list, pos, ctrl, shift, now_secs) {
                    any_card_clicked = true;
                }
            }
        });
        ui.add_space(CARD_GAP);
    }
    ui.allocate_space(Vec2::new(avail, rows.saturating_sub(last) as f32 * row_h));

    // Scrolled away or filtered out while its name was typed: the name counts,
    // and the keys belong to the library again.
    if let (Some((id, _)), Source::Library, None) = (&state.clean.title_edit, src, one_row) {
        let drawn = &list[(first * cols).min(list.len())..(last * cols).min(list.len())];
        if !drawn.iter().any(|&i| state.snapshot.library.clips.get(i).is_some_and(|c| c.id == *id)) {
            card::finish_title(ui.ctx(), state, true, now_secs);
        }
    }

    if selecting && !any_card_clicked && ui.input(|i| i.pointer.primary_clicked()) {
        let over_bar = ui
            .ctx()
            .data(|d| d.get_temp::<Rect>(Id::new("bulk_bar_rect")))
            .zip(ui.ctx().pointer_interact_pos())
            .is_some_and(|(r, p)| r.contains(p));
        let inside = ui.ctx().pointer_interact_pos().is_some_and(|p| ui.clip_rect().contains(p));
        if inside && !over_bar {
            state.marked.clear();
        }
    }
}

/// The name shown for a clip's game: "Unknown" when it is not known.
pub(crate) fn game_label(game: &str) -> &str {
    if is_unknown_game(game) {
        tr_ui("Unknown")
    } else {
        game
    }
}
