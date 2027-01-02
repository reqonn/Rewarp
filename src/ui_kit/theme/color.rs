//! The colours. The greys follow the theme of the user and the accent is theirs
//! too, so those are functions. Everything else looks the same in every theme.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use egui::{Color32, Rgba};

use crate::config::{AppSettings, LIME};
use crate::ui_kit::colors::Rgb;

macro_rules! greys {
    ($( $(#[$about:meta])* $name:ident = $r:literal, $g:literal, $b:literal; )*) => {
        /// All greys of one theme.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Greys {
            $( pub $name: Color32, )*
        }

        /// Those of the chosen theme.
        struct Chosen {
            $( $name: AtomicU32, )*
        }

        static CHOSEN: Chosen = Chosen { $( $name: AtomicU32::new(in_one([$r, $g, $b])), )* };

        impl Greys {
            fn of(tone: Tone) -> Self {
                Self { $( $name: tone.on([$r, $g, $b]), )* }
            }

            fn choose(&self) {
                $( CHOSEN.$name.store(in_one(parts(self.$name)), Relaxed); )*
            }
        }

        $(
            $(#[$about])*
            pub fn $name() -> Color32 {
                out_of_one(CHOSEN.$name.load(Relaxed))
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
    /// Lies over the app, behind an open clip.
    veil = 6, 8, 13;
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
    /// Words that are not the main thing, and those that matter least.
    text_muted = 160, 160, 168;
    text_dim = 102, 102, 110;
}

/// What a colour makes of the greys of the black theme: some of it lies behind
/// them all, and each takes on a little.
#[derive(Clone, Copy)]
struct Tone {
    behind: [f32; 3],
    share: [f32; 3],
}

impl Tone {
    /// How light the window itself is with the brightest colours, of 255.
    const BEHIND: f32 = 22.0;
    /// How much the greys take on.
    const TINT: f32 = 0.45;

    fn of(color: Rgb) -> Self {
        let color = color.map(|v| f32::from(v) / 255.0);
        let bright = color.into_iter().fold(0.0, f32::max);
        if bright == 0.0 {
            return Self { behind: [0.0; 3], share: [1.0; 3] };
        }
        // Blue alone hardly looks light at all: some white makes up for it.
        let pure = color.map(|v| v / bright);
        let white = ((0.45 - light(pure)) / (1.0 - light(pure))).max(0.15);
        let pale = pure.map(|v| v + (1.0 - v) * white);
        let even = pale.map(|v| v / light(pale));
        let tint = Self::TINT * (bright * 2.0).min(1.0);
        Self { behind: even.map(|v| v * bright * Self::BEHIND), share: even.map(|v| 1.0 + (v - 1.0) * tint) }
    }

    fn on(self, grey: Rgb) -> Color32 {
        let grey = grey.map(f32::from);
        let full = [0, 1, 2].map(|n| self.behind[n] + grey[n] * self.share[n]);
        // Words and handles keep little of the colour: they have to stand out.
        let calm = ((light(grey) - 60.0) / 40.0).clamp(0.0, 1.0) * 0.6;
        let lighter = light(full) - light(grey);
        let [r, g, b] = [0, 1, 2].map(|n| (full[n] + (grey[n] + lighter - full[n]) * calm).round() as u8);
        Color32::from_rgb(r, g, b)
    }
}

/// The colour of the chosen theme, and the accent.
static THEME: AtomicU32 = AtomicU32::new(0);
static ACCENT: AtomicU32 = AtomicU32::new(in_one(LIME));

const fn in_one([r, g, b]: Rgb) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

fn out_of_one(it: u32) -> Color32 {
    let [_, r, g, b] = it.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

fn parts(c: Color32) -> Rgb {
    [c.r(), c.g(), c.b()]
}

/// The greys of a theme of this colour, for its picture.
pub fn greys_of(color: Rgb) -> Greys {
    Greys::of(Tone::of(color))
}

/// Takes what is set from now on. Says whether that looks any different.
pub fn follow(app: &AppSettings) -> bool {
    let (theme, accent) = (app.theme_color(), in_one(bright_enough(app.accent)));
    let other_theme = THEME.swap(in_one(theme), Relaxed) != in_one(theme);
    if other_theme {
        greys_of(theme).choose();
    }
    ACCENT.swap(accent, Relaxed) != accent || other_theme
}

/// Accent, used sparingly: switches that are on, ticks, small dots, the
/// playhead and the button that saves your work. Selections and sliders are
/// white or grey.
pub fn accent() -> Color32 {
    out_of_one(ACCENT.load(Relaxed))
}

/// The main button (saving your work) under the pointer.
pub fn accent_hover() -> Color32 {
    lit(accent())
}

fn lit(color: Color32) -> Color32 {
    let [r, g, b] = parts(color).map(|v| towards_white(v, 0.22));
    Color32::from_rgb(r, g, b)
}

/// Soft tint of it behind a tick in a notification.
pub fn accent_soft() -> Color32 {
    const SOLID: u16 = 36;
    let [r, g, b] = parts(accent()).map(|v| (u16::from(v) * SOLID / 255) as u8);
    Color32::from_rgba_premultiplied(r, g, b, SOLID as u8)
}

/// Words and signs on the accent: white while that is easy to read, also under the
/// pointer, else dark.
pub fn on_accent() -> Color32 {
    words_on(accent())
}

const EASY_TO_READ: f32 = 2.6;

fn words_on(accent: Color32) -> Color32 {
    if contrast(Color32::WHITE, lit(accent)) >= EASY_TO_READ { Color32::WHITE } else { ON_PRIMARY }
}

/// How well one colour stands out on another, from 1 to 21, as the rules for
/// accessible websites (WCAG) count it.
fn contrast(a: Color32, b: Color32) -> f32 {
    let bright = |c: Color32| {
        let c = Rgba::from(c);
        0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
    };
    let (a, b) = (bright(a), bright(b));
    a.max(b) / a.min(b)
}

/// How light a colour looks, on the scale of its parts.
fn light([r, g, b]: [f32; 3]) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn towards_white(v: u8, by: f32) -> u8 {
    (f32::from(v) + (255.0 - f32::from(v)) * by).round() as u8
}

/// A very dark accent would not be seen on the dark app.
fn bright_enough(accent: Rgb) -> Rgb {
    const LEAST: f32 = 95.0;
    let is = light(accent.map(f32::from));
    let missing = (LEAST - is).max(0.0);
    accent.map(|v| towards_white(v, missing / (255.0 - is).max(1.0)))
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
    use crate::config::Theme;

    /// Every test sees the black theme: the chosen one is the same for all of
    /// them, so none changes it.
    #[test]
    fn nothing_looks_different_until_something_is_chosen() {
        assert_eq!((bg(), side(), surface()), (Color32::from_rgb(11, 11, 12), Color32::BLACK, Color32::from_rgb(20, 20, 21)));
        assert_eq!((grey_button(), text_muted()), (Color32::from_rgb(48, 48, 53), Color32::from_rgb(160, 160, 168)));
        let black = greys_of([0; 3]);
        assert_eq!((black.bg, black.hover, black.handle_held, black.text_dim), (bg(), hover(), handle_held(), text_dim()));
        assert_eq!(accent(), Color32::from_rgb(182, 240, 60));
        assert_eq!(on_accent(), ON_PRIMARY);
        assert!(!follow(&AppSettings::default()));
    }

    /// The colours of our themes, and some nobody would think of.
    fn colors() -> impl Iterator<Item = Rgb> {
        let odd = [[0, 0, 255], [255, 0, 0], [0, 255, 0], [255, 255, 0], [255; 3], [3, 0, 0], [20, 60, 40]];
        Theme::ALL.into_iter().filter_map(Theme::color).chain(odd)
    }

    fn looks(c: Color32) -> f32 {
        light(parts(c).map(f32::from))
    }

    #[test]
    fn surfaces_can_be_told_apart_in_every_theme() {
        for color in colors() {
            let g = greys_of(color);
            let steps = [g.side, g.bg, g.surface, g.raised, g.hover, g.grey_button, g.grey_button_hover];
            assert!(steps.windows(2).all(|two| looks(two[1]) > looks(two[0]) + 5.0), "{color:?}: {steps:?}");
            assert!(looks(g.grey_button_hover) < 90.0, "{color:?}: white words are easy to read on it");
            assert!(looks(g.text_dim) > looks(g.raised) + 60.0 && looks(g.text_muted) > looks(g.text_dim) + 40.0, "{color:?}");
        }
    }

    /// The bars around the page too: they were as black as ever in the first themes.
    #[test]
    fn a_theme_colors_the_whole_window() {
        for theme in Theme::ALL.into_iter().filter(|theme| *theme != Theme::Black) {
            let Some(color) = theme.color() else { continue };
            let side = greys_of(color).side;
            assert!(looks(side) > 15.0, "{theme:?}: {side:?}");
            let strongest = |c: Rgb| (0..3).max_by_key(|n| c[*n]);
            assert_eq!(strongest(parts(side)), strongest(color), "{theme:?}");
        }
    }

    #[test]
    fn words_can_be_read_on_every_accent() {
        let steps = || (0..=255_u8).step_by(51);
        let of = |c: Rgb| Color32::from_rgb(c[0], c[1], c[2]);
        for chosen in steps().flat_map(|r| steps().flat_map(move |g| steps().map(move |b| [r, g, b]))) {
            let accent = of(bright_enough(chosen));
            let worst = [accent, lit(accent)].map(|back| contrast(words_on(accent), back)).into_iter().fold(21.0, f32::min);
            assert!(worst >= EASY_TO_READ, "{chosen:?}: {worst}");
        }
        let is_dark = |c: Rgb| words_on(of(c)) == ON_PRIMARY;
        assert!([LIME, [0, 238, 0], [20, 184, 166], [110, 140, 255]].into_iter().all(is_dark));
        assert!(![[255, 77, 77], [59, 130, 246], [139, 92, 246]].into_iter().any(is_dark));
        assert!((contrast(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.01);
    }

    #[test]
    fn a_dark_accent_is_made_light_enough() {
        assert_eq!(bright_enough(LIME), LIME);
        for dark in [[0, 0, 0], [20, 20, 22], [0, 0, 255], [90, 0, 0]] {
            let c = bright_enough(dark);
            assert!((94.0..97.0).contains(&light(c.map(f32::from))), "{dark:?} became {c:?}");
        }
        assert_eq!(bright_enough([255; 3]), [255; 3]);
    }
}
