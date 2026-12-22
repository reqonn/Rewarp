//! How much gameplay a clip holds: presets, own lengths, and typing one in.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipLength {
    Sec15,
    Sec30,
    Min1,
    Min2,
    Min5,
    /// Seconds as saved. Limited when used, not when read, so a hand-edited
    /// file keeps what was written in it.
    Custom(u32),
}

impl ClipLength {
    pub const CUSTOM_MIN: u32 = 5;
    pub const CUSTOM_MAX: u32 = 1800;

    /// The presets, shortest first.
    pub const ALL: [Self; 5] = [Self::Sec15, Self::Sec30, Self::Min1, Self::Min2, Self::Min5];

    pub fn seconds(self) -> u32 {
        match self {
            Self::Sec15 => 15,
            Self::Sec30 => 30,
            Self::Min1 => 60,
            Self::Min2 => 120,
            Self::Min5 => 300,
            Self::Custom(secs) => limit(secs),
        }
    }

    pub fn is_custom(self) -> bool {
        matches!(self, Self::Custom(_))
    }

    /// Reads a typed length such as `90`, `1:30`, `1m 30s` or `2,5 min`.
    /// `None` when it makes no sense; otherwise limited to what is allowed.
    pub fn parse_custom(input: &str) -> Option<u32> {
        let text: String = input
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        let total = match text.split_once(':') {
            Some((minutes, seconds)) => number_or_zero(minutes)? * 60.0 + number_or_zero(seconds)?,
            None => sum_of_units(&text.replace(',', "."))?,
        };
        if !total.is_finite() || total <= 0.0 {
            return None;
        }
        let max = f64::from(Self::CUSTOM_MAX);
        Some(limit(total.round().min(max) as u32))
    }

    /// The next round length above or below, for the plus and minus buttons.
    /// The steps grow with the length so long clips do not take forever to set.
    pub fn custom_step(secs: u32, up: bool) -> u32 {
        let secs = limit(secs);
        let next = if up {
            let step = grid_at(secs);
            (secs / step + 1) * step
        } else {
            // One second less decides, so that a border such as 60 already
            // moves on the finer grid below it.
            let below = secs - 1;
            let step = grid_at(below);
            below / step * step
        };
        limit(next)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Sec15 => "Clip 15s",
            Self::Sec30 => "Clip 30s",
            Self::Min1 => "Clip 1m",
            Self::Min2 => "Clip 2m",
            Self::Min5 => "Clip 5m",
            Self::Custom(secs) => {
                static KEPT: LabelCache = LabelCache::new();
                KEPT.get(secs, short_text)
            }
        }
    }

    pub fn settings_label(self) -> &'static str {
        match self {
            Self::Sec15 => "15 seconds",
            Self::Sec30 => "30 seconds",
            Self::Min1 => "1 minute",
            Self::Min2 => "2 minutes",
            Self::Min5 => "5 minutes",
            Self::Custom(secs) => {
                static KEPT: LabelCache = LabelCache::new();
                KEPT.get(secs, long_text)
            }
        }
    }
}

fn limit(secs: u32) -> u32 {
    secs.clamp(ClipLength::CUSTOM_MIN, ClipLength::CUSTOM_MAX)
}

/// Distance between round lengths around `secs`.
fn grid_at(secs: u32) -> u32 {
    match secs {
        0..=59 => 5,
        60..=299 => 15,
        _ => 60,
    }
}

/// One side of `minutes:seconds`; `:30` and `2:` are fine.
fn number_or_zero(text: &str) -> Option<f64> {
    if text.is_empty() {
        Some(0.0)
    } else {
        plain_number(text)
    }
}

/// Stricter than Rust's own parser, which also takes `inf`, `1e5` and signs.
fn plain_number(text: &str) -> Option<f64> {
    if text.chars().all(|c| c.is_ascii_digit() || c == '.') {
        text.parse().ok()
    } else {
        None
    }
}

/// Adds up pairs such as `1m30s`. A last number without a unit is seconds.
fn sum_of_units(text: &str) -> Option<f64> {
    let mut rest = text;
    let mut total = 0.0;
    while !rest.is_empty() {
        let (number, after) = split_where(rest, |c| !c.is_ascii_digit() && c != '.');
        let (unit, after) = split_where(after, |c| c.is_ascii_digit() || c == '.');
        total += plain_number(number)? * unit_seconds(unit)?;
        rest = after;
    }
    Some(total)
}

/// Splits before the first character that `stop` accepts.
fn split_where(text: &str, stop: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(stop).unwrap_or(text.len()))
}

/// A missing unit can only happen at the end of the text.
fn unit_seconds(unit: &str) -> Option<f64> {
    match unit {
        "" | "s" | "sec" | "secs" | "second" | "seconds" => Some(1.0),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60.0),
        _ => None,
    }
}

fn short_text(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("Clip {s}s"),
        (m, 0) => format!("Clip {m}m"),
        (m, s) => format!("Clip {m}m {s}s"),
    }
}

fn long_text(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} seconds"),
        (1, 0) => "1 minute".to_owned(),
        (m, 0) => format!("{m} minutes"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// Texts for own lengths, made on first use. Labels are asked for on every
/// frame, so there is one fixed place per possible length: memory is bounded
/// and no thread ever waits for a lock once a text exists.
struct LabelCache([OnceLock<String>; ClipLength::CUSTOM_MAX as usize + 1]);

impl LabelCache {
    const fn new() -> Self {
        Self([const { OnceLock::new() }; ClipLength::CUSTOM_MAX as usize + 1])
    }

    fn get(&'static self, secs: u32, make: fn(u32) -> String) -> &'static str {
        let secs = limit(secs);
        self.0[secs as usize].get_or_init(|| make(secs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_lengths_are_understood() {
        let cases = [
            ("90", 90),
            ("90s", 90),
            ("1:30", 90),
            ("1m30s", 90),
            ("1m30", 90),
            ("30s1m", 90),
            ("2m", 120),
            ("2:", 120),
            ("2 MINUTES", 120),
            ("2.5 min", 150),
            ("2,5m", 150),
            ("1.5:0", 90),
            (":30", 30),
            (" 45 sec ", 45),
            ("1", 5),
            ("0.4", 5),
            ("999m", 1800),
            ("90.5", 91),
            ("1:90", 150),
        ];
        for (input, secs) in cases {
            assert_eq!(ClipLength::parse_custom(input), Some(secs), "{input:?}");
        }
    }

    #[test]
    fn nonsense_is_refused() {
        let endless = "9".repeat(400);
        let cases = [
            "", " ", "abc", "0", "0:00", ":", "m", ".", "1h", "-5", "1.2.3", "1:2:3", "1:30s",
            "1,5:0", "inf", "inf:0", "nan:1", "1e2:0", "5m²", &endless,
        ];
        for input in cases {
            assert_eq!(ClipLength::parse_custom(input), None, "{input:?}");
        }
    }

    #[test]
    fn stepping_goes_to_the_neighbouring_grid_point() {
        let cases = [
            (0, 5, 10),
            (5, 5, 10),
            (7, 5, 10),
            (12, 10, 15),
            (55, 50, 60),
            (58, 55, 60),
            (60, 55, 75),
            (62, 60, 75),
            (75, 60, 90),
            (295, 285, 300),
            (300, 285, 360),
            (301, 300, 360),
            (310, 300, 360),
            (360, 300, 420),
            (1790, 1740, 1800),
            (1800, 1740, 1800),
            (u32::MAX, 1740, 1800),
        ];
        for (from, down, up) in cases {
            assert_eq!(ClipLength::custom_step(from, false), down, "{from} down");
            assert_eq!(ClipLength::custom_step(from, true), up, "{from} up");
        }
    }

    #[test]
    fn stepping_never_skips_a_grid_point() {
        let on_grid = |s: &u32| s.is_multiple_of(grid_at(*s));
        for secs in 5..=1800 {
            let below = (5..secs).rev().find(on_grid).unwrap_or(5);
            let above = (secs + 1..=1800).find(on_grid).unwrap_or(1800);
            assert_eq!(ClipLength::custom_step(secs, false), below);
            assert_eq!(ClipLength::custom_step(secs, true), above);
        }
    }

    #[test]
    fn labels_of_own_lengths() {
        let cases = [
            (1, "Clip 5s", "5 seconds"),
            (45, "Clip 45s", "45 seconds"),
            (60, "Clip 1m", "1 minute"),
            (90, "Clip 1m 30s", "1 min 30 s"),
            (600, "Clip 10m", "10 minutes"),
            (99_999, "Clip 30m", "30 minutes"),
        ];
        for (secs, short, long) in cases {
            assert_eq!(ClipLength::Custom(secs).short_label(), short);
            assert_eq!(ClipLength::Custom(secs).settings_label(), long);
        }
    }

    #[test]
    fn a_label_is_only_made_once() {
        let first = ClipLength::Custom(77).short_label();
        let again = ClipLength::Custom(77).short_label();
        assert!(std::ptr::eq(first, again));
    }

    #[test]
    fn presets_read_like_own_lengths_of_the_same_size() {
        for preset in ClipLength::ALL {
            let own = ClipLength::Custom(preset.seconds());
            assert_eq!(preset.short_label(), own.short_label());
            assert_eq!(preset.settings_label(), own.settings_label());
            assert_ne!(preset, own);
            assert!(own.is_custom() && !preset.is_custom());
        }
    }
}
