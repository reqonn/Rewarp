//! What is being marked: an area drawn with the mouse, or the window under it.

use rewarp::config::DYNAMIC_DRAG_PX_RANGE;
use windows::Win32::Foundation::{POINT, RECT};

/// Less than this is a click with a shaky hand.
const DRAWN: i32 = 5;

/// What can be marked with the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Shape {
    Area,
    Window,
    Screen,
    Dynamic,
}

/// All numbers are pixels from the top left of the frozen picture.
pub(super) struct Choice {
    shape: Shape,
    whole: RECT,
    /// Windows from front to back, then the screens.
    windows: Vec<RECT>,
    screens: Vec<RECT>,
    pointer: POINT,
    pressed: Option<POINT>,
    drawing: bool,
    dynamic_drag_px: i32,
}

impl Choice {
    pub(super) fn new(whole: RECT, windows: &[RECT], screens: Vec<RECT>, pointer: POINT) -> Self {
        let windows = windows.iter().chain(&screens).filter_map(|w| overlap(*w, whole)).collect();
        Self { shape: Shape::Area, whole, windows, screens, pointer, pressed: None, drawing: false, dynamic_drag_px: DRAWN }
    }

    pub(super) fn dynamic_drag_px(mut self, pixels: u32) -> Self {
        self.dynamic_drag_px = pixels.clamp(*DYNAMIC_DRAG_PX_RANGE.start(), *DYNAMIC_DRAG_PX_RANGE.end()) as i32;
        self
    }

    pub(super) fn shape(&self) -> Shape {
        self.shape
    }

    pub(super) fn set_shape(&mut self, shape: Shape) {
        self.shape = shape;
        self.pressed = None;
        self.drawing = false;
    }

    pub(super) fn press(&mut self, at: POINT) {
        self.pointer = at;
        self.pressed = Some(at);
        self.drawing = false;
    }

    pub(super) fn point(&mut self, at: POINT) {
        self.pointer = at;
        if let Some(from) = self.pressed {
            let threshold = if self.shape == Shape::Dynamic { self.dynamic_drag_px } else { DRAWN };
            self.drawing |= matches!(self.shape, Shape::Area | Shape::Dynamic)
                && ((at.x - from.x).abs() >= threshold || (at.y - from.y).abs() >= threshold);
        }
    }

    /// The button is let go: what was chosen.
    pub(super) fn release(&mut self, at: POINT) -> Option<RECT> {
        self.pressed?;
        self.point(at);
        let chosen = self.marked();
        self.pressed = None;
        self.drawing = false;
        chosen
    }

    pub(super) fn is_drawing(&self) -> bool {
        self.drawing
    }

    pub(super) fn marked(&self) -> Option<RECT> {
        if let Some(from) = self.pressed.filter(|_| self.drawing) {
            let to = self.pointer;
            let drawn = RECT {
                left: from.x.min(to.x),
                top: from.y.min(to.y),
                // The pixel under the pointer belongs to it.
                right: from.x.max(to.x) + 1,
                bottom: from.y.max(to.y) + 1,
            };
            return overlap(drawn, self.whole);
        }
        match self.shape {
            Shape::Area => return None,
            Shape::Screen => return Some(self.screen()),
            Shape::Window | Shape::Dynamic => {}
        }
        self.windows.iter().copied().find(|w| holds(w, self.pointer))
    }

    pub(super) fn is_over(&self, area: &RECT) -> bool {
        holds(area, self.pointer)
    }

    /// The screen with the pointer on it.
    pub(super) fn screen(&self) -> RECT {
        self.screens.iter().copied().find(|s| holds(s, self.pointer)).unwrap_or(self.whole)
    }
}

fn holds(area: &RECT, at: POINT) -> bool {
    (area.left..area.right).contains(&at.x) && (area.top..area.bottom).contains(&at.y)
}

/// The part both have, if any.
pub(super) fn overlap(a: RECT, b: RECT) -> Option<RECT> {
    let both = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (both.left < both.right && both.top < both.bottom).then_some(both)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    const fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    const LEFT: RECT = rect(0, 0, 100, 100);
    const RIGHT: RECT = rect(100, 0, 300, 100);
    const FRONT: RECT = rect(-20, 10, 50, 60);
    const BACK: RECT = rect(30, 30, 90, 90);

    fn choice() -> Choice {
        Choice::new(rect(0, 0, 300, 100), &[FRONT, BACK], vec![LEFT, RIGHT], at(0, 0))
    }

    #[test]
    fn dynamic_drag_respects_the_selected_distance() {
        let mut c = choice().dynamic_drag_px(12);
        c.set_shape(Shape::Dynamic);
        c.press(at(40, 40));
        c.point(at(50, 40));
        assert!(!c.is_drawing());
        c.point(at(52, 40));
        assert!(c.is_drawing());
    }

    #[test]
    fn a_click_takes_the_window_in_front_or_the_screen() {
        let mut c = choice();
        assert_eq!(c.marked(), None, "nothing before something is drawn");
        c.set_shape(Shape::Window);
        // Only what can be seen of a window counts.
        for (point, want) in [(at(40, 40), rect(0, 10, 50, 60)), (at(80, 80), BACK), (at(95, 5), LEFT), (at(200, 50), RIGHT)] {
            c.point(point);
            assert_eq!(c.marked(), Some(want));
            c.press(point);
            assert_eq!(c.release(at(point.x + 2, point.y + 2)), Some(want));
        }
    }

    #[test]
    fn an_area_can_be_drawn_in_any_direction() {
        let mut c = choice();
        for (from, to) in [(at(10, 10), at(59, 39)), (at(59, 39), at(10, 10)), (at(10, 39), at(59, 10))] {
            c.press(from);
            c.point(to);
            assert!(c.is_drawing());
            assert_eq!(c.release(to), Some(rect(10, 10, 60, 40)));
            assert!(!c.is_drawing());
        }
    }

    #[test]
    fn it_ends_at_the_edge_of_the_picture() {
        let mut c = choice();
        c.press(at(280, 80));
        assert_eq!(c.release(at(900, 900)), Some(rect(280, 80, 300, 100)));
    }

    #[test]
    fn coming_back_to_the_start_still_draws() {
        let mut c = choice();
        c.press(at(10, 10));
        c.point(at(40, 40));
        assert_eq!(c.release(at(11, 11)), Some(rect(10, 10, 12, 12)));
    }

    #[test]
    fn a_click_draws_no_area() {
        let mut c = choice();
        c.press(at(40, 40));
        assert_eq!(c.release(at(41, 41)), None);
    }

    #[test]
    fn letting_go_without_a_press_is_nothing() {
        assert_eq!(choice().release(at(40, 40)), None);
    }

    #[test]
    fn the_screen_is_the_one_with_the_pointer() {
        let mut c = choice();
        assert_eq!(c.screen(), LEFT);
        c.point(at(100, 0));
        assert_eq!(c.screen(), RIGHT);
        // To be taken, it has to be clicked.
        c.set_shape(Shape::Screen);
        assert_eq!((c.marked(), c.release(at(150, 50))), (Some(RIGHT), None));
        c.press(at(40, 40));
        assert_eq!(c.release(at(40, 40)), Some(LEFT));
    }
}
