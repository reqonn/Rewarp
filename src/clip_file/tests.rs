//! Whole files: saved, read, edited and damaged. The pictures are made up; the sound is real.

use std::f64::consts::TAU;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::mp4_boxes::{boxed, pcm_description, with_pasp};
use super::mp4_parse::{boxes, read_movie, seconds, start_times, FileTrack, Movie};
use super::*;
use crate::clip_tag::content_mark;
use crate::player::whole_sound;
use crate::config::VideoCodec;
use crate::library::Mark;
use crate::replay_buffer::{MediaTrack, PacketData};
use crate::test_dir::TestDir;

pub(super) const SEC: i64 = 10_000_000;
pub(super) const CODECS: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1];

/// Without the file of the edit before, as only the clip itself is replaced.
pub(super) fn edit_with(
    src: &Path,
    dst: &Path,
    spec: &ClipEdit,
    maker: super::edit::Maker<'_>,
) -> Result<(VideoFacts, Vec<(f32, f32)>), String> {
    if src != dst {
        let _ = fs::remove_file(dst);
    }
    super::edit::edit_with(src, dst, spec, maker)
}

// ---- edits that begin at key frames, as made-up pictures cannot be made again ----

fn edit_mp4_with_segments(
    src: &Path,
    dst: &Path,
    spec: &ClipEdit,
) -> Result<(VideoFacts, Vec<(f32, f32)>), String> {
    edit_with(src, dst, spec, &|_, _, _| Err("made-up pictures".into()))
}

fn edit_clip_file(src: &Path, dst: &Path, spec: &ClipEdit) -> Result<VideoFacts, String> {
    edit_mp4_with_segments(src, dst, spec).map(|(meta, _)| meta)
}

// ---- made-up recordings ----

pub(super) fn packet(track: MediaTrack, pts: i64, duration: i64, key: bool, data: Vec<u8>) -> MediaPacket {
    MediaPacket {
        track,
        at_100ns: pts,
        decode_at_100ns: pts,
        lasts_100ns: duration,
        is_key: key,
        data: PacketData::from(data),
    }
}

/// Parameter sets (on key frames) and one picture, as the encoders deliver them.
pub(super) fn frame_data(codec: VideoCodec, key: bool, index: usize) -> Vec<u8> {
    let content = [0x80 | index as u8, 0x55, (index >> 7) as u8 | 0x10];
    let units: &[&[u8]] = match (codec, key) {
        (VideoCodec::H264, true) => {
            &[&[0x67, 0x64, 0, 0x2A, 0xAC, 0xD9], &[0x68, 0xEB, 0xE3], &[0x65]]
        }
        (VideoCodec::H264, false) => &[&[0x41]],
        (VideoCodec::Hevc, true) => &[
            &[0x40, 1, 0x0C],
            &[0x42, 1, 1, 1, 0x60, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x99, 0xA0],
            &[0x44, 1, 0xC1],
            &[0x26, 1],
        ],
        (VideoCodec::Hevc, false) => &[&[0x02, 1]],
        (VideoCodec::Av1, _) => {
            let mut data = vec![0x12, 0];
            if key {
                data.extend([0x0A, 5, 0, 0, 0, 0x48, 0x10]);
            }
            data.extend([0x32, 3]);
            data.extend(content);
            return data;
        }
    };
    let mut data = Vec::new();
    for unit in units {
        data.extend([0, 0, 0, 1]);
        data.extend(*unit);
    }
    data.extend(content);
    data
}

pub(super) fn video(codec: VideoCodec, count: usize, fps: i64, key_every: usize) -> Vec<MediaPacket> {
    let start = 7 * SEC;
    (0..count)
        .map(|i| {
            let time = |i: usize| start + i as i64 * SEC / fps;
            let key = i % key_every == 0;
            let data = frame_data(codec, key, i);
            packet(MediaTrack::Video, time(i), time(i + 1) - time(i), key, data)
        })
        .collect()
}

pub(super) fn tone(track: MediaTrack, hertz: f64, secs: usize) -> Vec<MediaPacket> {
    let sample = |i: usize| ((i as f64 * hertz * TAU / 48_000.0).sin() * 8000.0) as i16;
    (0..secs * 100)
        .map(|part| {
            let samples = part * 480..(part + 1) * 480;
            let pcm = samples.flat_map(|i| [sample(i).to_le_bytes(); 2].concat()).collect();
            packet(track, 7 * SEC + part as i64 * SEC / 100, SEC / 100, true, pcm)
        })
        .collect()
}

/// Six seconds with a key frame every half second, a 440 Hz game and a 1000 Hz microphone.
pub(super) fn recording(codec: VideoCodec) -> Vec<MediaPacket> {
    let mut packets = video(codec, 180, 30, 15);
    packets.extend(tone(MediaTrack::GameAudio, 440.0, 6));
    packets.extend(tone(MediaTrack::MicAudio, 1000.0, 6));
    packets
}

pub(super) fn save(path: &Path, packets: &[MediaPacket], codec: VideoCodec, separate: bool) {
    let mkv = path.extension().is_some_and(|e| e == "mkv");
    let container = if mkv { ContainerFormat::Mkv } else { ContainerFormat::Mp4 };
    save_packets(path, packets, StreamFormat {
        width: 640,
        height: 360,
        fps: 30,
        codec,
    }, container, separate.then_some(&Default::default())).unwrap();
}

fn saved_clip(dir: &TestDir, name: &str) -> PathBuf {
    let path = dir.join(name);
    save(&path, &recording(VideoCodec::H264), VideoCodec::H264, true);
    path
}

// ---- looking at results ----

pub(super) fn movie(path: &Path) -> Movie {
    read_movie(&mut File::open(path).unwrap()).unwrap()
}

fn track_secs(track: &FileTrack) -> f64 {
    seconds(*start_times(&track.samples).last().unwrap(), track.timescale)
}

pub(super) fn sample_data<'a>(file: &'a [u8], sample: &FileSample) -> &'a [u8] {
    &file[sample.offset as usize..][..sample.size as usize]
}

/// How loud one tone is within a stretch of sound, 1 being as recorded.
pub(super) fn loudness(pcm: &[u8], hertz: f64, from: f64, to: f64) -> f64 {
    let at = |secs: f64| (secs * 48_000.0) as usize * 4;
    let part = &pcm[at(from)..at(to).min(pcm.len())];
    let (mut a, mut b) = (0.0, 0.0);
    for (i, frame) in part.as_chunks::<4>().0.iter().enumerate() {
        let value = f64::from(i16::from_le_bytes([frame[0], frame[1]]));
        let (sin, cos) = (i as f64 * hertz * TAU / 48_000.0).sin_cos();
        a += value * sin;
        b += value * cos;
    }
    a.hypot(b) * 2.0 / (part.len() / 4) as f64 / 8000.0
}

/// The sound of the mix alone: a copy in which the mix no longer has its special name.
pub(super) fn decoded_mix(path: &Path) -> Vec<u8> {
    let mut bytes = fs::read(path).unwrap();
    let name = MIX_NAME.as_bytes();
    let at = bytes.windows(name.len()).rposition(|w| w == name).unwrap();
    bytes[at] = b'X';
    let copy = path.with_extension("copy.mp4");
    fs::write(&copy, bytes).unwrap();
    whole_sound(&copy, 100.0).remove(0).1
}

pub(super) fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

pub(super) fn trim(starts_at: f32, ends_at: f32) -> ClipEdit<'static> {
    ClipEdit { starts_at, ends_at, ..Default::default() }
}

// ---- saving ----

#[test]
fn a_second_at_120_fps() {
    let dir = TestDir::new("120fps");
    let path = dir.join("deep/er/clip.mp4");
    save(&path, &video(VideoCodec::H264, 120, 120, 60), VideoCodec::H264, true);
    let movie = movie(&path);
    let samples = &movie.tracks[0].samples;
    assert_eq!(samples.len(), 120);
    assert!(samples.iter().all(|s| s.lasts == 750));
    let meta = read_video_facts(&path).unwrap();
    assert_eq!((meta.fps, meta.duration_secs, meta.track_count), (120, 1.0, 1));
    assert_eq!((meta.width, meta.height, meta.codec.as_str()), (640, 360, "H.264"));
    assert_eq!(key_frame_times(&path), [0.0, 0.5]);
    assert_eq!(files_in(path.parent().unwrap()), ["clip.mp4"]);
}

#[test]
fn the_file_is_laid_out_as_described() {
    let dir = TestDir::new("layout");
    let file = fs::read(saved_clip(&dir, "clip.mp4")).unwrap();
    let top: Vec<_> = boxes(&file).collect();
    let tags: Vec<_> = top.iter().map(|(tag, _)| tag).collect();
    assert_eq!(tags, [b"ftyp", b"free", b"mdat", b"moov"]);
    let traks: Vec<_> = boxes(top[3].1).filter(|(tag, _)| tag == b"trak").collect();
    // Flags, alternate group: video and mix are on, the rest is off. All sounds are
    // alternatives, or an iPhone plays the mix and one of the others together.
    let heads: Vec<_> = traks
        .iter()
        .map(|(_, trak)| boxes(trak).next().unwrap().1)
        .map(|tkhd| (tkhd[3], tkhd[35]))
        .collect();
    assert_eq!(heads, [(3, 0), (3, 1), (2, 1), (2, 1)]);
}

#[test]
fn rounding_never_adds_up() {
    let dir = TestDir::new("rounding");
    let path = dir.join("clip.mp4");
    // 144 fps is not a whole number of anything.
    save(&path, &video(VideoCodec::H264, 1440, 144, 144), VideoCodec::H264, false);
    assert_eq!(track_secs(&movie(&path).tracks[0]), 10.0);
}

#[test]
fn saving_never_overwrites_and_cleans_up() {
    let dir = TestDir::new("refuse");
    let path = dir.join("clip.mp4");
    fs::write(&path, b"precious").unwrap();
    let packets = video(VideoCodec::H264, 3, 30, 1);
    let put = |path: &Path, packets: &[MediaPacket], container| {
        save_packets(path, packets, StreamFormat {
            width: 64,
            height: 64,
            fps: 0,
            codec: VideoCodec::H264,
        }, container, Some(&Default::default()))
    };
    let error = put(&path, &packets, ContainerFormat::Mp4).unwrap_err();
    assert!(error.starts_with("There is a file with this name already: "), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"precious");

    let sets_only = [packet(MediaTrack::Video, 0, 1, true, vec![0, 0, 1, 0x67, 1])];
    let empty = [packet(MediaTrack::Video, 0, 1, true, vec![])];
    for (container, name) in [(ContainerFormat::Mp4, "a.mp4"), (ContainerFormat::Mkv, "a.mkv")] {
        let new = dir.join(name);
        let error = put(&new, &sets_only, container).unwrap_err();
        assert_eq!(error, "No whole picture was recorded");
        assert_eq!(put(&new, &empty, container).unwrap_err(), "Nothing has been recorded yet");
        assert_eq!(files_in(&dir), ["clip.mp4"]);
    }
    put(&dir.join("fps0.mkv"), &packets, ContainerFormat::Mkv).unwrap();

    let too_long = dir.join("x".repeat(300)).join("clip.mp4");
    assert_eq!(put(&too_long, &packets, ContainerFormat::Mp4).unwrap_err(), TOO_LONG);
}

#[test]
fn a_panic_leaves_no_temporary_file() {
    let dir = TestDir::new("panic");
    let target = dir.join("clip.mp4");
    let result = std::panic::catch_unwind(|| {
        save_new_file(&target, "mp4", |temp| {
            fs::write(temp, b"half").unwrap();
            panic!("on purpose");
        })
    });
    assert!(result.is_err());
    assert!(files_in(&dir).is_empty());
}

#[test]
fn a_file_that_came_meanwhile_is_not_replaced() {
    let dir = TestDir::new("came-meanwhile");
    let target = dir.join("clip.mp4");
    let saved = save_new_file(&target, "mp4", |temp| {
        fs::write(temp, b"ours").unwrap();
        fs::write(&target, b"theirs").map_err(|e| e.to_string())
    });
    assert!(saved.unwrap_err().starts_with("rename clip: "));
    assert_eq!((fs::read(&target).unwrap(), files_in(&dir)), (b"theirs".to_vec(), vec!["clip.mp4".to_owned()]));
}

#[test]
fn names_of_the_mix() {
    for name in ["Master Mix", "rewind mix", "REWARP MIX", MIX_NAME] {
        assert!(is_mix_name(name));
    }
    for name in ["Rewind Audio", "Rewarp Audio", "Mix", ""] {
        assert!(!is_mix_name(name));
    }
}

// ---- both containers ----

#[test]
fn mkv_holds_the_same_as_mp4_for_every_codec() {
    let dir = TestDir::new("codecs");
    for codec in CODECS {
        let name = codec.short_name();
        let (mp4, mkv) = (dir.join(format!("{name}.mp4")), dir.join(format!("{name}.mkv")));
        let packets = recording(codec);
        save(&mp4, &packets, codec, true);
        save(&mkv, &packets, codec, true);
        assert!(is_mkv(&mkv) && !is_mkv(&mp4) && !is_mkv(&dir.join("none")));
        assert_same_contents(&mp4, &mkv);
        for path in [&mp4, &mkv] {
            let meta = read_video_facts(path).unwrap();
            assert_eq!((meta.codec.as_str(), meta.fps, meta.track_count), (name, 30, 4));
            assert!((meta.duration_secs - 6.0).abs() < 0.001);
            let names = sound_track_names(path);
            assert_eq!(names, ["Rewarp Mix", "Game Audio", "Microphone"]);
            assert_eq!(key_frame_times(path).len(), 12);
        }
        edit_with_a_cut(&mkv, &dir.join(format!("{name}-edit.mp4")));
    }
}

#[test]
fn tracks_of_programs_carry_their_names() {
    let dir = TestDir::new("programs");
    let mut packets = recording(VideoCodec::H264);
    for slot in 0..4 {
        packets.extend(tone(MediaTrack::AppAudio(slot), 300.0, 6));
    }
    let names = ["Discord", "", "Brave", ""].map(String::from);
    for (file, container) in [("a.mp4", ContainerFormat::Mp4), ("a.mkv", ContainerFormat::Mkv)] {
        let path = dir.join(file);
        let format = StreamFormat { width: 640, height: 360, fps: 30, codec: VideoCodec::H264 };
        save_packets(&path, &packets, format, container, Some(&names)).unwrap();
        let found = sound_track_names(&path);
        assert_eq!(found, ["Rewarp Mix", "Game Audio", "Discord", "Music", "Brave", "App", "Microphone"]);
    }
}

/// The browser and other programs next to a game.
#[test]
fn everything_else_has_a_track_only_if_it_can_be_heard() {
    let dir = TestDir::new("other");
    let format = StreamFormat { width: 640, height: 360, fps: 30, codec: VideoCodec::H264 };
    let other = |loud: bool| {
        let mut sound = tone(MediaTrack::OtherAudio, 700.0, 6);
        if !loud {
            // The noise some programs make while they play nothing.
            sound.iter_mut().for_each(|p| p.data = [3_i16, -4].map(i16::to_le_bytes).concat().repeat(480).into());
        }
        sound
    };
    let all = |loud| [recording(VideoCodec::H264), other(loud)].concat();
    let alone = |loud| [video(VideoCodec::H264, 180, 30, 15), other(loud)].concat();
    for (file, container) in [("a.mp4", ContainerFormat::Mp4), ("a.mkv", ContainerFormat::Mkv)] {
        let path = dir.join(file);
        let names = |packets: &[MediaPacket]| {
            let _ = fs::remove_file(&path);
            save_packets(&path, packets, format, container, Some(&Default::default())).unwrap();
            sound_track_names(&path)
        };
        assert_eq!(names(&all(true)), ["Rewarp Mix", "Game Audio", "Other Audio", "Microphone"]);
        let tracks = whole_sound(&path, 100.0);
        let tones = [440.0, 700.0, 1000.0];
        assert_eq!(tracks.len(), tones.len());
        for ((_, pcm), own) in tracks.iter().zip(tones) {
            for hertz in tones {
                let loud = loudness(pcm, hertz, 1.0, 5.0);
                let expected = if hertz == own { 1.0 } else { 0.0 };
                assert!((loud - expected).abs() < 0.05, "{hertz} Hz on the track of {own} Hz: {loud}");
            }
        }
        assert_eq!(names(&all(false)), ["Rewarp Mix", "Game Audio", "Microphone"]);
        // On the desktop it is all there is, also when it is silent.
        for loud in [true, false] {
            assert_eq!(names(&alone(loud)), ["Rewarp Mix", "Other Audio"]);
        }
    }
}

/// The player has to find all of them.
#[test]
fn a_clip_can_have_every_track_there_is() {
    let dir = TestDir::new("all-tracks");
    let mut packets = recording(VideoCodec::H264);
    for slot in 0..4 {
        packets.extend(tone(MediaTrack::AppAudio(slot), 200.0 + f64::from(slot) * 50.0, 6));
    }
    packets.extend(tone(MediaTrack::OtherAudio, 700.0, 6));
    let names = ["Discord", "Spotify", "Brave", "Steam"].map(String::from);
    for (file, container) in [("a.mp4", ContainerFormat::Mp4), ("a.mkv", ContainerFormat::Mkv)] {
        let path = dir.join(file);
        let format = StreamFormat { width: 640, height: 360, fps: 30, codec: VideoCodec::H264 };
        save_packets(&path, &packets, format, container, Some(&names)).unwrap();
        let found = sound_track_names(&path);
        assert_eq!(found, ["Rewarp Mix", "Game Audio", "Discord", "Spotify", "Brave", "Steam", "Other Audio", "Microphone"]);
        assert_eq!(found.len(), crate::config::SOUND_TRACKS);
        let tracks = whole_sound(&path, 100.0);
        assert_eq!(tracks.len(), found.len() - 1);
        for ((_, pcm), hertz) in tracks.iter().zip([440.0, 200.0, 250.0, 300.0, 350.0, 700.0, 1000.0]) {
            let loud = loudness(pcm, hertz, 1.0, 5.0);
            assert!((loud - 1.0).abs() < 0.05, "{file}: {hertz} Hz at {loud}");
        }
    }
}

#[test]
fn the_chat_of_older_clips_is_not_taken_for_the_microphone() {
    let mut packets = recording(VideoCodec::H264);
    packets.extend(tone(MediaTrack::AppAudio(0), 300.0, 6));
    // "Voice" is what older versions wrote.
    for name in ["Voice", ""] {
        let dir = TestDir::new("voice");
        for (file, container) in [("a.mp4", ContainerFormat::Mp4), ("a.mkv", ContainerFormat::Mkv)] {
            let path = dir.join(file);
            let format = StreamFormat { width: 640, height: 360, fps: 30, codec: VideoCodec::H264 };
            let names = [name, "", "", ""].map(String::from);
            save_packets(&path, &packets, format, container, Some(&names)).unwrap();
            assert_eq!(sound_track_names(&path), ["Rewarp Mix", "Game Audio", "Voice chat", "Microphone"]);
        }
    }
}

fn assert_same_contents(mp4: &Path, mkv: &Path) {
    let (a_file, b_file) = (fs::read(mp4).unwrap(), fs::read(mkv).unwrap());
    let (a, b) = (movie(mp4), movie(mkv));
    assert_eq!((a.tracks.len(), a.tracks[0].samples.len()), (4, 180));
    for (a, b) in a.tracks.iter().zip(&b.tracks) {
        assert_eq!((&a.setup_box, a.samples.len()), (&b.setup_box, b.samples.len()));
        for (x, y) in a.samples.iter().zip(&b.samples) {
            assert_eq!(sample_data(&a_file, x), sample_data(&b_file, y));
            assert_eq!(x.is_key, y.is_key);
            let secs = |s: &FileSample, t: &FileTrack| {
                seconds(u64::from(s.lasts), t.timescale)
            };
            assert!((secs(x, a) - secs(y, b)).abs() < 0.000_15);
        }
    }
}

fn edit_with_a_cut(source: &Path, target: &Path) {
    let spec = ClipEdit { cuts: &[(3.0, 4.0)], ..trim(2.0, 5.0) };
    let (meta, kept) = edit_mp4_with_segments(source, target, &spec).unwrap();
    assert!((meta.duration_secs - 2.0).abs() < 0.6);
    assert_eq!(kept, [(2.0, 3.0), (4.0, 5.0)]);
    assert_eq!(kept_bookmarks(&kept, &[2500].map(Mark::plain)), [500].map(Mark::plain));
    let sound = whole_sound(target, 10.0);
    assert_eq!(sound.len(), 2);
    // Before and after the cut, where the tones may jump.
    for (from, to) in [(0.2, 0.9), (1.1, 1.8)] {
        assert!(loudness(&sound[0].1, 440.0, from, to) > 0.8);
        assert!(loudness(&sound[1].1, 1000.0, from, to) > 0.8);
    }
    let error = edit_clip_file(source, &target.with_extension("MKV"), &spec).unwrap_err();
    assert_eq!(error, "Edited clips are saved as MP4");
}

#[test]
fn mkv_from_other_programs() {
    let element = |id: &[u8], data: &[u8]| {
        [id, &(0x1000_0000 | data.len() as u32).to_be_bytes(), data].concat()
    };
    let video = [
        element(&[0xD7], &[1]),
        element(&[0x83], &[1]),
        element(&[0x86], b"V_MPEG4/ISO/AVC"),
        element(&[0x63, 0xA2], &[1, 0x64, 0, 0x2A, 0xFF, 0xE0, 0]),
        element(&[0x23, 0xE3, 0x83], &33_333_333u32.to_be_bytes()),
        element(&[0xE0], &[element(&[0xB0], &[64]), element(&[0xBA], &[48])].concat()),
    ];
    let sound = [
        element(&[0xD7], &[2]),
        element(&[0x83], &[2]),
        element(&[0x86], b"A_AAC"),
        element(&[0x63, 0xA2], &[0x12, 0x10]),
        element(&[0x53, 0x6E], b"Desktop"),
        element(&[0xE1], &element(&[0xB5], &44_100f32.to_be_bytes())),
    ];
    let entries = [element(&[0xAE], &video.concat()), element(&[0xAE], &sound.concat())].concat();
    let picture = |time: u8, flags: u8, size: usize| {
        element(&[0xA3], &[&[0x81, 0, time, flags], vec![7; size].as_slice()].concat())
    };
    // Three packets of 3, 5 and 2 bytes: the first size, the difference (+2), the rest.
    let lace = [&[0x82, 0, 0, 0x86, 2, 0x83, 0xBF + 2][..], &[1; 3], &[2; 5], &[3; 2]].concat();
    let cluster = [
        element(&[0xE7], &[0]),
        element(&[0xA3], &lace),
        picture(0, 0x80, 9),
        picture(33, 0, 4),
        picture(67, 0, 5),
        picture(100, 0x80, 6),
    ];
    let segment = [
        element(&[0x15, 0x49, 0xA9, 0x66], &element(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40])),
        element(&[0x16, 0x54, 0xAE, 0x6B], &entries),
        element(&[0x1F, 0x43, 0xB6, 0x75], &cluster.concat()),
    ]
    .concat();
    let head = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"matroska"));
    let unknown = [0x18, 0x53, 0x80, 0x67, 1, 255, 255, 255, 255, 255, 255, 255];
    let dir = TestDir::new("foreign");
    let path = dir.join("foreign.mp4"); // the wrong ending must not matter
    fs::write(&path, [&head[..], &unknown, &segment].concat()).unwrap();

    let movie = movie(&path);
    let sizes = |t: &FileTrack| t.samples.iter().map(|s| s.size).collect::<Vec<_>>();
    assert_eq!(sizes(&movie.tracks[0]), [9, 4, 5, 6]);
    assert_eq!(sizes(&movie.tracks[1]), [3, 5, 2]);
    let keys: Vec<_> = movie.tracks[0].samples.iter().map(|s| s.is_key).collect();
    assert_eq!(keys, [true, false, false, true]);
    assert_eq!(sound_track_names(&path), ["Desktop"]);
    for (time, expected) in probe_mp4_frame_times(&path).iter().zip([0.0, 0.033, 0.067, 0.1]) {
        assert!((time - expected).abs() < 0.0005);
    }
    let meta = edit_clip_file(&path, &dir.join("edit.mp4"), &trim(0.0, 1.0)).unwrap();
    assert_eq!((meta.track_count, meta.width), (2, 64));
}

// ---- edits ----

#[test]
fn without_new_pictures_edits_start_at_key_frames() {
    let dir = TestDir::new("keyframes");
    let source = saved_clip(&dir, "clip.mp4");
    let target = dir.join("edit.mp4");
    let (_, kept) = edit_mp4_with_segments(&source, &target, &trim(0.7, 2.0)).unwrap();
    assert_eq!(kept, [(0.5, 2.0)]);
    let first = fs::read(&target).unwrap();
    edit_clip_file(&source, &target, &trim(0.7, 2.0)).unwrap();
    assert_eq!(first, fs::read(&target).unwrap(), "same edit, same bytes");

    let (source_file, movies) = (fs::read(&source).unwrap(), (movie(&source), movie(&target)));
    let (old, new) = (&movies.0.tracks[0].samples[15..60], &movies.1.tracks[0].samples);
    assert_eq!(old.len(), new.len());
    for (old, new) in old.iter().zip(new) {
        assert_eq!(sample_data(&source_file, old), sample_data(&first, new));
    }
    let error = edit_clip_file(&source, &target, &trim(50.0, 60.0)).unwrap_err();
    assert_eq!(error, NO_PICTURE_HERE);
    let all = ClipEdit { cuts: &[(0.0, 9.0)], ..trim(0.0, 6.0) };
    let error = edit_clip_file(&source, &target, &all).unwrap_err();
    assert_eq!(error, "Nothing would be left of this clip");
}

#[test]
fn a_clip_can_replace_itself() {
    let dir = TestDir::new("in-place");
    let path = saved_clip(&dir, "clip.mp4");
    fs::write(dir.join("clip.mp4.bak"), b"from last time").unwrap();
    let before = fs::read(&path).unwrap();

    let stop = AtomicBool::new(true);
    let cancelled = ClipEdit { cancel: Some(&stop), ..trim(1.0, 2.0) };
    assert_eq!(edit_clip_file(&path, &path, &cancelled).unwrap_err(), "Cancelled");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(files_in(&dir), ["clip.mp4", "clip.mp4.bak"]);

    let meta = edit_clip_file(&path, &path, &trim(1.0, 2.0)).unwrap();
    assert_eq!(meta.duration_secs, 1.0);
    // It may be all that is left of a clip.
    assert_eq!(files_in(&dir), ["clip.mp4", "clip.mp4.bak"]);
    assert_eq!(fs::read(dir.join("clip.mp4.bak")).unwrap(), b"from last time");
}

#[test]
fn if_replacing_fails_the_old_clip_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TestDir::new("locked");
    let path = saved_clip(&dir, "clip.mp4");
    let before = fs::read(&path).unwrap();
    // Open elsewhere: it may be read, but neither renamed nor deleted.
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    let error = edit_clip_file(&path, &path, &trim(1.0, 2.0)).unwrap_err();
    assert!(error.starts_with("replace clip: "), "{error}");
    drop(lock);
    // The new file vanishes at the worst moment: the old one goes back to its place.
    let lost = TempFile::beside(&path, "edit.mp4");
    let error = super::edit::put_in_place(lost, &path, content_mark(&path).unwrap()).unwrap_err();
    assert!(error.starts_with("replace clip: ") && !error.contains("(the clip is now"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn a_muted_track_is_gone_from_the_mix_too() {
    let dir = TestDir::new("mute");
    let (source, target) = (saved_clip(&dir, "clip.mp4"), dir.join("edit.mp4"));
    let spec = ClipEdit { silent_tracks: &[1], ..trim(0.0, 6.0) };
    edit_clip_file(&source, &target, &spec).unwrap();
    assert_eq!(sound_track_names(&target), ["Rewarp Mix", "Game Audio"]);
    let mix = decoded_mix(&target);
    assert!(loudness(&mix, 440.0, 0.5, 5.5) > 0.8);
    assert!(loudness(&mix, 1000.0, 0.5, 5.5) < 0.01);

    let spec = ClipEdit { silent_tracks: &[0, 1], ..trim(0.0, 6.0) };
    edit_clip_file(&source, &target, &spec).unwrap();
    assert_eq!(movie(&target).tracks.len(), 1);
}

/// As when the window has given them motion blur. The sounds are those of the clip.
#[test]
fn an_edit_can_have_the_pictures_of_another_video() {
    let dir = TestDir::new("pictures");
    let (source, made) = (saved_clip(&dir, "clip.mp4"), dir.join("made.mp4"));
    let mut packets = video(VideoCodec::Hevc, 180, 60, 30);
    packets.extend(tone(MediaTrack::GameAudio, 3000.0, 3));
    save(&made, &packets, VideoCodec::Hevc, false);
    let made_from = content_mark(&source).unwrap();
    let spec = ClipEdit { pictures: Some(NewPictures { file: &made, made_from }), ..trim(2.0, 5.0) };
    let check = |edited: &Path| {
        let (movies, files) = ([&made, edited].map(movie), [&made, edited].map(|path| fs::read(path).unwrap()));
        let [new, now] = movies.each_ref().map(|movie| movie.video().unwrap());
        assert_eq!((now.samples.len(), now.timescale), (180, new.timescale));
        for (new, now) in new.samples.iter().zip(&now.samples) {
            assert_eq!(sample_data(&files[0], new), sample_data(&files[1], now));
            assert_eq!((new.is_key, new.lasts), (now.is_key, now.lasts));
        }
        assert_eq!(sound_track_names(edited), ["Rewarp Mix", "Game Audio", "Microphone"]);
        let sounds = whole_sound(edited, 10.0);
        for (i, hertz) in [(0, 440.0), (1, 1000.0)] {
            assert!(loudness(&sounds[i].1, hertz, 0.2, 2.8) > 0.8);
            assert!(loudness(&sounds[i].1, 3000.0, 0.2, 2.8) < 0.01);
        }
    };
    let edited = dir.join("edit.mp4");
    let (meta, kept) = edit_mp4_with_segments(&source, &edited, &spec).unwrap();
    assert_eq!((kept, meta.fps), (vec![(2.0, 5.0)], 60));
    assert!((meta.duration_secs - 3.0).abs() < 0.1, "{}", meta.duration_secs);
    check(&edited);

    let other = ClipEdit { pictures: Some(NewPictures { file: &made, made_from: made_from + 1 }), ..spec.clone() };
    assert_eq!(edit_clip_file(&source, &source, &other).unwrap_err(), super::edit::CHANGED);
    edit_clip_file(&source, &source, &spec).unwrap();
    check(&source);
    assert_eq!(files_in(&dir), ["clip.mp4", "edit.mp4", "made.mp4"]);
}

/// What becomes of a clip is never less than what was made for it.
#[test]
fn new_pictures_have_to_be_all_there() {
    let dir = TestDir::new("half-pictures");
    let (source, made) = (saved_clip(&dir, "clip.mp4"), dir.join("made.mp4"));
    let before = fs::read(&source).unwrap();
    let whole = old_file();
    let made_from = content_mark(&source).unwrap();
    let spec = ClipEdit { pictures: Some(NewPictures { file: &made, made_from }), ..trim(0.0, 4.0) };
    // Its sound comes last, and nobody asks for that.
    let sound = 768_000;
    for (missing, works) in [(sound, true), (sound + 1, false), (sound + 50, false), (sound + 200, false)] {
        fs::write(&made, &whole[..whole.len() - missing]).unwrap();
        let edited = edit_clip_file(&source, &dir.join(format!("edit-{missing}.mp4")), &spec);
        assert_eq!(edited.is_ok(), works, "{missing} bytes are missing: {edited:?}");
        if !works {
            assert!(edit_clip_file(&source, &source, &spec).is_err());
            assert_eq!(fs::read(&source).unwrap(), before);
        }
    }
}

#[test]
fn a_muted_part_is_silent_everywhere() {
    let dir = TestDir::new("part");
    let (source, target) = (saved_clip(&dir, "clip.mp4"), dir.join("edit.mp4"));
    // The range is given backwards on purpose.
    let ranges = [(1, 4.0, 2.0)];
    let spec = ClipEdit { silences: &ranges, ..trim(0.0, 6.0) };
    edit_clip_file(&source, &target, &spec).unwrap();
    let tracks = whole_sound(&target, 10.0);
    for sound in [&tracks[1].1, &decoded_mix(&target)] {
        assert!(loudness(sound, 1000.0, 0.2, 1.8) > 0.8);
        assert!(loudness(sound, 1000.0, 2.1, 3.9) < 0.01);
        assert!(loudness(sound, 1000.0, 4.2, 5.8) > 0.8);
    }
    assert!(loudness(&tracks[0].1, 440.0, 2.1, 3.9) > 0.8);
}

#[test]
fn volumes_change_the_mix_or_the_only_track() {
    let dir = TestDir::new("volume");
    let (source, target) = (saved_clip(&dir, "clip.mp4"), dir.join("edit.mp4"));
    let spec = ClipEdit { volumes: &[(0, 0.5), (1, 0.0)], ..trim(0.0, 6.0) };
    edit_clip_file(&source, &target, &spec).unwrap();
    let mix = decoded_mix(&target);
    assert!((loudness(&mix, 440.0, 0.5, 5.5) - 0.5).abs() < 0.08);
    assert!(loudness(&mix, 1000.0, 0.5, 5.5) < 0.01);
    let tracks = whole_sound(&target, 10.0);
    assert!(loudness(&tracks[1].1, 1000.0, 0.5, 5.5) > 0.8);

    let mut packets = video(VideoCodec::H264, 180, 30, 15);
    packets.extend(tone(MediaTrack::GameAudio, 440.0, 6));
    let single = dir.join("single.mp4");
    save(&single, &packets, VideoCodec::H264, false);
    let spec = ClipEdit { volumes: &[(0, 0.5)], ..trim(0.0, 6.0) };
    edit_clip_file(&single, &target, &spec).unwrap();
    let before = loudness(&whole_sound(&single, 10.0)[0].1, 440.0, 0.5, 5.5);
    let after = loudness(&whole_sound(&target, 10.0)[0].1, 440.0, 0.5, 5.5);
    assert!((after / before - 0.5).abs() < 0.08);
}

// ---- old and damaged files ----

fn table(tag: &[u8; 4], numbers: &[u32]) -> Vec<u8> {
    let numbers: Vec<u8> = numbers.iter().flat_map(|n| n.to_be_bytes()).collect();
    boxed(tag, &[&[0; 4], numbers.as_slice()].concat())
}

fn old_trak(handler: &[u8; 4], name: &str, timescale: u32, length: u32, stbl: &[u8]) -> Vec<u8> {
    let hdlr = [&[0; 8], handler.as_slice(), &[0; 12], name.as_bytes(), &[0]].concat();
    let mdia = [
        table(b"mdhd", &[0, 0, timescale, length, 0]),
        boxed(b"hdlr", &hdlr),
        boxed(b"minf", &boxed(b"stbl", stbl)),
    ];
    boxed(b"trak", &boxed(b"mdia", &mdia.concat()))
}

/// Tables first, `co64`, several samples per chunk, negative `ctts`, no `pasp`, PCM sound.
fn old_file() -> Vec<u8> {
    let mut entry = vec![0; 78];
    entry[25] = 64;
    entry[27] = 48;
    let avc1 = boxed(b"avc1", &entry);
    let video_stsd = boxed(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &avc1[..]].concat());
    let build = |media: u32| {
        let video = [
            video_stsd.clone(),
            table(b"stts", &[1, 40, 100]),
            table(b"ctts", &[2, 20, 0, 20, -50i32 as u32]),
            table(b"stss", &[4, 1, 11, 21, 31]),
            table(b"stsc", &[1, 1, 20, 1]),
            table(b"stsz", &[5, 40]),
            table(b"co64", &[2, 0, media, 0, media + 100]),
        ];
        let sound = [
            pcm_description(),
            table(b"stts", &[1, 4, 48_000]),
            table(b"stsc", &[1, 1, 4, 1]),
            table(b"stsz", &[192_000, 4]),
            table(b"co64", &[1, 0, media + 200]),
        ];
        let traks = [
            old_trak(b"vide", "", 1000, 4000, &video.concat()),
            old_trak(b"soun", "Rewind Audio", 48_000, 192_000, &sound.concat()),
        ];
        boxed(b"moov", &traks.concat())
    };
    let media = build(0).len() as u32 + 8;
    let content: Vec<u8> = (0..200u8).chain((0..768_000).map(|_| 1)).collect();
    [build(media), boxed(b"mdat", &content)].concat()
}

#[test]
fn files_of_older_versions_can_be_edited() {
    let dir = TestDir::new("old");
    let (source, target) = (dir.join("old.mp4"), dir.join("edit.mp4"));
    fs::write(&source, old_file()).unwrap();
    let meta = read_video_facts(&source).unwrap();
    assert_eq!((meta.fps, meta.width, meta.height, meta.duration_secs), (10, 64, 48, 4.0));
    assert_eq!(key_frame_times(&source), [0.0, 1.0, 1.95, 2.95]);

    let ranges = [(0, 2.0, 3.0)];
    let spec = ClipEdit { silences: &ranges, ..trim(1.0, 4.0) };
    edit_clip_file(&source, &target, &spec).unwrap();
    let (new, file) = (movie(&target), fs::read(&target).unwrap());
    let old_stsd = &movie(&source).tracks[0].setup_box;
    assert_eq!(new.tracks[0].setup_box, with_pasp(old_stsd));
    assert_ne!(new.tracks[0].setup_box, *old_stsd);
    let shifts: Vec<_> = new.tracks[0].samples.iter().map(|s| s.shown_later).collect();
    assert_eq!(shifts, [vec![0; 10], vec![-50; 20]].concat());
    assert_eq!(sample_data(&file, &new.tracks[0].samples[0]), [50, 51, 52, 53, 54]);

    let sound = &new.tracks[1];
    assert_eq!(sound.track_title, "Rewind Audio");
    let bytes = sound.samples.iter().map(|s| sample_data(&file, s)).collect::<Vec<_>>().concat();
    let silent: Vec<_> = bytes.chunks(192_000).map(|second| second.iter().all(|b| *b == 0)).collect();
    assert_eq!(silent, [false, true, false]);
    // Those versions wrote whole seconds, which players took for four samples.
    let heard = whole_sound(&target, 10.0);
    assert_eq!(heard.iter().map(|(_, pcm)| pcm.len()).collect::<Vec<_>>(), [3 * 192_000]);
}

/// Uses a file in every way there is. Only panics and changes to the file count.
fn poke(dir: &TestDir, bytes: &[u8]) {
    let (path, target) = (dir.join("broken.mp4"), dir.join("edit.mp4"));
    fs::write(&path, bytes).unwrap();
    let _ = read_video_facts(&path);
    let _ = sound_track_names(&path);
    let _ = key_frame_times(&path);
    let _ = probe_mp4_frame_times(&path);
    let _ = edit_clip_file(&path, &target, &trim(0.2, 3.0));
    let _ = edit_with(&path, &target, &trim(0.2, 3.0), &super::exact_tests::new_pictures(VideoCodec::H264));
    assert!(fs::read(&path).unwrap() == bytes);
    assert!(!dir.join("edit.edit.mp4.rewarptmp").exists());
}

/// Where each box begins, those inside other boxes included.
pub(super) fn box_starts(data: &[u8], base: usize, out: &mut Vec<usize>) {
    let mut at = base;
    for (tag, contents) in boxes(data) {
        out.push(at);
        if matches!(&tag, b"moov" | b"trak" | b"mdia" | b"minf" | b"dinf" | b"stbl") {
            box_starts(contents, at + 8, out);
        }
        at += contents.len() + 8;
    }
}

fn small_clip(dir: &TestDir, name: &str) -> Vec<u8> {
    let path = dir.join(name);
    save(&path, &video(VideoCodec::H264, 90, 30, 15), VideoCodec::H264, true);
    fs::read(path).unwrap()
}

#[test]
fn files_cut_off_at_every_box() {
    let dir = TestDir::new("cut");
    let mut old = old_file();
    old.truncate(old.len() - 700_000);
    for file in [small_clip(&dir, "clip.mp4"), old] {
        let mut starts = Vec::new();
        box_starts(&file, 0, &mut starts);
        assert!(starts.len() > 15);
        let moov = file.windows(4).position(|w| w == b"moov").unwrap() - 4;
        for start in starts {
            for cut in [start, start + 4, start + 8, start + 13] {
                poke(&dir, &file[..cut.min(file.len())]);
                // The same with a `moov` that claims to be whole.
                if cut > moov + 8 {
                    let mut shorter = file[..cut.min(file.len())].to_vec();
                    let size = (shorter.len() - moov) as u32;
                    shorter[moov..moov + 4].copy_from_slice(&size.to_be_bytes());
                    poke(&dir, &shorter);
                }
            }
        }
    }
}

#[test]
fn files_with_wrong_bytes() {
    let dir = TestDir::new("random");
    let mut state = 12_345u64;
    let mut random = move |below: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963);
        (state >> 33) as usize % below
    };
    let file = small_clip(&dir, "clip.mp4");
    let tables = file.windows(4).position(|w| w == b"moov").unwrap() - 4;
    for _ in 0..400 {
        let mut broken = file.clone();
        for _ in 0..1 + random(4) {
            let at = tables + random(file.len() - tables);
            broken[at] = [0, 1, 0x7F, 0xFF, random(256) as u8][random(5)];
        }
        poke(&dir, &broken);
    }
    for _ in 0..50 {
        let noise: Vec<u8> = (0..random(300)).map(|_| random(256) as u8).collect();
        poke(&dir, &[boxed(b"moov", &noise), noise].concat());
    }
}

#[test]
fn half_a_file_keeps_what_is_there() {
    let dir = TestDir::new("half");
    let path = dir.join("half.mp4");
    let mut file = old_file(); // its tables come first, so the end can be missing
    file.truncate(file.len() - 384_000);
    fs::write(&path, &file).unwrap();
    edit_clip_file(&path, &dir.join("edit.mp4"), &trim(0.0, 4.0)).unwrap();
    let new = movie(&dir.join("edit.mp4"));
    let sound: u32 = new.tracks[1].samples.iter().map(|s| s.lasts).sum();
    assert_eq!((new.tracks[0].samples.len(), sound), (40, 2 * 48_000));
}

/// `REWARP_TEST_CLIP=<clip.mp4> cargo test real_clip -- --ignored`: MP4 to MKV and back.
#[test]
#[ignore = "needs a clip of your own"]
fn real_clip_to_mkv_and_back() {
    let source = PathBuf::from(std::env::var_os("REWARP_TEST_CLIP").expect("REWARP_TEST_CLIP"));
    let dir = TestDir::new("real");
    let (file, old) = (fs::read(&source).unwrap(), movie(&source));
    let track = old.video().unwrap();
    let codec = CODECS.into_iter().find(|c| c.short_name() == track.codec_name).unwrap();
    let times = start_times(&track.samples);
    let time = |i: usize| (seconds(times[i], track.timescale) * SEC as f64) as i64;
    let packets: Vec<_> = track
        .samples
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            let data = with_start_codes(codec, sample_data(&file, sample));
            packet(MediaTrack::Video, time(i), time(i + 1) - time(i), sample.is_key, data)
        })
        .collect();
    let mkv = dir.join("clip.mkv");
    save(&mkv, &packets, codec, true);
    edit_clip_file(&mkv, &dir.join("back.mp4"), &trim(0.0, f32::MAX)).unwrap();
    let (back, new) = (fs::read(dir.join("back.mp4")).unwrap(), movie(&dir.join("back.mp4")));
    let new = &new.tracks[0].samples;
    assert_eq!(new.len(), track.samples.len());
    for (a, b) in track.samples.iter().zip(new) {
        let (a, b) = (sample_data(&file, a), sample_data(&back, b));
        assert!(without_sets(codec, a) == without_sets(codec, b));
    }
}

/// Parameter sets may move between the frames and the header.
fn without_sets(codec: VideoCodec, sample: &[u8]) -> Vec<u8> {
    let data = with_start_codes(codec, sample);
    let is_set = |nal: &&[u8]| match codec {
        VideoCodec::H264 => matches!(nal[0] & 31, 7 | 8),
        _ => matches!((nal[0] >> 1) & 63, 32..=34),
    };
    match codec {
        VideoCodec::Av1 => data,
        _ => {
            annex_b_nals(&data).into_iter().filter(|nal| !is_set(nal)).collect::<Vec<_>>().concat()
        }
    }
}

pub(super) fn with_start_codes(codec: VideoCodec, sample: &[u8]) -> Vec<u8> {
    if codec == VideoCodec::Av1 {
        return sample.to_vec();
    }
    let mut out = Vec::new();
    let mut rest = sample;
    while let Some((len, behind)) = rest.split_first_chunk::<4>() {
        let (nal, behind) = behind.split_at(u32::from_be_bytes(*len) as usize);
        out.extend([0, 0, 0, 1]);
        out.extend(nal);
        rest = behind;
    }
    out
}
