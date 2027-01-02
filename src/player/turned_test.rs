//! A video filmed with a phone held upright, from the file to the screen and
//! into an export.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use egui::Color32;

use super::frame_pool::FrameBufferPool;
use super::video_reader::VideoReader;
use crate::config::VideoCodec;
use crate::remuxer::probe_mp4_metadata;
use crate::test_dir::TestDir;
use crate::transcoder::source::{probe, Pixels, Source};
use crate::video_out::{Backend, Gpu, MediaFoundation, Rate, Settings, VideoOut};

const SIZE: (u32, u32) = (320, 192);
const RED: Color32 = Color32::from_rgb(255, 0, 0);
const GREEN: Color32 = Color32::from_rgb(0, 255, 0);
const BLUE: Color32 = Color32::from_rgb(0, 0, 255);
const WHITE: Color32 = Color32::WHITE;

/// Red and green above blue and white. `None` where Windows has no encoder.
pub(super) fn film(path: &Path) -> Option<()> {
    let (w, h) = SIZE;
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: w,
        height: h,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(18),
        audio_bps: 0,
        secs: 0.5,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    let colour = |x: u32, y: u32| match (x < w / 2, y < h / 2) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => WHITE,
    };
    let bgra: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| colour(x, y))).flat_map(|c| [c.b(), c.g(), c.r(), 255]).collect();
    for n in 0..15 {
        out.push_bgra(&bgra, w as usize * 4, w, h, n * 333_333).unwrap();
    }
    out.finish().unwrap();
    Some(())
}

/// Writes into the file how the phone was held.
fn hold(path: &Path, degrees: u32) {
    let (w, h) = (SIZE.0 as i32, SIZE.1 as i32);
    let [a, b, c, d, x, y] = match degrees {
        90 => [0, 1, -1, 0, h, 0],
        180 => [-1, 0, 0, -1, w, h],
        270 => [0, -1, 1, 0, 0, w],
        _ => [1, 0, 0, 1, 0, 0],
    }
    .map(|n: i32| n << 16);
    let mut file = std::fs::read(path).unwrap();
    let tkhd = file.windows(4).position(|w| w == b"tkhd").unwrap() + 4;
    let at = tkhd + if file[tkhd] == 1 { 52 } else { 40 };
    file[at..at + 36].copy_from_slice(&[a, b, 0, c, d, 0, x, y, 1 << 30].map(i32::to_be_bytes).concat());
    std::fs::write(path, file).unwrap();
}

/// The colours in the corners, as one reads them.
fn corners([w, h]: [usize; 2], at: impl Fn(usize, usize) -> Color32) -> [Color32; 4] {
    [(w / 4, h / 4), (w * 3 / 4, h / 4), (w / 4, h * 3 / 4), (w * 3 / 4, h * 3 / 4)].map(|(x, y)| {
        let near = at(x, y);
        let alike = |c: &Color32| (0..3).all(|n| c.to_array()[n].abs_diff(near.to_array()[n]) < 40);
        [RED, GREEN, BLUE, WHITE].into_iter().find(alike).unwrap_or(near)
    })
}

/// Of an NV12 picture; only brightness and one colour are needed to tell them apart.
fn corners_nv12(data: &[u8], (w, h): (u32, u32)) -> [Color32; 4] {
    let (w, h) = (w as usize, h as usize);
    corners([w, h], |x, y| {
        let (light, blue) = (data[y * w + x], data[w * h + y / 2 * w + x / 2 * 2]);
        let known = [(63, 102, RED), (173, 42, GREEN), (32, 240, BLUE), (235, 128, WHITE)];
        let found = known.into_iter().find(|(l, b, _)| light.abs_diff(*l) < 12 && blue.abs_diff(*b) < 12);
        found.map_or(Color32::from_rgb(light, blue, 0), |(.., colour)| colour)
    })
}

fn check(open: fn(&Path) -> Result<VideoReader, String>, gpu: Option<&Gpu>) {
    let dir = TestDir::new("turned");
    let clip = dir.join("phone.mp4");
    if film(&clip).is_none() {
        return;
    }
    let _mf = MediaFoundation::start().unwrap();
    let wide = [RED, GREEN, BLUE, WHITE];
    for (degrees, shown) in [(0, wide), (90, [BLUE, RED, WHITE, GREEN]), (180, [WHITE, BLUE, GREEN, RED]), (270, [GREEN, WHITE, RED, BLUE])] {
        hold(&clip, degrees);
        let size = if degrees % 180 == 0 { SIZE } else { (SIZE.1, SIZE.0) };
        let known = probe_mp4_metadata(&clip).unwrap();
        assert_eq!((known.width, known.height), size, "in the library, {degrees}");

        let (pool, stop) = (FrameBufferPool::new(), AtomicBool::new(false));
        let mut reader = open(&clip).unwrap();
        assert_eq!(reader.size(), size, "in the viewer, {degrees}");
        for part in [1, 2] {
            let wanted = (size.0 / part, size.1 / part);
            reader.set_target_dims(wanted.0, wanted.1);
            assert_eq!(reader.effective_out_dims(), wanted);
            let picture = reader.seek_and_land(0.2, Duration::from_secs(9), &pool, &stop, None).unwrap().picture.unwrap();
            assert_eq!(picture.size, [wanted.0 as usize, wanted.1 as usize]);
            assert_eq!(corners(picture.size, |x, y| picture[(x, y)]), shown, "in the viewer, {degrees}");
        }

        let info = probe(&clip, 0.5).unwrap();
        assert_eq!((info.width, info.height), size, "in an export, {degrees}");
        let mut source = Source::open(&clip, &info, gpu, 0.0).unwrap();
        for _ in 0..3 {
            let frame = source.next().unwrap().unwrap();
            let (data, w, h) = match source.pixels(&frame).unwrap() {
                Pixels::Memory(data, w, h) => (data.to_vec(), w, h),
                Pixels::Texture(texture, slice, see) => (gpu.unwrap().read_decoded(&texture, slice, &see), see.width, see.height),
            };
            assert_eq!((w, h), size);
            assert_eq!(corners_nv12(&data, size), shown, "in an export, {degrees}");
        }
    }
}

#[test]
fn a_phone_video_is_shown_the_right_way_up() {
    check(VideoReader::open_cpu, None);
}

#[test]
#[ignore = "needs a graphics card"]
fn a_graphics_card_turns_phone_videos() {
    check(VideoReader::open, Some(&Gpu::new().unwrap()));
}
