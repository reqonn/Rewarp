//! Picture settings: size, codec, encoder and file type.
//!
//! Variant names are what the settings file holds. Renaming one needs an alias.

use super::choices::choices;
use super::FrameRate;

choices! {
    /// Picture size of a recording.
    Resolution {
        #[serde(alias = "720p")]
        P720 = "720p",
        #[serde(alias = "1080p")]
        P1080 = "1080p",
        #[serde(alias = "1440p")]
        P1440 = "1440p",
        #[serde(alias = "4K", alias = "2160p")]
        K4 = "4K",
        /// Whatever size the game or screen has.
        #[serde(alias = "InGame", alias = "In-Game", alias = "native")]
        Native = "Native",
    }
}

/// Stands in for a source whose size is not known.
pub(super) const FULL_HD: (u32, u32) = (1920, 1080);

impl Resolution {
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
    pub fn size_for(self, source: (u32, u32)) -> (u32, u32) {
        self.dimensions().unwrap_or_else(|| encodable(source))
    }

    /// Pixels in one frame, with Native counted as Full HD.
    pub(super) fn assumed_pixels(self) -> u64 {
        pixels(self.size_for(FULL_HD))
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

/// Pixels per second the encoder has to get through.
pub(super) fn pixel_rate(resolution: Resolution, fps: FrameRate) -> u64 {
    resolution.assumed_pixels() * u64::from(fps.as_u32())
}

/// The ready-made quality tiles. Only a shortcut for picking a resolution and
/// a frame rate, so never saved itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityTile {
    Fhd60,
    Hd60,
    Qhd60,
    Uhd60,
}

impl QualityTile {
    /// Smallest picture first, the order of the tiles.
    pub const ALL: [Self; 4] = [Self::Hd60, Self::Fhd60, Self::Qhd60, Self::Uhd60];

    pub fn title(self) -> (&'static str, &'static str) {
        let (resolution, fps) = self.parts();
        (resolution.label(), fps.label())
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

choices! {
    VideoCodec {
        Hevc = "H.265 (HEVC)",
        Av1 = "AV1",
        H264 = "H.264 (AVC)",
    }
}

impl VideoCodec {
    /// Stored with every clip in the library, so it must stay stable.
    pub fn short_name(self) -> &'static str {
        ["HEVC", "AV1", "H.264"][self as usize]
    }
}

choices! {
    /// Whether the quality or the size of the video is held steady.
    RateControl {
        Cqp = "CQP",
        Cbr = "CBR",
        Vbr = "VBR",
    }
}

/// What encoders take, in Mbit/s.
pub const MBPS_RANGE: std::ops::RangeInclusive<u32> = 5..=150;

/// The bitrate in Mbit/s that looks good in fast games. More than the sites ask
/// for, as a graphics card encodes while the game runs.
pub fn recommended_mbps(resolution: Resolution, fps: FrameRate) -> u32 {
    // At 30, 60 and 120 fps.
    let [slow, usual, fast]: [f32; 3] = match resolution {
        Resolution::P720 => [15.0, 20.0, 30.0],
        Resolution::P1080 => [20.0, 30.0, 45.0],
        // The screen may be larger or smaller than this.
        Resolution::P1440 | Resolution::Native => [35.0, 50.0, 75.0],
        Resolution::K4 => [50.0, 80.0, 120.0],
    };
    let mbps = usual * fps.grown(slow / usual, fast / usual);
    // In steps of five, like those.
    ((mbps / 5.0).round() as u32 * 5).clamp(*MBPS_RANGE.start(), *MBPS_RANGE.end())
}

/// And the maximum that goes with it, for VBR.
fn recommended_max(mbps: u32) -> u32 {
    mbps.saturating_mul(2).min(*MBPS_RANGE.end())
}

impl super::VideoSettings {
    /// Another size of the picture. The bitrates go along, except where the
    /// user has set their own.
    pub fn set_size(&mut self, resolution: Resolution, fps: FrameRate) {
        let (was, is) = (recommended_mbps(self.resolution, self.fps), recommended_mbps(resolution, fps));
        if self.mbps == was && self.max_mbps == recommended_max(was) {
            (self.mbps, self.max_mbps) = (is, recommended_max(is));
        }
        (self.resolution, self.fps) = (resolution, fps);
    }

    /// The same by hand. What people pick is what they get; the settings only warn.
    pub fn choose_size(&mut self, resolution: Resolution, fps: FrameRate) {
        self.set_size(resolution, fps);
        self.own_choice = true;
    }

    pub fn choose_rate_control(&mut self, mode: RateControl) {
        self.rate_control = mode;
        // Without room above the bitrate it would be the same as CBR.
        if mode == RateControl::Vbr && self.max_mbps <= self.mbps {
            self.max_mbps = recommended_max(self.mbps);
        }
    }

    /// For settings without a maximum. Up to 2.4.0 there was none, and the
    /// bitrate stayed at 30 for every size while CQP was chosen.
    pub(super) fn add_max(&mut self) {
        if self.rate_control.by_quality() && self.mbps == Self::default().mbps {
            self.mbps = recommended_mbps(self.resolution, self.fps);
        }
        self.max_mbps = recommended_max(self.mbps);
    }

    /// The bitrate and the most it may rise to, in Mbit/s.
    pub fn bitrates(&self) -> (u32, u32) {
        let limit = |mbps: u32| mbps.clamp(*MBPS_RANGE.start(), *MBPS_RANGE.end());
        let mbps = limit(self.mbps);
        match self.rate_control {
            RateControl::Vbr => (mbps, limit(self.max_mbps).max(mbps)),
            _ => (mbps, mbps),
        }
    }
}

impl RateControl {
    /// Goes by a quality level, not by a bitrate.
    pub fn by_quality(self) -> bool {
        self == Self::Cqp
    }
}

choices! {
    ContainerFormat {
        Mp4 = "MP4 (.mp4)",
        Mkv = "MKV (.mkv)",
    }
}

impl ContainerFormat {
    /// File extension without the dot.
    pub fn ext(self) -> &'static str {
        ["mp4", "mkv"][self as usize]
    }
}

choices! {
    SharpenLevel {
        Off = "Off",
        Light = "Light",
        Medium = "Medium",
    }
}

impl SharpenLevel {
    /// Strength handed to the sharpening filter, 0 being none.
    pub fn strength(self) -> f32 {
        [0.0, 0.42, 0.72][self as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_follows_the_source_with_even_sides() {
        let native = |w, h| Resolution::Native.size_for((w, h));
        assert_eq!(native(1366, 767), (1366, 766));
        assert_eq!(native(1, 1), (2, 2));
        assert_eq!(native(0, 1080), (1920, 1080));
        assert_eq!(Resolution::P720.size_for((9, 9)), (1280, 720));
        assert!(Resolution::Native.is_native() && !Resolution::K4.is_native());
    }

    #[test]
    fn tiles_describe_what_they_set() {
        let tiles = QualityTile::ALL.map(|q| (q.title().0, q.pixel_rate()));
        assert_eq!(
            tiles,
            [
                ("720p", 55_296_000),
                ("1080p", 124_416_000),
                ("1440p", 221_184_000),
                ("4K", 497_664_000),
            ]
        );
        assert!(QualityTile::ALL.iter().all(|q| q.title().1 == "60 fps"));
    }

    #[test]
    fn the_bitrate_goes_with_the_size_unless_it_was_set() {
        let mut video = crate::config::VideoSettings::default();
        assert_eq!(video.mbps, recommended_mbps(video.resolution, video.fps), "what a new user has");
        video.set_size(Resolution::K4, FrameRate::Fps60);
        assert_eq!((video.mbps, video.max_mbps), (80, 150));
        video.set_size(Resolution::P1080, FrameRate::Fps60);
        assert_eq!((video.mbps, video.max_mbps), (30, 60));
        video.max_mbps = 40;
        video.set_size(Resolution::P1440, FrameRate::Fps60);
        assert_eq!((video.mbps, video.max_mbps), (30, 40));
        for resolution in Resolution::ALL {
            let mbps = FrameRate::ALL.map(|fps| recommended_mbps(resolution, fps));
            assert!(mbps[0] < mbps[1] && mbps[1] < mbps[2] && MBPS_RANGE.contains(&mbps[2]));
        }
        assert_eq!(FrameRate::ALL.map(|fps| recommended_mbps(Resolution::P1440, fps)), [35, 50, 75]);
        let own = [15, 60, 90, 144, 180, 240].map(|fps| recommended_mbps(Resolution::P1080, FrameRate::Custom(fps)));
        assert_eq!(own, [15, 30, 40, 50, 55, 70]);
        assert_eq!(recommended_mbps(Resolution::K4, FrameRate::Custom(240)), 150);
    }

    #[test]
    fn vbr_has_room_above_the_bitrate() {
        let mut video = crate::config::VideoSettings { rate_control: RateControl::Cbr, mbps: 100, ..Default::default() };
        video.choose_rate_control(RateControl::Vbr);
        assert_eq!((video.mbps, video.max_mbps), (100, 150));
        (video.mbps, video.max_mbps) = (20, 25);
        video.choose_rate_control(RateControl::Vbr);
        assert_eq!((video.mbps, video.max_mbps), (20, 25), "the user's own");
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
            FrameRate::ALL.map(FrameRate::tight_label),
            ["30fps", "60fps", "120fps"]
        );
        assert_eq!(
            VideoCodec::ALL.map(VideoCodec::label),
            ["H.265 (HEVC)", "AV1", "H.264 (AVC)"]
        );
        assert_eq!(
            VideoCodec::ALL.map(VideoCodec::short_name),
            ["HEVC", "AV1", "H.264"]
        );
        assert_eq!(RateControl::ALL.map(RateControl::label), ["CQP", "CBR", "VBR"]);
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
