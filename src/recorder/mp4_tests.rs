//! From the spool to playable files. UNTESTED so far: these need the real MP4
//! writer, which was a stub where this was written. Remove the `ignore` lines
//! once it is there.

use super::tests::{frame, meta, push_patiently};
use super::*;
use crate::config::VideoCodec;
use crate::remuxer::{mux_packets_to_mp4, probe_mp4_metadata};
use crate::ring_buffer::{FootagePart, StreamFormat};
use crate::test_dir::TestDir;

const SMALL: StreamFormat = StreamFormat {
    width: 1280,
    height: 720,
    fps: 60,
    codec: VideoCodec::H264,
};

fn assert_playable(dir: &TestDir, part: &FootagePart) {
    let StreamFormat {
        width,
        height,
        fps,
        codec,
    } = part.format;
    let path = dir.join(format!("{width}.mp4"));
    mux_packets_to_mp4(&path, &part.packets, width, height, fps, codec, false).unwrap();
    let made = probe_mp4_metadata(&path).unwrap();
    assert_eq!(made.width, width);
    assert!((f64::from(made.duration_secs) - part.secs()).abs() < 0.1);
}

#[test]
fn a_dropped_recording_makes_a_playable_file() {
    let dir = TestDir::new("mp4-dropped");
    let path = spool_dir(&dir).join(".recording_1700000000_1.spool");
    let spooler = RecordingSpooler::start(path, &meta()).unwrap();
    for n in 0..125 {
        push_patiently(&spooler, frame(n, n == 0, 500));
    }
    drop(spooler);
    let found = leftover_spools(&dir);
    let parts = read_spool_parts(&found[0], &read_spool_meta(&found[0]).unwrap()).unwrap();
    assert_eq!(parts.len(), 1);
    assert_playable(&dir, &parts[0]);
}

#[test]
fn every_format_gets_a_file_of_its_own_size() {
    let dir = TestDir::new("mp4-formats");
    let path = spool_dir(&dir).join(".recording_1700000000_1.spool");
    let spooler = RecordingSpooler::start(path, &meta()).unwrap();
    for n in 0..125 {
        push_patiently(&spooler, frame(n, n == 0, 500));
    }
    spooler.begin_stream(SMALL);
    for n in 125..315 {
        push_patiently(&spooler, frame(n, n == 125, 9_000));
    }
    let parts = read_spool_parts(&spooler.finish(), &meta()).unwrap();
    let counts: Vec<_> = parts.iter().map(|part| part.packets.len()).collect();
    assert_eq!(counts, [125, 190]);
    for part in &parts {
        assert_playable(&dir, part);
    }
}
