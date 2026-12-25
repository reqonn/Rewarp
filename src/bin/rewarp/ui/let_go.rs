//! A mouse button that was let go over another window, as over the screenshot
//! bar, is never reported to this one. Whatever was dragged would stick to the
//! pointer. So this looks whether the button is really still down.

use egui::{Context, Event, PointerButton, RawInput};

/// The real message may only be a moment late.
const WAIT: f64 = 0.12;

#[derive(Default)]
pub struct LetGo {
    since: Option<f64>,
}

impl LetGo {
    pub fn look(&mut self, ctx: &Context, raw: &mut RawInput) {
        self.compare(ctx, raw, rewarp::win_ffi::mouse_is_down);
    }

    fn compare(&mut self, ctx: &Context, raw: &mut RawInput, is_down: impl Fn() -> bool) {
        const BUTTONS: [PointerButton; 3] = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle];
        let (held, at, before) = ctx.input(|i| (BUTTONS.map(|b| i.pointer.button_down(b)), i.pointer.latest_pos(), i.time));
        // A finger or a pen is no button.
        let touched = ctx.input(|i| i.any_touches());
        if !held.contains(&true) || touched || is_down() {
            self.since = None;
            return;
        }
        let now = raw.time.unwrap_or(before);
        if now - *self.since.get_or_insert(now) < WAIT {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
            return;
        }
        self.since = None;
        let told = |b: PointerButton| raw.events.iter().any(|e| matches!(e, Event::PointerButton { button, pressed: false, .. } if *button == b));
        let missing: Vec<PointerButton> = BUTTONS.into_iter().zip(held).filter(|(b, held)| *held && !told(*b)).map(|(b, _)| b).collect();
        let pos = at.unwrap_or_default();
        raw.events.extend(missing.into_iter().map(|button| Event::PointerButton { pos, button, pressed: false, modifiers: raw.modifiers }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_let_go_elsewhere_is_let_go_here() {
        let (ctx, mut look) = (Context::default(), LetGo::default());
        let mut frame = |at: f64, events: Vec<Event>, really: bool| {
            let mut raw = RawInput { time: Some(at), events, ..Default::default() };
            look.compare(&ctx, &mut raw, || really);
            let _ = ctx.run(raw, |_| {});
            ctx.input(|i| i.pointer.primary_down())
        };
        let pos = egui::pos2(5.0, 5.0);
        let press = Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() };
        assert!(frame(0.0, vec![Event::PointerMoved(pos), press], true));
        assert!(frame(5.0, vec![], true), "held for long");
        assert!(frame(5.1, vec![], false), "the message may be on its way");
        assert!(frame(5.15, vec![], false));
        assert!(!frame(5.3, vec![], false));
        assert!(!frame(6.0, vec![], false));
    }
}
