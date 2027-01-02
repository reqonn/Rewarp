use eframe::egui::{self, epaint::Shadow, style::ScrollStyle, vec2, Color32, Rounding, Stroke, Theme, Visuals};
use rewarp::config::AppSettings;
use rewarp::ui_kit::theme::{color, radius};

/// Takes the theme and the accent color that are set. Costs nothing while they
/// stay the same.
pub fn follow_theme(ctx: &egui::Context, app: &AppSettings) {
    if color::follow(app) {
        install_style(ctx);
        ctx.request_repaint();
    }
}

/// The look of everything egui draws by itself. Set when the app starts, and
/// again with every other theme.
pub fn install_style(ctx: &egui::Context) {
    // Whatever Windows is set to: there is no light look.
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.visuals = visuals();
        style.spacing.scroll = scroll_bars();
        style.spacing.tooltip_width = 280.0;
        style.interaction.tooltip_delay = 0.35;
    });
}

/// The shadow under things that float above the app.
pub fn float_shadow(blur: f32) -> Shadow {
    Shadow { offset: vec2(0.0, 6.0), blur, spread: 0.0, color: Color32::from_black_alpha(130) }
}

/// Thin and always faintly visible. Under the pointer they widen a little, in
/// grey (never white), inside their own strip on the right, so they never cover
/// the content.
fn scroll_bars() -> ScrollStyle {
    ScrollStyle {
        bar_width: 8.0,
        floating_width: 4.0,
        floating_allocated_width: 12.0,
        bar_inner_margin: 2.0,
        bar_outer_margin: 2.0,
        handle_min_length: 40.0,
        foreground_color: false,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.3,
        dormant_handle_opacity: 0.7,
        active_handle_opacity: 0.9,
        interact_handle_opacity: 1.0,
        ..ScrollStyle::floating()
    }
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.panel_fill = color::bg();
    // Behind the handle of a scroll bar.
    v.extreme_bg_color = color::raised();
    v.window_rounding = Rounding::same(16.0);
    v.menu_rounding = Rounding::same(14.0);
    // Tooltips take their back, line and shadow from these three.
    v.window_fill = color::popover();
    v.window_stroke = Stroke::NONE;
    v.popup_shadow = float_shadow(16.0);
    v.text_cursor.stroke = Stroke::new(1.0_f32, color::TEXT);

    let w = &mut v.widgets;
    for (widget, fill, line) in [
        (&mut w.noninteractive, color::surface(), color::line()),
        (&mut w.inactive, color::raised(), color::menu_divider()),
        (&mut w.hovered, color::hover(), color::card_edge_hover()),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, line);
    }
    // The handles of scroll bars.
    w.inactive.bg_fill = color::handle();
    w.hovered.bg_fill = color::handle_hover();
    w.active.bg_fill = color::handle_held();
    w.noninteractive.rounding = Rounding::same(radius::LG);
    w.noninteractive.fg_stroke.color = color::TEXT;
    for widget in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        widget.rounding = Rounding::same(10.0);
    }
    v
}
