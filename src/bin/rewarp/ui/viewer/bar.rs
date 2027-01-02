//! The bar over an open clip or screenshot, in the place of the usual one: the
//! way back, name and details, star and menu, and the window buttons.

use super::*;
use crate::ui::pages::{self, page_bar, widgets};
use rewarp::ipc::ClipChange;
use rewarp::ui_kit::{self, icons, theme::text};

const BUTTON: f32 = 32.0;
const PAD: f32 = 16.0;
/// Longer names are cut off.
const WORDS_W: f32 = 640.0;

/// What a clip and a screenshot have in common.
pub(super) struct Bar {
    pub back: bool,
    /// The star was clicked.
    pub star: bool,
    /// The button of the menu.
    pub more: Option<Response>,
    pub name: Rect,
    pub details: Rect,
}

/// Draws all but the words. Star and menu are left out without `favorite`.
pub(super) fn frame(ui: &mut Ui, state: &mut RewarpUiState, at: Rect, favorite: Option<bool>) -> Bar {
    ui.painter().rect_filled(at, Rounding::ZERO, color::side());
    page_bar::drag(ui, state, at);
    let (left, back) = page_bar::left(ui, state, at, "Back");
    let from = left.cursor().left();
    let mut own = page_bar::right(ui, state, at, from);
    let mut to = own.max_rect().right();
    let (mut more, mut star) = (None, false);
    if let Some(favorite) = favorite {
        more = Some(ui_kit::icon_button(&mut own, icons::MORE, BUTTON, 18.0, color::TEXT_MUTED));
        let (icon, tint, tip) = if favorite {
            (icons::FAVORITE, color::FAVORITE, "Remove from favorites")
        } else {
            (icons::FAVORITE_OUTLINE, color::TEXT_MUTED, "Add to favorites")
        };
        let button = ui_kit::icon_button(&mut own, icon, BUTTON, 18.0, tint);
        to = button.rect.left();
        star = button.on_hover_text(tr_ui(tip)).clicked();
    }
    let to = (to - PAD).clamp(from, from + WORDS_W);
    let line = |top: f32, height: f32| Rect::from_min_max(Pos2::new(from, top), Pos2::new(to, top + height));
    let middle = at.center().y;
    Bar { back, star, more, name: line(middle - 22.0, 22.0), details: line(middle, 20.0) }
}

/// The bar of a clip. `visible`: how much of its words is seen, 0 to 1.
pub(super) fn of_clip(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, at: Rect, visible: f32) -> Option<Action> {
    let bar = frame(ui, state, at, (!f.trashed).then_some(f.clip.favorite));
    if bar.star {
        state.dispatch_ipc(Request::Clip { id: f.clip.id, change: ClipChange::Star }, f.now_secs);
    }
    let mut chosen = bar.back.then_some(Action::Close);
    if let Some(button) = &bar.more {
        chosen = chosen.or(more_menu(state, f, button));
    }
    let words = &mut window::part(ui, "words", bar.name.union(bar.details), visible);
    title::render(words, state, f, bar.name);
    let about = details_text(f.clip, rewarp::win_ffi::unix_now_secs());
    details(words, state, &f.clip.game, &about, bar.details);
    chosen
}

fn more_menu(state: &mut RewarpUiState, f: &ViewerFrame, button: &Response) -> Option<Action> {
    const WIDTH: f32 = 210.0;
    let pos = Pos2::new(button.rect.right() - WIDTH, button.rect.bottom() + 4.0);
    let mut chosen = None;
    menus::attached(state, f, menus::ViewerMenu::More, button, pos, WIDTH, |ui, state| {
        if widgets::menu_item(ui, "Open in editor", widgets::ItemKind::Primary, None) {
            chosen = Some(Action::Edit);
            return true;
        }
        if crate::ui::editor::can_be_montage([f.clip]) && widgets::menu_item(ui, "Make a montage", widgets::ItemKind::Normal, None) {
            chosen = Some(Action::Montage);
            return true;
        }
        if widgets::menu_item(ui, "Show in File Explorer", widgets::ItemKind::Normal, None) {
            reveal_clip_with_toast(state, &f.clip.file, f.now_secs);
            return true;
        }
        false
    });
    chosen
}

/// The game's picture and what is known, in small letters.
pub(super) fn details(ui: &mut Ui, state: &mut RewarpUiState, game: &str, about: &str, line: Rect) {
    let mut left = line.left();
    if !pages::is_unknown_game(game) {
        let icon = Rect::from_min_size(Pos2::new(left, line.center().y - 8.0), Vec2::splat(16.0));
        paint_game_badge(ui, state, icon, game, color::TEXT_MUTED);
        left = icon.right() + 7.0;
    }
    let shown = fit_text_width(ui.painter(), about, text::body(), line.right() - left);
    let at = Pos2::new(left, line.center().y);
    ui.painter().text(at, egui::Align2::LEFT_CENTER, shown, text::body(), color::TEXT_MUTED);
}

/// `Valorant  ·  19h ago  ·  1080p 60fps  ·  41.7 MB`
pub(super) fn details_text(clip: &ClipRecord, unix_now: i64) -> String {
    let age = clip.relative_time(unix_now);
    let mut quality = clip.resolution_badge();
    if clip.fps > 0 {
        quality.push_str(&format!(" {}fps", clip.fps));
    }
    let size = format_file_size(clip.bytes);
    let parts = [tr_ui(pages::game_label(&clip.game)), tr_ui(&age), quality.trim(), &size];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ")
}
