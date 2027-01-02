//! Says once that the chosen picture settings are too much for the encoder.

use crate::ui::{pages::recorded_size, style::float_shadow, tr_ui};
use eframe::egui::{
    self, vec2, Align, Align2, Area, Frame, Id, Layout, Margin, Order, Rect, RichText, Rounding,
    Sense,
};
use rewarp::config::AppConfig;
use rewarp::ipc::RecorderState;
use rewarp::ui_kit::theme::{color, radius, space, text};
use std::time::Duration;

const SHOW_SECS: f64 = 6.5;
/// The most one frame takes off the time left, so that a stutter or a hidden
/// window does not use it up.
const LONGEST_STEP: f64 = 0.1;
const BAR: egui::Vec2 = vec2(250.0, 3.0);

/// Resolution, frame rate and codec.
type Combination = [&'static str; 3];

#[derive(Clone, Copy, Default)]
struct Warning {
    told_about: Option<Combination>,
    left: f64,
    last_frame: f64,
}

impl Warning {
    /// `too_much` is the combination that does not fit, `None` when all is
    /// well. Returns the part of the time that is left while the card shows.
    fn step(&mut self, now: f64, too_much: Option<Combination>, hold: bool) -> Option<f32> {
        let passed = (now - self.last_frame).clamp(0.0, LONGEST_STEP);
        self.last_frame = now;
        if self.told_about != too_much {
            self.told_about = too_much;
            self.left = SHOW_SECS;
        } else if !hold {
            self.left -= passed;
        }
        let visible = too_much.is_some() && self.left > 0.0;
        visible.then(|| (self.left / SHOW_SECS) as f32)
    }
}

/// `source` is the size that Native comes to.
fn combination_that_is_too_much(config: &AppConfig, budget: u64, source: impl FnOnce() -> (u32, u32)) -> Option<Combination> {
    let source = if config.video.resolution.is_native() { source() } else { (0, 0) };
    let fits = budget == 0 || config.fits_encode_budget(budget, source);
    (!fits)
        .then(|| [config.video.resolution.label(), config.video.fps.compact_label(), config.video.codec.short_name()])
}

pub fn render(ctx: &egui::Context, snapshot: &RecorderState, now: f64) {
    let config = &snapshot.config;
    let budget = snapshot.hardware.pixels_per_sec;
    let too_much = combination_that_is_too_much(config, budget, || recorded_size(ctx, config, now));
    let id = Id::new("encoder_warning");
    let hold = ctx.data(|d| d.get_temp(id.with("held"))).unwrap_or(false);
    let part_left =
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Warning>(id).step(now, too_much, hold));
    let Some(part_left) = part_left else { return };

    let warning = tr_ui("Too much for this graphics card. Clips may stutter.");
    let message = format!("{}: {warning}", config.top_bar_quality_label());
    let card = Area::new(id)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -66.0))
        .show(ctx, |ui| {
            Frame::none()
                .fill(color::popover())
                .rounding(Rounding::same(radius::MD))
                .shadow(float_shadow(16.0))
                .inner_margin(Margin::symmetric(14.0, 9.0))
                .show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.y = space::SM;
                        let text = RichText::new(message).font(text::caption());
                        ui.add(egui::Label::new(text.color(color::TEXT)).extend());
                        paint_bar(ui, part_left);
                    });
                });
        });
    rewarp::ui_kit::settle(&card.response);
    let held = card.response.contains_pointer();
    ctx.data_mut(|d| *d.get_temp_mut_or_default(id.with("held")) = held);
    ctx.request_repaint_after(Duration::from_millis(50));
}

fn paint_bar(ui: &mut egui::Ui, part_left: f32) {
    let (track, _) = ui.allocate_exact_size(BAR, Sense::hover());
    ui.painter().rect_filled(track, 1.5, color::grey_button());
    let left = Rect::from_min_size(track.min, vec2(BAR.x * part_left, BAR.y));
    ui.painter().rect_filled(left, 1.5, color::WARNING);
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Option<Combination> = Some(["1440p", "120fps", "HEVC"]);
    const B: Option<Combination> = Some(["4K", "120fps", "HEVC"]);

    /// How long it shows with a frame every 50 ms.
    fn run(warning: &mut Warning, from: f64, what: Option<Combination>, hold: bool) -> f64 {
        let shown =
            (1..=400).filter(|n| warning.step(from + f64::from(*n) * 0.05, what, hold).is_some());
        shown.count() as f64 * 0.05
    }

    #[test]
    fn once_for_each_combination() {
        let mut warning = Warning::default();
        assert_eq!(run(&mut warning, 0.0, None, false), 0.0);
        assert!((run(&mut warning, 100.0, A, false) - SHOW_SECS).abs() < 0.11);
        assert_eq!(run(&mut warning, 200.0, A, false), 0.0);
        assert!(run(&mut warning, 300.0, B, false) > 6.0);
        assert_eq!(run(&mut warning, 400.0, None, false), 0.0);
        assert!(run(&mut warning, 500.0, B, false) > 6.0);
    }

    #[test]
    fn time_stops_under_the_pointer_and_never_jumps() {
        let mut warning = Warning::default();
        assert_eq!(run(&mut warning, 0.0, A, true), 20.0);
        let before = warning.left;
        warning.step(5000.0, A, false);
        assert!(before - warning.left <= LONGEST_STEP);
    }
}
