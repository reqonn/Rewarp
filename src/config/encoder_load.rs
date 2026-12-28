//! Keeping the picture within what the graphics card can encode in time.
//!
//! The budget is a measured number of pixels per second; 0 means it has not
//! been measured, in which case nothing is held back.

use super::video::pixel_rate;
use super::{AppConfig, FrameRate, Resolution, VideoCodec};
use FrameRate::{Fps120, Fps30, Fps60};
use Resolution::{P1080, P1440, P720};

/// The measurement is a little pessimistic, so slightly more is accepted.
const ACCEPTED_PERCENT: u128 = 110;

/// Whether the card keeps up with this many pixels per second.
pub fn fits_encode_budget(pixels_per_sec: u64, budget_pixels_per_sec: u64) -> bool {
    // Wide enough that no budget can overflow.
    let accepted = u128::from(budget_pixels_per_sec) * ACCEPTED_PERCENT / 100;
    budget_pixels_per_sec == 0 || u128::from(pixels_per_sec) <= accepted
}

impl AppConfig {
    /// Whether the card keeps up with the chosen picture. Native counts as
    /// Full HD because the source is not known here.
    pub fn fits_encode_budget(&self, budget_pixels_per_sec: u64) -> bool {
        fits_encode_budget(pixel_rate(self.video.resolution, self.video.fps), budget_pixels_per_sec)
    }

    /// Lowers resolution and frame rate until the card keeps up, unless the
    /// user picked them. Returns whether anything changed.
    pub fn downgrade_to_encode_budget(&mut self, budget_pixels_per_sec: u64) -> bool {
        if self.video.own_choice {
            return false;
        }
        let before = (self.video.resolution, self.video.fps);
        if budget_pixels_per_sec != 0 {
            self.avoid_untested_h264_at_120();
        }
        if !self.fits_encode_budget(budget_pixels_per_sec) {
            let (resolution, fps) = best_fit(self.video.resolution, self.video.fps, budget_pixels_per_sec);
            self.video.set_size(resolution, fps);
        }
        before != (self.video.resolution, self.video.fps)
    }

    /// Whether 120 fps are known to work with the current codec.
    pub fn can_use_120fps(&self) -> bool {
        self.video.codec != VideoCodec::H264 || self.speed.h264_at_120
    }

    /// Many cards fall behind with H.264 at 120 fps whatever the pixel budget
    /// says, so it needs its own passed test.
    fn avoid_untested_h264_at_120(&mut self) {
        if self.video.fps.as_u32() == 120 && !self.can_use_120fps() {
            self.video.set_size(self.video.resolution, Fps60);
        }
    }
}

/// What to try, best first, for someone who chose this frame rate. No entry is
/// faster than the choice: lowering the load must not raise anything.
fn best_fit(resolution: Resolution, fps: FrameRate, budget: u64) -> (Resolution, FrameRate) {
    let most_pixels = resolution.assumed_pixels();
    let choices = match fps {
        Fps120 => [(P1080, fps), (P720, fps), (P720, Fps60)],
        _ => [(P1440, fps), (P1080, fps), (P720, fps)],
    };
    choices.into_iter()
        .filter(|(size, _)| size.assumed_pixels() <= most_pixels)
        .find(|&(size, rate)| fits_encode_budget(pixel_rate(size, rate), budget))
        .unwrap_or_else(|| {
            let rate = match fps {
                FrameRate::Custom(max) => {
                    let accepted = u128::from(budget) * ACCEPTED_PERCENT / 100;
                    let fps = (accepted / u128::from(P720.assumed_pixels())).min(u128::from(max));
                    FrameRate::Custom((fps as u32).max(1))
                }
                _ => Fps30,
            };
            (P720, rate)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Resolution::{Native, K4};
    use VideoCodec::{Hevc, H264};

    #[test]
    fn custom_fps_counts_towards_the_budget_without_overriding_a_manual_choice() {
        let fps = FrameRate::custom(48).unwrap();
        let mut cfg = AppConfig::default();
        cfg.video.choose_size(P1080, fps);
        assert!(cfg.fits_encode_budget(100_000_000));
        assert!(!cfg.fits_encode_budget(50_000_000));
        assert!(!cfg.downgrade_to_encode_budget(50_000_000));
        cfg.video.own_choice = false;
        assert!(cfg.downgrade_to_encode_budget(50_000_000));
        assert_eq!((cfg.video.resolution, cfg.video.fps), (P720, fps));
        assert_eq!(best_fit(P1080, FrameRate::Custom(25), 10_000_000), (P720, FrameRate::Custom(11)));
        assert_eq!(best_fit(P1080, FrameRate::Custom(25), 1), (P720, FrameRate::Custom(1)));
    }

    #[test]
    fn ten_percent_over_is_accepted() {
        assert!(fits_encode_budget(u64::MAX, 0));
        assert!(fits_encode_budget(110, 100));
        assert!(!fits_encode_budget(111, 100));
        assert!(!fits_encode_budget(497_664_000, 250_000_000));
        assert!(fits_encode_budget(u64::MAX, u64::MAX));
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
        let changed = cfg.downgrade_to_encode_budget(budget);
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
        ];
        for (from, budget, to) in cases {
            let expected = (to, from != to);
            assert_eq!(lowered(Hevc, false, from, budget), expected, "{from:?}");
        }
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
    }

    #[test]
    fn what_the_user_picked_stays() {
        let mut cfg = AppConfig::default();
        (cfg.video.resolution, cfg.video.fps, cfg.video.own_choice) = (K4, Fps120, true);
        assert!(!cfg.downgrade_to_encode_budget(1_000_000));
        assert_eq!((cfg.video.resolution, cfg.video.fps), (K4, Fps120));
    }

    #[test]
    fn lowering_never_raises_anything() {
        for size in Resolution::ALL {
            for fps in FrameRate::ALL {
                for budget in (1..600).map(|m| m * 1_000_000) {
                    let ((new_size, new_fps), _) = lowered(Hevc, false, (size, fps), budget);
                    assert!(new_size.assumed_pixels() <= size.assumed_pixels());
                    assert!(new_fps.as_u32() <= fps.as_u32());
                }
            }
        }
    }
}
