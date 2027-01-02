//! Design tokens. The only place colours, radii, spacing and type sizes are defined.
//!
//! Style rules (from the design review):
//! - Surfaces are separated by tone, not borders. Borders only on floating
//!   layers (dialogs, menus, popovers).
//! - Navigation and buttons are greyscale. The main button is white.
//! - The accent colour is reserved for "live" state: toggles, tick-boxes,
//!   the playhead, recording indicators.
//! - The user chooses the theme (the greys), which brings an accent colour along,
//!   and can take another accent. So nothing keeps one of those in a constant.

pub mod accent;
pub mod color;

use egui::{Color32, FontFamily, FontId};

/// Tells the buttons in `ui` that they lie on `color::popover`.
pub fn on_popover(ui: &mut egui::Ui) {
    ui.visuals_mut().widgets.inactive.weak_bg_fill = color::grey_button();
}

/// What grey buttons are filled with here: at rest and under the pointer.
pub fn grey_button(ui: &egui::Ui) -> (Color32, Color32) {
    if ui.visuals().widgets.inactive.weak_bg_fill == color::grey_button() {
        (color::grey_button(), color::grey_button_hover())
    } else {
        (color::raised(), color::hover())
    }
}

/// Colours of the editor's tracks, so every kind is known at a glance: a deep
/// fill and a light ink of the same hue.
pub mod track {
    use egui::Color32;

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Tint {
        pub fill: Color32,
        pub ink: Color32,
    }

    const fn tint(fill: (u8, u8, u8), ink: (u8, u8, u8)) -> Tint {
        Tint { fill: Color32::from_rgb(fill.0, fill.1, fill.2), ink: Color32::from_rgb(ink.0, ink.1, ink.2) }
    }

    pub const VIDEO: Tint = tint((36, 42, 56), (178, 196, 232));
    pub const GAME: Tint = tint((14, 62, 56), (94, 214, 188));
    pub const MIC: Tint = tint((58, 40, 98), (182, 158, 255));
    pub const CHAT: Tint = tint((28, 54, 100), (128, 176, 255));
    pub const MUSIC: Tint = tint((86, 32, 68), (246, 150, 204));
    pub const TEXT: Tint = tint((92, 64, 18), (250, 206, 110));

    /// By the name of a clip's sound track.
    pub fn of_sound(name: &str) -> Tint {
        let n = name.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
        if has(&["mic"]) {
            MIC
        } else if has(&["voice", "chat", "comm", "discord"]) {
            CHAT
        } else if has(&["music", "spotify"]) {
            MUSIC
        } else {
            GAME
        }
    }
}

/// Spacing scale in points. Use these instead of literal numbers.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 24.0;
}

/// Corner radii.
pub mod radius {
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
}

/// Fixed component sizes.
pub mod size {
    pub const BUTTON_H: f32 = 34.0;
    pub const BUTTON_H_SMALL: f32 = 28.0;
    pub const ICON: f32 = 18.0;
    pub const DIALOG_W: f32 = 360.0;
    pub const TOGGLE_W: f32 = 34.0;
    pub const TOGGLE_H: f32 = 20.0;
}

/// Font family names registered by [`super::fonts::install`].
pub const SEMIBOLD: &str = "rewarp-semibold";

pub fn semibold() -> FontFamily {
    FontFamily::Name(SEMIBOLD.into())
}

/// Type scale.
pub mod text {
    use super::{semibold, FontFamily, FontId};

    pub fn caption() -> FontId {
        FontId::new(12.0, FontFamily::Proportional)
    }
    pub fn body() -> FontId {
        FontId::new(13.0, FontFamily::Proportional)
    }
    pub fn label() -> FontId {
        FontId::new(13.0, semibold())
    }
    pub fn title() -> FontId {
        FontId::new(15.0, semibold())
    }
    pub fn heading() -> FontId {
        FontId::new(20.0, semibold())
    }
    /// Top navigation bar labels, a touch larger than others.
    pub fn nav() -> FontId {
        FontId::new(14.5, semibold())
    }
    /// Right-click and dropdown menu rows, larger than body text.
    pub fn menu() -> FontId {
        FontId::new(14.5, FontFamily::Proportional)
    }
    /// Uppercase section label in side panels (FOLDERS, GAMES).
    pub fn section() -> FontId {
        FontId::new(11.0, semibold())
    }
}
