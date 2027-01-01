use super::spooler::QUEUE_LEN;
use super::writer::{is_almost_full, Item};
use super::*;
use crate::config::{ContainerFormat, VideoCodec};
use crate::ring_buffer::{FootagePart, StreamFormat};
use crate::test_dir::TestDir;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::{Duration, Instant};

/// 16 ms.
pub(super) const FRAME: i64 = 160_000;
const HD: StreamFormat = StreamFormat {
    width: 1280,
    height: 720,
    fps: 60,
    codec: VideoCodec::H264,
};

pub(super) fn meta() -> SpoolMeta {
    SpoolMeta {
        target: "Desktop".into(),
        width: 1920,
        height: 1080,
        fps: 60,
        codec: VideoCodec::H264,
        container: ContainerFormat::Mp4,
        separate_audio: false,
        app_names: Default::default(),
        started_unix: 1_700_000_000,
        parts_saved: 0,
        ready: None,
        marks: Vec::new(),
    }
}

/// `len` includes the few bytes that make it look like H.264.
pub(super) fn frame(n: i64, is_key: bool, len: usize) -> EncodedPacket {
    let mut data = match is_key {
        true => vec![
            0, 0, 0, 1, 0x67, 66, 0, 31, 0, 0, 0, 1, 0x68, 206, 0, 0, 0, 1, 0x65,
        ],
        false => vec![0, 0, 0, 1, 0x41],
    };
    data.resize(len.max(data.len()), n as u8 | 1);
    EncodedPacket {
        track: PacketTrack::Video,
        pts_100ns: n * FRAME,
        dts_100ns: n * FRAME,
        duration_100ns: FRAME,
        is_idr_keyframe: is_key,
        data: data.into(),
    }
}

fn sound(n: i64) -> EncodedPacket {
    EncodedPacket {
        track: PacketTrack::MicAudio,
        ..frame(n, false, 8)
    }
}

fn new_spool(dir: &TestDir) -> PathBuf {
    spool_dir(&dir).join(".recording_1700000000_1.spool")
}

fn read(path: &Path) -> Vec<FootagePart> {
    read_spool_parts(path, &meta()).unwrap()
}

fn record(kind: u8, pts: i64, duration: i64, key: u8, data: &[u8]) -> Vec<u8> {
    let mut bytes = vec![kind];
    for time in [pts, pts, duration] {
        bytes.extend(time.to_le_bytes());
    }
    bytes.push(key);
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}

/// A key frame that lasts two seconds, so that it makes a part on its own.
fn long_key(pts: i64) -> Vec<u8> {
    record(0, pts, 20_000_000, 1, &[0, 0, 1, 0x65, 9])
}

fn read_bytes(dir: &TestDir, bytes: &[u8]) -> Vec<FootagePart> {
    let path = dir.join("bytes.spool");
    fs::write(&path, bytes).unwrap();
    read(&path)
}

// ---- the file format ----

/// Written out by hand: spools of older versions look exactly like this.
#[rustfmt::skip]
const OLD_SPOOL: &[u8] = &[
    // format change
    5, 0,0,0,0,0,0,0,0, 0,0,0,0,0,0,0,0, 0,0,0,0,0,0,0,0, 0, 51,0,0,0,
    b'{', b'"', b'w', b'i', b'd', b't', b'h', b'"', b':', b'1', b'2', b'8', b'0', b',',
    b'"', b'h', b'e', b'i', b'g', b'h', b't', b'"', b':', b'7', b'2', b'0', b',',
    b'"', b'f', b'p', b's', b'"', b':', b'6', b'0', b',',
    b'"', b'c', b'o', b'd', b'e', b'c', b'"', b':', b'"', b'H', b'2', b'6', b'4', b'"', b'}',
    // key frame at 0x0102, decoded at -2, 20,000,000 long
    0, 2,1,0,0,0,0,0,0, 254,255,255,255,255,255,255,255, 0,45,49,1,0,0,0,0, 1, 5,0,0,0,
    0, 0, 1, 0x65, 9,
    // game, microphone, voice chat, music
    1, 3,1,0,0,0,0,0,0, 3,1,0,0,0,0,0,0, 16,0,0,0,0,0,0,0, 0, 1,0,0,0, 11,
    2, 3,1,0,0,0,0,0,0, 3,1,0,0,0,0,0,0, 16,0,0,0,0,0,0,0, 0, 1,0,0,0, 12,
    3, 3,1,0,0,0,0,0,0, 3,1,0,0,0,0,0,0, 16,0,0,0,0,0,0,0, 0, 1,0,0,0, 13,
    4, 3,1,0,0,0,0,0,0, 3,1,0,0,0,0,0,0, 16,0,0,0,0,0,0,0, 0, 1,0,0,0, 14,
];

const OLD_TRACKS: [PacketTrack; 5] = [
    PacketTrack::Video,
    PacketTrack::GameAudio,
    PacketTrack::MicAudio,
    PacketTrack::AppAudio(0),
    PacketTrack::AppAudio(1),
];

#[test]
fn an_old_spool_is_read() {
    let dir = TestDir::new("old-spool");
    let parts = read_bytes(&dir, OLD_SPOOL);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].format, HD);
    let packets = &parts[0].packets;
    let tracks: Vec<_> = packets.iter().map(|p| p.track).collect();
    assert_eq!(tracks, OLD_TRACKS);
    let key = &packets[0];
    assert_eq!(
        (
            key.pts_100ns,
            key.dts_100ns,
            key.duration_100ns,
            key.is_idr_keyframe
        ),
        (0x0102, -2, 20_000_000, true)
    );
    assert_eq!(&*key.data.read().unwrap(), [0, 0, 1, 0x65, 9]);
    for (n, sound) in packets[1..].iter().enumerate() {
        assert_eq!((sound.pts_100ns, sound.duration_100ns), (0x0103, 16));
        assert_eq!(&*sound.data.read().unwrap(), [11 + n as u8]);
    }
}

#[test]
fn a_new_spool_has_the_same_bytes() {
    let dir = TestDir::new("new-spool");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    spooler.begin_stream(HD);
    for (n, track) in OLD_TRACKS.into_iter().enumerate() {
        let is_key = n == 0;
        spooler.push(EncodedPacket {
            track,
            pts_100ns: if is_key { 0x0102 } else { 0x0103 },
            dts_100ns: if is_key { -2 } else { 0x0103 },
            duration_100ns: if is_key { 20_000_000 } else { 16 },
            is_idr_keyframe: is_key,
            data: match is_key {
                true => vec![0, 0, 1, 0x65, 9].into(),
                false => vec![10 + n as u8].into(),
            },
        });
    }
    let path = spooler.finish();
    assert_eq!(fs::read(path).unwrap(), OLD_SPOOL);
}

#[test]
fn details_keep_their_keys() {
    let dir = TestDir::new("details");
    let spool = dir.join(".recording_5_1.spool");
    let old = r#"{"target":"Game","width":2560,"height":1440,"fps":120,"codec":"Hevc",
        "container":"Mkv","separate_audio":true,"started_unix":1700000000}"#;
    assert!(read_spool_meta(&spool).is_none());
    fs::write(dir.join(".recording_5_1.json"), old).unwrap();
    let mut meta = read_spool_meta(&spool).unwrap();
    assert_eq!((meta.target.as_str(), meta.parts_saved), ("Game", 0));
    assert_eq!(
        (meta.format().width, meta.format().codec),
        (2560, VideoCodec::Hevc)
    );

    meta.parts_saved = 2;
    update_spool_meta(&spool, &meta);
    let json = fs::read(dir.join(".recording_5_1.json")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
    let expected = serde_json::json!({
        "target": "Game", "width": 2560, "height": 1440, "fps": 120, "codec": "Hevc",
        "container": "Mkv", "separate_audio": true, "started_unix": 1_700_000_000,
        "parts_saved": 2
    });
    assert_eq!(json, expected);

    meta.app_names[2] = "Brave".into();
    update_spool_meta(&spool, &meta);
    assert_eq!(read_spool_meta(&spool).unwrap().app_names, ["", "", "Brave", ""]);

    fs::write(dir.join(".recording_5_1.json"), "{\"target\":").unwrap();
    assert!(read_spool_meta(&spool).is_none());
}

// ---- damage ----

#[test]
fn every_cut_keeps_the_whole_records_before_it() {
    let dir = TestDir::new("cuts");
    let first = long_key(0);
    let bytes = [first.clone(), long_key(20_000_000)].concat();
    for cut in 0..=bytes.len() {
        let packets: usize = read_bytes(&dir, &bytes[..cut])
            .iter()
            .map(|part| part.packets.len())
            .sum();
        assert_eq!(packets, cut / first.len(), "cut at {cut}");
    }
}

#[test]
fn reading_stops_at_damage() {
    let dir = TestDir::new("damage");
    let mut too_long = record(0, 0, 5, 0, &[]);
    too_long[26..30].copy_from_slice(&(MOST_DATA + 1).to_le_bytes());
    let past_the_end = {
        let mut bytes = long_key(1);
        bytes[26] = 200;
        bytes
    };
    for damage in [vec![0; 4096], too_long, past_the_end, vec![255; 500]] {
        let bytes = [long_key(0), damage, long_key(20_000_000)].concat();
        let parts = read_bytes(&dir, &bytes);
        assert_eq!((parts.len(), parts[0].packets.len()), (1, 1));
    }
}

#[test]
fn unknown_records_are_skipped() {
    let dir = TestDir::new("unknown");
    let bytes = [
        record(9, 0, 0, 0, &[1, 2, 3]),
        record(5, 0, 0, 0, b"not json"),
        long_key(0),
        record(5, 0, 0, 0, &[b' '; 1024]),
        // Any value but 0 marks a key frame.
        record(0, 20_000_000, 20_000_000, 7, &[0, 0, 1, 0x65, 9]),
    ]
    .concat();
    let parts = read_bytes(&dir, &bytes);
    assert_eq!((parts.len(), parts[0].packets.len()), (1, 2));
    assert_eq!(parts[0].format, meta().format());
    assert!(parts[0].packets[1].is_idr_keyframe);
}

#[test]
fn garbage_never_panics() {
    let dir = TestDir::new("garbage");
    let good = [OLD_SPOOL, &long_key(20_000_000), &long_key(i64::MAX)].concat();
    let mut random = 1u32;
    for _ in 0..400 {
        let mut bytes = good.clone();
        for _ in 0..4 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = (random >> 8) as usize % bytes.len();
            bytes[at] = (random >> 24) as u8;
        }
        for part in read_bytes(&dir, &bytes) {
            assert!(part.packets.iter().all(|p| p.data.read().is_ok()));
        }
    }
}

#[test]
fn a_missing_spool_is_an_error() {
    let error = read_spool_parts(Path::new("Z:/nowhere.spool"), &meta()).unwrap_err();
    assert!(error.starts_with("open spool failed: "));
}

// ---- which parts ----

#[test]
fn parts_of_a_second_are_kept() {
    let dir = TestDir::new("which-parts");
    let part = |width: u32, start: i64, frames: i64| {
        let json = serde_json::to_vec(&StreamFormat { width, ..HD }).unwrap();
        let mut bytes = record(5, 0, 0, 0, &json);
        for n in start..start + frames {
            bytes.extend(record(0, n * FRAME, FRAME, u8::from(n == start), &[1]));
        }
        bytes
    };
    let widths = |bytes: &[u8]| -> Vec<u32> {
        read_bytes(&dir, bytes)
            .iter()
            .map(|p| p.format.width)
            .collect()
    };
    let many = [
        part(1, 0, 63),
        part(2, 63, 10),
        part(3, 73, 80),
        part(4, 153, 63),
        part(5, 216, 63),
    ];
    assert_eq!(widths(&many.concat()), [1, 3, 4, 5]);
    let short = [part(1, 0, 20), part(2, 20, 30), part(3, 50, 10)];
    assert_eq!(widths(&short.concat()), [2]);
}

// ---- writing ----

#[test]
fn a_recording_starts_with_its_first_key_frame() {
    let dir = TestDir::new("first-key");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    spooler.push(frame(0, false, 9));
    for n in 0..100 {
        spooler.push(sound(n));
    }
    // Empty records would look like damage and hide what follows.
    let mut empty = sound(95);
    empty.data = vec![].into();
    empty.duration_100ns = 0;
    spooler.push(frame(90, true, 30));
    spooler.push(empty);
    for n in 91..200 {
        spooler.push(frame(n, false, 9));
    }
    let bytes = fs::read(spooler.finish()).unwrap();
    assert_eq!(bytes[0], 2);
    assert_eq!(bytes[1..9], (90 * FRAME).to_le_bytes());

    let parts = read(&new_spool(&dir));
    let count = |video| {
        parts[0]
            .packets
            .iter()
            .filter(|p| p.is_video() == video)
            .count()
    };
    assert_eq!((count(true), count(false)), (110, 10));
}

#[test]
fn only_the_last_sound_before_the_start_is_held() {
    let dir = TestDir::new("held-sound");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    for n in 0..100 {
        spooler.push(sound(n));
    }
    spooler.push(frame(0, true, 30));
    let bytes = fs::read(spooler.finish()).unwrap();
    assert_eq!(bytes[1..9], (36 * FRAME).to_le_bytes());
    assert_eq!(bytes.len(), 64 * (HEADER_LEN + 8) + HEADER_LEN + 30);
}

#[test]
fn a_dropped_recording_is_found_again() {
    let dir = TestDir::new("dropped");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    for n in 0..125 {
        spooler.push(frame(n, n == 0, 500));
    }
    drop(spooler);
    let old_place = dir.join(".recording_1600000000_1.spool");
    fs::write(&old_place, "").unwrap();
    fs::write(dir.join("recording_2.spool"), "").unwrap();

    assert_eq!(leftover_spools(&dir), [old_place, new_spool(&dir)]);
    let spool = new_spool(&dir);
    let parts = read_spool_parts(&spool, &read_spool_meta(&spool).unwrap()).unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(
        check_recording_packets(&parts[0].packets),
        RecordingCheck::Ok
    );
    drop(parts);

    remove_spool(&spool);
    remove_spool(&spool);
    assert!(!spool.exists() && read_spool_meta(&spool).is_none());
    assert_eq!(leftover_spools(&dir).len(), 1);
}

#[test]
fn a_recording_without_details_is_kept_aside() {
    let dir = TestDir::new("aside");
    let (full, empty) = (dir.join(".recording_1_1.spool"), dir.join(".recording_2_1.spool"));
    fs::write(&full, "video").unwrap();
    fs::write(&empty, "").unwrap();
    put_aside_spools_without_details(&dir);
    assert!(leftover_spools(&dir).is_empty() && !empty.exists());
    assert_eq!(fs::read(dir.join(".recording_1_1.spool.unreadable")).unwrap(), b"video");

    // Something in the way of the details: better no recording than one that
    // a crash would lose.
    fs::create_dir(dir.join(".recording_3_1.json")).unwrap();
    assert!(RecordingSpooler::start(dir.join(".recording_3_1.spool"), &meta()).is_err());
    assert!(!dir.join(".recording_3_1.spool").exists());
}

/// Two PCs with the same clips folder can have the same idea for a name.
#[test]
fn a_recording_does_not_touch_another_of_its_name() {
    for ending in ["spool", LIVE] {
        let dir = TestDir::new(&format!("same-name-{ending}"));
        let spool = new_spool(&dir).with_extension(ending);
        let first = RecordingSpooler::start(spool.clone(), &meta()).unwrap();
        let files = || {
            let list = fs::read_dir(spool_dir(&dir)).unwrap().map(|entry| entry.unwrap().path());
            let mut all: Vec<_> = list.map(|file| (file.clone(), fs::read(file).unwrap())).collect();
            all.sort();
            all
        };
        first.finish();
        let before = files();
        let other = SpoolMeta { target: "Another game".into(), ..meta() };
        assert!(RecordingSpooler::start(spool, &other).is_err(), "{ending}");
        assert!(!before.is_empty() && files() == before, "{ending}");
    }
}

#[test]
fn a_running_recording_is_on_the_disk_after_two_seconds() {
    let dir = TestDir::new("running");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    for n in 0..125 {
        spooler.push(frame(n, n == 0, 50));
    }
    // Nothing more arrives, as in a pause.
    let start = Instant::now();
    while read(&new_spool(&dir)).is_empty() && start.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(read(&new_spool(&dir))[0].packets.len(), 125);
    assert_eq!(spooler.trouble(), None);
}

#[test]
fn nobody_takes_away_a_recording_in_use() {
    for ending in ["spool", LIVE] {
        let dir = TestDir::new(&format!("in-use-{ending}"));
        let spool = new_spool(&dir).with_extension(ending);
        let spooler = RecordingSpooler::start(spool.clone(), &meta()).unwrap();
        let is_kept = || is_in_use(&spool) && fs::remove_file(&spool).is_err() && fs::rename(&spool, dir.join("x")).is_err();
        assert!(is_kept() && File::open(&spool).is_ok(), "{ending}");
        spooler.finish();
        assert!(!is_in_use(&spool));
        // While clips are made of it.
        let kept = keep_spool(&spool).unwrap();
        assert!(is_kept() && read(&spool).is_empty());
        assert!(keep_spool(&spool).is_err(), "another PC does not make them as well");
        drop(kept);
        remove_spool(&spool);
        assert_eq!(fs::read_dir(spool_dir(&dir)).unwrap().count(), 0);
        assert!(!is_in_use(&spool), "it is gone");
    }
}

#[test]
fn bookmarks_are_beside_the_recording_at_once() {
    let dir = TestDir::new("marks");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    let mark = |clock_100ns, what: Option<&str>| SpoolMark { clock_100ns, lead_100ns: 5, what: what.map(str::to_owned) };
    spooler.mark(mark(1, None));
    spooler.mark(mark(2, Some("kill")));
    spooler.mark(mark(2, Some("multi2")));
    let expected = [mark(1, None), mark(2, Some("multi2"))];
    let noted = || read_spool_meta(&new_spool(&dir)).unwrap().marks;
    let start = Instant::now();
    while noted() != expected && start.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(noted(), expected);
    drop(spooler);
    assert_eq!(noted(), expected);
}

#[test]
fn a_format_change_makes_two_parts() {
    let dir = TestDir::new("format-change");
    let spooler = RecordingSpooler::start(new_spool(&dir), &meta()).unwrap();
    for n in 0..125 {
        spooler.push_patiently(frame(n, n == 0, 300));
    }
    spooler.begin_stream(HD);
    for n in 125..315 {
        spooler.push_patiently(frame(n, n == 125, 9_000));
    }
    let parts = read(&spooler.finish());
    let sizes: Vec<_> = parts
        .iter()
        .map(|p| (p.format.width, p.packets.len()))
        .collect();
    assert_eq!(sizes, [(1920, 125), (1280, 190)]);
    for packet in &parts[1].packets {
        let n = packet.pts_100ns / FRAME;
        let data = packet.data.read().unwrap();
        assert_eq!((data.len(), data[8_999]), (9_000, n as u8 | 1));
    }
}

fn stuck_spooler() -> (RecordingSpooler, Receiver<Item>) {
    let (sender, receiver) = sync_channel(QUEUE_LEN);
    let spooler = RecordingSpooler::with_queue(PathBuf::new(), sender, None, Default::default());
    (spooler, receiver)
}

#[test]
fn after_a_lost_picture_video_waits_for_a_key_frame() {
    let (spooler, queue) = stuck_spooler();
    for n in 0..QUEUE_LEN as i64 {
        spooler.push(sound(n));
    }
    spooler.push(sound(0));
    spooler.push(frame(1, false, 9));
    assert_eq!(queue.try_iter().count(), QUEUE_LEN);

    // There is room again, but this picture builds on the lost one.
    spooler.push(frame(2, false, 9));
    spooler.push(sound(2));
    spooler.push(frame(3, true, 9));
    spooler.push(frame(4, false, 9));
    let arrived: Vec<_> = queue
        .try_iter()
        .map(|item| match item {
            Item::Packet(packet) => (packet.track, packet.pts_100ns / FRAME),
            Item::Format(_) | Item::Mark(_) => panic!("only packets were sent"),
        })
        .collect();
    let video = PacketTrack::Video;
    assert_eq!(
        arrived,
        [(PacketTrack::MicAudio, 2), (video, 3), (video, 4)]
    );
    assert_eq!(spooler.lost.load(std::sync::atomic::Ordering::Relaxed), 3);
}

#[test]
fn a_disk_that_cannot_be_written_is_reported() {
    let dir = TestDir::new("write-error");
    let path = dir.join("read-only.spool");
    fs::write(&path, "").unwrap();
    let read_only = File::open(&path).unwrap();
    let spooler = RecordingSpooler::with_file(path.clone(), read_only).unwrap();
    // More than the write buffer holds.
    spooler.push(frame(0, true, 1_000_000));
    let start = Instant::now();
    while spooler.trouble().is_none() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(spooler.trouble(), Some("the disk could not be written"));
    spooler.push(frame(1, false, 9));
    spooler.begin_stream(HD);
    assert_eq!(spooler.finish(), path);
}

#[test]
fn room_for_a_second_copy_is_kept_free() {
    let gib = 1024 * 1024 * 1024;
    assert!(is_almost_full(gib - 1, 0));
    assert!(!is_almost_full(gib, 0));
    assert!(is_almost_full(3 * gib, 2 * gib + 1));

    let (sender, _queue) = sync_channel(1);
    let full = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let spooler = RecordingSpooler::with_queue(PathBuf::new(), sender, None, full);
    assert_eq!(spooler.trouble(), Some("the disk is almost full"));
}

#[test]
fn a_new_format_never_waits_and_comes_before_its_pictures() {
    let (spooler, queue) = stuck_spooler();
    for n in 0..QUEUE_LEN as i64 {
        spooler.push(sound(n));
    }
    spooler.begin_stream(HD);
    spooler.push(frame(1, true, 9));
    assert_eq!(queue.try_iter().count(), QUEUE_LEN);
    // There is room again. The first picture was lost, so a key frame is next.
    spooler.push(frame(2, false, 9));
    spooler.push(frame(3, true, 9));
    let arrived: Vec<_> = queue.try_iter().collect();
    assert!(matches!(arrived[0], Item::Format(HD)));
    assert!(matches!(&arrived[1], Item::Packet(p) if p.pts_100ns == 3 * FRAME));
    assert_eq!(arrived.len(), 2);
}

#[test]
fn a_spool_that_cannot_be_created_is_an_error() {
    let dir = TestDir::new("no-create");
    let file = dir.join("file");
    fs::write(&file, "").unwrap();
    let start = |path| RecordingSpooler::start(path, &meta()).err().unwrap();
    assert!(start(file.join("x.spool")).starts_with("create_dir_all failed: "));
    let folder = dir.join("folder.spool");
    fs::create_dir(&folder).unwrap();
    assert!(start(folder).starts_with("create spool file failed: "));
}

// ---- the check ----

#[test]
fn short_or_unplayable_recordings_are_noticed() {
    let video =
        |frames: i64, key: i64| -> Vec<_> { (0..frames).map(|n| frame(n, n == key, 20)).collect() };
    let sounds: Vec<_> = (0..200).map(sound).collect();
    let check = check_recording_packets;
    assert_eq!(check(&[]), RecordingCheck::NoKeyframe);
    assert_eq!(check(&sounds), RecordingCheck::NoKeyframe);
    assert_eq!(check(&video(120, -1)), RecordingCheck::NoKeyframe);
    assert_eq!(check(&video(30, 0)), RecordingCheck::TooShort);
    assert_eq!(check(&video(125, 100)), RecordingCheck::TooShort);
    assert_eq!(check(&video(64, 0)), RecordingCheck::Ok);
}

#[test]
fn the_spooler_can_move_to_another_thread() {
    fn is_send<T: Send>() {}
    is_send::<RecordingSpooler>();
}

#[test]
fn clips_go_to_the_folder_the_recording_was_started_for() {
    let dir = TestDir::new("clips-root");
    let root: &Path = &dir;
    assert_eq!(clips_root_of(&new_spool(&dir)), root);
    // Where older versions kept them.
    assert_eq!(clips_root_of(&root.join(".recording_1_1.spool")), root);
}
