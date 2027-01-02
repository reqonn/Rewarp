//! Ignored developer aids that need a real clip: frame dumps, timings and preview checks.
//! Must not hold tests that CI relies on.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use super::decoder::ClipPlayer;
use super::blitter::Blitter;
use super::frame_pool::SpareFrames;
use super::video_reader::VideoReader;

#[cfg(test)]
mod frame_dump {
    use super::*;
    /// Dev aid: `REWARP_DUMP_CLIP=<mp4> REWARP_DUMP_DIR=<dir> cargo test --lib
    /// dump_frames -- --ignored` writes a frame every `REWARP_DUMP_STEP` s
    /// (`REWARP_DUMP_FROM`, `_TO` in seconds, `_SIZE` in pixels).
    #[test]
    #[ignore]
    fn dump_frames() {
        let (Ok(clip), Ok(dir)) = (std::env::var("REWARP_DUMP_CLIP"), std::env::var("REWARP_DUMP_DIR")) else { return };
        let step: f32 = std::env::var("REWARP_DUMP_STEP").ok().and_then(|s| s.parse().ok()).unwrap_or(2.0);
        let mut r = VideoReader::open_cpu(Path::new(&clip)).expect("open");
        let num = |name: &str| std::env::var(name).ok().and_then(|s| s.parse::<f32>().ok());
        let side = num("REWARP_DUMP_SIZE").unwrap_or(960.0) as u32;
        r.fit_into(side, side);
        let (from, to) = (num("REWARP_DUMP_FROM").unwrap_or(0.0), num("REWARP_DUMP_TO").unwrap_or(f32::INFINITY));
        println!("size {:?}", r.size());
        let (pool, go_on) = (SpareFrames::new(), AtomicBool::new(false));
        let mut next = from;
        let mut n = 0;
        while let Some((pts, f)) = r.next_frame_at(0.0, &pool, &go_on) {
            if pts > to {
                break;
            }
            if pts + 0.001 >= next {
                let img = image::RgbaImage::from_raw(f.size[0] as u32, f.size[1] as u32, f.as_raw().to_vec()).expect("img");
                img.save(format!("{dir}/f{n:03}_{pts:07.3}.png")).expect("save");
                n += 1;
                next += step;
            }
        }
        println!("{n} frames");
    }
}

#[cfg(test)]
mod viewer_bench {
    use super::*;
    /// Measures the clip viewer's decoder on a real clip:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --release --lib viewer_playback_bench -- --ignored --nocapture`
    /// With `REWARP_TEST_BLUR=0.5` half of the motion blur there is, and in the size
    /// `REWARP_TEST_SIZE=1920x1080`.
    #[test]
    #[ignore]
    fn viewer_playback_bench() {
        let set = |name: &str| std::env::var(name).ok();
        let Some(path) = set("REWARP_TEST_CLIP") else { return };
        let blur = set("REWARP_TEST_BLUR").and_then(|v| v.parse().ok()).unwrap_or(0.0_f32);
        let size = set("REWARP_TEST_SIZE").and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
        let (w, h) = size.unwrap_or((1190, 670));
        if blur > 0.0 {
            let t = Instant::now();
            while !crate::motion_blur::ready() {
                thread::sleep(Duration::from_millis(1));
            }
            println!("ready for it after {:?}", t.elapsed());
        }
        let t0 = Instant::now();
        let d = ClipPlayer::open_clip(Path::new(&path), 30.0, None).expect("open");
        d.set_motion_blur(blur);
        d.fit_into(w, h);
        d.set_volume(0.0);
        let mut seq = 0;
        // Wait for the first frame.
        while d.newest_picture(&mut seq).is_none() && t0.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(2));
        }
        println!("first frame after {:?} (preload {:?})", t0.elapsed(), d.sound_progress());
        d.set_playing(true);
        let t = Instant::now();
        let mut gaps = Vec::new();
        let mut last = Instant::now();
        let mut n = 0;
        while t.elapsed() < Duration::from_secs(3) {
            if d.newest_picture(&mut seq).is_some() {
                gaps.push(last.elapsed().as_secs_f32() * 1000.0);
                last = Instant::now();
                n += 1;
            }
            thread::sleep(Duration::from_millis(1));
        }
        gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p = |q: f32| gaps.get(((gaps.len() as f32 - 1.0) * q) as usize).copied().unwrap_or(0.0);
        println!("play: {n} frames in 3 s (~{:.0} fps), gap p50 {:.1} ms p95 {:.1} ms max {:.1} ms, pos {:.2}", n as f32 / 3.0, p(0.5), p(0.95), p(1.0), d.plays_at());

        for r in [0.5_f32, 2.0, 1.0] {
            d.set_rate(r);
            thread::sleep(Duration::from_millis(100));
            let p0 = d.plays_at();
            let t = Instant::now();
            let mut frames = 0;
            while t.elapsed() < Duration::from_secs(1) {
                if d.newest_picture(&mut seq).is_some() {
                    frames += 1;
                }
                thread::sleep(Duration::from_millis(1));
            }
            println!("speed {r}x: moved {:.2} s in 1 s, {frames} frames", d.plays_at() - p0);
        }

        // Click: one seek, time until a frame lands near it.
        for target in [12.0_f32, 4.5, 20.0] {
            let t = Instant::now();
            d.seek(target);
            let mut landed = None;
            while t.elapsed() < Duration::from_secs(2) && landed.is_none() {
                if d.newest_picture(&mut seq).is_some() && (d.plays_at() - target).abs() < 0.2 {
                    landed = Some(t.elapsed());
                }
                thread::sleep(Duration::from_millis(1));
            }
            println!("click seek to {target}: {landed:?} (pos {:.2})", d.plays_at());
        }
        println!("{w}x{h}, motion blur {blur}: {:?}", d.blur_state());
    }
}

#[cfg(test)]
mod steps_bench {
    use super::super::video_reader::NO_BLUR;
    use super::*;
    use crate::motion_blur::{ready, Exposure};

    /// How long pictures with motion blur take with each step down:
    /// `REWARP_TEST_CLIP=<mp4> REWARP_TEST_BLUR=0.5 cargo test --release --lib blur_steps_bench -- --ignored --nocapture`
    /// in the size `REWARP_TEST_SIZE=1920x1080`, from the second `REWARP_TEST_FROM` on,
    /// `REWARP_TEST_RATE=2` times as fast.
    #[test]
    #[ignore = "needs a clip of your own"]
    fn blur_steps_bench() {
        let set = |name: &str| std::env::var(name).ok();
        let number = |name: &str, or: f32| set(name).and_then(|v| v.parse().ok()).unwrap_or(or);
        let Some(path) = set("REWARP_TEST_CLIP") else { return };
        let size = set("REWARP_TEST_SIZE").and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
        let ((w, h), from, rate) = (size.unwrap_or((1190, 670)), number("REWARP_TEST_FROM", 0.0), number("REWARP_TEST_RATE", 1.0));
        while !ready() {
            thread::sleep(Duration::from_millis(5));
        }
        let (pool, never) = (SpareFrames::new(), AtomicBool::new(false));
        for down in 0..=NO_BLUR {
            let mut reader = VideoReader::open(Path::new(&path)).expect("open");
            // As the player does it: not more than 120 a second.
            let step = (1.0 / reader.fps().max(1) as f32).max(rate / 120.0);
            reader.fit_into(w, h);
            let light = Exposure::for_amount(number("REWARP_TEST_BLUR", 0.5), reader.fps(), rate, 60, (f64::MIN, f64::MAX));
            let on = reader.play_with_shutter(light, f64::from(step), down);
            reader.seek(from);
            let (mut at, mut took) = (from, Vec::new());
            let began = Instant::now();
            while took.len() < 90 && began.elapsed() < Duration::from_secs(6) {
                let t = Instant::now();
                let Some((pts, _)) = reader.next_frame_at(at, &pool, &never) else { break };
                took.push(t.elapsed().as_secs_f32() * 1000.0);
                at = pts + step * 0.5;
            }
            let (first, rest) = took.split_at(took.len().min(8));
            let mean = rest.iter().sum::<f32>() / rest.len().max(1) as f32;
            let first: Vec<String> = first.iter().map(|ms| format!("{ms:.0}")).collect();
            println!("step {down} (on {on}) at {:?}: {mean:.1} ms each, shown for {:.1}; the first ones {}", reader.size_out(), step * 1000.0 / rate, first.join(" "));
        }
    }
}

#[cfg(test)]
mod open_cost {
    use super::*;
    #[test]
    #[ignore]
    fn hw_open_cost() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        for round in 0..3 {
            let t = Instant::now();
            let b = Blitter::new();
            let dev = t.elapsed();
            drop(b);
            let t = Instant::now();
            let mut r = VideoReader::open(Path::new(&path)).expect("open");
            let open = t.elapsed();
            r.fit_into(480, 480);
            let pool = SpareFrames::new();
            let never = AtomicBool::new(false);
            let t = Instant::now();
            let f = r.next_picture_in_time(&pool, 0.0, Duration::from_millis(40), &never);
            println!("round {round}: device {dev:?}, open {open:?}, first frame {:?} ok={}", t.elapsed(), matches!(f, Ok(Some(_))));
        }
    }
}

#[cfg(test)]
mod export_checks {
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;

    use super::*;

    /// A size-capped export of a clip with a part cut out, with and without
    /// sound: `REWARP_TEST_CLIP=<mp4 of 10 s or more> cargo test --release --lib
    /// cut_parts_stay_out_of_exports -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cut_parts_stay_out_of_exports() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let src = Path::new(&path);
        let full = crate::clip_file::read_video_facts(src).expect("probe").duration_secs;
        let dir = std::env::temp_dir().join(format!("rewarp_cut_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        for muted in [&[][..], &[0, 1, 2, 3, 4][..]] {
            let (tmp, out) = (dir.join("cut.mp4"), dir.join("out.mp4"));
            let cuts = [(3.0, 7.0)];
            let spec = crate::clip_file::ClipEdit {
                starts_at: 0.0,
                ends_at: full,
                cuts: &cuts,
                silent_tracks: muted,
                ..Default::default()
            };
            let _ = std::fs::remove_file(&tmp);
            let meta = crate::clip_file::edit_clip_file(src, &tmp, &spec).expect("cut");
            let made = crate::recode::compress(
                &tmp,
                &out,
                crate::recode::CompressOptions {
                    max_mb: 20,
                    height: 0,
                    fps: 0,
                    codec: crate::recode::CompressCodec::Auto,
                    blur: crate::config::MotionBlur::Off,
                },
                None,
                meta.duration_secs,
                &Arc::new(AtomicU32::new(0)),
                &AtomicBool::new(false),
                None,
            )
            .expect("encode")
            .path;
            let got = crate::clip_file::read_video_facts(&made).expect("probe out").duration_secs;
            let want = crate::clip_file::kept_secs(0.0, full, &cuts);
            println!("full {full:.2} wanted {want:.2} cut file {:.2} export {got:.2}", meta.duration_secs);
            let _ = std::fs::remove_file(&made);
            assert!(got < full - 2.0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod sound_checks {
    use super::*;

    /// Plays nothing audible (volume 0) but runs the real output: the clock
    /// must follow time, a flush must reset it, and dropping must not hang.
    /// `cargo test --release --lib output_clock -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn output_clock() {
        let out = crate::audio::out::PcmOut::open(std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)));
        out.play_pcm(&vec![0_u8; 48_000 * 4 * 2]);
        let t = Instant::now();
        while out.bytes_heard() == 0 && t.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(1));
        }
        println!("first sound after {:?}", t.elapsed());
        let (a, t) = (out.bytes_heard(), Instant::now());
        thread::sleep(Duration::from_millis(1000));
        let ms = (out.bytes_heard() - a) as f64 / 192.0;
        println!("{ms:.0} ms played in {:?}", t.elapsed());
        assert!((ms - 1000.0).abs() < 40.0);
        out.flush();
        assert!(out.bytes_heard() < 200);
    }
}

#[cfg(test)]
mod quality_checks {
    use crate::config::{MotionBlur, VideoCodec};
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;

    use super::*;
    use crate::recode::source::{probe, Info, Pixels, Source};
    use crate::recode::{CompressCodec, CompressOptions, Force};
    use crate::video_out::{Backend, MediaFoundation, Tune};

    /// Brightness of a clip's frames one after the other, at the clip's size.
    struct Luma(Source, Info);

    impl Luma {
        fn open(path: &Path) -> Self {
            let info = probe(path, 1.0).expect("probe");
            Self(Source::open(path, &info, None, 0.0).expect("open"), info)
        }

        fn next(&mut self) -> Option<(f64, Vec<u8>)> {
            let f = self.0.next().expect("decode")?;
            let Pixels::Memory(px, w, h) = self.0.pixels(&f).expect("pixels") else { panic!("texture") };
            let mut px = std::sync::Arc::unwrap_or_clone(px);
            px.truncate((w * h) as usize);
            Some((f.at_100ns as f64 / 1e7, px))
        }
    }

    /// Bilinear resize, as a player does when it shows a smaller video.
    fn resize(a: &[u8], (w, h): (usize, usize), (ow, oh): (usize, usize)) -> Vec<u8> {
        if (w, h) == (ow, oh) {
            return a.to_vec();
        }
        let at = |i: usize, n: usize, on: usize| {
            let p = ((i as f32 + 0.5) * n as f32 / on as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            (p as usize, (p as usize + 1).min(n - 1), p.fract())
        };
        let cols: Vec<_> = (0..ow).map(|x| at(x, w, ow)).collect();
        let mut out = Vec::with_capacity(ow * oh);
        for y in 0..oh {
            let (y0, y1, fy) = at(y, h, oh);
            for &(x0, x1, fx) in &cols {
                let p = |x: usize, y: usize| f32::from(a[y * w + x]);
                let top = p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx;
                let low = p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx;
                out.push((top * (1.0 - fy) + low * fy + 0.5) as u8);
            }
        }
        out
    }

    /// Mean structural similarity over 8x8 blocks (1 is identical) and the
    /// mean squared error.
    fn compare(a: &[u8], b: &[u8], w: usize) -> (f64, f64) {
        let h = a.len() / w;
        let (mut sum, mut n, mut err) = (0.0, 0, 0_u64);
        for by in (0..h - 7).step_by(8) {
            for bx in (0..w - 7).step_by(8) {
                let (mut sa, mut sb, mut aa, mut bb, mut ab) = (0_u32, 0_u32, 0_u32, 0_u32, 0_u32);
                for y in by..by + 8 {
                    let (ra, rb) = (&a[y * w + bx..][..8], &b[y * w + bx..][..8]);
                    for (p, q) in ra.iter().zip(rb) {
                        let (p, q) = (u32::from(*p), u32::from(*q));
                        sa += p;
                        sb += q;
                        aa += p * p;
                        bb += q * q;
                        ab += p * q;
                    }
                }
                err += u64::from(aa + bb) - 2 * u64::from(ab);
                let (ma, mb) = (f64::from(sa) / 64.0, f64::from(sb) / 64.0);
                let (va, vb, cov) = (f64::from(aa) / 64.0 - ma * ma, f64::from(bb) / 64.0 - mb * mb, f64::from(ab) / 64.0 - ma * mb);
                sum += (2.0 * ma * mb + 6.5) * (2.0 * cov + 58.5) / ((ma * ma + mb * mb + 6.5) * (va + vb + 58.5));
                n += 1;
            }
        }
        (sum / f64::from(n), err as f64 / (f64::from(n) * 64.0))
    }

    /// `20`, `20:720`, `20:1080:30`, `20:0:0:hevc`, `20:0:0:auto:high`.
    fn options(s: &str) -> CompressOptions {
        let mut p = s.split(':');
        let mut num = || p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let (max_mb, height, fps) = (num(), num(), num());
        let codec = match p.next() {
            Some("h264") => CompressCodec::H264,
            Some("hevc") => CompressCodec::Hevc,
            Some("av1") => CompressCodec::Av1,
            _ => CompressCodec::Auto,
        };
        let named = |v: &str| MotionBlur::ALL.into_iter().find(|s| s.label().eq_ignore_ascii_case(v));
        let blur = p.next().and_then(named).unwrap_or(MotionBlur::Off);
        CompressOptions { max_mb, height, fps, codec, blur }
    }

    /// `preset=7 ultra=1 pass=2 la=32 b=4 aq=8 taq=1 vbv=4 peak=3 hardware software cpu`
    fn force(s: &str, codec: VideoCodec) -> Force {
        let mut f = Force::default();
        let mut t = Tune::small_file(codec);
        for (k, v) in s.split_whitespace().map(|w| w.split_once('=').unwrap_or((w, "1"))) {
            let n: f64 = v.parse().expect("number");
            match k {
                "hardware" => f.backend = Some(Backend::Hardware),
                "software" => f.backend = Some(Backend::Software),
                "cpu" => f.cpu_frames = true,
                "preset" => t.preset = n as u32,
                "ultra" => t.ultra = n > 0.0,
                "pass" => t.passes = n as u32,
                "la" => t.lookahead = n as u16,
                "b" => t.b_frames = n as u32,
                "aq" => t.aq = n as u32,
                "taq" => t.temporal_aq = n > 0.0,
                "vbv" => t.vbv_secs = n,
                "peak" => t.peak = n,
                _ => panic!("{k}?"),
            }
            if s.contains('=') {
                f.tune = Some(t);
            }
        }
        f
    }

    /// How close compressed clips come to the original, and how long it takes.
    /// `REWARP_TEST_CLIP` is a list of clips split by `;`, `REWARP_TEST_MB` of
    /// `options` and `REWARP_TEST_ENC` of `force` split by `,`:
    /// `REWARP_TEST_CLIP=<mp4> REWARP_TEST_MB=10,20:720 cargo test --release
    /// --lib compress_quality -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn compress_quality() {
        let Ok(paths) = std::env::var("REWARP_TEST_CLIP") else { return };
        let sizes = std::env::var("REWARP_TEST_MB").unwrap_or_else(|_| "10,20".into());
        let encoders = std::env::var("REWARP_TEST_ENC").unwrap_or_default();
        let keep = std::env::var("REWARP_TEST_KEEP").is_ok();
        let _mf = MediaFoundation::start().expect("mf");
        for path in paths.split(';') {
            let src = Path::new(path);
            let meta = crate::clip_file::read_video_facts(src).expect("probe");
            let total = crate::clip_file::probe_mp4_frame_times(src).len();
            println!("\n{} {}x{} {} {:.2} s, {total} frames", src.display(), meta.width, meta.height, meta.codec, meta.duration_secs);
            println!("| options | encoder | result | size MB | of limit | frames | avg fps | matched | SSIM | worst 5% | PSNR | time s |\n|---|---|---|---|---|---|---|---|---|---|---|---|");
            for what in sizes.split(',') {
                for enc in encoders.split(',') {
                    measure(src, what, enc, total, meta.duration_secs, keep);
                }
            }
        }
    }

    fn measure(src: &Path, what: &str, enc: &str, total: usize, secs: f32, keep: bool) {
        let o = options(what);
        let meta = crate::clip_file::read_video_facts(src).expect("probe");
        let bytes = std::fs::metadata(src).map_or(0, |m| m.len());
        let source = crate::recode::CompressSource {
            width: meta.width,
            height: meta.height,
            fps: meta.fps,
            secs,
            bytes,
            full_secs: secs,
        };
        println!("{what}: shown as {:.1} MB", crate::recode::preview_compress(source, o, true).mb);
        let codec = match o.codec {
            CompressCodec::Hevc => VideoCodec::Hevc,
            CompressCodec::Av1 => VideoCodec::Av1,
            CompressCodec::Auto | CompressCodec::H264 => VideoCodec::H264,
        };
        let out = std::env::temp_dir().join(format!("rewarp_q_{}_{}.mp4", what.replace(':', "_"), enc.replace([' ', '='], "_")));
        let t = Instant::now();
        let progress = Arc::new(AtomicU32::new(0));
        let made = crate::recode::compress_with(src, &out, o, None, secs, &progress, &AtomicBool::new(false), None, force(enc, codec));
        let took = t.elapsed().as_secs_f32();
        let (made, bytes) = match made {
            Ok(v) => (v.path, v.bytes),
            Err(e) => return println!("| {what} | {enc} | failed: {e} |"),
        };
        let got = crate::clip_file::read_video_facts(&made).expect("probe out");
        let times = crate::clip_file::probe_mp4_frame_times(&made);
        // Walk both clips, pairing frames shown at the same time.
        let (mut a, mut b) = (Luma::open(src), Luma::open(&made));
        let (aw, ah) = (a.1.width as usize & !1, a.1.height as usize & !1);
        let small = (b.1.width as usize & !1, b.1.height as usize & !1);
        let (mut scores, mut err, mut decoded, mut first) = (Vec::new(), 0.0, 0, None);
        let mut orig = a.next();
        while let Some((bt, bp)) = b.next() {
            decoded += 1;
            while orig.as_ref().is_some_and(|(at, _)| at - *first.get_or_insert(*at) < bt - 0.004) {
                orig = a.next();
            }
            let Some((at, ap)) = &orig else { break };
            if (at - first.unwrap_or(*at) - bt).abs() > 0.004 || decoded % 3 != 0 {
                continue;
            }
            let (s, e) = compare(ap, &resize(&bp, small, (aw, ah)), aw);
            scores.push(s);
            err += e;
        }
        let limit = f64::from(o.max_mb) * 1_048_576.0;
        let n = scores.len().max(1);
        let mean = scores.iter().sum::<f64>() / n as f64;
        scores.sort_by(f64::total_cmp);
        let low = &scores[..(n / 20).max(1).min(scores.len())];
        println!(
            "| {what} | {enc} | {}x{}@{} {} | {:.2} | {:.1}% | {}/{total} ({decoded} decoded) | {:.2} | {} | {mean:.4} | {:.4} | {:.2} | {took:.1} |",
            got.width,
            got.height,
            got.fps,
            got.codec,
            bytes as f64 / 1_048_576.0,
            bytes as f64 / limit * 100.0,
            times.len(),
            times.len() as f64 / f64::from(got.duration_secs),
            scores.len() * 3,
            low.iter().sum::<f64>() / low.len().max(1) as f64,
            10.0 * (255.0 * 255.0 / (err / n as f64)).log10(),
        );
        if !keep {
            let _ = std::fs::remove_file(&made);
        }
    }
}

#[cfg(test)]
mod sound_level {
    use super::*;

    /// Prints how loud each sound track of a clip is, second by second:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --release --lib clip_sound_level -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn clip_sound_level() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        for (name, pcm) in crate::player::whole_sound(Path::new(&path), 600.0) {
            let peaks: Vec<u16> = pcm
                .chunks(192_000)
                .map(|s| s.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max().unwrap_or(0))
                .collect();
            println!("{name}: {peaks:?}");
        }
    }
}

#[cfg(test)]
mod shrink {
    use super::*;
    /// Compares ways to shrink a picture to the window:
    /// `REWARP_TEST_CLIP=<mp4> REWARP_DUMP_DIR=<dir> REWARP_DUMP_FROM=<s> cargo test --lib shrink_compare -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn shrink_compare() {
        let (Ok(clip), Ok(dir)) = (std::env::var("REWARP_TEST_CLIP"), std::env::var("REWARP_DUMP_DIR")) else { return };
        let at: f32 = std::env::var("REWARP_DUMP_FROM").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        // About the size of the player in a full HD window.
        let (w, h) = (1398, 786);
        let shot = |w: u32, h: u32| {
            let mut r = VideoReader::open(Path::new(&clip)).expect("open");
            r.fit_into(w, h);
            let pool = SpareFrames::new();
            r.seek(at);
            let t = Instant::now();
            let Some((pts, f)) = r.next_frame_at(at, &pool, &AtomicBool::new(false)) else { panic!("no frame") };
            println!("{w}x{h}: {:?} at {pts}, {:?}", f.size, t.elapsed());
            let t = Instant::now();
            let mut n = 0;
            while n < 120 && r.next_frame_at(0.0, &pool, &AtomicBool::new(false)).is_some() {
                n += 1;
            }
            println!("  {:.2} ms a frame", t.elapsed().as_secs_f32() * 1000.0 / n.max(1) as f32);
            image::RgbaImage::from_raw(f.size[0] as u32, f.size[1] as u32, f.as_raw().to_vec()).expect("img")
        };
        let full = shot(3840, 2160);
        full.save(format!("{dir}/full.png")).unwrap();
        shot(w, h).save(format!("{dir}/exact.png")).unwrap();
        let steps = shot(1408, 792);
        image::imageops::resize(&steps, w, h, image::imageops::FilterType::Triangle).save(format!("{dir}/steps.png")).unwrap();
        image::imageops::resize(&full, w, h, image::imageops::FilterType::CatmullRom).save(format!("{dir}/ideal.png")).unwrap();
    }
}

#[cfg(test)]
mod paused_resize {
    use super::*;
    /// A paused clip that goes to fullscreen gets a picture of the new size:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --lib paused_resize -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn paused_resize() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let d = ClipPlayer::open_clip(Path::new(&path), 30.0, None).expect("open");
        d.set_volume(0.0);
        d.fit_into(984, 554);
        let mut seq = 0;
        let mut wait_for = |size: [usize; 2]| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(5) {
                if d.newest_picture(&mut seq).is_some_and(|f| f.size == size) {
                    return t.elapsed();
                }
                thread::sleep(Duration::from_millis(2));
            }
            panic!("never came in {size:?}");
        };
        wait_for([984, 554]);
        d.set_playing(true);
        thread::sleep(Duration::from_millis(1500));
        d.set_playing(false);
        for size in [[1920, 1080], [984, 554], [1920, 1080], [1398, 786]] {
            d.fit_into(size[0] as u32, size[1] as u32);
            println!("{size:?} after {:?}", wait_for(size));
        }
        d.set_playing(true);
        thread::sleep(Duration::from_millis(1000));
        for size in [[1920, 1080], [984, 554], [1920, 1080]] {
            d.fit_into(size[0] as u32, size[1] as u32);
            println!("{size:?} while playing after {:?}", wait_for(size));
            thread::sleep(Duration::from_millis(700));
        }
    }
}

#[cfg(test)]
mod paused_jumps {
    use super::*;
    /// What the player shows after a jump is what a trim from there begins with:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --lib paused_jumps -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn paused_jumps() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let path = Path::new(&path);
        let d = ClipPlayer::open_clip(path, 30.0, None).expect("open");
        d.set_volume(0.0);
        d.set_playing(false);
        d.fit_into(640, 360);
        let mut reader = VideoReader::open(path).unwrap();
        reader.fit_into(640, 360);
        let (pool, go_on) = (SpareFrames::new(), AtomicBool::new(false));
        let times = crate::clip_file::probe_mp4_frame_times(path);
        let mut seq = 0;
        let mut took = Vec::new();
        for i in 1..16 {
            let at = times[(i * 7919 + 13) % times.len()] as f32 + 0.003;
            let right = reader.jump_to(at, Duration::from_secs(9), &pool, &go_on, None).unwrap().picture.unwrap();
            let began = Instant::now();
            d.seek(at);
            while !d.seek_landed() {
                assert!(began.elapsed() < Duration::from_secs(9), "never got to {at} s");
                thread::sleep(Duration::from_millis(2));
            }
            took.push(began.elapsed().as_millis());
            let shown = d.newest_picture(&mut seq).expect("a picture");
            assert_eq!(shown.size, right.size);
            let off: u64 = shown.pixels.iter().zip(&right.pixels).map(|(a, b)| u64::from(a.g().abs_diff(b.g()))).sum();
            let off = off as f64 / right.pixels.len() as f64;
            assert!(off < 0.5, "another picture at {at} s: {off}");
        }
        println!("{took:?} ms");
    }
}

#[cfg(test)]
mod quick_toggles {
    use super::*;
    /// Play and pause in quick turns: it must follow each time and never jump:
    /// `REWARP_TEST_CLIP=<mp4> cargo test --release --lib quick_toggles -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn quick_toggles() {
        let Ok(path) = std::env::var("REWARP_TEST_CLIP") else { return };
        let d = ClipPlayer::open_clip(Path::new(&path), 30.0, None).expect("open");
        d.set_volume(0.0);
        d.fit_into(984, 554);
        thread::sleep(Duration::from_millis(900));
        for ms in [40, 80, 150, 300] {
            let (mut seq, mut last, mut slowest, mut back, mut crept) = (0, d.plays_at(), 0.0_f32, 0.0_f32, 0.0_f32);
            let from = last;
            for _ in 0..10 {
                let t = Instant::now();
                while d.newest_picture(&mut seq).is_some() {}
                d.set_playing(true);
                let mut first = None;
                while t.elapsed() < Duration::from_millis(ms) {
                    if first.is_none() && d.newest_picture(&mut seq).is_some() {
                        first = Some(t.elapsed().as_secs_f32() * 1000.0);
                    }
                    let at = d.plays_at();
                    back = back.max(last - at);
                    last = at;
                    thread::sleep(Duration::from_millis(1));
                }
                slowest = slowest.max(first.unwrap_or(f32::INFINITY));
                d.set_playing(false);
                thread::sleep(Duration::from_millis(30));
                let still = d.plays_at();
                back = back.max(last - still);
                thread::sleep(Duration::from_millis(ms));
                crept = crept.max((d.plays_at() - still).abs());
                last = d.plays_at();
            }
            println!("{ms} ms: first new picture after {slowest:.0} ms at most, jumped back {back:.3} s, moved {crept:.3} s while paused, played {:.2} of {:.2} s", last - from, ms as f32 * 0.01);
        }
    }
}

#[cfg(feature = "auto-clips")]
/// Goes through a clip the way automatic clips do and prints what they would
/// find: `REWARP_CLIP=<mp4> cargo test --lib words_on_screen -- --ignored --nocapture`
#[test]
#[ignore = "needs REWARP_CLIP"]
fn words_on_screen() {
    use crate::auto_clip::words::{moment_in, WordWatch, PARTS, WHOLE};
    use crate::read_text::built_in::{Grey, TextReader};
    let clip = std::env::var("REWARP_CLIP").unwrap();
    let reader = TextReader::new().expect("no text recognition");
    let mut r = VideoReader::open(Path::new(&clip)).expect("open");
    let pool = SpareFrames::new();
    let cancel = AtomicBool::new(false);
    let show_all = std::env::var_os("REWARP_ALL_WORDS").is_some();
    let (mut watch, mut at, mut looks) = (WordWatch::default(), 0.0_f32, 0);
    let (mut scaling, mut took) = (Duration::ZERO, Duration::ZERO);
    while let Ok(Some((pts, image))) = r.next_picture_in_time(&pool, at, Duration::from_secs(5), &cancel) {
        let [w, h] = image.size;
        let [x0, y0, x1, y1] = WHOLE.in_pixels(w as u32, h as u32).map(|n| n as usize);
        let bgra = (y0..y1).flat_map(|y| &image.pixels[y * w + x0..y * w + x1]).flat_map(|p| [p.b(), p.g(), p.r(), 0]).collect();
        let frame = crate::screenshot::RawFrame { width: (x1 - x0) as u32, height: (y1 - y0) as u32, bgra };
        looks += 1;
        let parts = if looks % 2 == 0 { &PARTS[..] } else { &PARTS[..1] };
        let start = Instant::now();
        let greys: Vec<Grey> = parts.iter().map(|(part, height)| Grey::of(&frame, WHOLE, *part, *height).unwrap()).collect();
        scaling += start.elapsed();
        let start = Instant::now();
        let lines: Vec<String> = greys.iter().flat_map(|grey| reader.read(grey).unwrap()).collect();
        took += start.elapsed();
        for line in lines.iter().filter(|line| show_all || moment_in(line).is_some()) {
            println!("{pts:6.1} said {line:?}");
        }
        for what in watch.update(lines.iter().map(String::as_str), (pts * 1000.0) as u64) {
            println!("{pts:6.1} MOMENT {what:?}");
        }
        at = pts + 0.6;
    }
    let each = |all: Duration| all.as_secs_f64() * 1000.0 / f64::from(looks.max(1));
    println!("LOOKS {looks}: {:.1} ms to read and {:.1} ms to resize each", each(took), each(scaling));
}
