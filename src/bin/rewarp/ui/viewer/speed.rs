//! The playback speed: button and menu.

use super::*;
use crate::ui::pages::widgets::{self, ItemKind};
use rewarp::ui_kit::{icons, theme::radius, theme::text};

const SPEEDS: [f32; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
const MENU_W: f32 = 180.0;
/// Heading, entries, and the frame's 6 above and below.
const MENU_H: f32 = 28.0 + SPEEDS.len() as f32 * 36.0 + 12.0;

pub(super) fn speed_label(speed: f32) -> String {
    format!("{speed}x")
}

fn is_same(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

fn galley(ui: &Ui, speed: f32) -> Arc<egui::Galley> {
    let tint = if is_same(speed, 1.0) { Color32::WHITE } else { color::ACCENT_DEFAULT };
    ui.painter().layout_no_wrap(speed_label(speed), text::title(), tint)
}

pub(super) fn button_width(ui: &Ui, speed: f32) -> f32 {
    (galley(ui, speed).size().x + 12.0).max(36.0)
}

pub(super) fn button(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, rect: Rect) {
    let resp = ui.interact(rect, Id::new(("viewer_speed", f.clip.id)), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, radius::MD, color::HOVER_VEIL);
        f.ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    let words = galley(ui, state.player.speed);
    let at = rect.center() - words.size() / 2.0;
    ui.painter().galley(at, words, Color32::WHITE);
    let resp = resp.on_hover_text(tr_ui("Playback speed"));

    let pos = Pos2::new(rect.right() - MENU_W, rect.top() - 8.0 - MENU_H);
    menus::attached(state, f, menus::ViewerMenu::Speed, &resp, pos, MENU_W, menu);
    if menus::is_open(f.ctx, state, menus::ViewerMenu::Speed) {
        hud::touch(f);
    }
}

fn menu(ui: &mut Ui, state: &mut RewarpUiState) -> bool {
    widgets::menu_heading(ui, "Playback speed");
    let mut picked = None;
    for speed in SPEEDS {
        let current = is_same(speed, state.player.speed);
        let (kind, tick) = if current { (ItemKind::Primary, Some(icons::CHECK)) } else { (ItemKind::Normal, None) };
        let label = if speed == 1.0 { "Normal".to_owned() } else { speed_label(speed) };
        if widgets::menu_item(ui, &label, kind, tick) {
            picked = Some(speed);
        }
    }
    if let Some(speed) = picked {
        state.player.speed = speed;
        play::send_speed(state);
    }
    picked.is_some()
}
