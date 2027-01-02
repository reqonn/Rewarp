//! The bar over the lower edge of the video.

use super::*;
use rewarp::ui_kit::{self, icons, theme::text};

const BAR_H: f32 = 48.0;
const TRAVEL: f32 = 64.0;
/// Presses this close to the picture's lower edge belong to the controls.
const KEEP_CLEAR: f32 = 56.0;
const PAD: f32 = 12.0;
const BUTTON: f32 = 30.0;
const ICON: f32 = 18.0;
const GAP: f32 = 6.0;
const SLIDER: Vec2 = Vec2::new(78.0, 20.0);

pub(super) fn draw_controls(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    click_rect: Rect,
    controls_rect: Rect,
    controls_alpha: f32,
) {
    // Also while hidden: the decoder may start late.
    play::send_speed(state);
    state.viewer.scrub.bar = Some(controls_rect.with_min_y(controls_rect.bottom() - BAR_H));
    press_on_video(ui, state, f, click_rect, controls_rect, controls_alpha);
    if controls_alpha <= 0.01 {
        hud::set_line_dragged(f, false);
        return;
    }

    let slide = TRAVEL * (1.0 - ease_out(controls_alpha));
    let top = controls_rect.bottom() - BAR_H + slide;
    let bar = Rect::from_min_size(Pos2::new(controls_rect.left(), top), Vec2::new(controls_rect.width(), BAR_H));
    let whole = ui.clip_rect();
    ui.set_clip_rect(whole.intersect(controls_rect));
    let low = if state.viewer.fullscreen { 0.0 } else { VIDEO_RADIUS };
    let round = Rounding { nw: 0.0, ne: 0.0, sw: low, se: low };
    ui.painter().rect_filled(bar, round, Color32::from_black_alpha(90));
    let hover = progress::line(ui, state, f, bar);
    buttons(ui, state, f, bar);
    ui.set_clip_rect(whole);
    if let Some(at) = hover {
        // Outside the clipping: the card stands above the line.
        scrub::hover_card(ui, state, f, at, state.viewer.trim.from);
    }
}

fn press_on_video(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    click_rect: Rect,
    picture: Rect,
    controls_alpha: f32,
) {
    let mut area = click_rect;
    area.max.y = area.max.y.min(picture.bottom() - KEEP_CLEAR);
    if !area.is_positive() {
        return;
    }
    let resp = ui.interact(area, Id::new(("viewer_play_area", f.clip.id)), Sense::click_and_drag());
    if controls_alpha > 0.01 && resp.hovered() {
        f.ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    // In fullscreen the arrows lie on the picture and take their own clicks.
    let arrows = state.viewer.fullscreen.then(|| arrows::places(f.ctx.screen_rect()));
    let on_arrow = |p: Pos2| arrows.is_some_and(|a| a.iter().any(|r| r.contains(p)));
    toggle_for_presses(ui, state, f, |p| area.contains(p) && !on_arrow(p));
}

/// Plays or pauses once for every press, as the button goes down: egui's clicks
/// get lost when the pointer moves or two presses fall into one frame.
fn toggle_for_presses(ui: &Ui, state: &mut RewarpUiState, f: &ViewerFrame, inside: impl Fn(Pos2) -> bool) {
    if menus::click_is_taken(f.ctx) {
        return;
    }
    let presses: Vec<Pos2> = ui.input(|i| {
        let press = |e: &egui::Event| match e {
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => Some(*pos),
            _ => None,
        };
        i.events.iter().filter_map(press).filter(|p| inside(*p)).collect()
    });
    for pos in presses {
        if f.ctx.layer_id_at(pos) == Some(ui.layer_id()) {
            play::toggle(state);
            hud::touch(f);
        }
    }
}

/// Which controls fit into the bar. Play always stays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BarPlan {
    pub fullscreen: bool,
    pub sound: bool,
    pub speed: bool,
    pub motion_blur: bool,
    pub time: bool,
    pub slider: bool,
}

impl BarPlan {
    /// Beside upright clips there is little room: the least needed goes first.
    pub(super) fn new(width: f32, time_w: f32, speed_w: f32) -> Self {
        let mut room = width - 2.0 * PAD - BUTTON;
        let mut fits = |w: f32| {
            room -= w;
            room >= 0.0
        };
        Self {
            fullscreen: fits(GAP + BUTTON),
            sound: fits(GAP + BUTTON),
            speed: fits(GAP + speed_w),
            motion_blur: fits(GAP + BUTTON),
            time: fits(GAP + 4.0 + time_w),
            slider: fits(GAP + SLIDER.x),
        }
    }
}

fn buttons(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, bar: Rect) {
    let len = progress::kept_len(state);
    let total = minutes_text(len);
    let at = (state.player.at_secs - state.viewer.trim.from).clamp(0.0, len);
    let time = ui.painter().layout_no_wrap(format!("{} / {total}", minutes_text(at)), text::label(), Color32::WHITE);
    let speed_w = speed::button_width(ui, state.player.speed);
    // The room of the longest time, so nothing comes and goes while playing.
    let widest = ui.painter().layout_no_wrap(format!("{total} / {total}"), text::label(), Color32::WHITE).size().x;
    let plan = BarPlan::new(bar.width(), widest, speed_w);

    let mid = bar.center().y;
    let slot = |left: f32, size: Vec2| Rect::from_min_size(Pos2::new(left, mid - size.y / 2.0), size);
    let square = Vec2::splat(BUTTON);

    let mut x = bar.left() + PAD;
    let play = slot(x, square);
    let icon = if state.player.playing { icons::PAUSE } else { icons::PLAY };
    icon_at(ui, "play", play, icon, Color32::WHITE);
    let visible = play.intersect(ui.clip_rect());
    toggle_for_presses(ui, state, f, |p| visible.contains(p));
    x += BUTTON + GAP;

    if plan.sound {
        let icon = if play::is_silent(state) { icons::MUTED } else { icons::AUDIO };
        if icon_at(ui, "sound", slot(x, square), icon, Color32::WHITE).clicked() {
            play::toggle_sound(state);
        }
        x += BUTTON + GAP;
    }
    if plan.slider {
        let mut level = if state.player.muted { 0.0 } else { state.player.volume };
        let mut place = window::part(ui, "volume", slot(x, SLIDER), 1.0);
        if ui_kit::level_slider(&mut place, &mut level, SLIDER) {
            play::set_volume(state, level);
        }
        x += SLIDER.x + GAP;
    }
    if plan.time {
        let pos = Pos2::new(x + 4.0, mid - time.size().y / 2.0);
        ui.painter().galley(pos, time, Color32::WHITE);
    }

    let mut right = bar.right() - PAD;
    if plan.fullscreen {
        right -= BUTTON;
        fullscreen_button(ui, state, f, slot(right, square));
        right -= GAP;
    }
    if plan.speed {
        right -= speed_w;
        speed::button(ui, state, f, slot(right, Vec2::new(speed_w, BUTTON)));
        right -= GAP;
    }
    if plan.motion_blur {
        motion_blur::button(ui, state, f, slot(right - BUTTON, square));
    }
}

pub(super) fn icon_at(ui: &mut Ui, name: &str, at: Rect, icon: &str, tint: Color32) -> Response {
    ui_kit::icon_button(&mut window::part(ui, name, at, 1.0), icon, BUTTON, ICON, tint)
}

fn fullscreen_button(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, at: Rect) {
    let (icon, tip) = if state.viewer.fullscreen {
        (icons::FULLSCREEN_EXIT, "Exit fullscreen (Esc)")
    } else {
        (icons::FULLSCREEN, "Fullscreen (F)")
    };
    if icon_at(ui, "fullscreen", at, icon, Color32::WHITE).on_hover_text(tr(tip)).clicked() {
        fullscreen::toggle(state, f);
    }
}
