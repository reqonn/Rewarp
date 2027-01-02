//! Video files for tests, of a kind that Rewarp itself never writes.

use std::fs::{self, File};
use std::path::Path;

use super::decoder_setup::Setup;
use super::mp4_boxes::boxed;
use super::mp4_mux::{ClipFile, ClipTrack};
use super::mp4_parse::{read_movie, read_video_facts};
use super::FileSample;

/// The pictures of two videos in one, as if it had changed its size on the way.
pub fn one_after_the_other(videos: [&Path; 2], out: &Path) {
    let mut file = ClipFile::new(File::create(out).unwrap()).unwrap();
    let mut track = ClipTrack { sound: None, size: (0, 0), turned: None, timescale: 0, stsd: Vec::new(), samples: Vec::new() };
    for path in videos {
        let (bytes, movie) = (fs::read(path).unwrap(), read_movie(&mut File::open(path).unwrap()).unwrap());
        let video = movie.video().unwrap();
        let setup = Setup::read(&video.setup_box).unwrap();
        for picture in &video.samples {
            let stored = &bytes[picture.offset as usize..][..picture.size as usize];
            // The header in front of the file only knows the first size.
            let data = if picture.is_key { setup.with_sets(stored) } else { stored.to_vec() };
            let added = file.add(&data, picture.lasts).unwrap();
            track.samples.push(FileSample { shown_later: picture.shown_later, is_key: picture.is_key, ..added });
        }
        if track.stsd.is_empty() {
            (track.stsd, track.timescale) = (video.setup_box.clone(), video.timescale);
            track.size = read_video_facts(path).map(|of| (of.width, of.height)).unwrap();
        }
        assert_eq!(track.timescale, video.timescale);
    }
    file.finish(&[track]).unwrap();
}

/// A box that begins with its flags, as most do.
fn table(tag: &[u8; 4], flags: u32, numbers: &[u32]) -> Vec<u8> {
    let all: Vec<u8> = [flags].iter().chain(numbers).flat_map(|n| n.to_be_bytes()).collect();
    boxed(tag, &all)
}

/// An MP4 that is written in parts, 60 pictures a second. Each part has the time it begins at,
/// counted in pictures, and the sizes of its pictures, the first of which is a key frame. All
/// bytes of a picture are its number, from 1 on.
pub fn in_parts(parts: &[(u32, &[u32])]) -> Vec<u8> {
    const ONE: u32 = 1 << 16;
    const ID: u32 = 7;
    let mut head = vec![0; 20];
    head[2] = ID;
    (head[9], head[13], head[17]) = (ONE, ONE, 1 << 30);
    (head[18], head[19]) = (640 << 16, 360 << 16);
    let name = |name: &[u8; 4]| u32::from_be_bytes(*name);
    let tables = [
        table(b"stsd", 0, &[1, 16, name(b"avc1"), 0, 0]),
        table(b"stsz", 0, &[0, 0]),
        table(b"stco", 0, &[0]),
        table(b"stsc", 0, &[0]),
        table(b"stts", 0, &[0]),
    ];
    let media = [
        table(b"mdhd", 0, &[0, 0, 60, 0]),
        table(b"hdlr", 0, &[0, name(b"vide"), 0, 0, 0, 0]),
        boxed(b"minf", &boxed(b"stbl", &tables.concat())),
    ];
    let track = [table(b"tkhd", 0, &head), boxed(b"mdia", &media.concat())];
    let usual = table(b"trex", 0, &[ID, 1, 1, 0, 1 << 16]);
    let moov = [table(b"mvhd", 0, &[0, 0, 1000, 0]), boxed(b"trak", &track.concat()), boxed(b"mvex", &usual)];
    let mut file = [boxed(b"ftyp", b"isom"), boxed(b"moov", &moov.concat())].concat();

    let mut number = 0;
    for (begins, sizes) in parts {
        let moof = |data_at: u32| {
            let run = [&[sizes.len() as u32, data_at, 0], *sizes].concat();
            let track = [table(b"tfhd", 0x2_0000, &[ID]), table(b"tfdt", 0, &[*begins]), table(b"trun", 0x205, &run)];
            boxed(b"moof", &[table(b"mfhd", 0, &[1]), boxed(b"traf", &track.concat())].concat())
        };
        let mut data = Vec::new();
        for size in *sizes {
            number += 1;
            data.extend(vec![number; *size as usize]);
        }
        file.extend(moof(moof(0).len() as u32 + 8));
        file.extend(boxed(b"mdat", &data));
    }
    file
}
