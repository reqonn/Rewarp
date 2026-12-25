use eframe::egui::{self, epaint::Shadow, vec2, Color32, Rounding, Stroke, Theme, Visuals};
use rewarp::ui_kit::theme::{color, radius};

/// The look of everything egui draws by itself. Set once when the app starts.
pub fn install_style(ctx: &egui::Context) {
    // Whatever Windows is set to: there is only a dark look.
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.visuals = visuals();
        style.spacing.tooltip_width = 280.0;
        style.interaction.tooltip_delay = 0.35;
    });
}

/// The shadow under things that float above the app.
pub fn float_shadow(blur: f32) -> Shadow {
    Shadow { offset: vec2(0.0, 6.0), blur, spread: 0.0, color: Color32::from_black_alpha(130) }
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.panel_fill = Color32::from_rgb(12, 12, 14);
    v.extreme_bg_color = Color32::from_rgb(18, 18, 21);
    v.window_rounding = Rounding::same(16.0);
    v.menu_rounding = Rounding::same(14.0);
    // Tooltips take their back, line and shadow from these three.
    v.window_fill = color::POPOVER;
    v.window_stroke = Stroke::NONE;
    v.popup_shadow = float_shadow(16.0);
    v.text_cursor.stroke = Stroke::new(1.0_f32, color::TEXT);

    let grey = Color32::from_rgb;
    let w = &mut v.widgets;
    for (widget, fill, line) in [
        (&mut w.noninteractive, grey(24, 24, 28), grey(44, 44, 50)),
        (&mut w.inactive, grey(30, 30, 34), grey(50, 50, 56)),
        (&mut w.hovered, grey(40, 40, 46), grey(72, 72, 80)),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, line);
    }
    w.noninteractive.rounding = Rounding::same(radius::LG);
    w.noninteractive.fg_stroke.color = color::TEXT;
    for widget in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        widget.rounding = Rounding::same(10.0);
    }
    v
}
