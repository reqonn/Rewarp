//! Trims real clips and looks at every picture that comes out, with every decoder of the PC:
//! `REWARP_TEST_CLIPS=<a.mp4;b.mp4> cargo test --lib remake_test -- --ignored --nocapture`

use std::path::Path;
use std::time::Instant;

use super::hardware::{open_recording_device, recording_cards};
use crate::mf::MediaFoundation;
use crate::clip_file::{edit_mp4_with_segments, probe_mp4_frame_times, ClipEdit};
use crate::test_dir::TestDir;
use crate::recode::source::{probe, Info, Pixels, Source};
use crate::video_out::Gpu;

/// Only every so many rows are compared, which is enough and saves time.
const ROWS: usize = 7;

struct Pictures<'a> {
    clip: Source,
    gpu: Option<&'a Gpu>,
}

impl<'a> Pictures<'a> {
    fn open(path: &Path, info: &Info, gpu: Option<&'a Gpu>, from: f64) -> Self {
        Self { clip: Source::open(path, info, gpu, from).unwrap(), gpu }
    }

    /// The time and brightness of the next picture.
    fn next(&mut self) -> Option<(i64, Vec<u8>)> {
        let frame = self.clip.next().unwrap()?;
        let (data, width, height) = match self.clip.pixels(&frame).unwrap() {
            Pixels::Memory(data, width, height) => (data.to_vec(), width, height),
            Pixels::Texture(from, slice, see) => (self.gpu.unwrap().read_decoded(&from, slice, &see), see.width, see.height),
        };
        let rows = data.chunks(width as usize).take(height as usize).step_by(ROWS);
        Some((frame.at_100ns, rows.flatten().copied().collect()))
    }
}

/// When the first picture is shown, in seconds: later than at 0 if some build on later ones.
fn delay(path: &Path, info: &Info) -> f64 {
    let first = Pictures::open(path, info, None, 0.0).clip.next().unwrap().unwrap();
    first.at_100ns as f64 / 1e7
}

/// How much two pictures are alike, in dB; 99 if they are the same.
fn likeness(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let off: u64 = a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2)).sum();
    if off == 0 { 99.0 } else { 10.0 * (255.0 * 255.0 * a.len() as f64 / off as f64).log10() }
}

/// The worst new picture and the worst copied one.
fn compare(source: &Path, target: &Path, kept: &[(f32, f32)], gpu: Option<&Gpu>) -> (f64, f64) {
    let (old_info, new_info) = (probe(source, 1.0).unwrap(), probe(target, 1.0).unwrap());
    let times = &old_info.times;
    let (old_delay, new_delay) = (delay(source, &old_info), delay(target, &new_info));
    let mut new = Pictures::open(target, &new_info, gpu, 0.0);
    let (mut worst_new, mut worst_copied) = (99.0f64, 99.0f64);
    let mut before = 0.0;
    let mut count = 0;
    for (from, to) in kept.iter().map(|(from, to)| (f64::from(*from), f64::from(*to))) {
        let first = times.partition_point(|time| *time < from - 0.002);
        let last = times.partition_point(|time| *time < to - 0.002);
        let mut old = Pictures::open(source, &old_info, gpu, times[first]);
        let mut copied = false;
        for (n, time) in times[first..last].iter().enumerate() {
            let expected = loop {
                let (at, picture) = old.next().expect("a picture of the source");
                if at as f64 / 1e7 - old_delay > time - 0.002 {
                    break picture;
                }
            };
            let (at, picture) = new.next().unwrap_or_else(|| panic!("picture {n} from {from} s is missing"));
            let place = before + time - from;
            let at = at as f64 / 1e7 - new_delay;
            assert!((at - place).abs() < 0.003, "picture {n} from {from} s is at {at}, not {place}");
            let alike = likeness(&expected, &picture);
            assert!(alike > 30.0, "picture {n} from {from} s shows something else: {alike} dB");
            copied |= alike == 99.0;
            let worst = if copied { &mut worst_copied } else { &mut worst_new };
            *worst = worst.min(alike);
            count += 1;
        }
        before += to - from;
    }
    assert!(new.next().is_none(), "more pictures than {count}");
    assert_eq!(count, probe_mp4_frame_times(target).len());
    (worst_new, worst_copied)
}

#[test]
#[ignore = "needs clips of your own"]
fn trims_show_what_was_there() {
    let _mf = MediaFoundation::start().unwrap();
    let clips = std::env::var("REWARP_TEST_CLIPS").expect("REWARP_TEST_CLIPS");
    let dir = TestDir::new("trims");
    let target = dir.join("edit.mp4");
    let cards: Vec<(String, Gpu)> = recording_cards()
        .into_iter()
        .map(|name| {
            let (device, _, _) = open_recording_device(&name).unwrap();
            (name, Gpu::from_device(&device).unwrap())
        })
        .collect();
    let decoders: Vec<(&str, Option<&Gpu>)> =
        std::iter::once(("processor", None)).chain(cards.iter().map(|(name, gpu)| (name.as_str(), Some(gpu)))).collect();
    for clip in clips.split(';').map(Path::new) {
        println!("{}", clip.file_name().unwrap().to_string_lossy());
        let plans: [(f32, f32, &[(f32, f32)]); 3] =
            [(0.37, 1.9, &[]), (1.73, 4.4, &[(2.21, 3.43)]), (2.05, 2.6, &[])];
        for (starts_at, ends_at, cuts) in plans {
            let spec = ClipEdit { starts_at, ends_at, cuts, ..Default::default() };
            let _ = std::fs::remove_file(&target);
            let began = Instant::now();
            let (_, kept) = edit_mp4_with_segments(clip, &target, &spec).unwrap();
            let took = began.elapsed().as_millis();
            // One picture, and up to two more by which those that build on later ones are delayed.
            assert!((-0.002..0.052).contains(&(starts_at - kept[0].0)), "it begins at {} s", kept[0].0);
            print!("  {starts_at}-{ends_at}: {took} ms");
            for (name, gpu) in &decoders {
                let (new, copied) = compare(clip, &target, &kept, *gpu);
                print!(" | {name}: new {new:.1} dB, copied {copied:.1} dB");
            }
            println!();
        }
    }
}
