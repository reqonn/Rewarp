//! Picture settings: size, frame rate, codec, encoder and file type.
//!
//! Variant names are what the settings file holds. Renaming one needs an alias.

use serde::{Deserialize, Serialize};

/// Picture size of a recording.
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
    /// Whatever size the game or screen has.
    #[serde(alias = "InGame", alias = "In-Game", alias = "native")]
    Native,
}

/// Stands in for a source whose size is not known.
pub(super) const FULL_HD: (u32, u32) = (1920, 1080);

impl Resolution {
    pub const ALL: [Self; 5] = [Self::P720, Self::P1080, Self::P1440, Self::K4, Self::Native];

    pub fn label(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::K4 => "4K",
            Self::Native => "Native",
        }
    }

    pub fn is_native(self) -> bool {
        self == Self::Native
    }

    /// The fixed size, or `None` when it depends on the source.
    pub fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::P720 => Some((1280, 720)),
            Self::P1080 => Some(FULL_HD),
            Self::P1440 => Some((2560, 1440)),
            Self::K4 => Some((3840, 2160)),
            Self::Native => None,
        }
    }

    /// The size that is really recorded from a source of the given size.
    pub fn resolved_dimensions(self, source: (u32, u32)) -> (u32, u32) {
        self.dimensions().unwrap_or_else(|| encodable(source))
    }

    /// Pixels in one frame, with Native counted as Full HD.
    pub(super) fn assumed_pixels(self) -> u64 {
        pixels(self.resolved_dimensions(FULL_HD))
    }
}

/// Video encoders only take even sides, and a side of 0 means the source
/// has not reported its size yet.
fn encodable((width, height): (u32, u32)) -> (u32, u32) {
    if width == 0 || height == 0 {
        return FULL_HD;
    }
    let even = |side: u32| (side & !1).max(2);
    (even(width), even(height))
}

pub(super) fn pixels((width, height): (u32, u32)) -> u64 {
    u64::from(width) * u64::from(height)
}

/// Frames per second of a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    Fps30,
    Fps60,
    Fps120,
}

impl FrameRate {
    pub const ALL: [Self; 3] = [Self::Fps30, Self::Fps60, Self::Fps120];

    pub fn as_u32(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Fps120 => 120,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fps30 => "30 fps",
            Self::Fps60 => "60 fps",
            Self::Fps120 => "120 fps",
        }
    }

    /// For places where the frame rate follows a resolution.
    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Fps30 => "30fps",
            Self::Fps60 => "60fps",
            Self::Fps120 => "120fps",
        }
    }
}

/// Pixels per second the encoder has to get through.
pub(super) fn pixel_rate(resolution: Resolution, fps: FrameRate) -> u64 {
    resolution.assumed_pixels() * u64::from(fps.as_u32())
}

/// The ready-made quality tiles. Only a shortcut for picking a resolution and
/// a frame rate, so never saved itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoQuality {
    Fhd60,
    Hd60,
    Qhd60,
    Uhd60,
}

impl VideoQuality {
    /// Smallest picture first, the order of the tiles.
    pub const ALL: [Self; 4] = [Self::Hd60, Self::Fhd60, Self::Qhd60, Self::Uhd60];

    pub fn title(self) -> (&'static str, &'static str) {
        let (resolution, fps) = self.parts();
        (resolution.label(), fps.label())
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Hd60 => "Smallest files",
            Self::Fhd60 => "Sharp and light",
            Self::Qhd60 => "More detail",
            Self::Uhd60 => "Most detail, big files",
        }
    }

    pub fn parts(self) -> (Resolution, FrameRate) {
        let resolution = match self {
            Self::Hd60 => Resolution::P720,
            Self::Fhd60 => Resolution::P1080,
            Self::Qhd60 => Resolution::P1440,
            Self::Uhd60 => Resolution::K4,
        };
        (resolution, FrameRate::Fps60)
    }

    pub fn pixel_rate(self) -> u64 {
        let (resolution, fps) = self.parts();
        pixel_rate(resolution, fps)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    Hevc,
    Av1,
    H264,
}

impl VideoCodec {
    pub const ALL: [Self; 3] = [Self::Hevc, Self::Av1, Self::H264];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hevc => "HEVC / H.265",
            Self::Av1 => "AV1 (Hardware)",
            Self::H264 => "AVC / H.264",
        }
    }

    /// Stored with every clip in the library, so it must stay stable.
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
            Self::H264 => "H.264",
        }
    }
}

/// Which maker's hardware encoder to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncoderPreference {
    Auto,
    Nvenc,
    Amf,
    Qsv,
}

impl EncoderPreference {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (GPU Vendor)",
            Self::Nvenc => "NVIDIA NVENC",
            Self::Amf => "AMD AMF",
            Self::Qsv => "Intel QuickSync",
        }
    }
}

/// Whether the quality or the size of the video is held steady.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateControl {
    Cqp,
    Cbr,
}

impl RateControl {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cqp => "CQP (Quality)",
            Self::Cbr => "CBR (Bitrate)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerFormat {
    Mp4,
    Mkv,
}

impl ContainerFormat {
    /// File extension without the dot.
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 (.mp4)",
            Self::Mkv => "MKV (.mkv)",
        }
    }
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

    /// Strength handed to the sharpening filter, 0 being none.
    pub fn strength(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Light => 0.42,
            Self::Medium => 0.72,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_follows_the_source_with_even_sides() {
        let native = |w, h| Resolution::Native.resolved_dimensions((w, h));
        assert_eq!(native(1366, 767), (1366, 766));
        assert_eq!(native(1, 1), (2, 2));
        assert_eq!(native(0, 1080), (1920, 1080));
        assert_eq!(Resolution::P720.resolved_dimensions((9, 9)), (1280, 720));
        assert!(Resolution::Native.is_native() && !Resolution::K4.is_native());
    }

    #[test]
    fn tiles_describe_what_they_set() {
        let tiles = VideoQuality::ALL.map(|q| (q.title().0, q.subtitle(), q.pixel_rate()));
        assert_eq!(
            tiles,
            [
                ("720p", "Smallest files", 55_296_000),
                ("1080p", "Sharp and light", 124_416_000),
                ("1440p", "More detail", 221_184_000),
                ("4K", "Most detail, big files", 497_664_000),
            ]
        );
        assert!(VideoQuality::ALL.iter().all(|q| q.title().1 == "60 fps"));
    }

    #[test]
    fn labels_are_as_shown_in_the_app() {
        assert_eq!(
            Resolution::ALL.map(Resolution::label),
            ["720p", "1080p", "1440p", "4K", "Native"]
        );
        assert_eq!(
            FrameRate::ALL.map(FrameRate::label),
            ["30 fps", "60 fps", "120 fps"]
        );
        assert_eq!(
            FrameRate::ALL.map(FrameRate::compact_label),
            ["30fps", "60fps", "120fps"]
        );
        assert_eq!(
            VideoCodec::ALL.map(VideoCodec::label),
            ["HEVC / H.265", "AV1 (Hardware)", "AVC / H.264"]
        );
        assert_eq!(
            VideoCodec::ALL.map(VideoCodec::short_name),
            ["HEVC", "AV1", "H.264"]
        );
        assert_eq!(EncoderPreference::Auto.label(), "Auto (GPU Vendor)");
        assert_eq!(EncoderPreference::Nvenc.label(), "NVIDIA NVENC");
        assert_eq!(EncoderPreference::Amf.label(), "AMD AMF");
        assert_eq!(EncoderPreference::Qsv.label(), "Intel QuickSync");
        assert_eq!(RateControl::Cqp.label(), "CQP (Quality)");
        assert_eq!(RateControl::Cbr.label(), "CBR (Bitrate)");
        assert_eq!(ContainerFormat::Mp4.ext(), "mp4");
        assert_eq!(ContainerFormat::Mp4.label(), "MP4 (.mp4)");
        assert_eq!(ContainerFormat::Mkv.ext(), "mkv");
        assert_eq!(ContainerFormat::Mkv.label(), "MKV (.mkv)");
        assert_eq!(
            SharpenLevel::ALL.map(|s| (s.label(), s.strength())),
            [("Off", 0.0), ("Light", 0.42), ("Medium", 0.72)]
        );
    }
}
