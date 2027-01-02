//! Video files for tests, of a kind that Rewarp itself never writes.

use std::fs::{self, File};
use std::path::Path;

use super::decoder_setup::Setup;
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
