//! Recordings that are an MP4 when they stop, held against the slow way.

use std::fs;
use std::path::{Path, PathBuf};

use super::tests::{decoded_mix, frame_data, loudness, movie, packet, sample_data, save, tone, video, CODECS, SEC};
use super::*;
use crate::config::VideoCodec;
use crate::recorder::{leftover_spools, put_aside_spools_without_details, read_spool_meta, read_spool_parts, remove_spool, spool_dir, RecordingSpooler, SpoolMark, SpoolMeta};
use crate::ring_buffer::PacketTrack;
use crate::test_dir::TestDir;

fn details(codec: VideoCodec, separate: bool) -> SpoolMeta {
    SpoolMeta {
        target: "Desktop".into(),
        width: 640,
        height: 360,
        fps: 30,
        codec,
        container: ContainerFormat::Mp4,
        separate_audio: separate,
        app_names: Default::default(),
        started_unix: 1_700_000_000,
        parts_saved: 0,
        ready: None,
        marks: Vec::new(),
    }
}

fn start(dir: &TestDir, details: &SpoolMeta) -> RecordingSpooler {
    RecordingSpooler::start(spool_dir(dir).join(".recording_1700000000_1.rec"), details).unwrap()
}

/// In the order in which they would come.
fn push(spooler: &RecordingSpooler, mut packets: Vec<EncodedPacket>) {
    packets.sort_by_key(|p| (p.pts_100ns, !p.is_video()));
    packets.into_iter().for_each(|packet| spooler.push_patiently(packet));
}

fn sound() -> Vec<EncodedPacket> {
    [tone(PacketTrack::GameAudio, 440.0, 6), tone(PacketTrack::MicAudio, 1000.0, 6)].concat()
}

/// The recording as it is, and the same made from its packets.
fn both(dir: &TestDir, spool: &Path, details: &SpoolMeta) -> [PathBuf; 2] {
    let (live, slow) = (dir.join("live.mp4"), dir.join("slow.mp4"));
    let parts = read_spool_parts(spool, details).unwrap();
    assert_eq!(parts.len(), 1);
    save(&slow, &parts[0].packets, details.codec, details.separate_audio);
    fs::copy(spool, &live).unwrap();
    [live, slow]
}

#[test]
fn it_is_the_clip_that_the_slow_way_makes() {
    for codec in CODECS {
        for separate in [true, false] {
            let dir = TestDir::new(&format!("live-{codec:?}-{separate}"));
            let mut details = details(codec, separate);
            let spooler = start(&dir, &details);
            push(&spooler, [video(codec, 180, 30, 15), sound()].concat());
            let spool = spooler.finish();
            details = read_spool_meta(&spool).unwrap();
            let ready = details.ready.clone().expect("it is ready");
            assert_eq!((ready.start_100ns, ready.end_100ns), (7 * SEC, 13 * SEC));

            let files = both(&dir, &spool, &details);
            let bytes = files.each_ref().map(|f| fs::read(f).unwrap());
            let movies = files.each_ref().map(|f| movie(f));
            assert_eq!(movies[0].duration, movies[1].duration);
            assert_eq!(movies[0].tracks.len(), if separate { 4 } else { 2 });
            assert_eq!(movies[0].tracks.len(), movies[1].tracks.len());
            for (live, slow) in movies[0].tracks.iter().zip(&movies[1].tracks) {
                assert_eq!((live.is_video, &live.handler_name), (slow.is_video, &slow.handler_name));
                assert_eq!((live.mdhd_duration, live.timescale), (slow.mdhd_duration, slow.timescale));
                assert_eq!((live.samples.len(), &live.stsd_box), (slow.samples.len(), &slow.stsd_box));
                for (a, b) in live.samples.iter().zip(&slow.samples) {
                    assert_eq!((a.duration_ticks, a.is_sync), (b.duration_ticks, b.is_sync));
                    if live.is_video {
                        assert_eq!(sample_data(&bytes[0], a), sample_data(&bytes[1], b));
                    }
                }
            }
            for file in &files {
                let mix = decoded_mix(file);
                for hertz in [440.0, 1000.0] {
                    for from in [0.1, 3.0, 5.4] {
                        let loud = loudness(&mix, hertz, from, from + 0.5);
                        assert!((loud - 1.0).abs() < 0.05, "{codec:?} {hertz} Hz at {from}: {loud}");
                    }
                }
            }
        }
    }
}

/// As graphics cards deliver them: a mark before every picture, and the
/// parameter sets behind it.
#[test]
fn pictures_of_a_real_encoder_are_ready_too() {
    for (codec, mark) in [(VideoCodec::H264, &[0x09_u8, 0x10][..]), (VideoCodec::Hevc, &[0x46, 1, 0x50])] {
        let dir = TestDir::new(&format!("live-marks-{codec:?}"));
        let details = details(codec, true);
        let spooler = start(&dir, &details);
        let mut packets = video(codec, 180, 30, 15);
        for picture in &mut packets {
            picture.data = [&[0, 0, 0, 1][..], mark, &picture.data.read().unwrap()].concat().into();
        }
        push(&spooler, [packets.clone(), sound()].concat());
        let spool = spooler.finish();
        assert!(read_spool_meta(&spool).unwrap().ready.is_some(), "{codec:?}");
        let files = both(&dir, &spool, &details);
        let bytes = files.each_ref().map(|f| fs::read(f).unwrap());
        let movies = files.each_ref().map(|f| movie(f));
        let [live, slow] = [&movies[0].tracks[0], &movies[1].tracks[0]];
        assert_eq!((live.samples.len(), &live.stsd_box), (180, &slow.stsd_box));
        for (a, b) in live.samples.iter().zip(&slow.samples) {
            assert_eq!(sample_data(&bytes[0], a), sample_data(&bytes[1], b));
        }
        let parts = read_spool_parts(&spool, &details).unwrap();
        let pictures = parts[0].packets.iter().filter(|p| p.is_video());
        assert!(pictures.zip(&packets).all(|(a, b)| a.data.read().unwrap() == b.data.read().unwrap()));
    }
}

#[test]
fn sound_that_begins_later_is_silent_until_then() {
    let dir = TestDir::new("live-late");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    let mut packets = video(VideoCodec::H264, 240, 30, 15);
    packets.extend(tone(PacketTrack::GameAudio, 440.0, 8));
    packets.extend(tone(PacketTrack::MicAudio, 1000.0, 8).into_iter().filter(|p| p.pts_100ns >= 12 * SEC));
    push(&spooler, packets);
    let spool = spooler.finish();
    assert!(read_spool_meta(&spool).unwrap().ready.is_some());
    for file in both(&dir, &spool, &details) {
        let mix = decoded_mix(&file);
        assert!(loudness(&mix, 1000.0, 1.0, 4.9) < 0.02);
        assert!((loudness(&mix, 1000.0, 5.1, 7.9) - 1.0).abs() < 0.05);
        assert!((loudness(&mix, 440.0, 1.0, 7.9) - 1.0).abs() < 0.05);
        let tracks = movie(&file).tracks;
        assert_eq!(tracks[2].samples.len(), tracks[3].samples.len());
    }
}

/// Everything that one MP4 cannot hold is saved from the packets.
#[test]
fn what_does_not_fit_loses_nothing() {
    let codec = VideoCodec::H264;
    let whole = || [video(codec, 180, 30, 15), sound()].concat();
    let later = |by: i64| {
        let mut packets = whole();
        packets.iter_mut().for_each(|p| {
            p.pts_100ns += by;
            p.dts_100ns += by;
        });
        packets
    };
    let details = details(codec, true);

    let dir = TestDir::new("live-formats");
    let spooler = start(&dir, &details);
    push(&spooler, whole());
    let other = StreamFormat { width: 1280, height: 720, ..details.format() };
    spooler.begin_stream(other);
    push(&spooler, later(6 * SEC));
    let spool = spooler.finish();
    assert_eq!(read_spool_meta(&spool).unwrap().ready, None);
    let parts = read_spool_parts(&spool, &details).unwrap();
    assert_eq!(parts.iter().map(|p| p.format.width).collect::<Vec<_>>(), [640, 1280]);
    for part in &parts {
        assert_eq!(part.packets.iter().filter(|p| p.is_video()).count(), 180);
        assert!(part.packets.iter().filter(|p| !p.is_video()).count() >= 1190, "{}", part.packets.len());
    }

    let dir = TestDir::new("live-pause");
    let spooler = start(&dir, &details);
    push(&spooler, whole());
    push(&spooler, later(600 * SEC));
    let spool = spooler.finish();
    assert_eq!(read_spool_meta(&spool).unwrap().ready, None);
    let parts = read_spool_parts(&spool, &details).unwrap();
    let pictures = parts.iter().flat_map(|p| &p.packets).filter(|p| p.is_video()).count();
    assert_eq!(pictures, 360);
}

#[test]
fn a_crash_leaves_a_recording_that_can_be_saved() {
    let dir = TestDir::new("live-crash");
    let codec = VideoCodec::Hevc;
    let details = details(codec, true);
    let spooler = start(&dir, &details);
    let packets = [video(codec, 180, 30, 15), sound()].concat();
    push(&spooler, packets.clone());
    let spool = spooler.finish();
    let whole = fs::read(&spool).unwrap();
    // Wherever it ends.
    let mut before = 0;
    for tenth in 3..=10 {
        fs::write(&spool, &whole[..whole.len() * tenth / 10]).unwrap();
        let parts = read_spool_parts(&spool, &details).unwrap();
        let pictures: Vec<_> = parts[0].packets.iter().filter(|p| p.is_video()).collect();
        assert!(pictures.len() >= before);
        before = pictures.len();
        for (picture, given) in pictures.iter().zip(&packets) {
            assert_eq!(picture.data.read().unwrap(), given.data.read().unwrap());
        }
    }
    assert_eq!(before, 180);
}

#[test]
fn a_recording_without_sound_is_ready_too() {
    let dir = TestDir::new("live-silent");
    let details = details(VideoCodec::Av1, true);
    let spooler = start(&dir, &details);
    push(&spooler, video(details.codec, 90, 30, 15));
    let mark = SpoolMark { clock_100ns: 8 * SEC, lead_100ns: 0, what: None };
    spooler.mark(mark.clone());
    let spool = spooler.finish();
    let beside = read_spool_meta(&spool).unwrap();
    assert!(beside.ready.is_some() && beside.marks == [mark]);
    let meta = probe_mp4_metadata(&both(&dir, &spool, &details)[0]).unwrap();
    assert_eq!((meta.duration_secs, meta.track_count), (3.0, 1));
}

#[test]
fn a_very_short_one_is_not_ready() {
    let dir = TestDir::new("live-short");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, video(details.codec, 15, 30, 15));
    let spool = spooler.finish();
    assert_eq!(read_spool_meta(&spool).unwrap().ready, None);
    remove_spool(&spool);
    drop(start(&dir, &details));
}

#[test]
fn sound_from_before_the_first_picture_is_left_out() {
    let dir = TestDir::new("live-early");
    let details = details(VideoCodec::H264, false);
    let spooler = start(&dir, &details);
    let early = (0..50).map(|n| packet(PacketTrack::GameAudio, 6 * SEC + n * SEC / 100, SEC / 100, true, vec![9; 1920]));
    push(&spooler, early.chain(video(details.codec, 90, 30, 15)).chain(tone(PacketTrack::GameAudio, 440.0, 3)).collect());
    let spool = spooler.finish();
    assert!(read_spool_meta(&spool).unwrap().ready.is_some());
    let mix = decoded_mix(&both(&dir, &spool, &details)[0]);
    assert!((loudness(&mix, 440.0, 0.1, 2.9) - 1.0).abs() < 0.05);
}

#[test]
fn sound_left_alone_is_removed() {
    let dir = TestDir::new("live-lone");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, [video(details.codec, 90, 30, 15), sound()].concat());
    let spool = spooler.finish();
    put_aside_spools_without_details(&dir);
    assert_eq!(leftover_spools(&dir), [spool.clone()]);
    assert_eq!(fs::read_dir(spool_dir(&dir)).unwrap().count(), 3);
    fs::rename(&spool, dir.join("clip.mp4")).unwrap();
    put_aside_spools_without_details(&dir);
    assert_eq!(fs::read_dir(spool_dir(&dir)).unwrap().count(), 0);
}

#[test]
fn a_damaged_beginning_loses_nothing() {
    let dir = TestDir::new("live-head");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, video(details.codec, 90, 30, 15));
    let spool = spooler.finish();
    let mut bytes = fs::read(&spool).unwrap();
    bytes.truncate(bytes.len() - 40);
    bytes[..32].fill(0);
    fs::write(&spool, bytes).unwrap();
    assert_eq!(read_spool_parts(&spool, &details).unwrap()[0].packets.len(), 90);
}

#[test]
fn damaged_tables_are_noticed() {
    let dir = TestDir::new("live-tables");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, [video(details.codec, 180, 30, 15), sound()].concat());
    let spool = spooler.finish();
    let ready = read_spool_meta(&spool).unwrap().ready.unwrap();
    assert_eq!((ready.tracks, ready.is_whole(&spool).unwrap()), (4, true));
    let mut bytes = fs::read(&spool).unwrap();
    // The video can still be read, the sound not.
    let sound = bytes.windows(4).enumerate().filter(|(_, w)| *w == b"trak").nth(1).unwrap().0;
    bytes[sound - 4..].fill(0);
    fs::write(&spool, bytes).unwrap();
    assert!(!ready.is_whole(&spool).unwrap());
    assert_eq!(read_spool_parts(&spool, &details).unwrap()[0].packets.len(), 1380);
}

#[test]
fn sound_after_the_last_picture_makes_no_track() {
    let dir = TestDir::new("live-after");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, video(details.codec, 90, 30, 15));
    spooler.push_patiently(packet(PacketTrack::MicAudio, 10 * SEC, SEC / 100, true, vec![9; 1920]));
    let spool = spooler.finish();
    assert_eq!(read_spool_meta(&spool).unwrap().ready.unwrap().tracks, 1);
    let [live, slow] = both(&dir, &spool, &details);
    assert_eq!(movie(&live).tracks.len(), movie(&slow).tracks.len());
}

#[test]
fn sound_does_not_pile_up_without_pictures() {
    let details = details(VideoCodec::H264, true);
    let mut clip = live::LiveClip::new(details.format(), None).unwrap();
    let picture = video(details.codec, 1, 30, 15).remove(0);
    clip.picture(&picture, &to_lengths(&picture.data.read().unwrap()), 100).unwrap();
    let mut sound = packet(PacketTrack::GameAudio, 7 * SEC, SEC / 100, true, vec![9; 1920]);
    let taken = (0..60_000).take_while(|_| {
        sound.pts_100ns += SEC / 100;
        clip.sound(&sound).is_ok()
    });
    assert!(taken.count() < 1100);
}

#[test]
fn only_files_of_recordings_are_cleaned_up() {
    let dir = TestDir::new("live-clean");
    let folder = spool_dir(&dir);
    let others = ["foo.sound", "foo.json", ".recording_a_b.sound", ".recording_session.rec", ".recording_5_1.sound", ".recording_5_1.json", ".recording_5_1.spool"];
    let json = serde_json::to_string(&details(VideoCodec::H264, true)).unwrap();
    for name in others {
        fs::write(folder.join(name), &json).unwrap();
    }
    fs::write(dir.join(".recording_6_1.rec"), "not in our folder").unwrap();
    put_aside_spools_without_details(&dir);
    assert!(others.iter().all(|name| folder.join(name).exists()));
    assert!(dir.join(".recording_6_1.rec").exists());

    // One that is kept never takes the place of another.
    let lost = folder.join(".recording_7_1.rec");
    fs::write(lost.with_extension("rec.unreadable"), "first").unwrap();
    fs::write(&lost, "second").unwrap();
    put_aside_spools_without_details(&dir);
    assert_eq!(fs::read_to_string(lost.with_extension("rec.unreadable")).unwrap(), "first");
    assert_eq!(fs::read_to_string(lost.with_extension("rec.2.unreadable")).unwrap(), "second");
    fs::write(lost.with_extension("sound"), "its sound").unwrap();
    fs::remove_file(lost.with_extension("rec.unreadable")).unwrap();
    put_aside_spools_without_details(&dir);
    assert!(lost.with_extension("sound").exists());
}

#[test]
fn a_late_microphone_can_be_heard_on_its_own_track() {
    for with_game in [false, true] {
        let dir = TestDir::new(&format!("live-mic-{with_game}"));
        let details = details(VideoCodec::H264, true);
        let spooler = start(&dir, &details);
        let mut packets = video(details.codec, 240, 30, 15);
        if with_game {
            packets.extend(tone(PacketTrack::GameAudio, 440.0, 8));
        }
        packets.extend(tone(PacketTrack::MicAudio, 1000.0, 8).into_iter().filter(|p| p.pts_100ns >= 12 * SEC));
        push(&spooler, packets);
        let spool = spooler.finish();
        assert!(read_spool_meta(&spool).unwrap().ready.is_some());
        for file in both(&dir, &spool, &details) {
            let tracks = crate::player::decode_audio_tracks_for_export(&file, 10.0);
            let mic = &tracks.last().unwrap().1;
            assert!(mic.len() >= 7 * 192_000, "{with_game} {file:?}: {}", mic.len());
            assert!((loudness(mic, 1000.0, 5.1, 7.9) - 1.0).abs() < 0.05);
            assert!(loudness(mic, 1000.0, 1.0, 4.9) < 0.02);
            assert!((loudness(&decoded_mix(&file), 1000.0, 5.1, 7.9) - 1.0).abs() < 0.05);
        }
    }
}

#[test]
fn details_that_cannot_be_replaced_stay_as_they_were() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TestDir::new("live-details");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    push(&spooler, video(details.codec, 90, 30, 15));
    let file = spool_dir(&dir).join(".recording_1700000000_1.json");
    // Others may read and write it, but not take it away.
    let held = fs::OpenOptions::new().read(true).share_mode(3).open(&file).unwrap();
    let spool = spooler.finish();
    drop(held);
    assert_eq!(read_spool_meta(&spool).unwrap().ready, None);
    assert_eq!(read_spool_parts(&spool, &details).unwrap()[0].packets.len(), 90);
}

/// Places beyond 4 GB: `cargo test --release --lib over_four -- --ignored`
#[test]
#[ignore = "writes 5 GB"]
fn a_recording_over_four_gigabytes_is_ready() {
    let dir = TestDir::new("live-large");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    let pad = |key: bool| crate::ring_buffer::PacketData::from([frame_data(VideoCodec::H264, key, 1), vec![0x77; 8 << 20]].concat());
    let (key, other) = (pad(true), pad(false));
    let mut packets = [video(VideoCodec::H264, 640, 30, 15), tone(PacketTrack::GameAudio, 440.0, 21)].concat();
    for picture in packets.iter_mut().filter(|p| p.is_video()) {
        picture.data = if picture.is_idr_keyframe { key.clone() } else { other.clone() };
    }
    packets.sort_by_key(|p| (p.pts_100ns, !p.is_video()));
    packets.into_iter().for_each(|packet| spooler.push_patiently(packet));
    let spool = spooler.finish();
    let ready = read_spool_meta(&spool).unwrap().ready.expect("it is ready");
    assert!(ready.bytes > 5 << 30 && ready.is_whole(&spool).unwrap());
    let tracks = movie(&spool).tracks;
    assert_eq!(tracks[0].samples.len(), 640);
    let last = tracks[0].samples.last().unwrap();
    assert!(last.offset > 4_u64 << 30);
    let mut stored = vec![0; 5];
    std::os::windows::fs::FileExt::seek_read(&fs::File::open(&spool).unwrap(), &mut stored, last.offset).unwrap();
    assert_eq!(stored[4], 0x41, "a picture is where the tables say");
    let mix = crate::player::decode_audio_tracks_for_export(&spool, 25.0).remove(0).1;
    assert!((loudness(&mix, 440.0, 18.0, 20.5) - 1.0).abs() < 0.05);
}

#[test]
fn sound_that_begins_after_hours_loses_nothing() {
    let dir = TestDir::new("live-hours");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    // A picture every 9 seconds for three hours, then a microphone.
    let hours = 3 * 3600;
    let mut packets: Vec<_> = (0..hours / 9)
        .map(|n| packet(PacketTrack::Video, (7 + n * 9) * SEC, 9 * SEC, true, frame_data(VideoCodec::H264, true, n as usize)))
        .collect();
    let later = |mut p: EncodedPacket| {
        p.pts_100ns += hours * SEC;
        p.dts_100ns += hours * SEC;
        p
    };
    packets.extend(video(details.codec, 180, 30, 15).into_iter().map(later));
    packets.extend(tone(PacketTrack::GameAudio, 440.0, 6).into_iter().map(later));
    packets.extend(tone(PacketTrack::MicAudio, 1000.0, 6).into_iter().map(later));
    push(&spooler, packets);
    let spool = spooler.finish();
    let ready = read_spool_meta(&spool).unwrap().ready.unwrap();
    assert!(ready.is_whole(&spool).unwrap());
    // Three tracks of silence take a few MB, not hundreds.
    assert!(ready.bytes < 30 << 20, "{}", ready.bytes);
    let parts = read_spool_parts(&spool, &details).unwrap();
    assert_eq!(parts.iter().flat_map(|p| &p.packets).filter(|p| p.is_video()).count(), 1200 + 180);
    let tracks = movie(&spool).tracks;
    let length = |t: &super::mp4_parse::ParsedTrack| super::mp4_parse::seconds(t.mdhd_duration, t.timescale);
    assert!(tracks.iter().all(|t| (length(t) - (hours as f64 + 6.0)).abs() < 0.1));
}

#[test]
fn other_sound_that_is_only_heard_after_the_end_makes_no_track() {
    let dir = TestDir::new("live-other");
    let details = details(VideoCodec::H264, true);
    let spooler = start(&dir, &details);
    let silent = (0..300).map(|n| packet(PacketTrack::OtherAudio, (700 + n) * SEC / 100, SEC / 100, true, vec![0; 1920]));
    push(&spooler, video(details.codec, 90, 30, 15).into_iter().chain(tone(PacketTrack::GameAudio, 440.0, 3)).chain(silent).collect());
    spooler.push_patiently(packet(PacketTrack::OtherAudio, 10 * SEC, SEC / 100, true, vec![99; 1920]));
    let spool = spooler.finish();
    let [live, slow] = both(&dir, &spool, &details);
    assert_eq!(movie(&live).tracks.len(), 3);
    assert_eq!(movie(&slow).tracks.len(), 3);
}
