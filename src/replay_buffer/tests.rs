use super::*;
use crate::config::VideoCodec;
use crate::test_dir::TestDir;
use std::fs::File;
use std::sync::Arc;

const FRAME: i64 = SECOND / 30;
const SOUND: i64 = SECOND / 100;
const HD: StreamFormat = StreamFormat {
    width: 1920,
    height: 1080,
    fps: 30,
    codec: VideoCodec::H264,
};
const QHD: StreamFormat = StreamFormat {
    width: 2560,
    height: 1440,
    ..HD
};

fn picture(pts: i64, setup: Option<u8>) -> MediaPacket {
    let data = match setup {
        Some(byte) => vec![
            0, 0, 0, 1, 0x67, 1, byte, 0, 0, 0, 1, 0x68, 9, 0, 0, 1, 0x65, 7,
        ],
        None => vec![0, 0, 0, 1, 0x41, 7],
    };
    MediaPacket {
        track: MediaTrack::Video,
        at_100ns: pts,
        decode_at_100ns: pts,
        lasts_100ns: FRAME,
        is_key: setup.is_some(),
        data: data.into(),
    }
}

fn sound(pts: i64) -> MediaPacket {
    MediaPacket {
        track: MediaTrack::GameAudio,
        lasts_100ns: SOUND,
        is_key: false,
        data: vec![1, 2, 3, 4].into(),
        ..picture(pts, None)
    }
}

/// An encoder and a sound card running from `from` on, a key frame every
/// `key_secs`. Returns the time they stopped.
fn play_with(
    from: i64,
    secs: i64,
    key_secs: i64,
    setup: u8,
    mut push: impl FnMut(MediaPacket),
) -> i64 {
    let end = from + secs * SECOND;
    let mut next_sound = from;
    for n in 0..secs * 30 {
        let pts = from + n * SECOND / 30;
        while next_sound <= pts {
            push(sound(next_sound));
            next_sound += SOUND;
        }
        push(picture(pts, (n % (30 * key_secs) == 0).then_some(setup)));
    }
    while next_sound < end {
        push(sound(next_sound));
        next_sound += SOUND;
    }
    end
}

fn play(buffer: &mut ReplayBuffer, from: i64, secs: i64) -> i64 {
    play_with(from, secs, 2, 1, |packet| buffer.push(packet))
}

fn buffer(window: u32) -> ReplayBuffer {
    let mut buffer = ReplayBuffer::new(window, 1 << 30);
    buffer.begin_stream(HD);
    buffer
}

fn clip(buffer: &ReplayBuffer, window: u32) -> Vec<FootagePart> {
    useful_parts(buffer.footage().parts(window))
}

fn video_times(part: &FootagePart) -> Vec<i64> {
    let video = part.packets.iter().filter(|p| p.is_video());
    video.map(|p| p.at_100ns).collect()
}

fn sound_end(part: &FootagePart) -> i64 {
    let sound = part.packets.iter().filter(|p| !p.is_video());
    sound.map(|p| p.end_100ns()).max().expect("no sound")
}

fn assert_rising(times: &[i64]) {
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
}

#[track_caller]
fn assert_secs(part: &FootagePart, from: f64, to: f64) {
    let secs = part.secs();
    assert!((from..=to).contains(&secs), "{secs} s");
}

// ---- the buffer ----

#[test]
fn holds_the_whole_window_wherever_the_key_frames_are() {
    for secs in 61..=64 {
        let mut buffer = buffer(60);
        play(&mut buffer, 5 * SECOND, secs);
        let parts = clip(&buffer, 60);
        assert_eq!(parts.len(), 1);
        assert_secs(&parts[0], 59.9999, 62.1);
        let first = parts[0].packets.iter().find(|p| p.is_video()).unwrap();
        assert!(first.is_key);
        assert_eq!(first.at_100ns, parts[0].start_100ns);
    }
}

#[test]
fn a_clip_ends_at_the_moment_it_is_asked_for() {
    let mut buffer = buffer(60);
    let other = play(&mut buffer, 0, 10);
    buffer.begin_stream(QHD);
    play(&mut buffer, other, 3);
    // From where to where, in whole seconds, and up to where its sound goes.
    let clip = |secs| {
        let whole = |time: i64| (time + ROUNDING) / SECOND;
        let parts = buffer.footage().until(secs * SECOND).parts(5);
        parts.iter().map(|p| [p.start_100ns, p.end_100ns, sound_end(p)].map(whole)).collect::<Vec<_>>()
    };
    assert_eq!(clip(8), [[2, 8, 8]]);
    assert_eq!(clip(12), [[6, 10, 10], [10, 12, 12]]);
    assert_eq!(clip(100), [[6, 10, 10], [10, 13, 13]]);
    assert!(clip(0).is_empty());
}

#[test]
fn a_clip_begins_where_the_last_one_ends() {
    let mut buffer = buffer(60);
    play(&mut buffer, 0, 7);
    // The key frame that was asked for at the end of that clip.
    let asked = 7 * SECOND + SECOND / 10;
    play(&mut buffer, asked, 5);
    let begins = |since: i64| {
        let parts = buffer.footage().parts_since(60, Some(since));
        parts.iter().map(|part| part.start_100ns).collect::<Vec<_>>()
    };
    assert_eq!(begins(7 * SECOND), [asked]);
    assert_eq!(begins(5 * SECOND), [4 * SECOND], "nobody asked for one: rather more than less");
    assert_eq!(begins(-9 * SECOND), [0]);
    assert!(begins(20 * SECOND).is_empty(), "nothing came after it");
    let short = buffer.footage().parts_since(3, Some(SECOND));
    assert_secs(&short[0], 3.0, 5.1);
}

#[test]
fn a_long_session_stays_bounded() {
    let mut buffer = buffer(10);
    play(&mut buffer, 0, 600);
    // 12 s of 30 pictures and 100 sounds, and a little sound at the edge.
    assert!(buffer.packets.len() <= 12 * 130 + 5);
    assert!(buffer.key_frames.len() <= 7);
    let sum: usize = buffer.packets.iter().map(|p| p.data.len()).sum();
    assert_eq!(sum, buffer.held_bytes());
}

#[test]
fn a_new_encoder_with_the_same_format_continues_the_part() {
    let mut buffer = buffer(60);
    let end = play(&mut buffer, 0, 80);
    buffer.begin_stream(HD);
    play(&mut buffer, end + SECOND / 2, 2);
    let parts = clip(&buffer, 60);
    assert_eq!(parts.len(), 1);
    assert_secs(&parts[0], 59.9999, 62.6);
    assert_rising(&video_times(&parts[0]));
}

#[test]
fn another_size_starts_another_part() {
    let mut buffer = buffer(60);
    let end = play(&mut buffer, 0, 80);
    buffer.begin_stream(QHD);
    let end = play(&mut buffer, end, 1);
    let parts = clip(&buffer, 60);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].format, HD);
    assert!(parts[0].secs() >= 58.9999);

    play_with(end, 19, 1, 1, |packet| buffer.push(packet));
    let parts = clip(&buffer, 60);
    let formats: Vec<_> = parts.iter().map(|p| p.format).collect();
    assert_eq!(formats, [HD, QHD]);
    assert!(parts.iter().map(FootagePart::secs).sum::<f64>() >= 59.9999);
    for part in &parts {
        assert!((sound_end(part) - part.end_100ns).abs() < SECOND / 10);
    }
}

#[test]
fn another_decoder_setup_starts_another_part() {
    let mut buffer = buffer(60);
    let end = play(&mut buffer, 0, 10);
    buffer.begin_stream(HD);
    play_with(end, 10, 2, 2, |packet| buffer.push(packet));
    assert_eq!(clip(&buffer, 60).len(), 2);
}

#[test]
fn an_hour_of_sleep_is_cut_out() {
    let mut buffer = buffer(60);
    let asleep = play(&mut buffer, 0, 70);
    let awake = asleep + 3600 * SECOND;
    play(&mut buffer, awake, 5);
    let parts = clip(&buffer, 60);
    assert_eq!(parts.len(), 1);
    let part = &parts[0];
    assert_secs(part, 59.9999, 62.1);
    assert_rising(&video_times(part));
    assert!((sound_end(part) - part.end_100ns).abs() < SECOND / 10);

    let moment = part.offset_of(awake + 3 * SECOND).unwrap();
    let before_end = part.end_100ns - part.start_100ns - moment;
    assert!((before_end - 2 * SECOND).abs() <= FRAME);
    assert_eq!(part.offset_of(asleep + 5 * SECOND), None);
    assert_eq!(part.offset_of(0), None);
}

#[test]
fn a_pause_is_forgotten_with_the_footage_before_it() {
    let mut buffer = buffer(10);
    let end = play(&mut buffer, 0, 12);
    play(&mut buffer, end + 100 * SECOND, 5);
    assert!((buffer.gaps.squeeze(end + 100 * SECOND) - end).abs() < 10);
    let end = play(&mut buffer, end + 105 * SECOND, 20);
    assert_eq!(buffer.gaps.squeeze(end), end);
    assert_secs(&clip(&buffer, 10)[0], 9.9999, 12.1);
}

#[test]
fn a_pause_of_ten_seconds_stays() {
    let mut buffer = buffer(60);
    let end = play(&mut buffer, 0, 4);
    // Rounded frame times end a hair before the full second.
    play(&mut buffer, end + 10 * SECOND - 10, 4);
    assert_secs(&clip(&buffer, 60)[0], 17.99, 18.01);
}

#[test]
fn sound_alone_does_not_push_video_out() {
    let mut buffer = buffer(30);
    let end = play(&mut buffer, 0, 30);
    for n in 0..12_000 {
        buffer.push(sound(end + n * SOUND));
    }
    assert!(clip(&buffer, 30)[0].secs() >= 29.9);
    assert_eq!(
        buffer.video_end_100ns().map(|t| (t - end).abs() < 10),
        Some(true)
    );
}

#[test]
fn sound_before_any_video_is_kept_for_the_window_only() {
    let mut buffer = buffer(5);
    for n in 0..2_000 {
        buffer.push(sound(n * SOUND));
    }
    assert_eq!(buffer.held_bytes(), 501 * 4);
    assert!(!buffer.has_keyframe());
    assert_eq!(buffer.video_end_100ns(), None);
    assert!(clip(&buffer, 5).is_empty());
}

#[test]
fn a_smaller_budget_waits_for_the_footage_to_fit() {
    let mut buffer = buffer(60);
    let end = play(&mut buffer, 0, 70);
    let used = buffer.held_bytes();
    let length = clip(&buffer, 60)[0].secs();
    buffer.set_room(60, used - 1000);
    assert_eq!(buffer.held_bytes(), used);
    assert_eq!(clip(&buffer, 60)[0].secs(), length);
    buffer.set_room(60, used / 2);
    play(&mut buffer, end, 10);
    assert!(clip(&buffer, 60)[0].secs() >= 59.9999);
    assert!(buffer.budget > used);

    // A shorter window makes it fit, and from then on the new limit holds.
    buffer.set_room(10, used / 2);
    play(&mut buffer, end + 10 * SECOND, 2);
    assert_eq!(buffer.budget, used / 2);
}

#[test]
fn a_larger_budget_applies_at_once() {
    let mut buffer = ReplayBuffer::new(60, 10);
    buffer.set_room(60, 1000);
    buffer.push(picture(0, Some(1)));
    assert!(buffer.has_keyframe());
}

#[test]
fn the_byte_budget_is_never_exceeded() {
    let mut buffer = ReplayBuffer::new(60, 120);
    buffer.begin_stream(HD);
    for n in 0..20 {
        let mut packet = picture(n * FRAME, Some(1));
        packet.data = vec![n as u8; 40].into();
        buffer.push(packet);
        assert!(buffer.held_bytes() <= 120);
        assert_eq!(buffer.packets.back().unwrap().at_100ns, n * FRAME);
    }
    assert_eq!(buffer.key_frames.len(), 3);
    let mut huge = picture(21 * FRAME, Some(1));
    huge.data = vec![0; 121].into();
    buffer.push(huge);
    assert_eq!(buffer.held_bytes(), 120);
}

#[test]
fn budget_zero_refuses_everything() {
    let mut buffer = buffer(60);
    play(&mut buffer, 0, 3);
    buffer.set_room(60, 0);
    buffer.reserve_memory();
    play(&mut buffer, 3 * SECOND, 1);
    assert_eq!(buffer.held_bytes(), 0);
    assert!(!buffer.has_keyframe());
    buffer.set_room(60, 1 << 20);
    play(&mut buffer, 0, 3);
    assert_eq!(clip(&buffer, 60)[0].format, HD);
}

#[test]
fn clear_keeps_the_format() {
    let mut buffer = buffer(60);
    play(&mut buffer, 0, 3);
    buffer.begin_stream(QHD);
    buffer.clear();
    assert_eq!((buffer.held_bytes(), buffer.has_keyframe()), (0, false));
    assert_eq!(buffer.video_end_100ns(), None);
    // The clock may even start again.
    play(&mut buffer, 0, 3);
    let parts = clip(&buffer, 60);
    assert_eq!((parts.len(), parts[0].format), (1, QHD));
}

#[test]
fn preallocate_reserves_within_its_limits() {
    for (window, least) in [(1, 1_024), (60, 19_200), (u32::MAX, 98_304)] {
        let mut buffer = buffer(window);
        buffer.push(picture(0, Some(1)));
        buffer.reserve_memory();
        assert!(buffer.packets.capacity() >= least);
        assert!(buffer.packets.capacity() < 2 * least);
        assert_eq!(buffer.packets.len(), 1);
    }
}

#[test]
fn unused_formats_are_forgotten() {
    let mut buffer = buffer(5);
    for n in 0..20 {
        buffer.begin_stream(QHD);
        buffer.begin_stream(HD);
        play(&mut buffer, n * 2 * SECOND, 2);
    }
    assert!(buffer.formats.len() <= 4);
    assert_secs(&clip(&buffer, 5)[0], 4.9999, 7.1);
}

#[test]
fn extreme_times_do_not_panic() {
    let mut buffer = buffer(u32::MAX);
    for pts in [0, i64::MIN, i64::MAX, -1, i64::MAX, 5] {
        for duration in [i64::MIN, 0, i64::MAX] {
            let mut packet = picture(pts, Some(1));
            packet.lasts_100ns = duration;
            buffer.push(packet.clone());
            packet.track = MediaTrack::MicAudio;
            buffer.push(packet);
            buffer.footage().parts(0);
            buffer.footage().all_parts();
        }
    }
}

// ---- parts ----

#[test]
fn a_shorter_window_starts_at_a_later_key_frame() {
    let mut buffer = buffer(60);
    play_with(0, 10, 1, 1, |packet| buffer.push(packet));
    let parts = buffer.footage().parts(3);
    assert_eq!(parts.len(), 1);
    assert_secs(&parts[0], 2.9999, 4.0001);
}

#[test]
fn video_without_its_key_frame_is_left_out() {
    let mut footage = Footage::default();
    footage.begin_stream(HD);
    footage.push(picture(0, None));
    let mut empty = picture(FRAME, Some(1));
    empty.data = vec![].into();
    footage.push(empty);
    footage.push(picture(2 * FRAME, Some(1)));
    footage.push(picture(3 * FRAME, None));
    footage.begin_stream(QHD);
    footage.push(picture(4 * FRAME, None));
    let parts = footage.all_parts();
    assert_eq!(parts.len(), 1);
    assert_eq!(video_times(&parts[0]), [2 * FRAME, 3 * FRAME]);
    assert_eq!(parts[0].end_100ns, 4 * FRAME);
}

#[test]
fn overlapping_encoders_play_nothing_twice() {
    let mut footage = Footage::default();
    footage.begin_stream(HD);
    for n in 0..10 {
        footage.push(picture(n * FRAME, (n == 0).then_some(1)));
    }
    footage.begin_stream(HD);
    for n in 8..12 {
        footage.push(picture(n * FRAME, (n == 8).then_some(1)));
    }
    let parts = footage.all_parts();
    assert_eq!(parts.len(), 1);
    let expected: Vec<_> = (0..12).map(|n| n * FRAME).collect();
    assert_eq!(video_times(&parts[0]), expected);
    let keys = parts[0].packets.iter().filter(|p| p.is_key);
    assert_eq!(keys.count(), 2);
}

#[test]
fn a_clock_that_jumps_back_loses_nothing() {
    let mut footage = Footage::default();
    footage.begin_stream(HD);
    play_with(100 * SECOND, 4, 2, 1, |packet| footage.push(packet));
    footage.begin_stream(HD);
    play_with(0, 4, 2, 1, |packet| footage.push(packet));
    let parts = footage.all_parts();
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().all(|part| video_times(part).len() == 120));
}

#[test]
fn sound_on_the_seam_is_in_both_parts_and_in_a_pause_in_none() {
    let mut footage = Footage::default();
    footage.begin_stream(HD);
    footage.push(picture(0, Some(1)));
    footage.push(sound(FRAME - SOUND / 2));
    footage.begin_stream(QHD);
    footage.push(picture(FRAME, Some(1)));
    footage.push(sound(5 * SECOND));
    let awake = 60 * SECOND;
    let mut late = picture(awake, None);
    late.decode_at_100ns = awake - FRAME;
    footage.push(late);
    let parts = footage.all_parts();
    let sounds = |part: &FootagePart| part.packets.iter().filter(|p| !p.is_video()).count();
    assert_eq!((sounds(&parts[0]), sounds(&parts[1])), (1, 1));
    let late = parts[1].packets.last().unwrap();
    assert_eq!((late.at_100ns, late.decode_at_100ns), (2 * FRAME, FRAME));
}

#[test]
fn repeated_setup_counts_once() {
    let key = |nals: &[&[u8]], pts| {
        let mut packet = picture(pts, Some(1));
        let data: Vec<u8> = nals
            .iter()
            .flat_map(|nal| [&[0, 0, 0, 1], *nal].concat())
            .collect();
        packet.data = data.into();
        packet
    };
    let h264: [&[u8]; 3] = [&[0x67, 5], &[0x68, 6], &[0x65, 1]];
    let hevc: [&[u8]; 4] = [&[0x40, 1, 5], &[0x42, 1, 6], &[0x44, 1, 7], &[0x26, 1, 1]];
    for (codec, nals) in [(VideoCodec::H264, &h264[..]), (VideoCodec::Hevc, &hevc[..])] {
        let format = StreamFormat { codec, ..HD };
        let parts_with = |second: MediaPacket| {
            let mut footage = Footage::default();
            footage.begin_stream(format);
            footage.push(key(nals, 0));
            footage.begin_stream(format);
            footage.push(second);
            footage.all_parts().len()
        };
        let twice = [&nals[..nals.len() - 1], nals].concat();
        assert_eq!(parts_with(key(&twice, FRAME)), 1);
        assert_eq!(parts_with(key(&nals[1..], FRAME)), 2);
    }
}

#[test]
fn av1_joins_by_sequence_header() {
    let format = StreamFormat {
        codec: VideoCodec::Av1,
        ..HD
    };
    let parts_with = |setup: u8| {
        let mut footage = Footage::default();
        for (n, byte) in [7, setup].into_iter().enumerate() {
            let mut packet = picture(n as i64 * FRAME, Some(1));
            // Temporal delimiter, sequence header, frame.
            packet.data = vec![0x12, 0, 0x0a, 1, byte, 0x32, 1, n as u8].into();
            footage.begin_stream(format);
            footage.push(packet);
        }
        footage.all_parts().len()
    };
    assert_eq!((parts_with(7), parts_with(8)), (1, 2));
}

#[test]
fn useful_parts_are_the_longest_in_time_order() {
    let parts = |lengths: &[i64]| -> Vec<FootagePart> {
        let part = |&len: &i64| FootagePart {
            format: HD,
            packets: Vec::new(),
            gaps: Gaps::default(),
            start_100ns: 0,
            end_100ns: len * SECOND,
        };
        lengths.iter().map(part).collect()
    };
    let useful = |lengths: &[i64]| -> Vec<i64> {
        let kept = useful_parts(parts(lengths));
        kept.iter().map(|p| p.end_100ns / SECOND).collect()
    };
    assert!(useful(&[]).is_empty());
    assert_eq!(useful(&[1]), [1]);
    assert_eq!(useful(&[1, 2, 1]), [2]);
    assert_eq!(useful(&[3, 2, 9]), [3, 9]);
    assert_eq!(useful(&[4, 9, 3, 5, 6]), [9, 5, 6]);
}

// ---- packet bytes ----

#[test]
fn bytes_come_from_memory_or_from_their_place_in_a_file() {
    let dir = TestDir::new("packet-data");
    let path = dir.join("data");
    std::fs::write(&path, b"0123456789").unwrap();
    let file = Arc::new(File::open(&path).unwrap());
    let at = |offset, len| PacketData::File {
        file: file.clone(),
        offset,
        len,
    };
    assert_eq!(&*at(6, 3).read().unwrap(), b"678");
    assert_eq!(&*at(2, 3).read().unwrap(), b"234");
    assert!(at(2, 0).is_empty());
    assert_eq!(at(8, 3).read().unwrap_err(), "recording file is cut off");
    assert!(at(u64::MAX, 3).read().is_err());

    let memory = PacketData::from(&b"abc"[..]);
    assert_eq!((memory.len(), &*memory.read().unwrap()), (3, &b"abc"[..]));
}

/// Not a check, a measurement: `cargo test --release -- --ignored speed --nocapture`
#[test]
#[ignore = "measures only"]
fn speed_of_push_and_footage() {
    let mut buffer = buffer(600);
    let end = play(&mut buffer, 0, 610);
    let start = std::time::Instant::now();
    play(&mut buffer, end, 600);
    println!("push: {:?} each", start.elapsed() / (600 * 130));
    let start = std::time::Instant::now();
    let footage = buffer.footage();
    println!("footage of 10 minutes: {:?}", start.elapsed());
    let start = std::time::Instant::now();
    assert_eq!(footage.parts(600).len(), 1);
    println!("parts: {:?}", start.elapsed());
}

/// A buffer that has room for `memory` bytes and the rest on the drive.
fn with_drive(memory: usize) -> (TestDir, std::sync::Mutex<ReplayBuffer>, Overflow) {
    let dir = TestDir::new("overflow");
    let mut buffer = ReplayBuffer::new(60, Room { total: 1 << 30, memory });
    buffer.begin_stream(HD);
    let overflow = Overflow::new(dir.join("replay"));
    (dir, std::sync::Mutex::new(buffer), overflow)
}

fn all_bytes(buffer: &ReplayBuffer) -> Vec<Vec<u8>> {
    buffer.packets.iter().map(|p| p.data.read().unwrap().into_owned()).collect()
}

#[test]
fn what_memory_has_no_room_for_waits_on_the_drive() {
    let (dir, shared, mut overflow) = with_drive(2_000);
    let mut plain = buffer(60);
    let mut end = 0;
    for _ in 0..50 {
        play(&mut plain, end, 2);
        end = play(&mut shared.lock().unwrap(), end, 2);
        overflow.relieve(&shared, |b| b).unwrap();
        let b = shared.lock().unwrap();
        assert!(b.memory_bytes() <= 2_000);
        let counted: usize = b.packets.iter().filter(|p| matches!(p.data, PacketData::Memory(_))).map(|p| p.data.len()).sum();
        assert_eq!(b.memory_bytes(), counted);
    }
    let b = shared.lock().unwrap();
    // The clip is as long as without a limit, and the same byte for byte.
    assert!(b.held_bytes() > 20_000);
    assert_eq!(b.held_bytes(), plain.held_bytes());
    assert_eq!(all_bytes(&b), all_bytes(&plain));
    assert_eq!(clip(&b, 60)[0].secs(), clip(&plain, 60)[0].secs());
    drop(b);
    // Footage that is being saved keeps its file.
    let footage = shared.lock().unwrap().footage();
    let files = || std::fs::read_dir(dir.join("replay")).unwrap().count();
    shared.lock().unwrap().clear();
    overflow.rest();
    assert_eq!(files(), 1);
    drop(footage);
    assert_eq!(files(), 0);
}

#[test]
fn footage_that_goes_while_it_is_written_does_no_harm() {
    let (_dir, shared, mut overflow) = with_drive(2_000);
    play(&mut shared.lock().unwrap(), 0, 20);
    let mut b = shared.lock().unwrap();
    let (first, packets) = b.too_much(5_000).unwrap();
    let places = overflow.store(&packets).unwrap();
    for _ in 0..100 {
        b.drop_oldest();
    }
    b.moved(first, places.clone());
    let in_memory: usize = b.packets.iter().filter(|p| matches!(p.data, PacketData::Memory(_))).map(|p| p.data.len()).sum();
    assert_eq!(b.memory_bytes(), in_memory);
    b.clear();
    play(&mut b, 0, 5);
    let before = b.memory_bytes();
    b.moved(first, places);
    assert_eq!(b.memory_bytes(), before);
}

#[test]
fn without_a_drive_the_clip_gets_shorter_but_goes_on() {
    let (_dir, shared, _) = with_drive(2_000);
    let mut b = shared.lock().unwrap();
    b.set_drive_ok(false);
    let end = play(&mut b, 0, 30);
    assert!(b.held_bytes() <= 2_000 && b.has_keyframe());
    assert!(b.video_end_100ns().unwrap() >= end - 10);
    b.set_drive_ok(true);
    play(&mut b, end, 30);
    assert!(b.held_bytes() > 2_000);
}

#[test]
fn a_smaller_limit_keeps_the_footage() {
    const MB: usize = 1 << 20;
    let (_dir, shared, mut overflow) = with_drive(300 * MB);
    let push = |b: &mut ReplayBuffer, n: i64| {
        let mut p = picture(n * SECOND, Some(1));
        p.data = PacketData::from(vec![n as u8; MB]);
        b.push(p);
    };
    let mut b = shared.lock().unwrap();
    b.set_room(600, Room { total: 1 << 30, memory: 300 * MB });
    (0..200).for_each(|n| push(&mut b, n));
    b.set_room(600, Room { total: 1 << 30, memory: 10 * MB });
    (200..230).for_each(|n| push(&mut b, n));
    assert!(b.drive_ok());
    assert_eq!(b.held_bytes(), 230 * MB);
    drop(b);
    overflow.relieve(&shared, |b| b).unwrap();
    let mut b = shared.lock().unwrap();
    assert!(b.memory_bytes() <= 10 * MB && b.held_bytes() == 230 * MB);
    // From now on it counts as slow as soon as anywhere else.
    (230..330).for_each(|n| push(&mut b, n));
    assert!(!b.drive_ok() && b.held_bytes() <= 110 * MB);
}

#[test]
fn silence_is_in_memory_once() {
    let same = |a: &PacketData, b: &PacketData| match (a, b) {
        (PacketData::Memory(a), PacketData::Memory(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    // It is fetched every 20 ms, so that is how long most packets are.
    for bytes in [1920, 3840, 7680] {
        assert!(same(&PacketData::sound(vec![0; bytes]), &PacketData::sound(vec![0; bytes])), "{bytes}");
        assert_eq!(PacketData::sound(vec![0; bytes]).len(), bytes);
    }
    let mut loud = vec![0; 1920];
    loud[1919] = 1;
    assert_eq!(*PacketData::sound(loud.clone()).read().unwrap(), loud);
    assert_eq!(PacketData::sound(vec![0; 4]).len(), 4);
}
