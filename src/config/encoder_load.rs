//! Keeping the picture within what the graphics card can encode in time.
//!
//! The budget is a measured number of pixels per second; 0 means it has not
//! been measured, in which case nothing is held back.

use super::video::{pixel_rate, pixels};
use super::{AppConfig, FrameRate, Resolution, VideoCodec};
use FrameRate::{Fps120, Fps30, Fps60};
use Resolution::{P1080, P1440, P720};

/// The measurement is a little pessimistic, so slightly more is accepted.
const ACCEPTED_PERCENT: u128 = 110;

/// Whether the card keeps up with this many pixels per second.
pub fn encoder_keeps_up(pixels_per_sec: u64, budget_pixels_per_sec: u64) -> bool {
    // Wide enough that no budget can overflow.
    let accepted = u128::from(budget_pixels_per_sec) * ACCEPTED_PERCENT / 100;
    budget_pixels_per_sec == 0 || u128::from(pixels_per_sec) <= accepted
}

impl AppConfig {
    /// Whether the card keeps up with the chosen picture. `source` is the size
    /// that Native comes to; (0, 0) counts as Full HD.
    pub fn encoder_keeps_up(&self, budget_pixels_per_sec: u64, source: (u32, u32)) -> bool {
        let size = self.video.resolution.size_for(source);
        encoder_keeps_up(pixels(size) * u64::from(self.video.fps.as_u32()), budget_pixels_per_sec)
    }

    /// Lowers resolution and frame rate until the card keeps up, unless the
    /// user picked them. Returns whether anything changed.
    pub fn lower_to_encoder_speed(&mut self, budget_pixels_per_sec: u64) -> bool {
        if self.video.own_choice {
            return false;
        }
        let before = (self.video.resolution, self.video.fps);
        if budget_pixels_per_sec != 0 {
            self.avoid_untested_h264_at_120();
        }
        if !self.encoder_keeps_up(budget_pixels_per_sec, (0, 0)) {
            let (resolution, fps) = best_fit(self.video.resolution, self.video.fps, budget_pixels_per_sec);
            self.video.set_size(resolution, fps);
        }
        before != (self.video.resolution, self.video.fps)
    }

    /// Whether more than 60 fps are known to work with the current codec.
    pub fn can_use_high_fps(&self) -> bool {
        self.video.codec != VideoCodec::H264 || self.speed.h264_at_120
    }

    /// Many cards fall behind with H.264 at 120 fps whatever the pixel budget
    /// says, so it needs its own passed test.
    fn avoid_untested_h264_at_120(&mut self) {
        if self.video.fps.is_high() && !self.can_use_high_fps() {
            self.video.set_size(self.video.resolution, Fps60);
        }
    }
}

/// What to try, best first, for someone who chose this frame rate. No entry is
/// faster than the choice: lowering the load must not raise anything.
fn candidates(fps: FrameRate) -> Vec<(Resolution, FrameRate)> {
    if !fps.is_high() {
        return [P1440, P1080, P720].map(|size| (size, fps)).to_vec();
    }
    let mut all = vec![(P1080, fps), (P720, fps)];
    if fps.as_u32() > 120 {
        all.extend([(P1080, Fps120), (P720, Fps120)]);
    }
    all.push((P720, Fps60));
    all
}

fn best_fit(resolution: Resolution, fps: FrameRate, budget: u64) -> (Resolution, FrameRate) {
    let most_pixels = resolution.assumed_pixels();
    let slowest = if fps.as_u32() < 30 { fps } else { Fps30 };
    candidates(fps)
        .into_iter()
        .filter(|(size, _)| size.assumed_pixels() <= most_pixels)
        .find(|&(size, rate)| encoder_keeps_up(pixel_rate(size, rate), budget))
        .unwrap_or((P720, slowest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Resolution::{Native, K4};
    use VideoCodec::{Hevc, H264};

    #[test]
    fn ten_percent_over_is_accepted() {
        assert!(encoder_keeps_up(u64::MAX, 0));
        assert!(encoder_keeps_up(110, 100));
        assert!(!encoder_keeps_up(111, 100));
        assert!(!encoder_keeps_up(497_664_000, 250_000_000));
        assert!(encoder_keeps_up(u64::MAX, u64::MAX));
    }

    fn lowered(
        codec: VideoCodec,
        ok: bool,
        from: (Resolution, FrameRate),
        budget: u64,
    ) -> ((Resolution, FrameRate), bool) {
        let mut cfg = AppConfig {
            video: crate::config::VideoSettings { codec, ..Default::default() },
            speed: crate::config::EncoderSpeed { h264_at_120: ok, ..Default::default() },
            ..Default::default()
        };
        cfg.video.set_size(from.0, from.1);
        let changed = cfg.lower_to_encoder_speed(budget);
        assert_eq!(cfg.video.codec, codec);
        assert_eq!(cfg.video.bitrates().0, crate::config::recommended_mbps(cfg.video.resolution, cfg.video.fps));
        ((cfg.video.resolution, cfg.video.fps), changed)
    }

    #[test]
    fn hevc_is_lowered_to_the_best_that_fits() {
        let cases = [
            ((K4, Fps60), 250_000_000, (P1440, Fps60)),
            ((P1080, Fps60), 250_000_000, (P1080, Fps60)),
            ((K4, Fps120), 250_000_000, (P1080, Fps120)),
            ((K4, Fps120), 200_000_000, (P720, Fps120)),
            ((P1080, Fps120), 90_000_000, (P720, Fps60)),
            ((K4, Fps30), 200_000_000, (P1440, Fps30)),
            ((K4, Fps30), 60_000_000, (P1080, Fps30)),
            ((P1080, Fps60), 30_000_000, (P720, Fps30)),
            ((P720, Fps30), 1_000_000, (P720, Fps30)),
            ((Native, Fps60), 100_000_000, (P720, Fps60)),
            ((Native, Fps60), 125_000_000, (Native, Fps60)),
            ((K4, FrameRate::Custom(180)), 400_000_000, (P1080, FrameRate::Custom(180))),
            ((P1080, FrameRate::Custom(240)), 250_000_000, (P720, FrameRate::Custom(240))),
            ((P720, FrameRate::Custom(240)), 120_000_000, (P720, Fps120)),
            ((K4, FrameRate::Custom(50)), 200_000_000, (P1440, FrameRate::Custom(50))),
            ((P720, FrameRate::Custom(20)), 1_000_000, (P720, FrameRate::Custom(20))),
        ];
        for (from, budget, to) in cases {
            let expected = (to, from != to);
            assert_eq!(lowered(Hevc, false, from, budget), expected, "{from:?}");
        }
    }

    #[test]
    fn native_counts_with_its_real_size() {
        let mut cfg = AppConfig::default();
        cfg.video.set_size(Native, Fps60);
        let fits = |cfg: &AppConfig, source| cfg.encoder_keeps_up(250_000_000, source);
        assert!(fits(&cfg, (0, 0)) && fits(&cfg, (2560, 1440)));
        assert!(!fits(&cfg, (3840, 2160)));
        cfg.video.set_size(P1080, Fps60);
        assert!(fits(&cfg, (3840, 2160)));
    }

    #[test]
    fn h264_at_120_needs_its_own_test() {
        let from = (P1080, Fps120);
        assert_eq!(lowered(H264, true, from, 280_000_000), (from, false));
        assert_eq!(lowered(H264, false, from, 0), (from, false));
        assert_eq!(
            lowered(H264, false, from, 280_000_000),
            ((P1080, Fps60), true)
        );
        assert_eq!(lowered(H264, false, (P1080, FrameRate::Custom(90)), 280_000_000), ((P1080, Fps60), true));
        let calm = (P1080, FrameRate::Custom(50));
        assert_eq!(lowered(H264, false, calm, 280_000_000), (calm, false));
    }

    #[test]
    fn what_the_user_picked_stays() {
        let mut cfg = AppConfig::default();
        (cfg.video.resolution, cfg.video.fps, cfg.video.own_choice) = (K4, Fps120, true);
        assert!(!cfg.lower_to_encoder_speed(1_000_000));
        assert_eq!((cfg.video.resolution, cfg.video.fps), (K4, Fps120));
    }

    #[test]
    fn lowering_never_raises_anything() {
        for size in Resolution::ALL {
            for fps in FrameRate::ALL.into_iter().chain([15, 45, 90, 165, 240].map(FrameRate::Custom)) {
                for budget in (1..600).map(|m| m * 1_000_000) {
                    let ((new_size, new_fps), _) = lowered(Hevc, false, (size, fps), budget);
                    assert!(new_size.assumed_pixels() <= size.assumed_pixels());
                    assert!(new_fps.as_u32() <= fps.as_u32());
                }
            }
        }
    }
}
