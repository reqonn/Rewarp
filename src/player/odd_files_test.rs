//! What becomes of files that are damaged or come from other programs:
//! `REWARP_TEST_FILES=<folder> cargo test --lib odd_files -- --ignored --nocapture`
//! prints what the list and the player make of each.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use super::frame_pool::SpareFrames;
use super::video_reader::VideoReader;

/// Pictures until the end, when the last one begins, and how long it took.
fn pictures(path: &Path) -> String {
    let now = Instant::now();
    let mut reader = match VideoReader::open(path) {
        Ok(reader) => reader,
        Err(why) => return format!("does not open: {}", why.chars().take(70).collect::<String>()),
    };
    reader.fit_into(320, 180);
    let (pool, stop) = (SpareFrames::new(), AtomicBool::new(false));
    let (mut count, mut last) = (0, -1.0);
    while let Some((at, _)) = reader.next_frame_at(last + 0.002, &pool, &stop) {
        (count, last) = (count + 1, at);
    }
    format!("{count} pictures until {last:.2} s ({} ms)", now.elapsed().as_millis())
}

#[test]
#[ignore = "needs a folder of files"]
fn what_becomes_of_odd_files() {
    let folder = std::env::var("REWARP_TEST_FILES").expect("a folder");
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    for file in files {
        let now = Instant::now();
        let facts = match crate::clip_file::read_video_facts(&file) {
            Ok(f) => format!("{:.2} s {}x{} {} fps {} {} tracks", f.duration_secs, f.width, f.height, f.fps, f.codec, f.track_count),
            Err(why) => format!("not read: {why}"),
        };
        let took = now.elapsed().as_millis();
        println!("{:<20} {facts} ({took} ms)\n{:<20} {}", file.file_name().unwrap().to_string_lossy(), "", pictures(&file));
    }
}
