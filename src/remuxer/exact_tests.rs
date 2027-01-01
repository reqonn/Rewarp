//! Trims that begin between two key frames. The new pictures are made up; real ones are
//! looked at in `capture/remake_test.rs`.

use std::fs;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::edit::{CHANGED, STILL_SAVING, TOO_SHORT};
use super::mp4_boxes::{box_bytes, build_moov, with_pasp, Kind, Track};
use super::mp4_parse::ParsedTrack;
use super::tests::{edit_with, files_in, frame_data, movie, recording, sample_data, save, tone, trim, video, CODECS, SEC};
use super::video_nals::{push_nal, strip_av1_delimiters};
use super::*;
use crate::capture::Again;
use crate::config::VideoCodec;
use crate::library::Mark;
use crate::player::decode_audio_tracks_for_export;
use crate::ring_buffer::{PacketData, PacketTrack};
use crate::test_dir::TestDir;

type Fits<'a> = &'a dyn Fn(&[u8]) -> bool;
type Each<'a> = &'a mut dyn FnMut(&[u8], bool) -> Result<(), String>;

/// New pictures count from here, so they can be told from the recorded ones.
const NEW: usize = 900;

/// Stands in for the encoder that made the clip: its pictures bring the same decoder setup.
pub(super) fn new_pictures(codec: VideoCodec) -> impl Fn(&Again, Fits, Each) -> Result<(), String> {
    move |what, _, each| {
        let picture = |i| frame_data(codec, i == 0, NEW + i);
        (0..what.times.len()).try_for_each(|i| each(&picture(i), i == 0))
    }
}

/// A packet of an encoder as a file holds it.
fn stored(codec: VideoCodec, data: &[u8]) -> Vec<u8> {
    if codec == VideoCodec::Av1 {
        return strip_av1_delimiters(data);
    }
    let mut out = Vec::new();
    annex_b_nals(data).into_iter().for_each(|nal| push_nal(&mut out, nal));
    out
}

fn clip(dir: &TestDir, codec: VideoCodec, ending: &str) -> PathBuf {
    let path = dir.join(format!("clip-{codec:?}.{ending}"));
    save(&path, &recording(codec), codec, true);
    path
}

#[test]
fn a_trim_begins_exactly_where_it_is_set() {
    let dir = TestDir::new("exact");
    let target = dir.join("edit.mp4");
    for codec in CODECS {
        for ending in ["mp4", "mkv"] {
            let source = clip(&dir, codec, ending);
            // Every 15th picture is a key frame, and this begins with number 21.
            let (meta, kept) = edit_with(&source, &target, &trim(0.7, 2.0), &new_pictures(codec)).unwrap();
            assert_eq!((kept, meta.duration_secs), (vec![(0.7, 2.0)], 1.3));

            let files = (fs::read(&source).unwrap(), fs::read(&target).unwrap());
            let (old, new) = (movie(&source), movie(&target));
            let (old, new) = (&old.tracks[0], &new.tracks[0]);
            assert_eq!(new.stsd_box, with_pasp(&old.stsd_box));
            assert_eq!(new.samples.len(), 39);
            for (i, sample) in new.samples.iter().enumerate() {
                let found = sample_data(&files.1, sample);
                match i {
                    0..9 => assert_eq!(found, stored(codec, &frame_data(codec, i == 0, NEW + i))),
                    // The first copied one always brings the clip's setup.
                    9 => assert_eq!(found, stored(codec, &frame_data(codec, true, 30))),
                    _ => assert_eq!(found, sample_data(&files.0, &old.samples[21 + i])),
                }
                assert_eq!((sample.is_sync, sample.duration_ticks), (i == 0 || (21 + i) % 15 == 0, 3000));
            }
        }
    }
}

#[test]
fn every_piece_between_cuts_is_exact() {
    let dir = TestDir::new("exact-cuts");
    let (source, target) = (clip(&dir, VideoCodec::H264, "mp4"), dir.join("edit.mp4"));
    // The last piece has no key frame of its own.
    let spec = ClipEditSpec { cut_ranges: &[(1.2, 1.7), (3.0, 4.1), (4.4, 5.6)], ..trim(0.3, 5.9) };
    let (meta, kept) = edit_with(&source, &target, &spec, &new_pictures(VideoCodec::H264)).unwrap();
    assert_eq!(kept, [(0.3, 1.2), (1.7, 3.0), (4.1, 4.4), (5.6, 5.9)]);
    assert!((meta.duration_secs - 2.8).abs() < 1e-5);
    assert_eq!(kept_bookmarks(&kept, &[2000, 5700].map(Mark::plain)), [1200, 2600].map(Mark::plain));
    let keys: Vec<f32> = probe_mp4_keyframe_times(&target).iter().map(|secs| (secs * 30.0).round()).collect();
    // Each new piece, and the key frames of the clip in it: 15, 30; 60, 75; none; none.
    assert_eq!(keys, [0.0, 6.0, 21.0, 27.0, 36.0, 51.0, 66.0, 75.0]);
}

#[test]
fn another_encoder_brings_its_own_setup() {
    let dir = TestDir::new("exact-other");
    let codec = VideoCodec::H264;
    let target = dir.join("edit.mp4");
    for ending in ["mp4", "mkv"] {
        let source = clip(&dir, codec, ending);
        // A different level changes nothing; anything else does.
        for (byte, same) in [(7, true), (8, false)] {
            let first = || {
                let mut data = frame_data(codec, true, NEW);
                data[byte] ^= 1;
                data
            };
            let maker = |what: &Again, fits: Fits, each: Each| {
                assert_eq!(fits(&first()), same);
                each(&first(), true)?;
                (1..what.times.len()).try_for_each(|i| each(&frame_data(codec, false, NEW + i), false))
            };
            edit_with(&source, &target, &trim(0.7, 2.0), &maker).unwrap();
            let (file, new) = (fs::read(&target).unwrap(), movie(&target));
            let expected = if same { frame_data(codec, true, NEW) } else { first() };
            assert_eq!(sample_data(&file, &new.tracks[0].samples[0]), stored(codec, &expected));
            assert_eq!(sample_data(&file, &new.tracks[0].samples[9]), stored(codec, &frame_data(codec, true, 30)));
        }
    }
}

#[test]
fn the_maker_learns_what_it_needs() {
    let dir = TestDir::new("exact-asks");
    let source = clip(&dir, VideoCodec::Hevc, "mp4");
    let maker = |what: &Again, _: Fits, _: Each| {
        assert_eq!((what.path, what.codec, what.size, what.fps), (&*source, VideoCodec::Hevc, (640, 360), 30));
        // From the key frame at 0.5 s: the pictures 21 to 29.
        assert_eq!((what.from, what.times.len(), what.times[0]), (SEC / 2, 9, 7_000_000));
        assert_eq!(what.times[8], 9_666_666);
        Err("that was all".to_owned())
    };
    edit_with(&source, &dir.join("edit.mp4"), &trim(0.7, 2.0), &maker).unwrap();
}

#[test]
fn if_making_fails_the_key_frame_before_begins() {
    let dir = TestDir::new("exact-fails");
    let (source, target) = (clip(&dir, VideoCodec::H264, "mp4"), dir.join("edit.mp4"));
    let picture = |i: usize| frame_data(VideoCodec::H264, i == 0, NEW + i);
    let spec = ClipEditSpec { cut_ranges: &[(2.1, 3.3)], ..trim(0.7, 5.0) };
    // How many it makes, whether it says that it failed, and whether the first is a key frame.
    let mut plain = None;
    for (count, fails, opens) in [(0, true, true), (5, true, true), (5, false, true), (99, false, true), (9, false, false)] {
        let maker = |_: &Again, _: Fits, each: Each| {
            (0..count).try_for_each(|i| each(&picture(i), i == 0 && opens))?;
            if fails { Err("no more".to_owned()) } else { Ok(()) }
        };
        let (_, kept) = edit_with(&source, &target, &spec, &maker).unwrap();
        assert_eq!(kept, [(0.5, 2.1), (3.0, 5.0)]);
        let file = fs::read(&target).unwrap();
        assert!(*plain.get_or_insert_with(|| file.clone()) == file, "{count} pictures left something behind");
    }
}

#[test]
fn a_part_that_cannot_be_made_is_not_lost_unseen() {
    let dir = TestDir::new("exact-short");
    let source = clip(&dir, VideoCodec::H264, "mp4");
    let before = fs::read(&source).unwrap();
    // Between the cuts there is no key frame.
    let spec = ClipEditSpec { cut_ranges: &[(1.1, 1.2), (1.4, 2.2)], ..trim(0.7, 3.0) };
    let (_, kept) = edit_with(&source, &dir.join("edit.mp4"), &spec, &new_pictures(VideoCodec::H264)).unwrap();
    assert_eq!(kept, [(0.7, 1.1), (1.2, 1.4), (2.2, 3.0)]);
    let maker = |_: &Again, _: Fits, _: Each| Err("no encoder".to_owned());
    assert_eq!(edit_with(&source, &source, &spec, &maker).unwrap_err(), TOO_SHORT);
    assert!(fs::read(&source).unwrap() == before);
    assert_eq!(files_in(&dir), ["clip-H264.mp4", "edit.mp4"]);
}

#[test]
fn an_edit_replaces_nothing_but_its_own_clip() {
    let dir = TestDir::new("exact-meanwhile");
    let (source, target) = (clip(&dir, VideoCodec::H264, "mp4"), dir.join("edit.mp4"));
    let before = fs::read(&source).unwrap();
    // Another file gets the name while the edit is being written.
    let maker = |_: &Again, _: Fits, _: Each| {
        fs::write(&target, b"theirs").unwrap();
        Err("no encoder".to_owned())
    };
    let error = edit_with(&source, &target, &trim(0.7, 2.0), &maker).unwrap_err();
    assert!(error.starts_with("replace clip: "), "{error}");
    assert_eq!((fs::read(&target).unwrap(), fs::read(&source).unwrap() == before), (b"theirs".to_vec(), true));
    assert_eq!(files_in(&dir), ["clip-H264.mp4", "edit.mp4"]);
    // Or it is the clip that is moved away, and another file gets its name. That one may still
    // be open somewhere when the edit is done.
    let moved = dir.join("moved.mp4");
    for busy in [false, true] {
        let maker = |_: &Again, _: Fits, _: Each| {
            fs::rename(&source, &moved).unwrap();
            let mut theirs = fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(&source).unwrap();
            theirs.write_all(b"theirs").unwrap();
            let wait = Duration::from_millis(if busy { 300 } else { 0 });
            let hold = std::thread::spawn(move || (std::thread::sleep(wait), drop(theirs)));
            if !busy {
                hold.join().unwrap();
            }
            Err("no encoder".to_owned())
        };
        assert_eq!(edit_with(&source, &source, &trim(0.7, 2.0), &maker).unwrap_err(), CHANGED, "{busy}");
        assert_eq!((fs::read(&source).unwrap(), fs::read(&moved).unwrap() == before), (b"theirs".to_vec(), true));
        assert_eq!(files_in(&dir), ["clip-H264.mp4", "edit.mp4", "moved.mp4"]);
        fs::rename(&moved, &source).unwrap();
    }
}

/// Its name and folder are written behind it.
#[test]
fn a_clip_can_be_renamed_while_it_is_edited() {
    use crate::clip_tag::{self, ClipTag};
    let dir = TestDir::new("exact-renamed");
    let source = clip(&dir, VideoCodec::H264, "mp4");
    clip_tag::write(&source, &ClipTag::default()).unwrap();
    let make = new_pictures(VideoCodec::H264);
    let maker = |what: &Again, fits: Fits, each: Each| {
        clip_tag::write(&source, &ClipTag { title: "A much longer name".into(), ..Default::default() }).unwrap();
        make(what, fits, each)
    };
    assert_eq!(edit_with(&source, &source, &trim(0.7, 2.0), &maker).unwrap().0.duration_secs, 1.3);
    assert_eq!(files_in(&dir), ["clip-H264.mp4"]);
}

#[test]
fn a_clip_is_only_changed_by_one_at_a_time() {
    let dir = TestDir::new("exact-twice");
    let source = clip(&dir, VideoCodec::H264, "mp4");
    let make = new_pictures(VideoCodec::H264);
    let maker = |what: &Again, fits: Fits, each: Each| {
        // Saved a second time meanwhile, and another clip too.
        assert_eq!(edit_with(&source, &source, &trim(1.0, 3.0), &make).unwrap_err(), STILL_SAVING);
        edit_with(&source, &dir.join("other.mp4"), &trim(1.0, 3.0), &make).unwrap();
        make(what, fits, each)
    };
    let (meta, _) = edit_with(&source, &source, &trim(0.7, 5.0), &maker).unwrap();
    assert_eq!(meta.duration_secs, 4.3);
    // It is free again, also after a failure.
    edit_with(&source, &source, &trim(9.0, 9.5), &make).unwrap_err();
    assert_eq!(edit_with(&source, &source, &trim(0.3, 3.0), &make).unwrap().0.duration_secs, 2.7);
    assert_eq!(files_in(&dir), ["clip-H264.mp4", "other.mp4"]);
}

#[test]
fn a_cut_within_a_picture_that_stands_for_long() {
    let dir = TestDir::new("exact-long");
    let (source, target) = (dir.join("clip.mp4"), dir.join("edit.mp4"));
    let mut packets = video(VideoCodec::H264, 180, 30, 15);
    let begin = packets[0].pts_100ns;
    packets.retain(|packet| !(begin + SEC * 11 / 10..begin + 3 * SEC).contains(&packet.pts_100ns));
    save(&source, &packets, VideoCodec::H264, false);
    let spec = ClipEditSpec { cut_ranges: &[(1.5, 2.0)], ..trim(0.7, 4.0) };
    let (meta, kept) = edit_with(&source, &target, &spec, &new_pictures(VideoCodec::H264)).unwrap();
    assert_eq!((kept, meta.duration_secs), (vec![(0.7, 1.5), (2.0, 4.0)], 2.8));
}

#[test]
fn stopping_leaves_everything_as_it_was() {
    let dir = TestDir::new("exact-stop");
    let source = clip(&dir, VideoCodec::H264, "mp4");
    let before = fs::read(&source).unwrap();
    let stop = AtomicBool::new(false);
    let maker = |_: &Again, _: Fits, each: Each| {
        (0..9).try_for_each(|i| {
            stop.store(i == 4, Ordering::Relaxed);
            each(&frame_data(VideoCodec::H264, i == 0, NEW + i), i == 0)
        })
    };
    let spec = ClipEditSpec { cancel: Some(&stop), ..trim(0.7, 2.0) };
    assert_eq!(edit_with(&source, &source, &spec, &maker).unwrap_err(), "Cancelled");
    assert!(fs::read(&source).unwrap() == before);
    assert_eq!(files_in(&dir), ["clip-H264.mp4"]);
}

/// When a sound begins, in seconds.
fn onset(path: &Path) -> f64 {
    let pcm = &decode_audio_tracks_for_export(path, 10.0)[0].1;
    let frames = pcm.as_chunks::<4>().0;
    let loud = frames.iter().position(|f| i16::from_le_bytes([f[0], f[1]]).unsigned_abs() > 2000);
    loud.unwrap() as f64 / 48_000.0
}

#[test]
fn sound_stays_with_its_picture() {
    let dir = TestDir::new("exact-sound");
    let (source, target) = (dir.join("clip.mp4"), dir.join("edit.mp4"));
    let mut packets = video(VideoCodec::H264, 180, 30, 15);
    // Nothing is heard until 3.5 s.
    packets.extend(tone(PacketTrack::GameAudio, 440.0, 6).into_iter().map(|mut packet| {
        if packet.pts_100ns < 7 * SEC + SEC * 7 / 2 {
            packet.data = PacketData::from(vec![0; 1920]);
        }
        packet
    }));
    save(&source, &packets, VideoCodec::H264, false);
    let before = onset(&source);
    assert!((before - 3.5).abs() < 0.03);
    // Copied, and made again for another volume.
    for volumes in [&[][..], &[(0, 0.9)]] {
        let edited = |start: f32, cuts: &[(f32, f32)]| {
            let spec = ClipEditSpec { cut_ranges: cuts, track_volumes: volumes, ..trim(start, 6.0) };
            let (_, kept) = edit_with(&source, &target, &spec, &new_pictures(VideoCodec::H264)).unwrap();
            let gone = f64::from(kept[0].0) + kept.windows(2).map(|two| f64::from(two[1].0 - two[0].1)).sum::<f64>();
            onset(&target) - (before - gone)
        };
        for start in [0.0, 0.7, 1.1, 1.9, 2.3, 3.1] {
            let late = edited(start, &[]);
            assert!(late.abs() < 0.0115, "from {start} s: {late} s late");
        }
        let late = edited(0.4, &[(0.8, 1.1), (1.3, 1.6), (1.9, 2.4), (2.7, 3.2)]);
        assert!(late.abs() < 0.0115, "after four cuts: {late} s late");
    }
}

/// A copy of a clip with a second of nothing after packet `n` of its sound: that packet
/// lasts longer. Other recorders write pauses like this, and sound that begins late.
fn with_pause(clip: &Path, n: usize) -> PathBuf {
    let mut movie = movie(clip);
    for track in movie.tracks.iter_mut().filter(|track| !track.is_video) {
        track.samples[n].duration_ticks += track.timescale;
    }
    let described = |track| {
        let ParsedTrack { is_video, width, height, timescale, stsd_box: stsd, handler_name: name, samples, .. }: &ParsedTrack = track;
        let (width, height, timescale) = (*width, *height, *timescale);
        let kind = if *is_video { Kind::Video { width, height, turned: None } } else { Kind::Sound { name, on: true } };
        Track { kind, timescale, ticks: samples.iter().map(|sample| u64::from(sample.duration_ticks)).sum(), stsd, samples }
    };
    let index = build_moov(&movie.tracks.iter().map(described).collect::<Vec<_>>(), true);
    let mut file = fs::read(clip).unwrap();
    // The old index counts as room that is not used, and the new one goes to the end.
    let old = file.windows(4).position(|w| w == b"moov").unwrap();
    file[old..old + 4].copy_from_slice(b"free");
    file.extend(box_bytes(*b"moov", &index));
    let path = clip.with_file_name(format!("pause-{n}.mp4"));
    fs::write(&path, file).unwrap();
    path
}

/// What comes after the pause used to be heard at once.
#[test]
fn sound_after_a_pause_is_heard_at_its_time() {
    let dir = TestDir::new("exact-pause");
    let (source, target) = (dir.join("clip.mp4"), dir.join("edit.mp4"));
    let mut packets = video(VideoCodec::H264, 210, 30, 15);
    packets.extend(tone(PacketTrack::GameAudio, 440.0, 6).into_iter().filter(|packet| packet.pts_100ns >= 10 * SEC));
    save(&source, &packets, VideoCodec::H264, false);
    assert!((onset(&source) - 3.0).abs() < 0.03);
    // Right at the beginning, and in the middle.
    for packet in [0, 60] {
        let paused = with_pause(&source, packet);
        assert!((onset(&paused) - 4.0).abs() < 0.03, "after packet {packet}: {}", onset(&paused));
        for volumes in [&[][..], &[(0, 0.9)]] {
            let spec = ClipEditSpec { track_volumes: volumes, ..trim(0.7, 6.5) };
            edit_with(&paused, &target, &spec, &new_pictures(VideoCodec::H264)).unwrap();
            assert!((onset(&target) - 3.3).abs() < 0.03, "after packet {packet}, {volumes:?}: {}", onset(&target));
        }
    }
}

#[test]
fn a_turned_video_stays_turned() {
    let dir = TestDir::new("exact-turned");
    let (source, target) = (clip(&dir, VideoCodec::H264, "mp4"), dir.join("edit.mp4"));
    let mut file = fs::read(&source).unwrap();
    let tkhd = file.windows(4).position(|w| w == b"tkhd").unwrap() + 4;
    // A phone held upright: a quarter turn, and back into the picture.
    let numbers = [0, 1 << 16, 0, -1 << 16, 0, 0, 360 << 16, 0, 1 << 30];
    let matrix = numbers.map(i32::to_be_bytes).concat();
    file[tkhd + 40..tkhd + 76].copy_from_slice(&matrix);
    fs::write(&source, file).unwrap();
    edit_with(&source, &target, &trim(0.7, 2.0), &new_pictures(VideoCodec::H264)).unwrap();
    let new = movie(&target);
    assert_eq!(new.tracks[0].turned.as_ref().map(|m| &m[..]), Some(&matrix[..]));
    assert!(new.tracks[1..].iter().all(|sound| sound.turned.is_none()));
}
