//! Video files for tests, of a kind that Rewarp itself never writes.

use std::fs::{self, File};
use std::path::Path;

use super::decoder_setup::Setup;
use super::mp4_mux::{ClipFile, ClipTrack};
use super::mp4_parse::{probe_mp4_metadata, read_movie};
use super::MuxedSample;

/// The pictures of two videos in one, as if it had changed its size on the way.
pub fn one_after_the_other(videos: [&Path; 2], out: &Path) {
    let mut file = ClipFile::new(File::create(out).unwrap()).unwrap();
    let mut track = ClipTrack { sound: None, size: (0, 0), turned: None, timescale: 0, stsd: Vec::new(), samples: Vec::new() };
    for path in videos {
        let (bytes, movie) = (fs::read(path).unwrap(), read_movie(&mut File::open(path).unwrap()).unwrap());
        let video = movie.video().unwrap();
        let setup = Setup::read(&video.stsd_box).unwrap();
        for picture in &video.samples {
            let stored = &bytes[picture.offset as usize..][..picture.size as usize];
            // The header in front of the file only knows the first size.
            let data = if picture.is_sync { setup.with_sets(stored) } else { stored.to_vec() };
            let added = file.add(&data, picture.duration_ticks).unwrap();
            track.samples.push(MuxedSample { cts_offset: picture.cts_offset, is_sync: picture.is_sync, ..added });
        }
        if track.stsd.is_empty() {
            (track.stsd, track.timescale) = (video.stsd_box.clone(), video.timescale);
            track.size = probe_mp4_metadata(path).map(|of| (of.width, of.height)).unwrap();
        }
        assert_eq!(track.timescale, video.timescale);
    }
    file.finish(&[track]).unwrap();
}
