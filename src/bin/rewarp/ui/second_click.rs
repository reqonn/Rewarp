//! The second click of a double-click. The first one has already opened a clip
//! or a folder, or closed a menu, so the second one would hit whatever is under
//! the pointer now: stop the clip, make a folder in the folder, delete the next
//! clip. It only counts where the first one did.

use egui::{Context, Event, Id, LayerId, PointerButton, Pos2, RawInput};

/// With the first click, about as long as Windows waits.
const TIME: f64 = 0.4;
/// A hand that clicks twice moves a little.
const NEAR: f32 = 8.0;

/// What the first click did, as far as it is not seen from the layers.
#[derive(Clone, Copy)]
enum Did {
    Nothing,
    /// Another page is there. The button that was clicked may be too, as the
    /// arrow back is.
    NewPage(Option<Id>),
    /// Something that is not wanted twice.
    Once,
}

#[derive(Clone, Copy)]
struct First {
    at: Pos2,
    /// What was on top there.
    layer: Option<LayerId>,
    did: Did,
    up: bool,
    /// Counted from the frame after it: opening something may take a while.
    since: Option<f64>,
    /// The second press was left out, so letting go is too.
    left_out: bool,
}

impl First {
    fn is_gone(&self, ctx: &Context, pos: Pos2) -> bool {
        let there = |id| ctx.viewport(|v| v.prev_pass.widgets.get(id).is_some_and(|it| it.rect.contains(pos)));
        ctx.layer_id_at(pos) != self.layer
            || match self.did {
                Did::Nothing => false,
                Did::NewPage(clicked) => !clicked.is_some_and(there),
                Did::Once => true,
            }
    }
}

fn key() -> Id {
    Id::new("second_click")
}

/// The page is another one than before this frame.
pub(super) fn new_page(ctx: &Context) {
    did(ctx, Did::NewPage(ctx.interaction_snapshot(|now| now.clicked)));
}

/// For a button that a double-click must not press twice. It adds something, or
/// takes something away and the next one is in its place.
pub(super) fn once(ctx: &Context) {
    did(ctx, Did::Once);
}

fn did(ctx: &Context, what: Did) {
    ctx.data_mut(|d| {
        if let Some(mut first) = d.get_temp::<First>(key()).filter(|first| first.since.is_none()) {
            first.did = what;
            d.insert_temp(key(), first);
        }
    });
}

/// Takes a second click that was meant for something else out of what came in.
pub fn leave_out(ctx: &Context, raw: &mut RawInput) {
    let now = raw.time.unwrap_or_else(|| ctx.input(|i| i.time));
    let mut first = ctx.data(|d| d.get_temp::<First>(key()));
    if let Some(it) = first.as_mut().filter(|it| it.up) {
        it.since.get_or_insert(now);
    }
    raw.events.retain(|event| {
        let Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } = *event else { return true };
        if !pressed {
            let Some(it) = &mut first else { return true };
            it.up = true;
            return !std::mem::take(&mut it.left_out);
        }
        let soon = |it: &&mut First| it.since.is_none_or(|t| now - t < TIME) && it.at.distance(pos) < NEAR;
        if let Some(it) = first.as_mut().filter(soon).filter(|it| it.is_gone(ctx, pos)) {
            it.left_out = true;
            return false;
        }
        let layer = ctx.layer_id_at(pos);
        first = Some(First { at: pos, layer, did: Did::Nothing, up: false, since: None, left_out: false });
        true
    });
    if let Some(first) = first {
        ctx.data_mut(|d| d.insert_temp(key(), first));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Area, Rect, Sense, Vec2};
    use rewarp::ui_kit::place;

    #[derive(Clone, Copy, Default, PartialEq)]
    enum Opens {
        #[default]
        Page,
        /// A page that has the same button.
        PageWithIt,
        /// Something over the page.
        Above,
        /// Nothing, but it counts once.
        Nothing,
    }

    #[derive(Default)]
    struct Window {
        ctx: Context,
        time: f64,
        opens: Opens,
        opened: u32,
        /// Clicks on what was opened.
        inside: u32,
    }

    impl Window {
        fn new(opens: Opens) -> Self {
            let mut window = Self { opens, ..Default::default() };
            window.frame(0.0, vec![]);
            window.frame(1.0, vec![Event::PointerMoved(Pos2::new(50.0, 50.0))]);
            window
        }

        fn frame(&mut self, after: f64, events: Vec<Event>) {
            self.time += after;
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0)));
            let mut raw = RawInput { time: Some(self.time), events, screen_rect, ..Default::default() };
            leave_out(&self.ctx, &mut raw);
            let ctx = self.ctx.clone();
            let _ = ctx.run(raw, |ctx| self.draw(ctx));
        }

        fn draw(&mut self, ctx: &Context) {
            let open = self.opened > 0;
            egui::CentralPanel::default().show(ctx, |ui| {
                let hit = |name: &str| place::clickable(ui, ui.max_rect(), name).clicked();
                if open && self.opens == Opens::Page {
                    self.inside += hit("inside") as u32;
                } else if hit("button") {
                    self.opened += 1;
                    match self.opens {
                        Opens::Page | Opens::PageWithIt => new_page(ctx),
                        Opens::Nothing => once(ctx),
                        Opens::Above => {}
                    }
                }
            });
            if open && self.opens == Opens::Above {
                Area::new(Id::new("above")).fixed_pos(Pos2::ZERO).show(ctx, |ui| {
                    self.inside += ui.allocate_response(Vec2::splat(400.0), Sense::click()).clicked() as u32;
                });
            }
        }

        fn click(&mut self, after: f64, x: f32) {
            let pos = Pos2::new(x, 50.0);
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(after, vec![Event::PointerMoved(pos), button(true)]);
            self.frame(0.05, vec![button(false)]);
            // egui measures a new layer first, and shows it a frame later.
            self.frame(0.01, vec![]);
            self.frame(0.01, vec![]);
        }

        fn clicks(&mut self, clicks: &[(f64, f32)]) -> (u32, u32) {
            for (after, x) in clicks {
                self.click(*after, *x);
            }
            (self.opened, self.inside)
        }
    }

    #[test]
    fn a_double_click_opens_and_does_nothing_more() {
        for opens in [Opens::Page, Opens::Above, Opens::Nothing] {
            let mut window = Window::new(opens);
            assert_eq!(window.clicks(&[(1.0, 50.0), (0.1, 52.0)]), (1, 0));
            assert!(!window.ctx.input(|i| i.pointer.any_down()));
            let (opened, inside) = window.clicks(&[(0.6, 52.0)]);
            assert_eq!(opened + inside, 2, "the next click counts again");
        }
    }

    #[test]
    fn a_later_click_and_one_elsewhere_count() {
        for second in [(0.6, 50.0), (0.1, 90.0)] {
            assert_eq!(Window::new(Opens::Page).clicks(&[(1.0, 50.0), second]), (1, 1));
            assert_eq!(Window::new(Opens::Above).clicks(&[(1.0, 50.0), second]), (1, 1));
        }
    }

    #[test]
    fn a_button_that_stays_takes_every_click() {
        assert_eq!(Window::new(Opens::PageWithIt).clicks(&[(0.1, 50.0); 5]), (5, 0));
    }

    #[test]
    fn opening_may_take_long() {
        for opens in [Opens::Page, Opens::Above] {
            let mut window = Window::new(opens);
            window.click(1.0, 50.0);
            let (pos, all) = (Pos2::new(50.0, 50.0), Default::default());
            // Everything came in while the page was being built.
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: all };
            window.frame(0.0, vec![button(true), button(false)]);
            assert_eq!((window.opened, window.inside), (1, 0));
        }
    }

    #[test]
    fn letting_go_out_of_sight_does_not_eat_the_next_click() {
        let mut window = Window::new(Opens::Page);
        window.click(1.0, 50.0);
        let press = Event::PointerButton { pos: Pos2::new(50.0, 50.0), button: PointerButton::Primary, pressed: true, modifiers: Default::default() };
        window.frame(0.1, vec![press]);
        assert_eq!(window.clicks(&[(3.0, 50.0)]), (1, 1));
    }
}
