//! The choices in the settings, with their names.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    #[serde(alias = "720p")]
    P720,
    #[serde(alias = "1080p")]
    P1080,
    #[serde(alias = "1440p")]
    P1440,
    #[serde(alias = "4K", alias = "2160p")]
    K4,
    #[serde(alias = "InGame", alias = "In-Game", alias = "native")]
    Native,
}

impl Resolution {
    pub const ALL: [Resolution; 5] = [
        Resolution::P720,
        Resolution::P1080,
        Resolution::P1440,
        Resolution::K4,
        Resolution::Native,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Resolution::P720 => "720p",
            Resolution::P1080 => "1080p",
            Resolution::P1440 => "1440p",
            Resolution::K4 => "4K",
            Resolution::Native => "Native",
        }
    }

    pub fn sublabel(self) -> Option<&'static str> {
        match self {
            Resolution::Native => Some("Matches active screen or game resolution (1:1)"),
            _ => None,
        }
    }

    pub fn is_native(self) -> bool {
        self == Resolution::Native
    }

    pub fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Resolution::P720 => Some((1280, 720)),
            Resolution::P1080 => Some((1920, 1080)),
            Resolution::P1440 => Some((2560, 1440)),
            Resolution::K4 => Some((3840, 2160)),
            Resolution::Native => None,
        }
    }

    pub fn resolve_native_dimensions(source: (u32, u32)) -> (u32, u32) {
        if source.0 == 0 || source.1 == 0 {
            return (1920, 1080);
        }
        let even = |v: u32| (v.max(2)) & !1;
        (even(source.0), even(source.1))
    }

    pub fn resolved_dimensions(self, source: (u32, u32)) -> (u32, u32) {
        if self.is_native() {
            Self::resolve_native_dimensions(source)
        } else {
            self.dimensions().unwrap_or((1920, 1080))
        }
    }

    pub fn pixel_count(self) -> u64 {
        match self.dimensions() {
            Some((w, h)) => w as u64 * h as u64,
            None => 1920 * 1080,
        }
    }

    pub fn resolved_pixel_count(self, source: (u32, u32)) -> u64 {
        let (w, h) = self.resolved_dimensions(source);
        (w as u64).saturating_mul(h as u64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    Fps30,
    Fps60,
    Fps120,
}

impl FrameRate {
    pub const ALL: [FrameRate; 3] = [FrameRate::Fps30, FrameRate::Fps60, FrameRate::Fps120];

    pub fn as_u32(self) -> u32 {
        match self {
            FrameRate::Fps30 => 30,
            FrameRate::Fps60 => 60,
            FrameRate::Fps120 => 120,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FrameRate::Fps30 => "30 fps",
            FrameRate::Fps60 => "60 fps",
            FrameRate::Fps120 => "120 fps",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            FrameRate::Fps30 => "30fps",
            FrameRate::Fps60 => "60fps",
            FrameRate::Fps120 => "120fps",
        }
    }

    pub fn pixel_rate(self, res: Resolution) -> u64 {
        res.pixel_count() * self.as_u32() as u64
    }

    pub fn pixel_rate_for(self, res: Resolution, source: (u32, u32)) -> u64 {
        res.resolved_pixel_count(source) * self.as_u32() as u64
    }
}

pub const ENCODE_BUDGET_TOLERANCE_PCT: u64 = 110;

pub fn fits_encode_budget(pixels_per_sec: u64, budget_pixels_per_sec: u64) -> bool {
    budget_pixels_per_sec == 0
        || pixels_per_sec <= budget_pixels_per_sec.saturating_mul(ENCODE_BUDGET_TOLERANCE_PCT) / 100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoQuality {
    Fhd60,
    Hd60,
    Qhd60,
    Uhd60,
}

impl VideoQuality {
    pub const ALL: [VideoQuality; 4] = [
        VideoQuality::Hd60,
        VideoQuality::Fhd60,
        VideoQuality::Qhd60,
        VideoQuality::Uhd60,
    ];

    /// Resolution and frame rate as shown on the quality tiles.
    pub fn title(self) -> (&'static str, &'static str) {
        match self {
            VideoQuality::Fhd60 => ("1080p", "60 fps"),
            VideoQuality::Hd60 => ("720p", "60 fps"),
            VideoQuality::Qhd60 => ("1440p", "60 fps"),
            VideoQuality::Uhd60 => ("4K", "60 fps"),
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            VideoQuality::Fhd60 => "Sharp and light",
            VideoQuality::Hd60 => "Smallest files",
            VideoQuality::Qhd60 => "More detail",
            VideoQuality::Uhd60 => "Most detail, big files",
        }
    }

    pub fn parts(self) -> (Resolution, FrameRate) {
        match self {
            VideoQuality::Fhd60 => (Resolution::P1080, FrameRate::Fps60),
            VideoQuality::Hd60 => (Resolution::P720, FrameRate::Fps60),
            VideoQuality::Qhd60 => (Resolution::P1440, FrameRate::Fps60),
            VideoQuality::Uhd60 => (Resolution::K4, FrameRate::Fps60),
        }
    }

    pub fn pixel_rate(self) -> u64 {
        let (res, fps) = self.parts();
        fps.pixel_rate(res)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    Hevc,
    Av1,
    H264,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 3] = [VideoCodec::Hevc, VideoCodec::Av1, VideoCodec::H264];

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::Hevc => "HEVC / H.265",
            VideoCodec::Av1 => "AV1 (Hardware)",
            VideoCodec::H264 => "AVC / H.264",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            VideoCodec::Hevc => "HEVC",
            VideoCodec::Av1 => "AV1",
            VideoCodec::H264 => "H.264",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncoderPreference {
    Auto,
    Nvenc,
    Amf,
    Qsv,
}

impl EncoderPreference {
    pub const ALL: [EncoderPreference; 4] = [
        EncoderPreference::Auto,
        EncoderPreference::Nvenc,
        EncoderPreference::Amf,
        EncoderPreference::Qsv,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EncoderPreference::Auto => "Auto (GPU Vendor)",
            EncoderPreference::Nvenc => "NVIDIA NVENC",
            EncoderPreference::Amf => "AMD AMF",
            EncoderPreference::Qsv => "Intel QuickSync",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateControl {
    Cqp,
    Cbr,
}

impl RateControl {
    pub fn label(self) -> &'static str {
        match self {
            RateControl::Cqp => "CQP (Quality)",
            RateControl::Cbr => "CBR (Bitrate)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerFormat {
    Mp4,
    Mkv,
}

impl ContainerFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ContainerFormat::Mp4 => "mp4",
            ContainerFormat::Mkv => "mkv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ContainerFormat::Mp4 => "MP4 (.mp4)",
            ContainerFormat::Mkv => "MKV (.mkv)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipLength {
    Sec15,
    Sec30,
    Min1,
    Min2,
    Min5,
    /// Any length in seconds, [`ClipLength::CUSTOM_MIN`]..=[`ClipLength::CUSTOM_MAX`].
    Custom(u32),
}

impl ClipLength {
    pub const CUSTOM_MIN: u32 = 5;
    pub const CUSTOM_MAX: u32 = 30 * 60;

    pub const ALL: [ClipLength; 5] = [
        ClipLength::Sec15,
        ClipLength::Sec30,
        ClipLength::Min1,
        ClipLength::Min2,
        ClipLength::Min5,
    ];

    pub fn seconds(self) -> u32 {
        match self {
            ClipLength::Sec15 => 15,
            ClipLength::Sec30 => 30,
            ClipLength::Min1 => 60,
            ClipLength::Min2 => 120,
            ClipLength::Min5 => 300,
            ClipLength::Custom(s) => s.clamp(Self::CUSTOM_MIN, Self::CUSTOM_MAX),
        }
    }

    pub fn is_custom(self) -> bool {
        matches!(self, ClipLength::Custom(_))
    }

    /// Reads a typed length: "90", "90s", "1:30", "2m", "2.5m", "1m30s" or
    /// "2 min". Bare numbers are seconds. The result is clamped to the custom
    /// range; `None` when it is not a length at all.
    pub fn parse_custom(input: &str) -> Option<u32> {
        let s: String = input.trim().to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
        if s.is_empty() {
            return None;
        }
        let secs: f64 = if let Some((m, sec)) = s.split_once(':') {
            let m: f64 = if m.is_empty() { 0.0 } else { m.parse().ok()? };
            let sec: f64 = if sec.is_empty() { 0.0 } else { sec.parse().ok()? };
            m * 60.0 + sec
        } else {
            // Number + unit pairs: "1m30s", "2min", "45sec", "90".
            let mut total = 0.0;
            let mut num = String::new();
            let mut chars = s.chars().peekable();
            while let Some(c) = chars.next() {
                if c.is_ascii_digit() || c == '.' || c == ',' {
                    num.push(if c == ',' { '.' } else { c });
                    continue;
                }
                let mut unit = c.to_string();
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphabetic() {
                        unit.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let v: f64 = num.parse().ok()?;
                num.clear();
                total += match unit.as_str() {
                    "s" | "sec" | "secs" | "second" | "seconds" => v,
                    "m" | "min" | "mins" | "minute" | "minutes" => v * 60.0,
                    _ => return None,
                };
            }
            if !num.is_empty() {
                total += num.parse::<f64>().ok()?;
            }
            total
        };
        if !secs.is_finite() || secs <= 0.0 {
            return None;
        }
        Some((secs.round() as u32).clamp(Self::CUSTOM_MIN, Self::CUSTOM_MAX))
    }

    /// The next custom length up or down from `secs`: 5 s steps to 1 min,
    /// 15 s to 5 min, then 1 min.
    pub fn custom_step(secs: u32, up: bool) -> u32 {
        let step = |s: u32| if s < 60 { 5 } else if s < 300 { 15 } else { 60 };
        let next = if up { secs + step(secs) } else { secs.saturating_sub(step(secs.saturating_sub(1))) };
        (next - next % step(next)).clamp(Self::CUSTOM_MIN, Self::CUSTOM_MAX)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            ClipLength::Sec15 => "Clip 15s",
            ClipLength::Sec30 => "Clip 30s",
            ClipLength::Min1 => "Clip 1m",
            ClipLength::Min2 => "Clip 2m",
            ClipLength::Min5 => "Clip 5m",
            ClipLength::Custom(s) => custom_label(s, true),
        }
    }

    pub fn settings_label(self) -> &'static str {
        match self {
            ClipLength::Sec15 => "15 seconds",
            ClipLength::Sec30 => "30 seconds",
            ClipLength::Min1 => "1 minute",
            ClipLength::Min2 => "2 minutes",
            ClipLength::Min5 => "5 minutes",
            ClipLength::Custom(s) => custom_label(s, false),
        }
    }
}

/// "1m 30s" (short, for the top bar) or "1 min 30 s". Cached per value so
/// the labels can stay `&'static` like the presets'.
pub(super) fn custom_label(secs: u32, short: bool) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(u32, bool), &'static str>>> = OnceLock::new();
    let secs = secs.clamp(ClipLength::CUSTOM_MIN, ClipLength::CUSTOM_MAX);
    let mut map = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    map.entry((secs, short)).or_insert_with(|| {
        let (m, s) = (secs / 60, secs % 60);
        let text = match (short, m, s) {
            (true, 0, s) => format!("Clip {s}s"),
            (true, m, 0) => format!("Clip {m}m"),
            (true, m, s) => format!("Clip {m}m {s}s"),
            (false, 0, s) => format!("{s} seconds"),
            (false, 1, 0) => "1 minute".to_owned(),
            (false, m, 0) => format!("{m} minutes"),
            (false, m, s) => format!("{m} min {s} s"),
        };
        Box::leak(text.into_boxed_str())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharpenLevel {
    Off,
    Light,
    Medium,
}

impl SharpenLevel {
    pub const ALL: [Self; 3] = [Self::Off, Self::Light, Self::Medium];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Light => "Light",
            Self::Medium => "Medium",
        }
    }

    pub fn strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 0.42,
            Self::Medium => 0.72,
        }
    }
}

/// A sound effect that can be switched off.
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
    pub const ALL: [Self; 6] = [Self::Clip, Self::Screenshot, Self::Bookmark, Self::Recording, Self::Countdown, Self::Microphone];

    pub const fn label(self) -> &'static str {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EcoMode {
    #[default]
    Auto,
    On,
    Off,
}

impl EcoMode {
    pub const ALL: [EcoMode; 3] = [EcoMode::Auto, EcoMode::On, EcoMode::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

/// Which moments automatic clips are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AutoClipMoments {
    /// Every kill and every round won.
    #[default]
    Everything,
    /// Two kills or more in a row.
    Multikills,
    /// Aces and penta kills only.
    Aces,
}

impl AutoClipMoments {
    pub const ALL: [AutoClipMoments; 3] = [Self::Everything, Self::Multikills, Self::Aces];

    pub fn label(self) -> &'static str {
        match self {
            Self::Everything => "Every kill",
            Self::Multikills => "Multikills",
            Self::Aces => "Aces and pentas",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AppLanguage {
    #[default]
    English,
    Deutsch,
    Greek,
}

impl AppLanguage {
    pub const ALL: [AppLanguage; 3] = [
        AppLanguage::English,
        AppLanguage::Deutsch,
        AppLanguage::Greek,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AppLanguage::English => "English",
            AppLanguage::Deutsch => "Deutsch",
            AppLanguage::Greek => "Ελληνικά",
        }
    }
}
