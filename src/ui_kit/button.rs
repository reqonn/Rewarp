//! The one button used everywhere.

use egui::{
    Color32, CursorIcon, Response, Rounding, Sense, Ui, Vec2, Widget, WidgetInfo, WidgetType,
};

use super::icons;
use super::theme::{color, grey_button, radius, size, space, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// In the accent colour, for saving your work. At most one on screen.
    Accent,
    /// The main action on a screen or dialog. White, at most one per view.
    Primary,
    /// Other actions.
    Secondary,
    /// Cancel and other ways out. Looks like [`Self::Secondary`]: every
    /// button has a visible fill, never bare text.
    Ghost,
    /// Delete, Discard and other actions that lose data.
    Danger,
}

impl ButtonKind {
    fn colors(self, hovered: bool, grey: (Color32, Color32)) -> (Color32, Color32) {
        match (self, hovered) {
            (Self::Primary, false) => (color::PRIMARY, color::ON_PRIMARY),
            (Self::Primary, true) => (color::PRIMARY_HOVER, color::ON_PRIMARY),
            (Self::Accent, false) => (color::accent(), color::on_accent()),
            (Self::Accent, true) => (color::accent_hover(), color::on_accent()),
            (Self::Secondary | Self::Ghost, false) => (grey.0, color::TEXT),
            (Self::Secondary | Self::Ghost, true) => (grey.1, color::TEXT),
            (Self::Danger, false) => (color::DANGER_BG, color::DANGER),
            (Self::Danger, true) => (color::DANGER_BG_HOVER, color::DANGER),
        }
    }
}

#[must_use = "add the button with `ui.add(...)`"]
pub struct Button<'a> {
    label: &'a str,
    kind: ButtonKind,
    icon: Option<&'static str>,
    full_width: bool,
    small: bool,
    enabled: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: ButtonKind) -> Self {
        Self { label, kind, icon: None, full_width: false, small: false, enabled: true }
    }
    pub fn primary(label: &'a str) -> Self {
        Self::new(label, ButtonKind::Primary)
    }
    /// In the accent colour: the one button that saves your work.
    pub fn accent(label: &'a str) -> Self {
        Self::new(label, ButtonKind::Accent)
    }
    pub fn secondary(label: &'a str) -> Self {
        Self::new(label, ButtonKind::Secondary)
    }
    pub fn ghost(label: &'a str) -> Self {
        Self::new(label, ButtonKind::Ghost)
    }
    pub fn danger(label: &'a str) -> Self {
        Self::new(label, ButtonKind::Danger)
    }
    /// Leading icon, from [`icons`].
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
    /// Stretch to the available width (used for stacked dialog actions).
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }
    /// Greyed out and not clickable when false.
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// 28 pt tall instead of 34 pt, for toolbars and dense rows.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
}

impl Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let font = text::label();
        let galley = ui
            .painter()
            .layout_no_wrap(self.label.to_owned(), font, Color32::PLACEHOLDER);
        let icon_gap = if self.label.is_empty() { 0.0 } else { space::SM };
        let icon_w = if self.icon.is_some() { size::ICON - 2.0 + icon_gap } else { 0.0 };
        let pad_x = if self.small || self.label.is_empty() { space::MD } else { space::LG };
        let height = if self.small { size::BUTTON_H_SMALL } else { size::BUTTON_H };
        let content_w = icon_w + galley.size().x;
        let width = if self.full_width {
            ui.available_width().max(content_w + pad_x * 2.0)
        } else {
            content_w + pad_x * 2.0
        };

        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), if self.enabled { Sense::click() } else { Sense::hover() });
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, self.enabled, self.label));

        if ui.is_rect_visible(rect) {
            let grey = grey_button(ui);
            let (fill, fg) = if self.enabled {
                self.kind.colors(response.hovered(), grey)
            } else {
                (grey.0, color::TEXT_DIM)
            };
            let painter = ui.painter();
            painter.rect_filled(rect, Rounding::same(radius::MD), fill);
            let mut x = rect.center().x - content_w / 2.0;
            if let Some(icon) = self.icon {
                let c = egui::pos2(x + (size::ICON - 2.0) / 2.0, rect.center().y);
                icons::paint(painter, c, icon, size::ICON - 2.0, fg);
                x += icon_w;
            }
            painter.galley(
                egui::pos2(x, rect.center().y - galley.size().y / 2.0),
                galley,
                fg,
            );
            if response.has_focus() {
                painter.rect_stroke(
                    rect.expand(2.0),
                    Rounding::same(radius::MD + 2.0),
                    egui::Stroke::new(1.5_f32, color::TEXT_MUTED),
                );
            }
        }
        if self.enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
    }
}

/// Lays out a row of buttons right-aligned, in reading order (`buttons[0]`
/// is leftmost). Returns the index of the clicked button.
pub fn right_aligned_row(ui: &mut Ui, buttons: Vec<Button<'_>>) -> Option<usize> {
    let mut clicked = None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let n = buttons.len();
        for (i, b) in buttons.into_iter().rev().enumerate() {
            if ui.add(b).clicked() {
                clicked = Some(n - 1 - i);
            }
        }
    });
    clicked
}

/// Words that do something, inside a sentence: white, underlined under the
/// pointer. For actions that would look heavy as a button.
pub fn link(ui: &mut Ui, words: &str, font: egui::FontId) -> Response {
    let id = ui.next_auto_id();
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let mut text = egui::RichText::new(words).font(font).color(if hovered { color::TEXT_BRIGHT } else { color::TEXT });
    if hovered {
        text = text.underline();
    }
    ui.add(egui::Label::new(text).sense(egui::Sense::click())).on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a see-through colour looks like on `under`.
    fn on(top: Color32, under: Color32) -> i32 {
        i32::from(top.g()) + i32::from(under.g()) * (255 - i32::from(top.a())) / 255
    }

    #[test]
    fn hovering_makes_lighter_everywhere() {
        let greys = [(color::raised(), color::hover()), (color::grey_button(), color::grey_button_hover())];
        for under in [color::side(), color::bg(), color::surface(), color::menu(), color::popover()] {
            for grey in greys {
                for kind in [ButtonKind::Secondary, ButtonKind::Ghost] {
                    let (rest, hover) = (kind.colors(false, grey).0, kind.colors(true, grey).0);
                    assert!(on(hover, under) >= on(rest, under) + 8, "{kind:?} on {under:?}");
                }
            }
        }
        assert!(color::grey_button().g() >= color::popover().g() + 8);
    }
}
