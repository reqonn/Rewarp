//! How big a clip will be and how much memory the replay needs.

use super::normalize::{allowed_post_buffer, QP_RANGE};
use super::video::{pixels, FULL_HD};
use crate::ring_buffer::Room;
use super::{AppConfig, FrameRate, RateControl, Resolution, VideoCodec, VideoSettings};

const BYTES_PER_MB: u64 = 1024 * 1024;
/// Room for everything that is neither picture nor sound.
const SPARE_MB: u64 = 16;
const SMALLEST_RING_MB: u64 = 48;
/// The ring may always grow to this, also when the PC's memory is unknown.
const CEILING_FLOOR_MB: u64 = 1024;

impl AppConfig {
    /// Seconds in one clip, including those after the key press.
    pub fn total_replay_window_secs(&self) -> u32 {
        self.replay.length.seconds() + allowed_post_buffer(self.replay.after_secs)
    }

    /// Expected size of a clip. Native is as large as `screen`.
    pub fn estimated_clip_mb(&self, screen: (u32, u32)) -> u32 {
        self.mb_of(&self.video, screen)
    }

    /// The same with another size of the picture.
    pub fn estimated_clip_mb_at(&self, resolution: Resolution, fps: FrameRate) -> u32 {
        let mut video = self.video.clone();
        video.set_size(resolution, fps);
        self.mb_of(&video, FULL_HD)
    }

    /// Memory the replay is expected to take, for showing to the user.
    pub fn replay_ram_estimate_mb(&self, screen: (u32, u32)) -> u64 {
        self.needed_mb(screen).min(self.chosen_mb())
    }

    /// The user's own limit for the memory of the replay.
    fn chosen_mb(&self) -> u64 {
        match self.limits.replay_mb {
            0 => u64::MAX,
            mb => u64::from(mb).max(SMALLEST_RING_MB),
        }
    }

    /// Upper limits for the replay. Real use follows the real bitrate, so they
    /// can be generous. What the memory has no room for waits on the drive.
    pub fn replay_room(&self, source: (u32, u32)) -> Room {
        let ram = crate::win_ffi::physical_memory_bytes();
        let bytes = |mb: u64| usize::try_from(mb.saturating_mul(BYTES_PER_MB)).unwrap_or(usize::MAX);
        let memory = self.ring_budget_mb(source, ram).min(self.chosen_mb());
        Room { total: bytes(self.wish_mb(source).max(memory)), memory: bytes(memory) }
    }

    /// Quality mode can go far above its average in busy scenes, hence the
    /// larger reserve. The need beats the ceiling: with less than that the
    /// clip would come out too short. Only where it would choke the whole PC
    /// is a shorter clip better.
    fn ring_budget_mb(&self, source: (u32, u32), ram_bytes: u64) -> u64 {
        self.wish_mb(source).min(ring_ceiling_mb(ram_bytes))
            .max(self.needed_mb(source).min(most_mb(ram_bytes)))
            .max(SMALLEST_RING_MB)
    }

    fn wish_mb(&self, source: (u32, u32)) -> u64 {
        let reserve_percent = match self.video.rate_control {
            RateControl::Cqp => 300,
            // Room for a clip that is busy from start to end.
            RateControl::Vbr => {
                let (mbps, most) = self.video.bitrates();
                u64::from(most * 125 / mbps)
            }
            RateControl::Cbr => 125,
        };
        let clip = u64::from(self.estimated_clip_mb(source));
        clip * reserve_percent / 100 + self.sound_mb() + SPARE_MB
    }

    fn needed_mb(&self, source: (u32, u32)) -> u64 {
        u64::from(self.estimated_clip_mb(source)) + self.sound_mb() + SPARE_MB
    }

    fn sound_mb(&self) -> u64 {
        u64::from(self.total_replay_window_secs()) * 384 / 1024
    }

    fn mb_of(&self, video: &VideoSettings, source: (u32, u32)) -> u32 {
        let seconds = self.total_replay_window_secs() as f32;
        (video.megabits_per_sec(source) * seconds / 8.0).round() as u32
    }
}

impl VideoSettings {
    fn megabits_per_sec(&self, source: (u32, u32)) -> f32 {
        match self.rate_control {
            RateControl::Vbr | RateControl::Cbr => self.mbps as f32,
            RateControl::Cqp => {
                let rate = 24.0
                    * size_factor(self.resolution, source)
                    * fps_factor(self.fps)
                    * codec_factor(self.codec)
                    * quality_factor(self.quality);
                rate.clamp(4.0, 120.0)
            }
        }
    }
}

/// Half of the PC's memory, for lengths that need so much. 0 is unknown.
fn most_mb(ram_bytes: u64) -> u64 {
    if ram_bytes == 0 { u64::MAX } else { ram_bytes / BYTES_PER_MB / 2 }
}

/// A quarter of the PC's memory at most; the rest is for the game.
fn ring_ceiling_mb(ram_bytes: u64) -> u64 {
    (ram_bytes / BYTES_PER_MB / 4).max(CEILING_FLOOR_MB)
}

/// Bigger pictures compress better, so this grows slower than the pixels.
fn size_factor(resolution: Resolution, source: (u32, u32)) -> f32 {
    match resolution {
        Resolution::P720 => 0.55,
        Resolution::P1080 => 1.0,
        Resolution::P1440 => 1.6,
        Resolution::K4 => 2.8,
        Resolution::Native => {
            let recorded = pixels(resolution.resolved_dimensions(source)) as f32;
            (recorded / pixels(FULL_HD) as f32).clamp(0.45, 3.0)
        }
    }
}

fn fps_factor(fps: FrameRate) -> f32 {
    match fps {
        FrameRate::Fps30 => 0.65,
        FrameRate::Fps60 => 1.0,
        FrameRate::Fps120 => 1.55,
    }
}

fn codec_factor(codec: VideoCodec) -> f32 {
    match codec {
        VideoCodec::Hevc => 1.0,
        VideoCodec::Av1 => 0.80,
        VideoCodec::H264 => 1.35,
    }
}

/// Six steps of QP halve or double the bitrate. Covers every QP that can be
/// set, so the estimate moves along the whole slider.
fn quality_factor(qp: u32) -> f32 {
    let qp = qp.clamp(*QP_RANGE.start(), *QP_RANGE.end());
    ((20.0 - qp as f32) / 6.0).exp2()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ClipLength;

    const GB: u64 = 1024 * BYTES_PER_MB;

    fn with(change: impl FnOnce(&mut AppConfig)) -> AppConfig {
        let mut cfg = AppConfig::default();
        change(&mut cfg);
        cfg
    }

    #[track_caller]
    fn check(change: impl FnOnce(&mut AppConfig), clip: u32, ram: u64, ring: u64) {
        let cfg = with(change);
        assert_eq!(cfg.estimated_clip_mb(FULL_HD), clip);
        assert_eq!(cfg.replay_ram_estimate_mb(FULL_HD), ram);
        assert_eq!(cfg.ring_budget_mb(FULL_HD, 32 * GB), ring);
    }

    #[test]
    fn estimates_per_setting() {
        check(|_| (), 101, 128, 330);
        check(|c| c.video.quality = 20, 90, 117, 297);
        check(|c| c.video.quality = 14, 180, 207, 567);
        check(|c| c.video.quality = 28, 36, 63, 135);
        check(|c| c.video.resolution = Resolution::P720, 56, 83, 195);
        check(|c| c.video.resolution = Resolution::P1440, 162, 189, 513);
        check(|c| c.video.resolution = Resolution::K4, 283, 310, 876);
        check(|c| c.video.fps = FrameRate::Fps30, 66, 93, 225);
        check(|c| c.video.fps = FrameRate::Fps120, 157, 184, 498);
        check(|c| c.video.codec = VideoCodec::Av1, 81, 108, 270);
        check(|c| c.video.codec = VideoCodec::H264, 136, 163, 435);
        check(|c| c.replay.length = ClipLength::Min2, 404, 465, 1273);
        check(|c| c.replay.after_secs = 10, 135, 166, 436);
        check(|c| c.video.rate_control = RateControl::Cbr, 113, 140, 168);
        // Twice the bitrate at most, and the replay has room for that.
        check(|c| c.video.rate_control = RateControl::Vbr, 113, 140, 309);
    }

    #[test]
    fn a_tile_tells_the_size_it_gives() {
        for mode in RateControl::ALL {
            let mut cfg = with(|c| c.video.rate_control = mode);
            let told = cfg.estimated_clip_mb_at(Resolution::K4, FrameRate::Fps60);
            cfg.video.set_size(Resolution::K4, FrameRate::Fps60);
            assert_eq!(told, cfg.estimated_clip_mb(FULL_HD));
            assert!(told > with(|_| ()).estimated_clip_mb(FULL_HD));
        }
    }

    #[test]
    fn the_whole_quality_range_counts() {
        check(|c| c.video.quality = 14, 180, 207, 567);
        check(|c| c.video.quality = 32, 23, 50, 96);
        let sizes: Vec<u32> = QP_RANGE
            .map(|qp| with(|c| c.video.quality = qp).estimated_clip_mb(FULL_HD))
            .collect();
        assert!(sizes.windows(2).all(|pair| pair[0] > pair[1]));
        assert_eq!(with(|c| c.video.quality = 0).estimated_clip_mb(FULL_HD), 180);
        assert_eq!(with(|c| c.video.quality = 99).estimated_clip_mb(FULL_HD), 23);
    }

    #[test]
    fn the_bitrate_has_limits() {
        let highest = |c: &mut AppConfig| {
            c.video.resolution = Resolution::K4;
            c.video.fps = FrameRate::Fps120;
            c.video.codec = VideoCodec::H264;
            c.video.quality = 14;
            c.replay.length = ClipLength::Min1;
        };
        check(highest, 900, 938, 2738);
        let lowest = |c: &mut AppConfig| {
            c.video.resolution = Resolution::P720;
            c.video.fps = FrameRate::Fps30;
            c.video.codec = VideoCodec::Av1;
            c.video.quality = 28;
            c.replay.length = ClipLength::Min1;
        };
        check(lowest, 30, 68, 128);
    }

    #[test]
    fn native_follows_the_source() {
        let cfg = with(|c| c.video.resolution = Resolution::Native);
        assert_eq!(cfg.estimated_clip_mb((1280, 720)), 45);
        assert_eq!(cfg.ring_budget_mb((1280, 720), 0), 162);
        assert_eq!(cfg.estimated_clip_mb((3840, 2160)), 303);
        assert_eq!(cfg.ring_budget_mb((3840, 2160), 0), 936);
    }

    #[test]
    fn memory_of_the_pc_limits_the_ring() {
        let cfg = with(|c| {
            c.video.rate_control = RateControl::Cbr;
            c.replay.length = ClipLength::Custom(1800);
        });
        assert_eq!(cfg.replay_ram_estimate_mb(FULL_HD), 7441);
        for (gb, ring) in [(32, 8192), (16, 7441), (8, 4096), (0, 7441)] {
            assert_eq!(cfg.ring_budget_mb(FULL_HD, gb * GB), ring);
        }
    }

    #[test]
    fn extreme_values_do_not_break_anything() {
        let tiny = with(|c| {
            c.video.rate_control = RateControl::Cbr;
            c.video.mbps = 0;
        });
        assert_eq!(tiny.replay_room(FULL_HD).memory as u64, 48 * BYTES_PER_MB);
        let huge = with(|c| {
            c.video.rate_control = RateControl::Cbr;
            c.video.mbps = u32::MAX;
        });
        assert!(huge.replay_room(FULL_HD).memory > 0);
    }

    #[test]
    fn a_limit_for_the_memory_does_not_shorten_the_clip() {
        let free = with(|_| ());
        let limited = with(|c| c.limits.replay_mb = 64);
        let (free, room) = (free.replay_room(FULL_HD), limited.replay_room(FULL_HD));
        assert_eq!((room.total, room.memory), (free.total, 64 << 20));
        assert_eq!(limited.replay_ram_estimate_mb(FULL_HD), 64);
        assert_eq!(with(|c| c.limits.replay_mb = 9000).replay_room(FULL_HD), free);
    }

    #[test]
    fn only_offered_post_buffers_count() {
        let window = |secs| with(|c| c.replay.after_secs = secs).total_replay_window_secs();
        assert_eq!((window(10), window(7), window(15)), (40, 30, 45));
    }
}
