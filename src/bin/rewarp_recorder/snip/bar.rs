//! The bar at the top while the screen stands still: photo or video, what to
//! take, and a way out. Signs only; the one under the pointer gets its name.

use rewarp::canvas::{Canvas, Font, Rgb};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{DT_CENTER, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};

use super::choice::Shape;

const BACK: Rgb = [30, 30, 33];
const LIT: Rgb = [48, 48, 53];
const CHOSEN: Rgb = [66, 66, 73];
const LINE: Rgb = [56, 56, 62];
const TEXT: Rgb = [236, 236, 239];
const MUTED: Rgb = [168, 168, 176];

/// In points.
const TILE: f32 = 36.0;
const GAP: f32 = 4.0;
const EDGE: f32 = 6.0;
/// Between groups, with a line in it.
const APART: f32 = 13.0;
const TOP: f32 = 18.0;
pub(super) const HEIGHT: f32 = TILE + EDGE * 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Photo,
    Video,
    Area,
    Window,
    Screen,
    Close,
}

const GROUPS: [&[Button]; 3] =
    [&[Button::Photo, Button::Video], &[Button::Area, Button::Window, Button::Screen], &[Button::Close]];

impl Button {
    /// English; the caller translates it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Video => "Video",
            Self::Area => "Area",
            Self::Window => "Window",
            Self::Screen => "Whole screen",
            Self::Close => "Close",
        }
    }
}

pub(super) struct Bar {
    signs: Font,
    font: Font,
    scale: f32,
}

impl Bar {
    pub(super) fn new(scale: f32) -> Self {
        let px = |points: f32| (points * scale).round() as i32;
        Self { signs: Font::signs(px(16.0)), font: Font::thin(px(12.0)), scale }
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.scale).round() as i32
    }

    /// The whole bar on this screen.
    pub(super) fn place(&self, screen: RECT) -> RECT {
        let tiles: f32 = GROUPS.iter().map(|g| g.len() as f32 * (TILE + GAP) - GAP).sum();
        let width = self.px(tiles + APART * (GROUPS.len() - 1) as f32 + EDGE * 2.0);
        let left = (screen.left + screen.right - width) / 2;
        let top = screen.top + self.px(TOP);
        RECT { left, top, right: left + width, bottom: top + self.px(HEIGHT) }
    }

    /// The buttons, and the lines between their groups.
    fn parts(&self, screen: RECT) -> (Vec<(Button, RECT)>, Vec<RECT>) {
        let bar = self.place(screen);
        let (mut x, mut buttons, mut lines) = (EDGE, Vec::new(), Vec::new());
        let at = |x: f32, y: f32, w: f32, h: f32| {
            let (left, top) = (bar.left + self.px(x), bar.top + self.px(y));
            RECT { left, top, right: left + self.px(w).max(1), bottom: top + self.px(h) }
        };
        for (n, group) in GROUPS.iter().enumerate() {
            if n > 0 {
                lines.push(at(x - GAP + APART / 2.0, EDGE + 8.0, 1.0, TILE - 16.0));
                x += APART - GAP;
            }
            for button in *group {
                buttons.push((*button, at(x, EDGE, TILE, TILE)));
                x += TILE + GAP;
            }
        }
        (buttons, lines)
    }

    pub(super) fn buttons(&self, screen: RECT) -> Vec<(Button, RECT)> {
        self.parts(screen).0
    }

    /// Draws it on what is there already. `over` is under the pointer.
    pub(super) fn paint(
        &self,
        on: &mut Canvas,
        screen: RECT,
        video: bool,
        shape: Shape,
        over: Option<Button>,
        name: impl Fn(Button) -> &'static str,
    ) {
        on.fill(self.place(screen), 12.0 * self.scale, BACK, 1.0);
        let (buttons, lines) = self.parts(screen);
        for line in lines {
            on.fill(line, 0.0, LINE, 1.0);
        }
        for (button, tile) in buttons {
            let chosen = match button {
                Button::Photo => !video,
                Button::Video => video,
                Button::Area => shape == Shape::Area,
                Button::Window => shape == Shape::Window,
                Button::Screen | Button::Close => false,
            };
            let lit = over == Some(button);
            let under = if chosen { CHOSEN } else if lit { LIT } else { BACK };
            if chosen || lit {
                on.fill(tile, 8.0 * self.scale, under, 1.0);
            }
            self.sign(on, button, tile, if chosen || lit { TEXT } else { MUTED }, under);
            if lit {
                self.name(on, name(button), tile);
            }
        }
    }

    fn sign(&self, on: &mut Canvas, button: Button, tile: RECT, ink: Rgb, under: Rgb) {
        let sign = match button {
            Button::Photo => "\u{E722}",
            Button::Video => "\u{E714}",
            Button::Close => "\u{E711}",
            _ => return self.shape(on, button, tile, ink, under),
        };
        on.write(sign, &self.signs, tile, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, ink);
    }

    /// An outline: broken for an area, with a title for a window, on a foot
    /// for a screen.
    fn shape(&self, on: &mut Canvas, button: Button, tile: RECT, ink: Rgb, under: Rgb) {
        let thick = self.px(1.5).max(1);
        let (w, h) = (self.px(17.0), self.px(if button == Button::Screen { 12.0 } else { 14.0 }));
        let left = (tile.left + tile.right - w) / 2;
        let top = (tile.top + tile.bottom - h) / 2 - if button == Button::Screen { thick } else { 0 };
        let outer = RECT { left, top, right: left + w, bottom: top + h };
        let inner = RECT { left: left + thick, top: top + thick, right: outer.right - thick, bottom: outer.bottom - thick };
        let round = 3.0 * self.scale;
        on.fill(outer, round, ink, 1.0);
        on.fill(inner, (round - thick as f32).max(0.0), under, 1.0);
        match button {
            Button::Area => {
                let (gap, middle) = (self.px(5.0), ((outer.left + outer.right) / 2, (outer.top + outer.bottom) / 2));
                let across = RECT { left: middle.0 - gap / 2, right: middle.0 - gap / 2 + gap, ..outer };
                let down = RECT { top: middle.1 - gap / 2, bottom: middle.1 - gap / 2 + gap, ..outer };
                on.fill(across, 0.0, under, 1.0);
                on.fill(down, 0.0, under, 1.0);
            }
            Button::Window => {
                let title = RECT { top: top + self.px(4.0), bottom: top + self.px(4.0) + thick, ..inner };
                on.fill(title, 0.0, ink, 1.0);
            }
            _ => {
                let foot = self.px(8.0);
                let foot_left = left + (w - foot) / 2;
                let foot_top = outer.bottom + thick;
                on.fill(RECT { left: foot_left, top: foot_top, right: foot_left + foot, bottom: foot_top + thick }, 0.0, ink, 1.0);
            }
        }
    }

    fn name(&self, on: &mut Canvas, name: &str, tile: RECT) {
        let (width, height) = on.measure(name, &self.font);
        let (width, height) = (width + self.px(16.0), height + self.px(8.0));
        let left = (tile.left + tile.right - width) / 2;
        let top = tile.bottom + self.px(EDGE + 6.0);
        let place = RECT { left, top, right: left + width, bottom: top + height };
        on.fill(place, 6.0 * self.scale, BACK, 1.0);
        on.write(name, &self.font, place, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP, TEXT);
    }

    /// Everything it may draw into, names included.
    pub(super) fn reach(&self, screen: RECT) -> RECT {
        let bar = self.place(screen);
        let side = self.px(60.0);
        RECT { left: bar.left - side, top: bar.top, right: bar.right + side, bottom: bar.bottom + self.px(40.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_lie_inside_the_bar_one_after_the_other() {
        let screen = RECT { left: 100, top: 50, right: 2020, bottom: 1130 };
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let bar = Bar::new(scale);
            let (place, (buttons, lines)) = (bar.place(screen), bar.parts(screen));
            assert_eq!((buttons.len(), lines.len()), (6, 2));
            assert!(buttons.windows(2).all(|b| b[0].1.right < b[1].1.left));
            let last = buttons[5].1;
            assert!(((place.right - last.right) - (buttons[0].1.left - place.left)).abs() <= 1, "{scale}");
            for line in lines {
                assert!(buttons.iter().all(|(_, b)| b.right <= line.left || b.left >= line.right));
            }
        }
    }
}
