//! The pill that tells the zoom after Ctrl and + or -.

use crate::ui::style::float_shadow;
use crate::ui::{pages, tr_ui};
use eframe::egui::{
    self, pos2, vec2, Area, Color32, FontId, Galley, Id, Order, Painter, Rect, Rounding, Sense, Ui,
};
use rewarp::ui_kit::theme::{color, radius, space, text};
use std::sync::Arc;
use std::time::Duration;

const SHOW_SECS: f64 = 2.2;
const FADE_SECS: f64 = 0.16;
const HEIGHT: f32 = 40.0;
const BUTTON_HEIGHT: f32 = 26.0;

#[derive(Clone, Copy, Default)]
struct Notice {
    /// The zoom seen last; `None` before the first frame.
    zoom: Option<f32>,
    until: f64,
    hovered: bool,
}

impl Notice {
    /// How visible the pill is, `None` when it is not there.
    fn step(&mut self, now: f64, zoom: f32) -> Option<f32> {
        let changed = self.zoom.is_some_and(|before| (before - zoom).abs() > 0.001);
        // Small steps must add up to a change, so the old value stays till then.
        if changed || self.zoom.is_none() {
            self.zoom = Some(zoom);
        }
        let visible = now < self.until;
        if changed || (visible && self.hovered) {
            self.until = now + SHOW_SECS;
        }
        let left = self.until - now;
        (left > 0.0).then(|| (left / FADE_SECS).min(1.0) as f32)
    }
}

fn notice_id() -> Id {
    Id::new("zoom_notice")
}

#[cfg(any(debug_assertions, feature = "dev", test))]
/// Shows the pill as if the zoom had just changed, for screenshots.
pub(crate) fn hold_zoom_notice(ctx: &egui::Context) {
    let until = ctx.input(|i| i.time) + SHOW_SECS;
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Notice>(notice_id()).until = until);
}

pub fn render(ctx: &egui::Context, now: f64) {
    let id = notice_id();
    let zoom = ctx.zoom_factor();
    let visible = ctx.data_mut(|d| d.get_temp_mut_or_default::<Notice>(id).step(now, zoom));
    let Some(alpha) = visible else { return };

    let parts = Parts::new(ctx, zoom);
    let corner = pages::title_line(ctx) - vec2(parts.width(), HEIGHT) / 2.0;
    let pill = Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(pos2(corner.x.round(), corner.y.round()))
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_opacity(alpha);
            parts.show(ui, zoom)
        });
    if pill.inner {
        ctx.set_zoom_factor(1.0);
    }
    let hovered = pill.response.contains_pointer();
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Notice>(id).hovered = hovered);
    ctx.request_repaint_after(Duration::from_millis(30));
}

struct Parts {
    name: Arc<Galley>,
    percent: Arc<Galley>,
    percent_width: f32,
    reset: Arc<Galley>,
    keys: Arc<Galley>,
}

impl Parts {
    fn new(ctx: &egui::Context, zoom: f32) -> Self {
        let layout = |text: String, font: FontId, color: Color32| {
            ctx.fonts(|f| f.layout_no_wrap(text, font, color))
        };
        let percent = layout(format!("{:.0}%", zoom * 100.0), text::label(), color::TEXT);
        let usual = layout("100%".to_owned(), text::label(), color::TEXT);
        let ink = if is_reset(zoom) { color::TEXT_DIM } else { color::TEXT };
        Self {
            name: layout(tr_ui("Zoom").to_owned(), text::label(), color::TEXT_MUTED),
            percent_width: usual.size().x.max(percent.size().x),
            percent,
            reset: layout(tr_ui("Reset").to_owned(), text::label(), ink),
            keys: layout("Ctrl+0".to_owned(), text::caption(), color::TEXT_DIM),
        }
    }

    fn button_width(&self) -> f32 {
        self.reset.size().x + 2.0 * space::MD
    }

    fn width(&self) -> f32 {
        let inside = self.name.size().x
            + space::SM
            + self.percent_width
            + space::LG
            + self.button_width()
            + space::MD
            + self.keys.size().x;
        (inside + 2.0 * space::LG).ceil()
    }

    /// True when "Reset" was clicked.
    fn show(self, ui: &mut Ui, zoom: f32) -> bool {
        let button_width = self.button_width();
        let (pill, _) = ui.allocate_exact_size(vec2(self.width(), HEIGHT), Sense::click());
        let rounding = Rounding::same(radius::MD);
        ui.painter().add(float_shadow(20.0).as_shape(pill, rounding));
        ui.painter().rect_filled(pill, rounding, color::popover());

        let mut x = pill.left() + space::LG;
        let name_width = self.name.size().x;
        put_text(ui.painter(), x, pill, self.name);
        x += name_width + space::SM;
        put_text(ui.painter(), x, pill, self.percent);
        x += self.percent_width + space::LG;

        let corner = pos2(x, pill.center().y - BUTTON_HEIGHT / 2.0);
        let button = Rect::from_min_size(corner, vec2(button_width, BUTTON_HEIGHT));
        let sense = if is_reset(zoom) { Sense::hover() } else { Sense::click() };
        let response = ui.interact(button, ui.id().with("reset"), sense);
        let lit = response.hovered() && !is_reset(zoom);
        let back = if lit { color::grey_button_hover() } else { color::grey_button() };
        ui.painter().rect_filled(button, radius::SM, back);
        put_text(ui.painter(), x + space::MD, pill, self.reset);
        x += button_width + space::MD;
        put_text(ui.painter(), x, pill, self.keys);
        response.clicked()
    }
}

fn is_reset(zoom: f32) -> bool {
    (zoom - 1.0).abs() < 0.001
}

fn put_text(painter: &Painter, x: f32, line: Rect, galley: Arc<Galley>) {
    let y = line.center().y - galley.size().y / 2.0;
    painter.galley(pos2(x, y), galley, color::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_after_a_change_only() {
        let mut notice = Notice::default();
        assert_eq!(notice.step(0.0, 1.25), None);
        assert_eq!(notice.step(1.0, 1.25), None);
        assert_eq!(notice.step(2.0, 1.35), Some(1.0));
        assert_eq!(notice.step(4.0, 1.35), Some(1.0));
        let fading = notice.step(4.12, 1.35).unwrap();
        assert!((0.4..0.6).contains(&fading));
        assert_eq!(notice.step(4.21, 1.35), None);
    }

    #[test]
    fn stays_under_the_pointer() {
        let mut notice = Notice { zoom: Some(1.0), ..Default::default() };
        assert!(notice.step(1.0, 1.1).is_some());
        notice.hovered = true;
        for n in 1..100 {
            assert_eq!(notice.step(1.0 + f64::from(n) * 0.5, 1.1), Some(1.0));
        }
        notice.hovered = false;
        assert_eq!(notice.step(60.0, 1.1), None);
        // A pointer that rested where the pill was does not bring it back.
        notice.hovered = true;
        assert_eq!(notice.step(61.0, 1.1), None);
    }
}
