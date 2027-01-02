//! The accent colours to choose from, and the one that goes with a theme.

use crate::config::LIME;
use crate::ui_kit::colors::{hue_of, Rgb};

/// That of the black theme, and the others around the circle of hues. No plain red:
/// that one is for recording and deleting.
pub const READY: [Rgb; 12] = [
    LIME,
    [74, 222, 128],
    [40, 214, 205],
    [56, 189, 248],
    [100, 150, 255],
    [167, 120, 250],
    [217, 110, 250],
    [244, 114, 182],
    [251, 113, 133],
    [251, 146, 60],
    [250, 204, 21],
    WHITE,
];

const WHITE: Rgb = [236, 236, 239];
/// Anything darker makes a theme as good as black.
const BLACK: u8 = 40;

/// The one a theme of this colour brings along: that of the closest hue. Grey has
/// none, so white goes with it.
pub fn for_theme(theme: Rgb) -> Rgb {
    if theme.into_iter().all(|v| v < BLACK) {
        return LIME;
    }
    let Some(hue) = hue_of(theme) else { return WHITE };
    let away = |accent: &Rgb| {
        let by = hue_of(*accent).map_or(1.0, |other| (other - hue).abs());
        by.min((1.0 - by).abs())
    };
    let colorful = READY.into_iter().filter(|accent| *accent != WHITE);
    colorful.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap_or(LIME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppSettings, Theme};

    #[test]
    fn every_theme_brings_an_accent_of_its_color() {
        let of = |theme: Theme| for_theme(theme.color().unwrap_or(AppSettings::default().own_theme));
        let expected = [
            (Theme::Black, LIME),
            (Theme::Grey, WHITE),
            (Theme::Blue, [100, 150, 255]),
            (Theme::Teal, [40, 214, 205]),
            (Theme::Green, [74, 222, 128]),
            (Theme::Purple, [167, 120, 250]),
            (Theme::Pink, [244, 114, 182]),
            (Theme::Red, [251, 113, 133]),
            (Theme::Custom, [251, 146, 60]),
        ];
        assert_eq!(Theme::ALL.map(|theme| (theme, of(theme))), expected);
        assert_eq!(for_theme(AppSettings::default().theme_color()), AppSettings::default().accent);
    }

    #[test]
    fn any_color_has_one_that_goes_with_it() {
        assert_eq!([[0, 0, 0], [39, 0, 0], [12, 12, 14]].map(for_theme), [LIME; 3]);
        assert_eq!([[90, 90, 90], [255, 255, 255], [200, 205, 210]].map(for_theme), [WHITE; 3]);
        // Red is at both ends of the line of hues.
        assert_eq!([[255, 0, 20], [255, 8, 0], [120, 0, 0]].map(for_theme), [[251, 113, 133]; 3]);
        assert_eq!(for_theme([255, 255, 0]), [250, 204, 21]);
        for accent in READY {
            assert_eq!(for_theme(accent), accent, "each goes with itself");
        }
    }
}
