//! Where things go, and what a click next to them does: the few steps nearly
//! every screen begins with.

use std::hash::Hash;

use egui::{
    Align, CentralPanel, Context, Frame, Id, InnerResponse, Key, LayerId, Layout, Order, Painter, Pos2, Rect, Response,
    Sense, Ui, Vec2,
};

use super::theme::color;

/// All of a picture, for painting it uncut.
pub const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

/// A line that begins at its right end.
pub fn from_right() -> Layout {
    Layout::right_to_left(Align::Center)
}

/// Puts things at the right end of the line, the first one outermost.
pub fn at_right<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.with_layout(from_right(), add)
}

/// Room for something painted by hand, from the left edge to the right one.
pub fn strip(ui: &mut Ui, height: f32) -> Rect {
    strip_for(ui, height, Sense::hover()).0
}

/// [`strip`] that can be clicked or dragged.
pub fn strip_for(ui: &mut Ui, height: f32, sense: Sense) -> (Rect, Response) {
    let size = Vec2::new(ui.available_width(), height);
    ui.allocate_exact_size(size, sense)
}

/// Room for an icon or a small picture.
pub fn square(ui: &mut Ui, side: f32) -> Rect {
    ui.allocate_exact_size(Vec2::splat(side), Sense::hover()).0
}

/// A place that can be clicked, whatever is painted there.
pub fn clickable(ui: &Ui, place: Rect, id: impl Hash) -> Response {
    ui.interact(place, Id::new(id), Sense::click())
}

/// For painting above everything else: what hangs at the pointer, or is carried
/// by it.
pub fn over_all(ctx: &Context, id: impl Hash) -> Painter {
    ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new(id)))
}

/// What the bars leave of the window, filled up to its edges.
pub fn rest_of_window<R>(ctx: &Context, add: impl FnOnce(&mut Ui) -> R) -> R {
    let plain = Frame::none().fill(color::side());
    CentralPanel::default().frame(plain).show(ctx, add).inner
}

/// Whether the window fills the screen down to the taskbar.
pub fn is_maximized(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().maximized == Some(true))
}

/// Makes a card as wide as its place, however little is in it.
pub fn fill_width(ui: &mut Ui) {
    let all = ui.available_width();
    ui.set_width(all);
}

/// A click that hit none of these, which closes what is open there.
pub fn clicked_beside(ctx: &Context, parts: &[Rect]) -> bool {
    let at = ctx.input(|i| i.pointer.any_click().then(|| i.pointer.interact_pos()).flatten());
    at.is_some_and(|at| !parts.iter().any(|part| part.contains(at)))
}

/// Whether typing in this field is over, and if so whether to keep the words:
/// Enter and a click elsewhere keep them, Esc does not.
pub fn typing_over(field: &Response) -> Option<bool> {
    let (enter, esc) = field.ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    (enter || esc || field.lost_focus() || field.clicked_elsewhere()).then_some(!esc)
}

/// Enter was pressed in this field.
pub fn entered(field: &Response) -> bool {
    field.lost_focus() && field.ctx.input(|i| i.key_pressed(Key::Enter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput};

    /// One frame with a field that has the focus, and what came of `events`.
    fn after(events: Vec<Event>) -> (Option<bool>, bool, bool) {
        let ctx = Context::default();
        let mut words = String::from("Ace");
        let mut told = (None, false, false);
        for events in [Vec::new(), Vec::new(), events] {
            let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = ui.text_edit_singleline(&mut words);
                    told = (typing_over(&field), entered(&field), clicked_beside(ctx, &[field.rect]));
                    if !field.lost_focus() {
                        field.request_focus();
                    }
                });
            });
        }
        told
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    fn click(at: Pos2) -> Vec<Event> {
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        vec![Event::PointerMoved(at), press(true), press(false)]
    }

    #[test]
    fn enter_and_a_click_elsewhere_keep_what_was_typed() {
        assert_eq!(after(Vec::new()), (None, false, false));
        assert_eq!(after(key(Key::Enter)), (Some(true), true, false));
        assert_eq!(after(key(Key::Escape)), (Some(false), false, false));
        assert_eq!(after(click(Pos2::new(400.0, 300.0))), (Some(true), false, true));
        assert_eq!(after(click(Pos2::new(20.0, 16.0))), (None, false, false));
    }

    #[test]
    fn a_strip_and_a_card_are_as_wide_as_their_place() {
        let ctx = Context::default();
        let _ = ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let wide = ui.available_width();
                assert_eq!(strip(ui, 22.0).size(), Vec2::new(wide, 22.0));
                assert_eq!(square(ui, 20.0).size(), Vec2::splat(20.0));
                let card = ui.vertical(fill_width).response.rect;
                assert_eq!(card.width(), wide);
                let last = at_right(ui, |ui| square(ui, 10.0)).inner;
                assert_eq!(last.right(), card.right());
            });
        });
    }
}
