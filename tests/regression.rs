//! What must never break again, seen from outside the crate.

#[path = "../src/test_dir.rs"]
mod test_dir;

use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rewarp::clip_tag::{self, ClipTag};
use rewarp::config::{
    normalize_loaded_config, AppConfig, ContainerFormat, VideoCodec,
};
use rewarp::library::{import_external_clips, ClipLibrary, Import, Layout};
use rewarp::remuxer::{
    edit_mp4_lossless, is_mix_track_name, save_packets,
    probe_mp4_audio_track_names, probe_mp4_metadata, ClipEditSpec, Mp4Metadata, MIX_TRACK_NAME,
};
use rewarp::ring_buffer::{CompressedRingBuffer, EncodedPacket, PacketTrack, StreamFormat};
use rewarp::win_ffi::verbatim_path;
use test_dir::TestDir;

// ---- How the tests talk to the crate ----

const SECOND: i64 = 10_000_000;
const FPS: u32 = 30;
const SIZE: (u32, u32) = (640, 360);

const FORMAT: StreamFormat =
    StreamFormat { width: SIZE.0, height: SIZE.1, fps: FPS, codec: VideoCodec::H264 };

fn packet(track: PacketTrack, data: Vec<u8>, pts: i64, duration: i64, key: bool) -> EncodedPacket {
    EncodedPacket {
        track,
        data: data.into(),
        pts_100ns: pts,
        dts_100ns: pts,
        duration_100ns: duration,
        is_idr_keyframe: key,
    }
}

fn save_mp4(packets: &[EncodedPacket], file: &Path) {
    let separate = packets.iter().any(|packet| packet.track == PacketTrack::MicAudio);
    save_packets(file, packets, FORMAT, ContainerFormat::Mp4, separate.then_some(&Default::default())).unwrap();
}

fn save_mkv(packets: &[EncodedPacket], file: &Path) {
    save_packets(file, packets, FORMAT, ContainerFormat::Mkv, None).unwrap();
}

fn try_trim(from: &Path, to: &Path, start: f32, end: f32, cancelled: bool) -> Result<(), String> {
    let cancel = AtomicBool::new(cancelled);
    let spec = ClipEditSpec {
        start_secs: start,
        end_secs: end,
        cancel: Some(&cancel),
        ..Default::default()
    };
    edit_mp4_lossless(from, to, &spec).map(|_| ())
}

fn trim(from: &Path, to: &Path, start: f32, end: f32) -> Mp4Metadata {
    try_trim(from, to, start, end, false).unwrap();
    probe_mp4_metadata(to).unwrap()
}

fn metadata(width: u32) -> Mp4Metadata {
    Mp4Metadata {
        width,
        height: 360,
        duration_secs: 2.0,
        fps: FPS,
        codec: "H.264".to_owned(),
        track_count: 1,
    }
}

fn titles(library: &ClipLibrary) -> Vec<String> {
    let clips = library.list_active_clips().unwrap();
    clips.into_iter().map(|clip| clip.title).collect()
}

// ---- Test clips ----

/// H.264 for 640 × 360 without a real picture: nothing here decodes it.
fn frame(number: u32, key: bool) -> Vec<u8> {
    const SPS: [u8; 23] = [
        0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x2F, 0xF9, 0x70, 0x11, 0x00, 0x00, 0x03, 0x00,
        0x01, 0x00, 0x00, 0x03, 0x00, 0x3C, 0x0F, 0x16,
    ];
    const PPS: [u8; 4] = [0x68, 0xCB, 0x83, 0xCB];
    const START: [u8; 4] = [0, 0, 0, 1];
    let mut bytes = Vec::new();
    if key {
        for unit in [&SPS[..], &PPS[..]] {
            bytes.extend(START);
            bytes.extend(unit);
        }
    }
    bytes.extend(START);
    bytes.push(if key { 0x65 } else { 0x41 });
    bytes.extend([0x88, 0x84, 0x21, 0xA0]);
    // Never 0 in a byte, which could look like the start of the next unit.
    bytes.extend([(number % 250) as u8 + 1, 0xFF]);
    bytes
}

/// Two seconds with a key frame every half second.
fn video() -> Vec<EncodedPacket> {
    let at = |number: u32| i64::from(number) * SECOND / i64::from(FPS);
    (0..2 * FPS)
        .map(|number| {
            let key = number % 15 == 0;
            let length = at(number + 1) - at(number);
            packet(
                PacketTrack::Video,
                frame(number, key),
                at(number),
                length,
                key,
            )
        })
        .collect()
}

/// Two seconds of a quiet tone in pieces of 10 ms, 48 kHz, 16 bit, both sides.
fn tone(track: PacketTrack, hertz: f32) -> Vec<EncodedPacket> {
    const PIECE: u32 = 480;
    (0..200u32)
        .map(|piece| {
            let mut data = Vec::new();
            for sample in piece * PIECE..(piece + 1) * PIECE {
                let turn = sample as f32 * hertz / 48_000.0;
                let value = (3000.0 * (turn.fract() * std::f32::consts::TAU).sin()) as i16;
                data.extend(value.to_le_bytes());
                data.extend(value.to_le_bytes());
            }
            let length = SECOND / 100;
            packet(track, data, i64::from(piece) * length, length, true)
        })
        .collect()
}

fn with_sound(tracks: &[PacketTrack]) -> Vec<EncodedPacket> {
    let mut packets = video();
    for (number, track) in tracks.iter().enumerate() {
        packets.extend(tone(*track, 220.0 * (number + 1) as f32));
    }
    packets.sort_by_key(|packet| packet.pts_100ns);
    packets
}

fn test_clip(folder: &TestDir) -> PathBuf {
    let file = folder.join("clip.mp4");
    save_mp4(&video(), &file);
    file
}

fn file_names(folder: &Path) -> Vec<String> {
    let entries = folder.read_dir().unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

// ---- Reading track headers without the app's own reader ----

#[derive(Debug, PartialEq)]
struct SoundTrack {
    name: String,
    on: bool,
    group: u16,
}

/// The boxes directly inside `bytes`: kind and content.
fn boxes(mut bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    while bytes.len() >= 8 {
        let kind = bytes[4..8].try_into().unwrap();
        let short = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        let (head, size) = match short {
            0 => (8, bytes.len()),
            1 => {
                let long = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
                (16, long as usize)
            }
            size => (8, size),
        };
        assert!(size >= head && size <= bytes.len(), "broken box {kind:?}");
        found.push((kind, &bytes[head..size]));
        bytes = &bytes[size..];
    }
    found
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    let found = boxes(bytes).into_iter().find(|(is, _)| is == kind);
    found.unwrap_or_else(|| panic!("no {kind:?}")).1
}

fn sound_tracks(file: &Path) -> Vec<SoundTrack> {
    let bytes = std::fs::read(file).unwrap();
    boxes(child(&bytes, b"moov"))
        .into_iter()
        .filter(|(kind, _)| kind == b"trak")
        .filter_map(|(_, track)| {
            let handler = child(child(track, b"mdia"), b"hdlr");
            if &handler[8..12] != b"soun" {
                return None;
            }
            let header = child(track, b"tkhd");
            // Version 1 has 64-bit times and length: 12 bytes more.
            let group_at = if header[0] == 0 { 34 } else { 46 };
            let name = handler[24..].split(|byte| *byte == 0).next().unwrap();
            Some(SoundTrack {
                name: String::from_utf8(name.to_vec()).unwrap(),
                on: header[3] & 1 == 1,
                group: u16::from_be_bytes([header[group_at], header[group_at + 1]]),
            })
        })
        .collect()
}

// ---- Trims ----

#[test]
fn trims_are_repeatable() {
    let folder = TestDir::new("repeat");
    let clip = test_clip(&folder);
    let (one, two) = (folder.join("1.mp4"), folder.join("2.mp4"));
    trim(&clip, &one, 0.5, 1.5);
    trim(&clip, &two, 0.5, 1.5);
    assert!(std::fs::read(one).unwrap() == std::fs::read(two).unwrap());
}

#[test]
fn trims_begin_at_a_key_frame() {
    let folder = TestDir::new("key");
    let clip = test_clip(&folder);
    // From the key frame at 0.5 to 1.4.
    let result = trim(&clip, &folder.join("out.mp4"), 0.7, 1.4);
    assert!(result.duration_secs >= 0.9, "{result:?}");
}

#[test]
fn trims_may_end_beyond_the_clip() {
    let folder = TestDir::new("beyond");
    let clip = test_clip(&folder);
    let result = trim(&clip, &folder.join("out.mp4"), 1.0, 3.0);
    assert!(result.duration_secs >= 0.95, "{result:?}");
    assert_eq!((result.width, result.height), SIZE);
}

#[test]
fn a_cancelled_trim_leaves_no_file() {
    let folder = TestDir::new("cancel");
    let clip = test_clip(&folder);
    let out = folder.join("wanted.mp4");
    assert!(try_trim(&clip, &out, 0.5, 1.5, true).is_err());
    let names = file_names(&folder);
    assert!(
        !names.iter().any(|name| name.contains("wanted")),
        "{names:?}"
    );
}

// ---- Replay memory ----

/// Ten seconds, ready for a picture.
fn ring(budget: usize) -> CompressedRingBuffer {
    let mut ring = CompressedRingBuffer::new(10, budget);
    ring.begin_stream(StreamFormat {
        width: SIZE.0,
        height: SIZE.1,
        fps: 30,
        codec: VideoCodec::H264,
    });
    ring
}

#[test]
fn a_replay_begins_at_a_key_frame() {
    let mut ring = ring(64 * 1024);
    for number in 0..20u32 {
        let key = number % 2 == 0;
        let at = i64::from(number) * SECOND / 2;
        ring.push(packet(
            PacketTrack::Video,
            frame(number, key),
            at,
            SECOND / 2,
            key,
        ));
    }
    let parts = ring.footage().parts(3);
    assert_eq!(parts.len(), 1);
    assert!(parts[0].packets[0].is_idr_keyframe);
    let secs = parts[0].secs();
    assert!((3.0..=4.0).contains(&secs), "{secs}");
}

#[test]
fn a_tiny_memory_limit_keeps_the_newest() {
    let mut ring = ring(120);
    for number in 0..20u8 {
        let at = i64::from(number) * SECOND / 10;
        ring.push(packet(
            PacketTrack::Video,
            vec![number; 40],
            at,
            SECOND / 10,
            true,
        ));
    }
    assert!(ring.total_bytes() <= 120);
    let parts = ring.footage().parts(10);
    let last = parts.last().unwrap().packets.last().unwrap();
    assert!(last.data.read().unwrap().iter().all(|byte| *byte == 19));
}

// ---- Settings ----

/// The warning of the last load belongs to the whole process, so these tests
/// run one after the other.
fn settings_lock() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn impossible_settings_are_repaired() {
    assert_eq!(AppConfig::default().library.limit_gb, 50);
    let settings = AppConfig {
        library: rewarp::config::LibrarySettings { limit_gb: 2, ..Default::default() },
        replay: rewarp::config::ReplaySettings { after_secs: 7, ..Default::default() },
        sound: rewarp::config::SoundSettings {
            voice: rewarp::config::ProgramSound { volume: 250, ..Default::default() },
            music: rewarp::config::ProgramSound { volume: 999, ..Default::default() },
            ..Default::default()
        },
        ..AppConfig::default()
    };
    let settings = normalize_loaded_config(settings);
    assert_eq!(settings.library.limit_gb, 10);
    assert_eq!(settings.replay.after_secs, 0);
    assert_eq!(settings.sound.voice.volume, 100);
    assert_eq!(settings.sound.music.volume, 100);
    assert!(settings.replay_room((1920, 1080)).memory > 0);
}

#[test]
fn damaged_settings_become_defaults_with_a_warning() {
    let _lock = settings_lock();
    let folder = TestDir::new("damaged");
    std::fs::write(folder.join("settings.toml"), "volume = = [broken").unwrap();
    let _ = AppConfig::take_last_load_warning();
    let settings = AppConfig::load_from_dir(&folder);
    assert_eq!(settings.library.limit_gb, 50);
    assert!(AppConfig::take_last_load_warning().is_some());
    let names = file_names(&folder);
    let kept = names
        .iter()
        .any(|name| name.starts_with("settings.toml.bad."));
    assert!(kept, "{names:?}");
}

#[test]
fn compress_size_is_kept() {
    let _lock = settings_lock();
    let folder = TestDir::new("compress");
    let settings = AppConfig {
        sharing: rewarp::config::SharingSettings { mb: 50, ..Default::default() },
        ..AppConfig::default()
    };
    settings.save_to_dir(&folder).unwrap();
    assert_eq!(AppConfig::load_from_dir(&folder).sharing.mb, 50);
}

#[test]
fn damaged_settings_come_back_from_the_second_copy() {
    let _lock = settings_lock();
    let folder = TestDir::new("copy");
    let settings = AppConfig {
        sharing: rewarp::config::SharingSettings { mb: 50, ..Default::default() },
        library: rewarp::config::LibrarySettings { limit_gb: 77, ..Default::default() },
        ..AppConfig::default()
    };
    settings.save_to_dir(&folder).unwrap();
    std::fs::write(folder.join("settings.toml"), [0u8; 200]).unwrap();
    let loaded = AppConfig::load_from_dir(&folder);
    assert_eq!(loaded.sharing.mb, 50);
    assert_eq!(loaded.library.limit_gb, 77);
}

#[test]
fn the_second_copy_is_hidden_and_can_be_written_again() {
    const HIDDEN: u32 = 2;
    let _lock = settings_lock();
    let folder = TestDir::new("hidden");
    let copy = folder.join("settings.json");
    let mut settings = AppConfig::default();
    let mut texts = Vec::new();
    for size in [50, 25] {
        settings.sharing.mb = size;
        settings.save_to_dir(&folder).unwrap();
        assert_ne!(copy.metadata().unwrap().file_attributes() & HIDDEN, 0);
        texts.push(std::fs::read(&copy).unwrap());
    }
    assert_ne!(texts[0], texts[1]);
}

// ---- Library ----

/// A library beside an existing clips folder.
fn library(folder: &TestDir) -> (ClipLibrary, PathBuf) {
    let root = folder.join("clips");
    std::fs::create_dir(&root).unwrap();
    let library = ClipLibrary::open(&folder.join("library.db")).unwrap();
    (library, root)
}

#[test]
fn an_unplugged_drive_loses_no_clips() {
    let folder = TestDir::new("unplugged");
    let (library, root) = library(&folder);
    for number in 0..6 {
        let file = root.join(format!("{number}.mp4"));
        std::fs::write(&file, b"clip").unwrap();
        library
            .register_clip(&file, &root, "Clip", "Hades", &metadata(640), number)
            .unwrap();
        std::fs::remove_file(&file).unwrap();
    }
    assert!(library.sync_folder(&root, Layout::Together).is_err());
    assert_eq!(titles(&library).len(), 6);

    std::fs::remove_dir_all(&root).unwrap();
    assert!(library.sync_folder(&root, Layout::Together).is_err());
    assert!(!root.exists());
    assert_eq!(titles(&library).len(), 6);
}

#[test]
fn impossible_sizes_are_unknown() {
    let folder = TestDir::new("sizes");
    let (library, root) = library(&folder);
    let file = root.join("clip.mp4");
    std::fs::write(&file, b"clip").unwrap();
    library
        .register_clip(&file, &root, "Clip", "Hades", &metadata(u32::MAX), 1)
        .unwrap();
    let clips = library.list_active_clips().unwrap();
    assert_eq!(clips[0].width, 0);
    assert_eq!(clips[0].resolution_badge(), "unknown");
}

#[test]
fn the_storage_limit_spares_the_clip_being_kept() {
    let folder = TestDir::new("quota");
    let (library, root) = library(&folder);
    let mut ids = Vec::new();
    for (number, title) in ["kept", "other"].into_iter().enumerate() {
        let file = root.join(format!("{title}.mp4"));
        std::fs::write(&file, vec![1u8; 1000]).unwrap();
        // The kept one is the oldest, so it would be the first to go.
        let clip = library
            .register_clip(&file, &root, title, "Hades", &metadata(640), number as i64)
            .unwrap();
        ids.push(clip.id);
    }
    let (used, deletable) = library.look_for_room(&root, &[ids[0]]).unwrap();
    assert_eq!((used, deletable.len()), (2000, 1));
    assert_eq!(library.delete_for_room(&root, &deletable[0]), Ok(true));
    assert_eq!(titles(&library), ["kept"]);
    assert!(root.join("kept.mp4").exists() && !root.join("other.mp4").exists());
}

#[test]
fn only_clips_count_for_the_storage_limit() {
    let folder = TestDir::new("quota-foreign");
    let (library, root) = library(&folder);
    let file = root.join("clip.mp4");
    std::fs::write(&file, vec![1u8; 400]).unwrap();
    library
        .register_clip(&file, &root, "clip", "Hades", &metadata(640), 1)
        .unwrap();
    std::fs::write(root.join("holiday.iso"), vec![1u8; 5000]).unwrap();
    // From before another clips folder was chosen.
    let elsewhere = folder.join("elsewhere.mp4");
    std::fs::write(&elsewhere, vec![1u8; 5000]).unwrap();
    library
        .register_clip(&elsewhere, &root, "elsewhere", "Hades", &metadata(640), 1)
        .unwrap();
    assert_eq!(library.used_bytes(&root), 400);
    let (used, deletable) = library.look_for_room(&root, &[]).unwrap();
    assert_eq!((used, deletable.len()), (400, 1));
    assert!(file.exists() && elsewhere.exists());
}

#[test]
fn a_file_missing_once_is_not_forgotten() {
    let folder = TestDir::new("missing");
    let (library, root) = library(&folder);
    for name in ["here", "gone"] {
        let file = root.join(format!("{name}.mp4"));
        std::fs::write(&file, b"clip").unwrap();
        library
            .register_clip(&file, &root, name, "Hades", &metadata(640), 1)
            .unwrap();
    }
    std::fs::remove_file(root.join("gone.mp4")).unwrap();
    let mut missing = HashSet::new();
    library.prune_missing(&root, Layout::Together, Some(&mut missing)).unwrap();
    assert_eq!(titles(&library).len(), 2);
}

#[test]
fn import_compares_contents() {
    let folder = TestDir::new("import");
    let (_library, root) = library(&folder);
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for (place, last_byte) in [("a", 0xFE), ("b", 0xFF)] {
        let place = folder.join(place);
        std::fs::create_dir(&place).unwrap();
        let mut packets = video();
        let mut data = frame(59, false);
        *data.last_mut().unwrap() = last_byte;
        packets.last_mut().unwrap().data = data.into();
        let file = place.join("Replay 1.mkv");
        save_mkv(&packets, &file);
        files.push(file);
        folders.push(place);
    }
    let size = |file: &PathBuf| file.metadata().unwrap().len();
    assert_eq!(size(&files[0]), size(&files[1]));
    let import = || import_external_clips(&folders, &root, false).unwrap();
    assert_eq!(import(), Import { imported: 2, known: 0, failed: 0 });
    assert_eq!(import(), Import { imported: 0, known: 2, failed: 0 });
}

/// Rewarp writes its info into a clip and renames it. That must not make the
/// original look new.
#[test]
fn import_knows_tagged_clips() {
    let folder = TestDir::new("tagged");
    let (_library, root) = library(&folder);
    let source = folder.join("other recorder");
    std::fs::create_dir(&source).unwrap();
    std::fs::rename(test_clip(&folder), source.join("clip.mp4")).unwrap();
    let import = || import_external_clips(std::slice::from_ref(&source), &root, false).unwrap();
    assert_eq!(import(), Import { imported: 1, known: 0, failed: 0 });
    let ours = root.join("other recorder").join("clip.mp4");
    let tag = ClipTag {
        game: "Hades".into(),
        title: "Good run".into(),
        ..Default::default()
    };
    clip_tag::write(&ours, &tag).unwrap();
    std::fs::rename(&ours, ours.with_file_name("Good run.mp4")).unwrap();
    assert_eq!(import(), Import { imported: 0, known: 1, failed: 0 });
}

// ---- Files and program ----

#[test]
fn long_folders_work() {
    let folder = TestDir::new("long");
    let mut deep = folder.canonicalize().unwrap();
    let plain = deep
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    deep = PathBuf::from(plain);
    while deep.as_os_str().len() <= 280 {
        deep.push("a folder with a rather long name");
    }
    std::fs::create_dir_all(verbatim_path(&deep)).unwrap();
    let file = deep.join("clip.mp4");
    save_mp4(&video(), &file);
    assert!(verbatim_path(&file).metadata().unwrap().len() > 0);
}

#[test]
fn panics_can_be_caught() {
    let result = std::panic::catch_unwind(|| panic!("expected by the test"));
    assert!(result.is_err());
}

// ---- Sound tracks ----

#[test]
fn mix_tracks_are_known_by_name() {
    for name in ["Master Mix", "Rewarp Mix", "rewarp mix"] {
        assert!(is_mix_track_name(name), "{name}");
    }
    assert!(!is_mix_track_name("Game Audio"));
}

#[test]
fn a_single_track_is_the_mix_and_stays_on() {
    let folder = TestDir::new("single");
    let clip = folder.join("clip.mp4");
    save_mp4(&with_sound(&[PacketTrack::GameAudio]), &clip);
    let out = folder.join("out.mp4");
    trim(&clip, &out, 0.5, 1.5);
    for file in [&clip, &out] {
        let tracks = sound_tracks(file);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "Rewarp Mix");
        assert_eq!(tracks[0].name, MIX_TRACK_NAME);
        assert!(tracks[0].on);
    }
    assert_eq!(probe_mp4_audio_track_names(&out), [MIX_TRACK_NAME]);
}

/// One group of alternatives with one of them on, as Apple asks for: with the mix
/// outside of it an iPhone plays the mix and a separate track at once.
#[test]
fn separate_tracks_stay_off_behind_the_mix() {
    let folder = TestDir::new("separate");
    let clip = folder.join("clip.mp4");
    let kinds = [
        PacketTrack::GameAudio,
        PacketTrack::AppAudio(0),
        PacketTrack::MicAudio,
    ];
    save_mp4(&with_sound(&kinds), &clip);
    let out = folder.join("out.mp4");
    trim(&clip, &out, 0.5, 1.5);
    for file in [&clip, &out] {
        let tracks = sound_tracks(file);
        assert_eq!(tracks.len(), 4, "{tracks:?}");
        assert!(is_mix_track_name(&tracks[0].name));
        assert!(tracks[0].on);
        assert!(tracks[1..].iter().all(|track| !track.on), "{tracks:?}");
        assert!(tracks.iter().all(|track| track.group == 1), "{tracks:?}");
    }
}
