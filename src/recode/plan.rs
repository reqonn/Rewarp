//! Decides how a clip is compressed: picture size, frame rate and bitrate for
//! a size limit. Pure arithmetic, no files, cheap enough to run every UI frame.

use super::{CompressCodec, CompressOptions, CompressPreview, CompressSource};
use crate::clip_file::{mp4_stream::index_bytes, AAC_FRAME};

/// Share of the limit a result aims for.
pub(super) const AIM: f64 = 0.972;
/// A result above this share of the limit is too big. The rest is a margin
/// for sites that count differently.
pub(super) const CEILING: f64 = 0.985;
/// A result below this share of what was aimed for is worth a second try.
const FLOOR: f64 = 0.965;

/// Picture heights (the short side of vertical clips) tried when the size is automatic.
const HEIGHTS: [u32; 8] = [2160, 1440, 1080, 900, 720, 540, 480, 360];
/// Frame rates tried when the rate is automatic.
const RATES: [u32; 5] = [120, 60, 30, 24, 15];
const MIN_VIDEO_BPS: f64 = 60_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Plan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bps: u32,
    /// 0 for a clip without sound.
    pub sound_bps: u32,
    /// Size the whole file should get.
    pub aim: f64,
    pub quality: f32,
    /// Whether an encoder can make it that small at all.
    pub fits: bool,
}

pub(super) fn limit_bytes(max_mb: u32) -> u64 {
    u64::from(max_mb.max(1)) * 1_048_576
}

/// How close the result looks to the original, 0..1.
///
/// `need` is the bitrate at which a fast game clip looks clean: bigger
/// pictures need fewer bits per pixel, and extra frames cost less than the
/// first ones because they resemble each other. The numbers come from the
/// `compress_quality` check: 1080p60 stays closest to the original down to
/// about 2 Mbit/s in HEVC, 720p60 to about 1.
fn quality(need: f64, s: &CompressSource, w: u32, h: u32, fps: u32, bps: f64) -> f64 {
    let clean = 1.0 - (-1.9 * bps / need).exp();
    let sharp = (f64::from(w.min(h)) / f64::from(s.width.min(s.height).clamp(1, 1440))).min(1.0).powf(0.4);
    // Above 60 fps the difference is small; below 30 it is ugly.
    let smooth = (f64::from(fps.min(60)) / f64::from(s.fps.clamp(1, 60))).min(1.0).powf(0.3)
        * (f64::from(fps) / f64::from(s.fps.max(1))).min(1.0).powf(0.03);
    (clean * sharp * smooth).clamp(0.0, 1.0)
}

/// The bitrate at which a fast game clip looks clean.
fn need(codec: CompressCodec, w: u32, h: u32, fps: u32) -> f64 {
    let full = match codec {
        CompressCodec::Auto | CompressCodec::H264 => 3.2e6,
        CompressCodec::Av1 => 2.0e6,
        CompressCodec::Hevc => 2.2e6,
    };
    full * load(w, h, fps)
}

/// Bits a size and rate need, compared to 1080p60.
pub(super) fn load(w: u32, h: u32, fps: u32) -> f64 {
    let pixels = f64::from(w) * f64::from(h) / (1920.0 * 1080.0);
    pixels.powf(0.6) * (f64::from(fps) / 60.0).powf(0.6)
}

/// Somebody who picks a smaller picture or frame rate wants a smaller file: it
/// gets the same share of what it needs as the full one would. Only where that
/// would look bad it may use up to the whole limit.
fn lighter(codec: CompressCodec, s: &CompressSource, o: &CompressOptions, (w, h): (u32, u32), fps: u32, bps: f64, demand: f64) -> f64 {
    // What was not picked counts as it is in the clip.
    let rate = if o.fps > 0 { fps } else { s.fps };
    let (pw, ph) = if o.height > 0 { (w, h) } else { scaled(s, 0, codec) };
    let (full_w, full_h) = scaled(s, 0, codec);
    let share = need(codec, pw, ph, rate) / need(codec, full_w, full_h, s.fps);
    let good = need(codec, w, h, fps) * demand * 1.8;
    (bps * share).max(good).min(bps)
}

/// Size for a height (a vertical clip goes by its short side), keeping the shape; both even, never larger than the
/// clip or than what encoders take.
fn scaled(s: &CompressSource, h: u32, codec: CompressCodec) -> (u32, u32) {
    let (sw, sh) = (f64::from(s.width.max(16)), f64::from(s.height.max(16)));
    // Windows plays H.264 up to 4096x2304.
    let (max_long, max_short) = if matches!(codec, CompressCodec::Auto | CompressCodec::H264) { (4096.0, 2304.0) } else { (8192.0, 8192.0) };
    let short = sw.min(sh);
    let want = if h == 0 { short } else { f64::from(h).min(short) };
    let k = (want / short).min(max_long / sw.max(sh)).min(max_short / short);
    let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(16);
    if k >= 1.0 {
        return ((sw as u32 & !1).max(16), (sh as u32 & !1).max(16));
    }
    (even(sw * k), even(sh * k))
}

fn sound_bps(total_bps: f64) -> u32 {
    match total_bps {
        t if t >= 2.5e6 => 192_000,
        t if t >= 1.2e6 => 128_000,
        _ => 96_000,
    }
}

/// Bytes of the file that are not video.
fn other_bytes(secs: f64, fps: u32, sound_bps: u32) -> f64 {
    let packets = if sound_bps > 0 { secs * 48_000.0 / AAC_FRAME as f64 } else { 0.0 };
    index_bytes((secs * f64::from(fps)) as u64, packets as u64) as f64 + f64::from(sound_bps) * secs / 8.0
}

/// `demand` is how much more or less than usual the clip needs, see `demand`.
pub(super) fn make(s: CompressSource, o: CompressOptions, has_audio: bool, demand: f64) -> Plan {
    let codec = if o.codec == CompressCodec::Auto { CompressCodec::H264 } else { o.codec };
    let secs = f64::from(s.secs.max(0.3));
    // Never above the clip's own size: that adds bytes, not detail.
    let own = match s.bytes {
        0 => f64::MAX,
        b => b as f64 * (secs / f64::from(s.full_secs.max(0.3))).min(1.0),
    };
    let aim = (limit_bytes(o.max_mb) as f64 * AIM).min(own);
    let audio = if has_audio { sound_bps(aim * 8.0 / secs) } else { 0 };

    let src_fps = s.fps.clamp(1, 480);
    let auto = |own: u32, steps: &[u32], chosen: u32| {
        if chosen > 0 { vec![chosen.min(own)] } else { std::iter::once(own).chain(steps.iter().copied().filter(|&v| v < own)).collect() }
    };
    let heights = auto(s.width.min(s.height).max(16), &HEIGHTS, o.height);
    let rates = auto(src_fps, &RATES, o.fps);
    let mut best: Option<Plan> = None;
    for &h in &heights {
        let (width, height) = scaled(&s, h, codec);
        for &fps in &rates {
            let other = other_bytes(secs, fps, audio);
            let most = ((aim - other) * 8.0 / secs).max(MIN_VIDEO_BPS);
            let video = lighter(codec, &s, &o, (width, height), fps, most, demand);
            let aim = if video < most { video * secs / 8.0 + other } else { aim };
            let quality = quality(need(codec, width, height, fps) * demand, &s, width, height, fps, video) as f32;
            let fits = video * secs / 8.0 + other <= limit_bytes(o.max_mb) as f64 * CEILING;
            if best.is_none_or(|b| (fits, quality) > (b.fits, b.quality)) {
                best = Some(Plan { width, height, fps, video_bps: video as u32, sound_bps: audio, aim, quality, fits });
            }
        }
    }
    best.expect("at least one size and rate")
}

/// The video bitrate for another try after a result of `size` bytes, or
/// `None` when the result is good (or cannot get any better).
pub(super) fn corrected(p: &Plan, size: f64, limit: f64) -> Option<u32> {
    let too_big = size > limit * CEILING;
    if !too_big && size >= p.aim * FLOOR {
        return None;
    }
    // Sound and index stay the same; only the video can change. Two percent
    // less when shrinking, so that the next result surely fits.
    let aim = if too_big { p.aim.min(limit * AIM) * 0.99 } else { p.aim };
    let old = f64::from(p.video_bps);
    let video_now = size * old / (old + f64::from(p.sound_bps));
    let bps = old * ((aim - (size - video_now)) / video_now).clamp(0.2, 2.0);
    let bps = bps.max(MIN_VIDEO_BPS / 2.0) as u32;
    (bps != p.video_bps).then_some(bps)
}

/// What [`super::compress`] will make of a clip. Pure and cheap. `has_audio`:
/// also when that is not known.
pub fn preview_compress(clip: CompressSource, o: CompressOptions, has_audio: bool) -> CompressPreview {
    let p = make(clip, o, has_audio, 1.0);
    let secs = f64::from(clip.secs.max(0.3));
    let bytes = f64::from(p.video_bps) * secs / 8.0 + other_bytes(secs, p.fps, p.sound_bps);
    CompressPreview {
        width: p.width,
        height: p.height,
        fps: p.fps,
        mb: bytes / 1_048_576.0,
        quality: p.quality,
        fits: p.fits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Smoothness;

    fn clip(width: u32, height: u32, fps: u32, secs: f32, mbps: f64) -> CompressSource {
        CompressSource {
            width,
            height,
            fps,
            secs,
            full_secs: secs,
            bytes: (mbps * 125_000.0 * f64::from(secs)) as u64,
        }
    }

    fn auto(max_mb: u32) -> CompressOptions {
        CompressOptions { max_mb, height: 0, fps: 0, codec: CompressCodec::Auto, smooth: Smoothness::Off }
    }

    #[test]
    fn thirty_seconds_for_discord_stay_full_hd_60() {
        for secs in [15.0, 29.0, 30.0] {
            let p = make(clip(1920, 1080, 60, secs, 20.0), auto(20), true, 1.0);
            assert_eq!((p.width, p.height, p.fps), (1920, 1080, 60), "{secs} s");
        }
    }

    #[test]
    fn long_clips_step_down_bit_by_bit() {
        let mut last = f64::MAX;
        for secs in [30.0, 60.0, 120.0, 240.0, 480.0, 900.0, 1800.0] {
            let p = make(clip(1920, 1080, 60, secs, 20.0), auto(20), true, 1.0);
            let load = f64::from(p.height) * f64::from(p.height) * f64::from(p.fps);
            assert!(load <= last, "{secs} s: {p:?}");
            assert!(p.height >= 360 && p.fps >= 15);
            last = load;
        }
        let p = make(clip(1920, 1080, 60, 600.0, 20.0), auto(20), true, 1.0);
        assert!(p.height < 720, "{p:?}");
    }

    /// Measured with `compress_quality` and VMAF on six game clips.
    #[test]
    fn calm_clips_stay_sharp_and_hectic_ones_get_smaller() {
        let height = |secs, demand| make(clip(1920, 1080, 60, secs, 20.0), auto(10), true, demand).height;
        assert_eq!(height(30.0, 0.4), 1080);
        assert!(height(30.0, 1.3) <= 720);
        assert!(height(60.0, 0.4) > height(60.0, 1.3));
    }

    #[test]
    fn large_h264_stays_playable_on_windows() {
        for (w, h) in [(3840, 2400), (2400, 3840), (5120, 2880), (7680, 2160)] {
            let p = make(clip(w, h, 60, 10.0, 100.0), CompressOptions { height: w.min(h), ..auto(1000) }, true, 1.0);
            assert!(p.width.max(p.height) <= 4096 && p.width.min(p.height) <= 2304, "{p:?}");
        }
        let p = make(clip(3840, 2160, 60, 10.0, 100.0), CompressOptions { height: 2160, ..auto(1000) }, true, 1.0);
        assert_eq!((p.width, p.height), (3840, 2160));
    }

    #[test]
    fn plans_fit_the_limit() {
        for mb in [8, 10, 20, 50, 500] {
            for secs in [3.0, 30.0, 300.0] {
                let c = clip(2560, 1440, 120, secs, 40.0);
                let v = preview_compress(c, auto(mb), true);
                assert!(v.mb <= f64::from(mb) * CEILING, "{mb} MB {secs} s: {}", v.mb);
            }
        }
    }

    #[test]
    fn a_clip_that_is_too_long_is_known_before() {
        let fits = |mins: f32, max_mb, height, fps| {
            let o = CompressOptions { height, fps, ..auto(max_mb) };
            preview_compress(clip(1920, 1080, 60, mins * 60.0, 20.0), o, true).fits
        };
        assert!(fits(0.5, 5, 0, 0) && fits(10.0, 20, 0, 0) && fits(10.0, 20, 1080, 60) && fits(60.0, 100, 0, 0));
        assert!(!fits(30.0, 20, 0, 0) && !fits(30.0, 20, 480, 30) && !fits(10.0, 5, 0, 0));
        // Left to itself it picks a size and rate that fits if there is one.
        let needs_care = |mins: f32| !fits(mins, 20, 1080, 60) && fits(mins, 20, 360, 15);
        let lengths: Vec<f32> = (100..250).map(|n| n as f32 / 10.0).filter(|mins| needs_care(*mins)).collect();
        assert!(!lengths.is_empty());
        assert!(lengths.iter().all(|mins| fits(*mins, 20, 0, 0)), "{lengths:?}");
    }

    #[test]
    fn small_clips_do_not_grow() {
        let c = clip(1920, 1080, 60, 2.0, 0.8);
        for codec in [CompressCodec::Auto, CompressCodec::H264, CompressCodec::Av1] {
            let v = preview_compress(c, CompressOptions { codec, ..auto(100) }, true);
            assert!(v.mb * 1_048_576.0 <= c.bytes as f64 * 1.01, "{codec:?}: {} MB", v.mb);
        }
    }

    #[test]
    fn choices_are_kept_and_never_scale_up() {
        let c = clip(1920, 1080, 60, 30.0, 20.0);
        let p = make(c, CompressOptions { height: 720, fps: 30, ..auto(20) }, true, 1.0);
        assert_eq!((p.width, p.height, p.fps), (1280, 720, 30));
        let p = make(c, CompressOptions { height: 2160, fps: 144, ..auto(20) }, true, 1.0);
        assert_eq!((p.width, p.height, p.fps), (1920, 1080, 60));
        // 4:3, upright and ultra wide keep their shape and even sizes.
        for (w, h) in [(1440, 1080), (1080, 1920), (3440, 1440), (5120, 1440), (1366, 768)] {
            let p = make(clip(w, h, 60, 30.0, 20.0), CompressOptions {
                height: 720,
                codec: CompressCodec::H264,
                smooth: Smoothness::Off,
                ..auto(20)
            }, true, 1.0);
            assert_eq!((p.width % 2, p.height % 2), (0, 0));
            let (a, b) = (f64::from(w) / f64::from(h), f64::from(p.width) / f64::from(p.height));
            assert!((a / b - 1.0).abs() < 0.01, "{w}x{h} -> {}x{}", p.width, p.height);
            assert!(p.width <= 4096);
        }
    }

    #[test]
    fn a_smaller_picture_or_rate_makes_a_smaller_file() {
        let c = clip(1920, 1080, 60, 30.0, 33.0);
        let mb = |max_mb, height, fps| preview_compress(c, CompressOptions { height, fps, ..auto(max_mb) }, true).mb;
        for limit in [20, 50, 100] {
            assert!((mb(limit, 1080, 60) - mb(limit, 0, 0)).abs() < 0.01, "the clip's own size and rate change nothing");
            assert!(mb(limit, 720, 0) < mb(limit, 1080, 0) * 0.75, "{limit}");
            assert!(mb(limit, 480, 0) < mb(limit, 720, 0) * 0.9, "{limit}");
            assert!(mb(limit, 0, 30) < mb(limit, 0, 60) * 0.8, "{limit}");
            assert!(mb(limit, 720, 30) < mb(limit, 720, 0), "{limit}");
        }
    }

    #[test]
    fn tight_limits_are_used_up() {
        let c = clip(1920, 1080, 60, 300.0, 20.0);
        let v = preview_compress(c, CompressOptions { height: 720, ..auto(20) }, true);
        assert!(v.mb > 19.0, "{}", v.mb);
    }

    #[test]
    fn vertical_clips_are_treated_like_wide_ones() {
        let (wide, tall) = (clip(1920, 1080, 60, 30.0, 20.0), clip(1080, 1920, 60, 30.0, 20.0));
        for o in [auto(20), auto(3), CompressOptions { height: 720, ..auto(20) }] {
            let (a, b) = (make(wide, o, true, 1.0), make(tall, o, true, 1.0));
            assert_eq!((a.width, a.height, a.fps), (b.height, b.width, b.fps));
        }
    }

    #[test]
    fn h264_needs_more_bits_for_the_same_look() {
        let c = clip(1920, 1080, 60, 60.0, 20.0);
        let quality = |codec| preview_compress(c, CompressOptions { codec, ..auto(20) }, true).quality;
        assert!(quality(CompressCodec::Hevc) > quality(CompressCodec::H264));
        assert_eq!(quality(CompressCodec::Auto), quality(CompressCodec::H264));
    }

    #[test]
    fn a_miss_is_corrected_by_the_measured_ratio() {
        let limit = limit_bytes(20) as f64;
        let p = make(clip(1920, 1080, 60, 30.0, 20.0), auto(20), true, 1.0);
        assert_eq!(corrected(&p, limit * 0.97, limit), None);
        for size in [limit * 1.12, limit * 0.80, limit * 0.99] {
            let bps = corrected(&p, size, limit).expect("another try");
            // The encoder misses by the same factor again.
            let video = size * f64::from(p.video_bps) / f64::from(p.video_bps + p.sound_bps);
            let next = size - video + video * f64::from(bps) / f64::from(p.video_bps);
            assert!(next <= limit * CEILING && next >= limit * 0.95, "{size} -> {}", next / limit);
        }
    }

    #[test]
    fn a_clip_held_at_its_own_size_is_not_grown() {
        let limit = limit_bytes(100) as f64;
        let c = clip(1920, 1080, 60, 30.0, 10.0);
        let p = make(c, auto(100), true, 1.0);
        assert!(p.aim <= c.bytes as f64);
        assert_eq!(corrected(&p, p.aim, limit), None);
    }
}
