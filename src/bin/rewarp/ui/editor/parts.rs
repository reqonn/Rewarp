//! Small controls the editor's panels share.

use egui::{Align2, Color32, CursorIcon, Id, Rect, Response, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, space, text};

use crate::ui::pages::{settings_slider, widgets};
use crate::ui::tr_ui;

pub(super) fn heading(ui: &mut Ui, label: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, tr_ui(label), text::title(), color::TEXT);
    ui.add_space(space::SM);
}

/// Scrolls inside a card: the content keeps its margin, the bar sits at the
/// card's right edge.
pub(super) fn scroll(ui: &mut Ui, card: Rect, id: &str, add: impl FnOnce(&mut Ui)) {
    const PAD: f32 = space::MD;
    let area = Rect::from_min_max(card.min + Vec2::new(PAD, 0.0), card.max - Vec2::new(3.0, 0.0));
    let mut ui = super::child(ui, area);
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(&mut ui, |ui| {
        // Room for the bar beside it, whether it is there or not.
        ui.set_max_width(card.width() - PAD * 2.0 - 5.0);
        ui.add_space(PAD);
        add(ui);
        ui.add_space(PAD);
    });
}

/// Things that belong together: a lighter box with a small name on top.
pub(super) fn group(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::none().fill(color::SURFACE).rounding(Rounding::same(radius::MD)).inner_margin(egui::Margin::same(space::LG)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        if !label.is_empty() {
            heading(ui, label);
            ui.add_space(space::XS);
        }
        add(ui);
    });
    ui.add_space(space::MD);
}

/// A few values as buttons of their own; the one in use is white. `cols` next
/// to each other. The last two of them share a whole row, which leaves room for
/// longer words.
pub(super) fn pills<T: Copy + PartialEq>(ui: &mut Ui, salt: &str, options: &[(T, &str)], now: Option<T>, cols: usize) -> Option<T> {
    const H: f32 = 34.0;
    let mut out = None;
    for (n, row) in options.chunks(cols).enumerate() {
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::hover());
        let next = if row.len() == 2 { 2.0 } else { cols as f32 };
        let w = (line.width() - space::SM * (next - 1.0)) / next;
        for (i, (v, label)) in row.iter().enumerate() {
            let r = Rect::from_min_size(line.min + Vec2::new(i as f32 * (w + space::SM), 0.0), Vec2::new(w, H));
            let resp = ui.interact(r, Id::new(("editor_pill", salt, n * cols + i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let on = now == Some(*v);
            let (fill, fg) = if on { (color::PRIMARY, color::ON_PRIMARY) } else if resp.hovered() { (color::HOVER, color::TEXT) } else { (color::RAISED, color::TEXT) };
            ui.painter().rect_filled(r, Rounding::same(radius::SM), fill);
            let shown = widgets::fit(ui, tr_ui(label), text::label(), w - 8.0);
            ui.painter().text(r.center(), Align2::CENTER_CENTER, shown, text::label(), fg);
            if resp.clicked() && !on {
                out = Some(*v);
            }
        }
        ui.add_space(space::SM);
    }
    out
}

/// Label on the left, value on the right.
pub(super) fn caption(ui: &mut Ui, label: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, tr_ui(label), text::body(), color::TEXT_MUTED);
    ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, value, text::label(), color::TEXT);
}

/// Caption with a slider under it. True while the value changes.
pub(super) fn slider(ui: &mut Ui, label: &str, shown: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) -> bool {
    caption(ui, label, shown);
    let w = ui.available_width();
    let changed = settings_slider(ui, &format!("editor_{label}"), v, range, w);
    ui.add_space(space::MD);
    changed
}

/// Choice across the full width.
pub(super) fn choice<T: Copy + PartialEq>(ui: &mut Ui, salt: &str, options: &[(T, &str)], now: T) -> Option<T> {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
    let out = widgets::segmented_in(ui, r, salt, options, now);
    ui.add_space(space::MD);
    out
}

/// Icon button of the bars. Greyed out when it cannot do anything.
pub(super) fn tool(ui: &mut Ui, icon: &str, tip: &str, on: bool) -> Response {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
    tool_in(ui, r, icon, 17.0, tip, on)
}

/// Like [`tool`], for something that is on or off.
pub(super) fn switch(ui: &mut Ui, icon: &str, tip: &str, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    if on || resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(radius::MD), if on && !resp.hovered() { color::RAISED } else { color::HOVER });
    }
    icons::paint(ui.painter(), r.center(), icon, 17.0, if on { color::TEXT } else { color::TEXT_DIM });
    resp.on_hover_text(tr_ui(tip)).on_hover_cursor(CursorIcon::PointingHand)
}

/// Thin line between groups of tools.
pub(super) fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 20.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0_f32, color::LINE));
}

/// Small dark label, centred on `at`.
pub(super) fn bubble(ui: &Ui, at: egui::Pos2, label: &str) {
    let g = ui.painter().layout_no_wrap(label.to_owned(), text::caption(), color::TEXT_BRIGHT);
    let r = Rect::from_center_size(at, g.size() + Vec2::new(14.0, 6.0));
    ui.painter().rect_filled(r, Rounding::same(radius::SM), Color32::from_black_alpha(190));
    ui.painter().galley(r.min + Vec2::new(7.0, 3.0), g, color::TEXT_BRIGHT);
}

pub(super) fn tool_in(ui: &mut Ui, r: Rect, icon: &str, size: f32, tip: &str, on: bool) -> Response {
    let resp = ui.interact(r, ui.id().with(tip), if on { Sense::click() } else { Sense::hover() });
    if on && resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(radius::MD), color::HOVER);
    }
    let fg = match (on, resp.hovered()) {
        (false, _) => color::TEXT_DIM.gamma_multiply(0.6),
        (true, true) => color::TEXT,
        (true, false) => color::TEXT_MUTED,
    };
    icons::paint(ui.painter(), r.center(), icon, size, fg);
    let resp = resp.on_hover_text(tr_ui(tip));
    if on { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

/// A card to click: filled, lighter under the pointer and when on.
pub(super) fn card(ui: &mut Ui, id: Id, r: Rect, on: bool) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    ui.painter().rect_filled(r, Rounding::same(radius::MD), if on { color::GREY_BUTTON } else if resp.hovered() { color::HOVER } else { color::SURFACE });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Round colour sample.
pub(super) fn swatch(ui: &mut Ui, salt: usize, c: [u8; 3], on: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let resp = ui.interact(r, Id::new(("editor_swatch", salt)), Sense::click());
    let p = ui.painter();
    let size = if resp.hovered() { 9.5 } else { 8.5 };
    // The ring keeps black visible on the dark panel.
    p.circle(r.center(), size, Color32::from_rgb(c[0], c[1], c[2]), Stroke::new(1.0_f32, color::CARD_EDGE_HOVER));
    if on {
        p.circle_stroke(r.center(), 12.0, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
