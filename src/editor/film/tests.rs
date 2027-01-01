//! A wall that moves past the camera, with and without motion blur. These end
//! early on machines without a real graphics card.

use std::sync::atomic::{AtomicBool, AtomicU32};

use super::super::model::{Media, Project};
use super::super::render;
use super::*;
use crate::remuxer::test_files::one_after_the_other;
use crate::test_card::{film, film_with_gaps, wall};
use crate::test_dir::TestDir;
use crate::transcoder::source::probe;
use crate::video_out::MediaFoundation;

const SIZE: (u32, u32) = (320, 192);
const FRAMES: u32 = 24;

fn clip(dir: &TestDir) -> Option<(std::path::PathBuf, Info)> {
    let path = dir.join("a.mp4");
    film(&path, SIZE, FRAMES, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8)?;
    let info = probe(&path, 0.8).unwrap();
    Some((path, info))
}

/// Every moment from `start` on, with the brightness of its picture.
fn all(path: &Path, info: &Info, wanted: Wanted, start: f64) -> Vec<(f64, Vec<u8>)> {
    let mut film = Film::open(path, info, wanted, start).unwrap();
    let mut out = Vec::new();
    while let Some(moment) = film.next().unwrap() {
        let Pixels::Memory(data, w, h) = film.pixels(&moment).unwrap() else { panic!("not in memory") };
        assert_eq!((w, h), SIZE);
        out.push((moment.secs, data[..(w * h) as usize].to_vec()));
    }
    out
}

/// How different pixels beside and below each other are on average.
fn contrast(light: &[u8]) -> (f32, f32) {
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let places = || (16..h - 16).flat_map(|y| (32..w - 32).map(move |x| y * w + x));
    let mean = |step: usize| places().map(|i| f32::from(light[i].abs_diff(light[i + step]))).sum::<f32>() / places().count() as f32;
    (mean(1), mean(w))
}

#[test]
fn blurred_pictures_come_at_the_same_moments() {
    let _mf = MediaFoundation::start().unwrap();
    let Ok(gpu) = Gpu::new() else { return };
    let dir = TestDir::new("film-blur");
    let Some((path, info)) = clip(&dir) else { return };
    let sharp = Wanted { gpu: None, blurs: Some(&gpu), light: Exposure::NONE };
    let blurred = Wanted { light: Exposure::of(1.0 / 30.0), ..sharp };
    let (a, b) = (all(&path, &info, sharp, 0.0), all(&path, &info, blurred, 0.0));
    let times = |v: &[(f64, Vec<u8>)]| v.iter().map(|m| m.0).collect::<Vec<_>>();
    assert_eq!((a.len(), times(&a)), (FRAMES as usize, times(&b)));
    for (n, (a, b)) in a.iter().zip(&b).enumerate() {
        let (before, now) = (contrast(&a.1), contrast(&b.1));
        assert!(now.0 < before.0 * 0.6, "picture {n} is not blurred along its way: {before:?} {now:?}");
        assert!(now.1 > before.1 * 0.3, "picture {n} is blurred across its way: {before:?} {now:?}");
    }
    // Begun in the middle it is the same picture.
    let late = all(&path, &info, blurred, a[12].0);
    let at = late.iter().position(|m| m.0 == a[12].0).unwrap();
    for n in [0, 3] {
        let most = late[at + n].1.iter().zip(&b[12 + n].1).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(most <= Some(2), "{n} later: {most:?}");
    }
}

/// Size and brightness of all pictures, one asked for when the next is known
/// already, as it is done where pictures of several tracks come together.
fn one_late(path: &Path, wanted: Wanted) -> Vec<((u32, u32), Vec<u8>)> {
    let mut film = Film::open(path, &probe(path, 0.8).unwrap(), wanted, 0.0).unwrap();
    let (mut out, mut next) = (Vec::new(), film.next().unwrap());
    while let Some(now) = next {
        next = film.next().unwrap();
        out.push(match film.pixels(&now).unwrap() {
            Pixels::Memory(data, w, h) => ((w, h), data[..(w * h) as usize].to_vec()),
            Pixels::Texture(_, _, pic) => ((pic.width, pic.height), Vec::new()),
        });
    }
    out
}

/// Where pictures are missing the one before them is still there, also when a part
/// begins.
#[test]
fn a_part_begins_with_the_picture_that_is_there() {
    let _mf = MediaFoundation::start().unwrap();
    let dir = TestDir::new("part-stays");
    let (path, out) = (dir.join("a.mp4"), dir.join("out.mp4"));
    let times: Vec<f64> = (0..10).chain(25..45).map(|n| f64::from(n) / 30.0).collect();
    if film_with_gaps(&path, &times).is_none() {
        return;
    }
    let of = crate::editor::media::video(&path, "a").unwrap();
    let project = Project::of_stretches(vec![(of, vec![(0.5, 1.2)])]).unwrap();
    let options = render::Options { quality: 12, ..Default::default() };
    render::render(&project, &out, options, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
    let begin = crate::remuxer::probe_mp4_frame_times(&out);
    assert!(begin[0] < 0.001 && (begin[1] - (times[10] - 0.5)).abs() < 0.002, "{begin:?}");
    let sharp = Wanted { gpu: None, blurs: None, light: Exposure::NONE };
    let (before, made) = (one_late(&path, sharp), one_late(&out, sharp));
    for (n, was) in [(0, 9), (1, 10), (2, 11)] {
        let (made, was) = (made[n].1[32 * 64 + 32], before[was].1[32 * 64 + 32]);
        assert!(made.abs_diff(was) < 4, "picture {n}: {made} instead of {was}");
    }
}

#[test]
fn a_clip_may_change_its_size() {
    let _mf = MediaFoundation::start().unwrap();
    let Ok(gpu) = Gpu::new() else { return };
    let dir = TestDir::new("film-size");
    let [first, second, both] = ["1.mp4", "2.mp4", "both.mp4"].map(|name| dir.join(name));
    for (path, size) in [(&first, SIZE), (&second, (256, 256))] {
        if film(path, size, 12, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8).is_none() {
            return;
        }
    }
    one_after_the_other([&first, &second], &both);
    for light in [Exposure::NONE, Exposure::of(1.0 / 30.0)] {
        for decoder in [None, Some(&gpu)] {
            let wanted = Wanted { gpu: decoder, blurs: Some(&gpu), light };
            let (alone, made) = ([one_late(&first, wanted), one_late(&second, wanted)].concat(), one_late(&both, wanted));
            assert_eq!(made.len(), 24);
            for (n, (alone, made)) in alone.iter().zip(&made).enumerate() {
                assert_eq!(alone.0, made.0, "picture {n}, {light:?}");
                let most = alone.1.iter().zip(&made.1).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(most <= Some(2), "picture {n}, {light:?}: {most:?}");
            }
        }
    }
}

#[test]
fn a_saved_edit_is_blurred_where_it_should_be() {
    let _mf = MediaFoundation::start().unwrap();
    if Gpu::new().is_err() {
        return;
    }
    let dir = TestDir::new("saved-blur");
    let Some((path, _)) = clip(&dir) else { return };
    let of = Media { secs: f64::from(FRAMES) / 30.0, still: false, fps: 30, ..Media::picture(path.to_string_lossy().into_owned(), "a".into(), SIZE.0, SIZE.1) };
    let mut project = Project::new(of);
    let second = project.split(0.4).unwrap();
    project.any_mut(second).unwrap().blur = 1.0;
    let out = dir.join("out.mp4");
    let made = render::render(&project, &out, render::Options { quality: 12, ..Default::default() }, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
    assert!(!made.blur_is_missing);
    let info = probe(&out, 0.8).unwrap();
    let made = all(&out, &info, Wanted { gpu: None, blurs: None, light: Exposure::NONE }, 0.0);
    assert_eq!(made.len(), FRAMES as usize);
    let along: Vec<f32> = made.iter().map(|m| contrast(&m.1).0).collect();
    let (sharp, blurred) = along.split_at(12);
    let least = sharp.iter().copied().fold(f32::MAX, f32::min);
    assert!(blurred.iter().all(|v| *v < least * 0.7), "{along:?}");
}

/// The card can blur, but not pictures as small as these.
#[test]
fn it_says_so_when_the_blur_is_missing() {
    let _mf = MediaFoundation::start().unwrap();
    if Gpu::new().is_err() {
        return;
    }
    let dir = TestDir::new("missing-blur");
    let (path, out) = (dir.join("a.mp4"), dir.join("out.mp4"));
    if film(&path, (160, 48), 12, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8).is_none() {
        return;
    }
    let of = Media { secs: 0.4, still: false, fps: 30, ..Media::picture(path.to_string_lossy().into_owned(), "a".into(), 160, 48) };
    for (blur, speed, fade_in) in [(0.0, 1.0, 0.0), (1.0, 1.0, 0.0), (1.0, 0.5, 0.2)] {
        let mut project = Project::new(of.clone());
        let part = &mut project.parts[0];
        (part.blur, part.speed, part.fade_in) = (blur, speed, fade_in);
        let options = render::Options { quality: 12, ..Default::default() };
        let made = render::render(&project, &out, options, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!(made.blur_is_missing, blur > 0.0, "blur {blur}, speed {speed}");
    }
}

/// Saves some seconds of a clip of your own, with each of these amounts of motion
/// blur, and tells how long that takes:
/// `REWARP_TEST_CLIP=<mp4> REWARP_TEST_BLUR=0,0.5,1 REWARP_DUMP_DIR=<dir>
/// cargo test --release --lib save_bench -- --ignored --nocapture`, from the
/// second `REWARP_DUMP_FROM` on
#[test]
#[ignore = "needs a clip of your own"]
fn save_bench() {
    let set = |name: &str| std::env::var(name).ok();
    let number = |name: &str, or: f64| set(name).and_then(|v| v.parse().ok()).unwrap_or(or);
    let (Some(path), Some(dir)) = (set("REWARP_TEST_CLIP"), set("REWARP_DUMP_DIR")) else { return };
    let of = crate::remuxer::probe_mp4_metadata(Path::new(&path)).expect("clip");
    let (from, secs) = (number("REWARP_DUMP_FROM", 0.0), number("REWARP_TEST_SECS", 4.0));
    let media = Media { secs: f64::from(of.duration_secs), still: false, fps: of.fps, ..Media::picture(path, "clip".into(), of.width, of.height) };
    let mut project = Project::of_stretches(vec![(media, vec![(from, from + secs)])]).unwrap();
    let amounts = set("REWARP_TEST_BLUR").unwrap_or("0,0.5".to_owned());
    for blur in amounts.split(',').filter_map(|v| v.parse::<f32>().ok()) {
        project.parts[0].blur = blur;
        let name = format!("blur-{:.0}", blur * 100.0);
        let out = Path::new(&dir).join(format!("{name}.mp4"));
        let began = std::time::Instant::now();
        let bytes = render::render(&project, &out, render::Options::default(), &AtomicU32::new(0), &AtomicBool::new(false)).unwrap().bytes;
        println!("{name}: {secs} s at {}x{} {} fps in {:.1} s, {:.1} MB", of.width, of.height, of.fps, began.elapsed().as_secs_f64(), bytes as f64 / 1_048_576.0);
    }
}
