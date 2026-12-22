//! Small pick-one settings that have nothing to do with the picture.
//!
//! The labels are translation keys, so they must not be reworded casually.

use serde::{Deserialize, Serialize};

/// The moments Rewarp can play a sound for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiSound {
    Clip,
    Screenshot,
    Bookmark,
    Recording,
    Countdown,
    Microphone,
}

impl UiSound {
    pub const ALL: [Self; 6] = [
        Self::Clip,
        Self::Screenshot,
        Self::Bookmark,
        Self::Recording,
        Self::Countdown,
        Self::Microphone,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clip => "Clip saved",
            Self::Screenshot => "Screenshot taken",
            Self::Bookmark => "Bookmark added",
            Self::Recording => "Recording started or stopped",
            Self::Countdown => "Countdown",
            Self::Microphone => "Microphone muted or unmuted",
        }
    }
}

/// Whether the app saves power; `Auto` leaves the decision to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EcoMode {
    Auto,
    On,
    Off,
}

impl EcoMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

/// How special a moment has to be before it is clipped automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoClipMoments {
    /// Every kill and every round won.
    Everything,
    /// Two kills or more in a row.
    Multikills,
    /// Only aces and penta kills.
    Aces,
}

impl AutoClipMoments {
    pub const ALL: [Self; 3] = [Self::Everything, Self::Multikills, Self::Aces];

    pub fn label(self) -> &'static str {
        match self {
            Self::Everything => "Every kill",
            Self::Multikills => "Multikills",
            Self::Aces => "Aces and pentas",
        }
    }
}

/// The languages the app is translated into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppLanguage {
    English,
    Deutsch,
    Greek,
}

impl AppLanguage {
    pub const ALL: [Self; 3] = [Self::English, Self::Deutsch, Self::Greek];

    /// Each language in its own words, so it can be found by someone who
    /// cannot read the current one.
    pub fn label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Deutsch => "Deutsch",
            Self::Greek => "Ελληνικά",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_match_the_translation_keys() {
        assert_eq!(
            UiSound::ALL.map(UiSound::label),
            [
                "Clip saved",
                "Screenshot taken",
                "Bookmark added",
                "Recording started or stopped",
                "Countdown",
                "Microphone muted or unmuted"
            ]
        );
        assert_eq!(EcoMode::ALL.map(EcoMode::label), ["Auto", "On", "Off"]);
        assert_eq!(
            AutoClipMoments::ALL.map(AutoClipMoments::label),
            ["Every kill", "Multikills", "Aces and pentas"]
        );
        assert_eq!(
            AppLanguage::ALL.map(AppLanguage::label),
            ["English", "Deutsch", "Ελληνικά"]
        );
    }
}
