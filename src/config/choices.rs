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
        /// Only in old files: starting and stopping were one.
        Recording = "Recording started",
        RecordStart = "Recording started",
        RecordStop = "Recording stopped",
        Countdown = "Countdown",
        /// Only in old files: unmuted and muted were one.
        Microphone = "Microphone on",
        MicOn = "Microphone on",
        MicOff = "Microphone muted",
    }
}

impl UiSound {
    /// Those there are now, in the order they are shown in.
    pub const NOW: [Self; 8] =
        [Self::Clip, Self::Screenshot, Self::Bookmark, Self::MicOn, Self::MicOff, Self::RecordStart, Self::RecordStop, Self::Countdown];

    /// What one from an old file stands for.
    pub(super) fn split(self) -> Vec<Self> {
        match self {
            Self::Recording => vec![Self::RecordStart, Self::RecordStop],
            Self::Microphone => vec![Self::MicOn, Self::MicOff],
            now => vec![now],
        }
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
    /// What is made by itself while a game reports its kills.
    AutoKeep {
        /// A clip of every moment.
        Clips = "Clips",
        /// One recording of the match, with the moments marked in it.
        Matches = "Whole matches",
        Both = "Both",
    }
}

choices! {
    /// What appears in the corner after a screenshot.
    ScreenshotCard {
        Picture = "Picture",
        Minimal = "Minimal",
        Off = "Off",
    }
}

choices! {
    /// How the bar looks while a screenshot is taken.
    SnipBar {
        /// A button for everything.
        Full = "Full",
        /// What belongs together is in a menu.
        Small = "Compact",
    }
}

choices! {
    /// The languages the app is translated into, each in its own words, so
    /// that someone who cannot read the current one finds theirs.
    AppLanguage {
        /// Nobody chose one yet: the one Windows is in, if there is one, else
        /// English. Not to be seen in a list.
        Windows = "",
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
        QuickScreenshot = "Quick screenshot",
        PushToTalk = "Push to talk key",
    }
}
