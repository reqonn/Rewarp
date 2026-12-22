//! The strip above the video: title, details, star, menu, close.

use rewarp::ipc::ClipChange;
use super::*;
use crate::ui::clean::{self, widgets};
use rewarp::ui_kit::{self, icons, theme::text};

const BUTTON: f32 = 32.0;
const PAD: f32 = 16.0;

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, rect: Rect) -> Option<Action> {
    // Beside the buttons the same space as above them.
    let edge = (rect.height() - BUTTON) / 2.0;
    let slot = |n: usize| {
        let right = rect.right() - edge - n as f32 * (BUTTON + 4.0);
        Rect::from_min_size(Pos2::new(right - BUTTON, rect.top() + edge), Vec2::splat(BUTTON))
    };

    let close = ui_kit::close_button(&mut window::part(ui, "close", slot(0), 1.0), BUTTON);
    let mut chosen = close.clicked().then_some(Action::Close);
    if !f.trashed {
        chosen = chosen.or(more_menu(ui, state, f, slot(1)));
        star(ui, state, f, slot(2));
    }
    let first_button = slot(if f.trashed { 0 } else { 2 });
    let words = Rect::from_min_max(
        Pos2::new(rect.left() + PAD, rect.top()),
        Pos2::new((first_button.left() - PAD).max(rect.left() + PAD), rect.bottom()),
    );
    let line = |top: f32, height: f32| {
        Rect::from_min_max(Pos2::new(words.left(), top), Pos2::new(words.right(), top + height))
    };
    let middle = rect.center().y;
    title::render(ui, state, f, line(middle - 22.0, 22.0));
    details(ui, state, f, line(middle, 20.0));
    chosen
}

fn star(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, at: Rect) {
    let (icon, tint, tip) = if f.clip.favorite {
        (icons::FAVORITE, color::FAVORITE, "Remove from favorites")
    } else {
        (icons::FAVORITE_OUTLINE, color::TEXT_MUTED, "Add to favorites")
    };
    let button = ui_kit::icon_button(&mut window::part(ui, "star", at, 1.0), icon, BUTTON, 18.0, tint);
    if button.on_hover_text(tr_ui(tip)).clicked() {
        state.dispatch_ipc(Request::Clip { id: f.clip.id, change: ClipChange::Star }, f.now_secs);
    }
}

fn more_menu(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, at: Rect) -> Option<Action> {
    const WIDTH: f32 = 210.0;
    let mut place = window::part(ui, "more", at, 1.0);
    let button = ui_kit::icon_button(&mut place, icons::MORE, BUTTON, 18.0, color::TEXT_MUTED);
    let pos = Pos2::new(at.right() - WIDTH, at.bottom() + 4.0);
    let mut chosen = None;
    menus::attached(state, f, menus::ViewerMenu::More, &button, pos, WIDTH, |ui, state| {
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

/// `Valorant  ·  19h ago  ·  1080p 60fps  ·  41.7 MB`
fn details(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, line: Rect) {
    let clip = f.clip;
    let mut left = line.left();
    if !clean::is_unknown_game(&clip.game) {
        let icon = Rect::from_min_size(Pos2::new(left, line.center().y - 8.0), Vec2::splat(16.0));
        paint_game_badge(ui, state, icon, &clip.game, color::TEXT_MUTED);
        left = icon.right() + 7.0;
    }
    let words = details_text(clip, rewarp::win_ffi::unix_now_secs());
    let shown = fit_text_width(ui.painter(), &words, text::body(), line.right() - left);
    let at = Pos2::new(left, line.center().y);
    ui.painter().text(at, egui::Align2::LEFT_CENTER, shown, text::body(), color::TEXT_MUTED);
}

pub(super) fn details_text(clip: &ClipRecord, unix_now: i64) -> String {
    let age = clip.relative_time(unix_now);
    let mut quality = clip.resolution_badge();
    if clip.fps > 0 {
        quality.push_str(&format!(" {}fps", clip.fps));
    }
    let size = format_file_size(clip.bytes);
    let parts = [tr_ui(clean::game_label(&clip.game)), tr_ui(&age), quality.trim(), &size];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ")
}
