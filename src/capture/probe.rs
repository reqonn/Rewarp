//! Measures once how fast this PC can encode, by really recording for a moment.

use super::*;
use crate::config::{EncoderSpeed, FrameRate, Resolution, SharpenLevel};
use crate::pace::Pacer;
use crate::win_ffi::TimerPeriodGuard;

/// Largest first: the first size that is fast enough ends the search.
const SIZES: [Resolution; 4] = [Resolution::K4, Resolution::P1440, Resolution::P1080, Resolution::P720];
const SECOND: i64 = 10_000_000;
const MEASURE_TIME: i64 = SECOND * 12 / 10;
const CHECK_TIME: i64 = SECOND * 6 / 10;
const FAST_ENOUGH_FPS: f64 = 100.0;
/// A bit under 120, because the measurement itself is not perfect.
const SMOOTH_120_FPS: f64 = 110.0;
/// Below this not even 720p can reach 120 fps.
const MIN_FOR_120: u64 = 85_536_000;
/// From here on 1080p should reach 120 fps.
const MIN_FOR_1080P120: u64 = 1920 * 1080 * 114;

/// How fast this PC records, and on what: the processor, if the encoder of the
/// card does not open. `None` if nothing could be measured.
pub fn probe_encode_budget(hw: &HardwareInfo) -> Option<EncoderSpeed> {
    let _fine_timer = TimerPeriodGuard::acquire_1ms();
    let codec = if hw.codecs.hevc { VideoCodec::Hevc } else { VideoCodec::H264 };
    let mut best = EncoderSpeed::default();
    for size in SIZES {
        let Some(speed) = measure(hw, codec, size, MEASURE_TIME) else {
            continue;
        };
        if speed.pixels_per_sec() > best.pixels_per_sec {
            (best.pixels_per_sec, best.measured_on) = (speed.pixels_per_sec(), speed.recorded_on.clone());
        }
        if speed.fps >= FAST_ENOUGH_FPS {
            break;
        }
    }
    best.h264_at_120 = h264_reaches_120(hw, best.pixels_per_sec);
    (best.pixels_per_sec > 0).then_some(best)
}

fn h264_reaches_120(hw: &HardwareInfo, best: u64) -> bool {
    size_for_120(best)
        .and_then(|size| measure(hw, VideoCodec::H264, size, CHECK_TIME))
        .is_some_and(|speed| speed.fps >= SMOOTH_120_FPS)
}

/// The size to try 120 fps with; `None` if it is hopeless.
fn size_for_120(best: u64) -> Option<Resolution> {
    match best {
        0..MIN_FOR_120 => None,
        MIN_FOR_120..MIN_FOR_1080P120 => Some(Resolution::P720),
        _ => Some(Resolution::P1080),
    }
}

struct Speed {
    fps: f64,
    width: u32,
    height: u32,
    recorded_on: String,
}

impl Speed {
    fn pixels_per_sec(&self) -> u64 {
        (self.fps * f64::from(self.width) * f64::from(self.height)).round() as u64
    }
}

/// Records the main screen for `time`; `None` if that gave nothing.
fn measure(hw: &HardwareInfo, codec: VideoCodec, size: Resolution, time: i64) -> Option<Speed> {
    let cfg = AppConfig {
        video: crate::config::VideoSettings {
            codec,
            resolution: size,
            fps: FrameRate::Fps120,
            rate_control: RateControl::Cqp,
            quality: 22,
            sharpen: SharpenLevel::Off,
            ..Default::default()
        },
        ..AppConfig::default()
    };
    let source = Source { upscale: true, ..Source::default() };
    let mut pipeline = GpuCapturePipeline::open(&cfg, hw, source)?;
    if !super::hardware::is_at(&hw.gpu.name, &pipeline.recorded_on) {
        // Switched off just now: this would be the speed of another card. The
        // processor counts, as an encoder that is listed may not open.
        return None;
    }
    let mut pacer = Pacer::new(pipeline.fps);
    let mut arrivals = Arrivals::default();
    let end = qpc_now_100ns() + time;
    while pipeline.has_hardware_encoder() && qpc_now_100ns() < end {
        let packets = pipeline.capture_and_encode_frame().len();
        arrivals.add(packets, qpc_now_100ns());
        pacer.wait();
    }
    // Black pictures are easy to encode and would flatter the card.
    if !pipeline.has_seen_picture() {
        return None;
    }
    let recorded_on = pipeline.recorded_on.clone();
    Some(Speed { fps: arrivals.fps()?, width: pipeline.width, height: pipeline.height, recorded_on })
}

/// Counts packets from the first one on, so the encoder's start does not count.
#[derive(Default)]
struct Arrivals {
    first: Option<i64>,
    last: i64,
    after_first: usize,
}

impl Arrivals {
    fn add(&mut self, packets: usize, now: i64) {
        if packets == 0 {
            return;
        }
        if self.first.is_some() {
            self.after_first += packets;
        } else {
            self.first = Some(now);
        }
        self.last = now;
    }

    fn fps(&self) -> Option<f64> {
        let time = self.last - self.first?;
        (time > 0).then(|| self.after_first as f64 * SECOND as f64 / time as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_for_the_120_check() {
        assert_eq!(size_for_120(0), None);
        assert_eq!(size_for_120(85_535_999), None);
        assert_eq!(size_for_120(85_536_000), Some(Resolution::P720));
        assert_eq!(size_for_120(236_390_399), Some(Resolution::P720));
        assert_eq!(size_for_120(236_390_400), Some(Resolution::P1080));
    }

    /// A PC whose card has no encoder gets measured too, 120 fps included.
    #[test]
    #[ignore = "needs a screen"]
    fn the_processor_is_measured() {
        super::encoder::FORCE_SOFTWARE.set(true);
        let mut hw = detect_hardware("");
        (hw.codecs.h264, hw.codecs.hevc, hw.codecs.av1) = (false, false, false);
        for size in [Resolution::P1080, Resolution::P1440, Resolution::K4] {
            let speed = measure(&hw, VideoCodec::H264, size, MEASURE_TIME).expect("a picture");
            println!("{}x{}: {:.0} fps", speed.width, speed.height, speed.fps);
        }
        let speed = probe_encode_budget(&hw).expect("a measurement");
        println!("{} Mpix/s on {}, 120 fps: {}", speed.pixels_per_sec / 1_000_000, speed.measured_on, speed.h264_at_120);
        assert_eq!(speed.measured_on, hw.measured_as());
    }

    #[test]
    fn speed_is_counted_from_the_first_packet() {
        let mut arrivals = Arrivals::default();
        assert_eq!(arrivals.fps(), None);
        arrivals.add(0, 5 * SECOND);
        arrivals.add(3, 6 * SECOND);
        assert_eq!(arrivals.fps(), None);
        arrivals.add(60, 6 * SECOND + SECOND / 2);
        assert_eq!(arrivals.fps(), Some(120.0));
        let speed = Speed { fps: 119.9996, width: 1920, height: 1080, recorded_on: String::new() };
        assert_eq!(speed.pixels_per_sec(), 248_831_171);
    }
}
