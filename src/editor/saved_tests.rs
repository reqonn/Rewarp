//! What was saved, looked at again. Most of these end early on machines without a
//! real graphics card.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32};

use super::model::{Media, Project};
use super::render;
use crate::motion_blur::Exposure;
use crate::recode::film::tests::{all, clip, contrast, one_late, FRAMES, SIZE};
use crate::recode::film::Wanted;
use crate::recode::source::probe;
use crate::test_card::{film, film_with_gaps, wall};
use crate::test_dir::TestDir;
use crate::video_out::{Gpu, MediaFoundation};

/// Where pictures are missing the one before them is still there, also when a part
/// begins or ends.
#[test]
fn a_picture_stays_until_the_next_one() {
    let _mf = MediaFoundation::start().unwrap();
    let dir = TestDir::new("part-stays");
    let (path, out) = (dir.join("a.mp4"), dir.join("out.mp4"));
    let times: Vec<f64> = (0..10).chain(25..45).map(|n| f64::from(n) / 30.0).collect();
    if film_with_gaps(&path, &times).is_none() {
        return;
    }
    let save = |part: (f64, f64)| {
        let of = crate::editor::media::video(&path, "a").unwrap();
        let project = Project::of_stretches(vec![(of, vec![part])]).unwrap();
        let options = render::Options { quality: 12, ..Default::default() };
        render::render(&project, &out, options, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
    };
    save((0.1, 0.7));
    let secs = crate::clip_file::read_video_facts(&out).unwrap().duration_secs;
    assert!((secs - 0.6).abs() < 0.01, "{secs} s");

    save((0.5, 1.2));
    let begin = crate::clip_file::probe_mp4_frame_times(&out);
    assert!(begin[0] < 0.001 && (begin[1] - (times[10] - 0.5)).abs() < 0.002, "{begin:?}");
    let sharp = Wanted { gpu: None, blurs: None, light: Exposure::NONE };
    let (before, made) = (one_late(&path, sharp), one_late(&out, sharp));
    for (n, was) in [(0, 9), (1, 10), (2, 11)] {
        let (made, was) = (made[n].1[32 * 64 + 32], before[was].1[32 * 64 + 32]);
        assert!(made.abs_diff(was) < 4, "picture {n}: {made} instead of {was}");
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
    let of = crate::clip_file::read_video_facts(Path::new(&path)).expect("clip");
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
