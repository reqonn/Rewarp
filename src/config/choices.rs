//! Settings where one of a few things is picked, that have nothing to do
//! with the picture.

/// Declares things to pick from, each with the text it is shown as. The texts
/// are translation keys, and the names are what the settings file holds, so
/// neither may be changed casually.
macro_rules! choices {
    (
        $(#[$about:meta])*
        $name:ident { $( $(#[$note:meta])* $choice:ident = $label:literal, )* }
    ) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name { $( $(#[$note])* $choice, )* }

        impl $name {
            pub const ALL: [Self; [$($label),*].len()] = [$(Self::$choice),*];

            pub fn label(self) -> &'static str {
                match self { $( Self::$choice => $label, )* }
            }
        }
    };
}
pub(super) use choices;

choices! {
    /// The moments Rewarp can play a sound for.
    UiSound {
        Clip = "Clip saved",
        Screenshot = "Screenshot taken",
        Bookmark = "Bookmark added",
        Recording = "Recording started or stopped",
        Countdown = "Countdown",
        Microphone = "Microphone muted or unmuted",
    }
}

choices! {
    /// Whether the app saves power; `Auto` leaves the decision to the app.
    EcoMode {
        Auto = "Auto",
        On = "On",
        Off = "Off",
    }
}

choices! {
    /// How special a moment has to be before it is clipped automatically.
    AutoClipMoments {
        /// Every kill and every round won.
        Everything = "Every kill",
        /// Two kills or more in a row.
        Multikills = "Multikills",
        /// Only aces and penta kills.
        Aces = "Aces and pentas",
    }
}

choices! {
    /// The languages the app is translated into, each in its own words, so
    /// that someone who cannot read the current one finds theirs.
    AppLanguage {
        English = "English",
        Deutsch = "Deutsch",
        Greek = "Ελληνικά",
    }
}

choices! {
    /// Everything a hotkey can be set for.
    Hotkey {
        SaveClip = "Save clip",
        Replay = "Instant replay on or off",
        Record = "Start or stop recording",
        Bookmark = "Add bookmark",
        Microphone = "Mute microphone",
        Screenshot = "Take screenshot",
        PushToTalk = "Push to talk key",
    }
}
