//! Settings where one of a few things is picked, that have nothing to do
//! with the picture.

/// Declares things to pick from, each with the text it is shown as. The names
/// are what the settings file holds, so they may not be changed casually.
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
    /// How the snipping tool looks: the bar while a screenshot is taken, and the window.
    SnipBar {
        /// A button with a word for everything.
        Full = "Default",
        /// In the bar, what belongs together is in a menu. The window has icons only.
        Small = "Minimal",
    }
}

choices! {
    /// How smooth clips look: for how long what moves leaves a trace.
    Smoothness {
        Off = "Off",
        Subtle = "Subtle",
        Smooth = "Smooth",
        Cinematic = "Cinematic",
        Extra = "Extra",
    }
}

impl Smoothness {
    /// What making the pictures goes by: 0 is none, 1 the most there is.
    pub const fn amount(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Subtle => 0.25,
            Self::Smooth => 0.5,
            Self::Cinematic => 0.75,
            Self::Extra => 1.0,
        }
    }
}

choices! {
    /// What the app is colored in. The first one is how it has always looked.
    Theme {
        Black = "Black",
        Grey = "Gray",
        Blue = "Blue",
        Teal = "Teal",
        Green = "Green",
        Purple = "Purple",
        Pink = "Pink",
        Red = "Red",
        Custom = "Custom",
    }
}

impl Theme {
    /// What `ui_kit::theme::color` makes all greys of. `None`: the user's own.
    pub const fn color(self) -> Option<[u8; 3]> {
        Some(match self {
            Self::Black => [0, 0, 0],
            Self::Grey => [235, 235, 240],
            Self::Blue => [70, 125, 250],
            Self::Teal => [40, 205, 225],
            Self::Green => [66, 220, 143],
            Self::Purple => [160, 100, 250],
            Self::Pink => [245, 100, 180],
            Self::Red => [245, 80, 80],
            Self::Custom => return None,
        })
    }
}

/// The accent color until the user takes another: red, green and blue.
pub const LIME: [u8; 3] = [182, 240, 60];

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
