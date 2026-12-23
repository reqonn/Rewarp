//! First-run setup: one short page per step, centred on a plain background,
//! with the steps as a progress line on top. Nothing scrolls. No account or
//! sign-in. The page bodies are in `settings::setup_pages`.

use egui::{Align, Align2, Id, Layout, Order, Pos2, Rect, RichText, Rounding, Sense, Ui, UiBuilder, Vec2};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::Button;

use super::settings::setup_pages as pages;
use crate::state::{RewarpUiState};
use crate::ui::tr_ui;

struct Step {
    /// Short name on the progress line.
    name: &'static str,
    title: &'static str,
    hint: &'static str,
    body: fn(&mut Ui, &mut RewarpUiState, f64),
}

const STEPS: [Step; 6] = [
    Step {
        name: "Quality",
        title: "How should your clips look?",
        hint: "Pick one. You can change it any time.",
        body: pages::quality,
    },
    Step {
        name: "Clips",
        title: "How much should a clip keep?",
        hint: "One key saves what just happened.",
        body: pages::clips,
    },
    Step {
        name: "Audio",
        title: "Choose your audio sources",
        hint: "Your microphone gets its own track, so you can mute it later.",
        body: pages::audio,
    },
    Step {
        name: "Screenshots",
        title: "Screenshots too?",
        hint: "Rewarp can take over from the snipping tool of Windows.",
        body: pages::screenshots,
    },
    Step {
        name: "Storage",
        title: "Where should clips go?",
        hint: "Choose a drive with room to spare.",
        body: pages::storage,
    },
    Step {
        name: "Ready",
        title: "Ready to play",
        hint: "Rewarp runs quietly in the background while you play.",
        body: pages::finish,
    },
];

/// Widest the pages get, and the height the block is centred for.
const COLUMN: Vec2 = Vec2::new(760.0, 620.0);

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
    let step = state.first_run.step.min(STEPS.len() - 1);
    let screen = ctx.screen_rect();

    // One solid layer over the whole app. It sits below the menu layer, so
    // dropdowns open on top of it. It also covers the title bar, so it moves
    // the window when dragged and has its own window buttons.
    egui::Area::new(Id::new("clean_setup"))
        .order(Order::Middle)
        .fixed_pos(screen.left_top())
        .constrain(false)
        .show(ctx, |ui| {
            let bg = ui.allocate_rect(screen, Sense::click_and_drag());
            ui.painter().rect_filled(screen, Rounding::ZERO, color::BG);
            if bg.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            top_corners(ui, ctx, screen, state, now_secs);

            let avail = screen.shrink2(Vec2::new(space::XXL, 0.0));
            let h = COLUMN.y.min(avail.height() - 72.0);
            let top = (avail.center().y - h * 0.5).max(avail.top() + 54.0);
            let w = COLUMN.x.min(avail.width());
            let col = Rect::from_min_size(Pos2::new(avail.center().x - w * 0.5, top), Vec2::new(w, h));
            let mut page = ui.new_child(UiBuilder::new().max_rect(col).layout(Layout::top_down(Align::Min)));
            page.spacing_mut().item_spacing = Vec2::ZERO;
            progress(&mut page, state, step);
            page.add_space(space::XXL);
            let s = &STEPS[step];
            page.vertical_centered(|ui| {
                ui.label(RichText::new(tr_ui(s.title)).font(text::heading()).color(color::TEXT));
                ui.add_space(space::XS + 2.0);
                ui.label(RichText::new(tr_ui(s.hint)).font(text::body()).color(color::TEXT_MUTED));
            });
            page.add_space(space::XL);
            page.push_id(step, |ui| (s.body)(ui, state, now_secs));

            let foot = Rect::from_min_max(Pos2::new(col.left(), col.bottom() - 36.0), col.max);
            let mut foot = ui.new_child(UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)));
            footer(&mut foot, state, step, now_secs);
        });
}

/// Language on the left, window buttons on the right.
fn top_corners(ui: &mut Ui, ctx: &egui::Context, screen: Rect, state: &mut RewarpUiState, now_secs: f64) {
    let bar = Rect::from_min_size(screen.min, Vec2::new(screen.width(), 48.0)).shrink2(Vec2::new(space::SM, 0.0));
    let mut left = ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = space::SM;
    left.add_space(space::SM);
    left.label(RichText::new(tr_ui("Language")).font(text::body()).color(color::TEXT_MUTED));
    super::settings::language_dropdown(&mut left, "setup_language", 130.0, state, now_secs);
    let mut right = ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
    right.spacing_mut().item_spacing.x = 2.0;
    for (icon, cmd) in [
        (crate::ui::WindowButton::Close, egui::ViewportCommand::Close),
        (crate::ui::WindowButton::Minimize, egui::ViewportCommand::Minimized(true)),
    ] {
        if crate::ui::window_ctrl_button(&mut right, icon).clicked() {
            ctx.send_viewport_cmd(cmd);
        }
    }
}

/// One bar per step, lit up to the current one, names underneath. Steps
/// already seen can be clicked to go back.
fn progress(ui: &mut Ui, state: &mut RewarpUiState, step: usize) {
    let gap = space::SM;
    let n = STEPS.len() as f32;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let w = (row.width() - gap * (n - 1.0)) / n;
    for (i, s) in STEPS.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(row.left() + i as f32 * (w + gap), row.top()), Vec2::new(w, row.height()));
        let resp = ui.interact(r, Id::new(("clean_setup_step", i)), Sense::click());
        let back = i < step;
        let bar = Rect::from_min_size(r.min, Vec2::new(w, 4.0));
        ui.painter().rect_filled(bar, Rounding::same(2.0), if i <= step { color::ACCENT_DEFAULT } else { color::RAISED });
        let fg = if i == step || (back && resp.hovered()) {
            color::TEXT
        } else if back {
            color::TEXT_MUTED
        } else {
            color::TEXT_DIM
        };
        ui.painter().text(Pos2::new(r.center().x, r.bottom()), Align2::CENTER_BOTTOM, tr_ui(s.name), text::label(), fg);
        if back && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            go_to(state, i);
        }
    }
}

fn footer(ui: &mut Ui, state: &mut RewarpUiState, step: usize, now_secs: f64) {
    ui.spacing_mut().item_spacing.x = space::SM;
    let last = step + 1 == STEPS.len();
    if ui.add(Button::primary(tr_ui(if last { "Start using Rewarp" } else { "Continue" }))).clicked() {
        if last {
            finish(state, now_secs);
        } else {
            go_to(state, step + 1);
        }
    }
    if step > 0 && ui.add(Button::secondary(tr_ui("Back"))).clicked() {
        go_to(state, step - 1);
    }
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if !last && ui.add(Button::ghost(tr_ui("Skip setup"))).clicked() {
            finish(state, now_secs);
        }
    });
}

fn go_to(state: &mut RewarpUiState, step: usize) {
    state.settings.rebind = None;
    state.clean.mic_test = None;
    state.first_run.step = step;
}

fn finish(state: &mut RewarpUiState, now_secs: f64) {
    go_to(state, 0);
    state.first_run.again = false;
    state.snapshot.config.app.welcomed = true;
    state.push_config_update(now_secs);
}
