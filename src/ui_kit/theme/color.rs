//! The colours. The greys follow the theme of the user and the accent is theirs
//! too, so those are functions. Everything else looks the same in every theme.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use egui::Color32;

use crate::config::{AppSettings, Theme, LIME};

macro_rules! greys {
    ($( $(#[$about:meta])* $name:ident = $r:literal, $g:literal, $b:literal; )*) => {
        /// All greys of one theme.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Greys {
            $( pub $name: Color32, )*
        }

        impl Greys {
            const fn of(theme: Theme) -> Self {
                Self { $( $name: shaded([$r, $g, $b], theme), )* }
            }
        }

        $(
            $(#[$about])*
            pub fn $name() -> Color32 {
                GREYS[THEME.load(Relaxed)].$name
            }
        )*
    };
}

// As they are in the black theme.
greys! {
    /// Content frame (the rounded panel inset in the window).
    bg = 11, 11, 12;
    /// Window background: behind the rail, library panel and frame.
    side = 0, 0, 0;
    /// Cards, inputs, grouped setting blocks.
    surface = 20, 20, 21;
    /// Secondary buttons, selected rows, dropdowns.
    raised = 29, 29, 31;
    /// Hover state for anything on `raised` or `surface`.
    hover = 38, 38, 41;
    /// Dialogs, menus, popovers.
    popover = 30, 30, 33;
    /// Right-click menus and dropdown lists: darker than pop-outs, with a
    /// visible edge and dividers, and brighter text.
    menu = 17, 17, 19;
    menu_edge = 46, 46, 51;
    menu_divider = 50, 50, 55;
    menu_hover = 36, 36, 40;
    /// Inset box inside a pop-out (status area, hotkey field).
    inset = 8, 8, 9;
    /// Border for floating layers only.
    line = 42, 42, 45;
    /// Edge of the content frame and of cards: dark, never white.
    frame_line = 29, 29, 33;
    /// Hairline divider inside a surface (e.g. between setting rows).
    line_soft = 27, 27, 30;
    /// Thin edge around a hovered clip card.
    card_edge_hover = 72, 72, 78;
    /// Grey buttons on dialogs and pop-outs, where `raised` would not be seen,
    /// and their hover.
    grey_button = 48, 48, 53;
    grey_button_hover = 60, 60, 66;
    /// Key caps in the top bar and settings.
    keycap = 40, 40, 43;
    /// The handle of a scroll bar, under the pointer and held.
    handle = 78, 78, 84;
    handle_hover = 105, 105, 112;
    handle_held = 128, 128, 136;
}

/// What `theme` makes of a grey of the black one.
const fn shaded(grey: [u8; 3], theme: Theme) -> Color32 {
    // First so much lighter, then this much of red, green and blue, in percent.
    let (lighter, [r, g, b]) = match theme {
        Theme::Black => (0, [100, 100, 100]),
        Theme::Grey => (10, [100, 100, 100]),
        Theme::Blue => (5, [82, 98, 150]),
        Theme::Purple => (5, [118, 84, 150]),
        Theme::Green => (4, [78, 112, 96]),
        Theme::Red => (4, [150, 82, 84]),
    };
    const fn part(grey: u8, lighter: u32, percent: u32) -> u8 {
        let it = (grey as u32 + lighter) * percent / 100;
        if it > 255 { 255 } else { it as u8 }
    }
    Color32::from_rgb(part(grey[0], lighter, r), part(grey[1], lighter, g), part(grey[2], lighter, b))
}

static GREYS: [Greys; Theme::ALL.len()] = {
    let mut all = [Greys::of(Theme::Black); Theme::ALL.len()];
    let mut n = 1;
    while n < all.len() {
        all[n] = Greys::of(Theme::ALL[n]);
        n += 1;
    }
    all
};

/// The chosen ones of `GREYS`.
static THEME: AtomicUsize = AtomicUsize::new(0);
static ACCENT: AtomicU32 = AtomicU32::new(in_one(LIME));

const fn in_one([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

/// The greys of a theme that is not the chosen one, for its picture.
pub fn greys_of(theme: Theme) -> &'static Greys {
    &GREYS[theme as usize]
}

/// Takes what is set from now on. Says whether that looks any different.
pub fn follow(app: &AppSettings) -> bool {
    let (theme, accent) = (app.theme as usize, in_one(bright_enough(app.accent)));
    let other_theme = THEME.swap(theme, Relaxed) != theme;
    ACCENT.swap(accent, Relaxed) != accent || other_theme
}

/// Accent, used sparingly: switches that are on, ticks, small dots, the
/// playhead and the button that saves your work. Selections and sliders are
/// white or grey.
pub fn accent() -> Color32 {
    let [_, r, g, b] = ACCENT.load(Relaxed).to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// The main button (saving your work) under the pointer.
pub fn accent_hover() -> Color32 {
    let c = accent();
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| towards_white(v, 0.22));
    Color32::from_rgb(r, g, b)
}

/// Soft tint of it behind a tick in a notification.
pub fn accent_soft() -> Color32 {
    const SOLID: u16 = 36;
    let c = accent();
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| (u16::from(v) * SOLID / 255) as u8);
    Color32::from_rgba_premultiplied(r, g, b, SOLID as u8)
}

/// Words and signs on the accent: dark on a light one, else white.
pub fn on_accent() -> Color32 {
    let c = accent();
    if light([c.r(), c.g(), c.b()]) > 140.0 { ON_PRIMARY } else { Color32::WHITE }
}

/// How light a colour looks, 0 to 255.
fn light([r, g, b]: [u8; 3]) -> f32 {
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
}

fn towards_white(v: u8, by: f32) -> u8 {
    (f32::from(v) + (255.0 - f32::from(v)) * by).round() as u8
}

/// A very dark accent would not be seen on the dark app.
fn bright_enough(accent: [u8; 3]) -> [u8; 3] {
    const LEAST: f32 = 95.0;
    let missing = (LEAST - light(accent)).max(0.0);
    accent.map(|v| towards_white(v, missing / (255.0 - light(accent)).max(1.0)))
}

/// The line around the picture in the editor: shows where it ends on black.
pub const PICTURE_EDGE: Color32 = Color32::from_rgb(74, 74, 80);
/// Back of a button without one of its own (icon buttons, Cancel) under the
/// pointer. Let through, so it is lighter than whatever it lies on.
pub const HOVER_VEIL: Color32 = Color32::from_rgba_premultiplied(24, 24, 26, 24);
/// Full-screen dimming behind a dialog.
pub const SCRIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);

pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(250, 250, 252);
pub const TEXT: Color32 = Color32::from_rgb(236, 236, 239);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(160, 160, 168);
pub const TEXT_DIM: Color32 = Color32::from_rgb(102, 102, 110);
/// Text drawn on a white (primary) button.
pub const ON_PRIMARY: Color32 = Color32::from_rgb(12, 12, 13);
/// Primary (white) button and its hover.
pub const PRIMARY: Color32 = Color32::from_rgb(236, 236, 239);
pub const PRIMARY_HOVER: Color32 = Color32::from_rgb(255, 255, 255);

pub const DANGER: Color32 = Color32::from_rgb(255, 77, 77);
pub const DANGER_BG: Color32 = Color32::from_rgba_premultiplied(41, 8, 8, 41);
pub const DANGER_BG_HOVER: Color32 = Color32::from_rgba_premultiplied(61, 12, 12, 61);
/// Fill of the "Start recording" button and its hover.
pub const RECORD: Color32 = Color32::from_rgb(226, 52, 60);
pub const RECORD_HOVER: Color32 = Color32::from_rgb(240, 68, 76);
pub const WARNING: Color32 = Color32::from_rgb(245, 166, 35);
pub const SUCCESS: Color32 = Color32::from_rgb(62, 207, 142);
pub const FAVORITE: Color32 = Color32::from_rgb(255, 209, 102);

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test sees the black theme: the chosen one is the same for all of
    /// them, so none changes it.
    #[test]
    fn nothing_looks_different_until_something_is_chosen() {
        assert_eq!((bg(), side(), surface()), (Color32::from_rgb(11, 11, 12), Color32::BLACK, Color32::from_rgb(20, 20, 21)));
        assert_eq!((grey_button(), handle_held()), (Color32::from_rgb(48, 48, 53), Color32::from_rgb(128, 128, 136)));
        assert_eq!(accent(), Color32::from_rgb(182, 240, 60));
        assert_eq!(on_accent(), ON_PRIMARY);
        assert!(!follow(&AppSettings::default()));
    }

    #[test]
    fn surfaces_can_be_told_apart_in_every_theme() {
        for theme in Theme::ALL {
            let g = greys_of(theme);
            let steps = [g.side, g.bg, g.surface, g.raised, g.hover, g.grey_button, g.grey_button_hover];
            for pair in steps.windows(2) {
                let [a, b] = [pair[0], pair[1]].map(|c| light([c.r(), c.g(), c.b()]));
                assert!(b > a + 5.0, "{theme:?}: {pair:?}");
            }
            let lightest = light([g.grey_button_hover.r(), g.grey_button_hover.g(), g.grey_button_hover.b()]);
            assert!(lightest < 90.0, "{theme:?}: white words are easy to read on it");
        }
        assert!(Theme::ALL.into_iter().enumerate().all(|(n, theme)| theme as usize == n));
    }

    #[test]
    fn a_dark_accent_is_made_light_enough() {
        assert_eq!(bright_enough(LIME), LIME);
        for dark in [[0, 0, 0], [20, 20, 22], [0, 0, 255], [90, 0, 0]] {
            let c = bright_enough(dark);
            assert!((94.0..97.0).contains(&light(c)), "{dark:?} became {c:?}");
        }
        assert_eq!(bright_enough([255; 3]), [255; 3]);
    }
}
