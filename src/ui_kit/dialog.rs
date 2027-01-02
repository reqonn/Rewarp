//! The shared confirm dialog. Every "are you sure?" prompt uses this, so they
//! all have the same size, spacing, wording style and keyboard behaviour.
//!
//! Layout (chosen in the design review): title, message, then full-width
//! actions stacked with the main action on top.
//! Keyboard: Enter confirms, Esc cancels. Clicking the dimmed backdrop cancels.
//!
//! Wording rules: the title is a question saying what will happen
//! ("Discard your edits?"); button labels name the action ("Discard"),
//! never "OK" or "Yes".

use egui::{Align2, Context, Frame, Id, Key, Margin, Order, Rounding, Sense, Ui, Vec2};

use super::button::{Button, ButtonKind};
use super::theme::{color, on_popover, radius, size, space, text};

/// Call with the response of a window that is centred or grows upwards. egui
/// places those by the size they had a frame ago; when the size changed this
/// lays everything out again before anything is shown, so nothing flickers.
pub fn settle(window: &egui::Response) {
    let (ctx, key, size) = (&window.ctx, window.id.with("settled"), window.rect.size());
    let before = ctx.data_mut(|d| d.get_temp::<Vec2>(key));
    if before.is_none_or(|b| (b - size).length() > 0.5) {
        ctx.data_mut(|d| d.insert_temp(key, size));
        ctx.request_discard("window size");
        // What is under a mouse that does not move is found out a frame later.
        ctx.request_repaint();
    }
}

/// A centred dialog card over a dimmed backdrop. Every modal window uses this
/// so they share one look. Returns what `add` returned, plus `true` when the
/// user dismissed it (Esc or a click on the backdrop) this frame.
pub fn modal<R>(ctx: &Context, id: Id, width: f32, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let screen = ctx.screen_rect();
    let mut dismissed = false;
    egui::Area::new(id.with("scrim"))
        .order(Order::Foreground)
        .fixed_pos(screen.left_top())
        .show(ctx, |ui| {
            let r = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(screen, Rounding::ZERO, color::SCRIM);
            dismissed = r.clicked();
        });
    let area = egui::Area::new(id)
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            Frame::none()
                .fill(color::popover())
                .rounding(Rounding::same(radius::LG))
                .inner_margin(Margin::same(space::XL))
                .shadow(egui::epaint::Shadow {
                    offset: Vec2::new(0.0, 14.0),
                    blur: 40.0,
                    spread: 0.0,
                    color: egui::Color32::from_black_alpha(150),
                })
                .show(ui, |ui| {
                    ui.set_width(width - space::XL * 2.0);
                    on_popover(ui);
                    add(ui)
                })
                .inner
        });
    settle(&area.response);
    let inner = area.inner;
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        dismissed = true;
    }
    (inner, dismissed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOutcome {
    /// Still open; nothing chosen this frame.
    Open,
    Confirmed,
    /// The second action, only in dialogs that have one.
    Other,
    Cancelled,
}

#[must_use = "call `.show(ctx)` and act on the outcome"]
pub struct ConfirmDialog<'a> {
    id: Id,
    title: &'a str,
    message: &'a str,
    confirm: &'a str,
    other: Option<&'a str>,
    cancel: &'a str,
    destructive: bool,
}

impl<'a> ConfirmDialog<'a> {
    pub fn new(id_source: impl std::hash::Hash, title: &'a str, message: &'a str) -> Self {
        Self {
            id: Id::new(id_source),
            title,
            message,
            confirm: "Confirm",
            other: None,
            cancel: "Cancel",
            destructive: false,
        }
    }
    /// Label of the main action.
    pub fn confirm(mut self, label: &'a str) -> Self {
        self.confirm = label;
        self
    }
    /// A second action that loses more: a Danger button below the main one.
    pub fn or_danger(mut self, label: &'a str) -> Self {
        self.other = Some(label);
        self
    }
    /// Label of the safe action.
    pub fn cancel(mut self, label: &'a str) -> Self {
        self.cancel = label;
        self
    }
    /// Main action loses data: shown as a Danger button.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    pub fn show(self, ctx: &Context) -> DialogOutcome {
        let mut outcome = DialogOutcome::Open;
        let ((), dismissed) = modal(ctx, self.id, size::DIALOG_W, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
            ui.label(egui::RichText::new(self.title).font(text::title()).color(color::TEXT));
            ui.add_space(space::XS + 2.0);
            ui.label(egui::RichText::new(self.message).font(text::body()).color(color::TEXT_MUTED));
            ui.add_space(space::XL);
            let kind = if self.destructive { ButtonKind::Danger } else { ButtonKind::Primary };
            if ui.add(Button::new(self.confirm, kind).full_width()).clicked() {
                outcome = DialogOutcome::Confirmed;
            }
            ui.add_space(space::SM);
            if let Some(other) = self.other {
                if ui.add(Button::new(other, ButtonKind::Danger).full_width()).clicked() {
                    outcome = DialogOutcome::Other;
                }
                ui.add_space(space::SM);
            }
            if ui.add(Button::secondary(self.cancel).full_width()).clicked() {
                outcome = DialogOutcome::Cancelled;
            }
        });
        if outcome == DialogOutcome::Open {
            if dismissed {
                outcome = DialogOutcome::Cancelled;
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                outcome = DialogOutcome::Confirmed;
            }
        }
        outcome
    }
}
