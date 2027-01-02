//! A wall that moves past the camera, with and without motion blur. These end
//! early on machines without a real graphics card.

use super::super::source::probe;
use super::*;
use crate::clip_file::test_files::one_after_the_other;
use crate::test_card::{film, wall};
use crate::test_dir::TestDir;
use crate::video_out::MediaFoundation;

pub(crate) const SIZE: (u32, u32) = (320, 192);
pub(crate) const FRAMES: u32 = 24;

/// The wall, 30 pictures a second.
pub(crate) fn clip(dir: &TestDir) -> Option<(std::path::PathBuf, Info)> {
    let path = dir.join("a.mp4");
    film(&path, SIZE, FRAMES, |n, x, y| (wall((x + n * 12) as i32, y as i32) * 255.0) as u8)?;
    let info = probe(&path, 0.8).unwrap();
    Some((path, info))
}

/// Every moment from `start` on, with the brightness of its picture.
pub(crate) fn all(path: &Path, info: &Info, wanted: Wanted, start: f64) -> Vec<(f64, Vec<u8>)> {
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
pub(crate) fn contrast(light: &[u8]) -> (f32, f32) {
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
pub(crate) fn one_late(path: &Path, wanted: Wanted) -> Vec<((u32, u32), Vec<u8>)> {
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
