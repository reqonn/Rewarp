//! The bar at the top while the screen stands still: photo or video, what to
//! take, and a way out. An icon with its name below, as everywhere in the app.

use rewarp::canvas::{Canvas, Font, Rgb};
use rewarp::ui_kit::icons;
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
const TILE: (f32, f32) = (66.0, 52.0);
const CLOSE_W: f32 = 40.0;
const GAP: f32 = 4.0;
const EDGE: f32 = 6.0;
/// Between groups, with a line in it.
const APART: f32 = 13.0;
const TOP: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Photo,
    Video,
    Text,
    Area,
    Window,
    Screen,
    Delay,
    Close,
}

/// What is made of the marked part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Take {
    Photo,
    Video,
    Text,
}

const GROUPS: [&[Button]; 4] = [
    &[Button::Photo, Button::Video, Button::Text],
    &[Button::Area, Button::Window, Button::Screen],
    &[Button::Delay],
    &[Button::Close],
];

impl Button {
    fn width(self) -> f32 {
        if self == Self::Close { CLOSE_W } else { TILE.0 }
    }

    /// The icon, and whether it is from the bold set.
    fn icon(self) -> (&'static str, bool) {
        match self {
            Self::Photo => (icons::PHOTO, false),
            Self::Video => (icons::VIDEO, false),
            Self::Text => (icons::TEXT, true),
            Self::Delay => (icons::TIMER, false),
            Self::Area => (icons::AREA, true),
            Self::Window => (icons::WINDOW, false),
            Self::Screen => (icons::DESKTOP, false),
            Self::Close => (icons::CLOSE, true),
        }
    }

    /// English; the caller translates it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Video => "Video",
            Self::Text => "Text",
            Self::Delay => "Delay",
            Self::Area => "Area",
            Self::Window => "Window",
            Self::Screen => "Screen",
            Self::Close => "Close",
        }
    }
}

pub(super) struct Bar {
    icons: Font,
    bold_icons: Font,
    font: Font,
    scale: f32,
}

impl Bar {
    /// Width of a screen on which it has some room, in points.
    pub(super) const NEEDS: f32 = 620.0;

    pub(super) fn new(scale: f32) -> Self {
        let px = |points: f32| (points * scale).round() as i32;
        Self {
            icons: Font::icons(px(21.0)),
            bold_icons: Font::bold_icons(px(20.0)),
            font: Font::new(px(11.0)),
            scale,
        }
    }

    fn px(&self, points: f32) -> i32 {
        (points * self.scale).round() as i32
    }

    /// The whole bar on this screen.
    pub(super) fn place(&self, screen: RECT) -> RECT {
        let tiles: f32 = GROUPS.iter().map(|g| g.iter().map(|b| b.width() + GAP).sum::<f32>() - GAP).sum();
        let width = self.px(tiles + APART * (GROUPS.len() - 1) as f32 + EDGE * 2.0);
        let left = (screen.left + screen.right - width) / 2;
        let top = screen.top + self.px(TOP);
        RECT { left, top, right: left + width, bottom: top + self.px(TILE.1 + EDGE * 2.0) }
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
                lines.push(at(x - GAP + APART / 2.0, EDGE + 12.0, 1.0, TILE.1 - 24.0));
                x += APART - GAP;
            }
            for button in *group {
                buttons.push((*button, at(x, EDGE, button.width(), TILE.1)));
                x += button.width() + GAP;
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
        take: Take,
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
                Button::Photo => take == Take::Photo,
                Button::Video => take == Take::Video,
                Button::Text => take == Take::Text,
                Button::Area => shape == Shape::Area,
                Button::Window => shape == Shape::Window,
                Button::Screen | Button::Delay | Button::Close => false,
            };
            let lit = over == Some(button);
            if chosen || lit {
                on.fill(tile, 8.0 * self.scale, if chosen { CHOSEN } else { LIT }, 1.0);
            }
            let ink = if chosen || lit { TEXT } else { MUTED };
            let how = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP;
            let (icon, bold) = button.icon();
            let font = if bold { &self.bold_icons } else { &self.icons };
            if button == Button::Close {
                on.write(icon, font, tile, how, ink);
                continue;
            }
            let split = tile.top + self.px(33.0);
            on.write(icon, font, RECT { top: tile.top + self.px(6.0), bottom: split, ..tile }, how, ink);
            on.write(name(button), &self.font, RECT { top: split - self.px(1.0), bottom: tile.bottom - self.px(5.0), ..tile }, how, ink);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::config::AppLanguage;
    use rewarp::i18n::tr;

    #[test]
    fn the_buttons_lie_inside_the_bar_one_after_the_other() {
        let screen = RECT { left: 100, top: 50, right: 2020, bottom: 1130 };
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let bar = Bar::new(scale);
            let (place, (buttons, lines)) = (bar.place(screen), bar.parts(screen));
            assert_eq!((buttons.len(), lines.len()), (8, 3));
            assert!(buttons.windows(2).all(|b| b[0].1.right < b[1].1.left));
            let last = buttons[7].1;
            assert!(((place.right - last.right) - (buttons[0].1.left - place.left)).abs() <= 1, "{scale}");
            for lang in [AppLanguage::English, AppLanguage::Deutsch, AppLanguage::Greek] {
                let canvas = Canvas::new(1, 1).unwrap();
                for (button, tile) in &buttons {
                    let wide = canvas.measure(tr(lang, button.name()), &bar.font).0;
                    assert!(*button == Button::Close || wide <= tile.right - tile.left, "{button:?} {lang:?} {wide}");
                }
            }
            for line in lines {
                assert!(buttons.iter().all(|(_, b)| b.right <= line.left || b.left >= line.right));
            }
        }
    }
}
