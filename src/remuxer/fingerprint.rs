//! For rewriting this folder without changing what it writes: prints a number
//! for the contents of many files it makes. Run it before and after and
//! compare the output:
//! `REWARP_TEST_CLIPS=<a.mp4;b.mp4> cargo test --lib fingerprint -- --ignored --nocapture`

use std::path::{Path, PathBuf};

use super::{edit_mp4_with_segments, probe_mp4_metadata, save_packets, ClipEditSpec};
use crate::config::{ContainerFormat, VideoCodec};
use crate::ring_buffer::{EncodedPacket, PacketTrack};
use crate::test_dir::TestDir;

fn number_of(file: &Path) -> String {
    let mut data = std::fs::read(file).unwrap();
    // The next free track number, and the group a track is in, may change.
    for (tag, at, len) in [(b"mvhd", 96, 4), (b"tkhd", 34, 2)] {
        let places: Vec<usize> = data.clone().windows(4).enumerate().filter(|(_, w)| w == tag).map(|(i, _)| i + 4 + at).collect();
        for p in places {
            data.iter_mut().skip(p).take(len).for_each(|b| *b = 0);
        }
    }
    let hash = data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    format!("{:>9} bytes {hash:016x}", data.len())
}

/// Five seconds at 30 fps, a key frame every second, with these sounds.
fn packets(codec: VideoCodec, sounds: &[PacketTrack]) -> Vec<EncodedPacket> {
    let mut all = Vec::new();
    for i in 0..150_i64 {
        let key = i % 30 == 0;
        let mut data: Vec<u8> = match (codec, key) {
            (VideoCodec::H264, true) => {
                let mut d = vec![0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E, 0x9A, 0x74, 0x05, 0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80];
                d.extend([0, 0, 0, 1, 0x65, 0x88]);
                d
            }
            (VideoCodec::H264, false) => vec![0, 0, 0, 1, 0x41, 0x9A],
            (VideoCodec::Hevc, true) => {
                let mut d = vec![0, 0, 0, 1, 0x40, 0x01, 0x0C, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0x01, 0x01, 0x60, 0, 0, 0x03, 0];
                d.extend([0xB0, 0, 0, 0x03, 0, 0, 0x03, 0, 0x99, 0, 0, 0, 1, 0x44, 0x01, 0xC1, 0, 0, 0, 1, 0x26, 0x01]);
                d
            }
            (VideoCodec::Hevc, false) => vec![0, 0, 0, 1, 0x02, 0x01],
            (VideoCodec::Av1, _) => vec![0x32, 5, 1, 2, 3],
        };
        data.extend((i as u32 + 0x0101_0101).to_be_bytes());
        // A little uneven, like the real thing.
        let at = i * 10_000_000 / 30 + i % 3 * 900;
        all.push(EncodedPacket {
            track: PacketTrack::Video,
            pts_100ns: at,
            dts_100ns: at,
            duration_100ns: 333_333,
            is_idr_keyframe: key,
            data: data.into(),
        });
    }
    for (n, track) in sounds.iter().enumerate() {
        for i in 0..50_i64 {
            let tone = |s: i64| (((i * 4800 + s) as f32 * (0.03 + n as f32 * 0.02)).sin() * 9000.0) as i16;
            let pcm: Vec<u8> = (0..4800).flat_map(|s| [tone(s), tone(s)]).flat_map(i16::to_le_bytes).collect();
            all.push(EncodedPacket {
                track: *track,
                pts_100ns: i * 1_000_000,
                dts_100ns: i * 1_000_000,
                duration_100ns: 1_000_000,
                is_idr_keyframe: false,
                data: pcm.into(),
            });
        }
    }
    all
}

#[test]
#[ignore]
fn fingerprint() {
    let dir = TestDir::new("fingerprint");
    let mut clips: Vec<(String, PathBuf)> = Vec::new();
    let three = [PacketTrack::GameAudio, PacketTrack::AppAudio(0), PacketTrack::MicAudio];
    for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
        for (kind, end) in [(ContainerFormat::Mp4, "mp4"), (ContainerFormat::Mkv, "mkv")] {
            for (sounds, separate) in [(&three[..0], false), (&three[..1], false), (&three[..], false), (&three[..], true)] {
                let name = format!("{codec:?}-{end}-{}-{separate}", sounds.len());
                let file = dir.join(format!("{name}.{end}"));
                save_packets(&file, &packets(codec, sounds), crate::ring_buffer::StreamFormat {
                    width: 640,
                    height: 360,
                    fps: 30,
                    codec,
                }, kind, separate.then_some(&Default::default())).unwrap();
                println!("{name}: {}", number_of(&file));
                clips.push((name, file));
            }
        }
    }
    for (i, clip) in std::env::var("REWARP_TEST_CLIPS").unwrap_or_default().split(';').filter(|c| !c.is_empty()).enumerate() {
        clips.push((format!("clip {i}"), PathBuf::from(clip)));
    }

    let whole = ClipEditSpec { start_secs: 0.0, end_secs: 1000.0, ..Default::default() };
    let some = ClipEditSpec { start_secs: 1.3, end_secs: 4.2, ..Default::default() };
    let edits = [
        ("whole", whole.clone()),
        ("trim", some.clone()),
        ("start", ClipEditSpec { start_secs: 0.0, end_secs: 1.1, ..Default::default() }),
        ("cuts", ClipEditSpec { cut_ranges: &[(1.2, 2.4), (2.39, 3.1)], ..whole.clone() }),
        ("cut and trim", ClipEditSpec { cut_ranges: &[(2.0, 3.0)], ..some.clone() }),
        ("mute first", ClipEditSpec { muted_audio_tracks: &[0], ..some.clone() }),
        ("mute second", ClipEditSpec { muted_audio_tracks: &[1], ..whole.clone() }),
        ("mute all", ClipEditSpec { muted_audio_tracks: &[0, 1, 2], ..whole.clone() }),
        ("quiet part", ClipEditSpec { audio_mute_ranges: &[(0, 1.5, 2.5), (1, 3.5, 3.0)], ..whole.clone() }),
        ("volumes", ClipEditSpec {
            track_volumes: &[(0, 0.5), (2, 1.7)],
            cut_ranges: &[(1.0, 2.0)],
            ..whole.clone()
        }),
        ("silent volume", ClipEditSpec { track_volumes: &[(0, 0.0)], ..some.clone() }),
    ];
    for (name, clip) in &clips {
        println!("{name}: {:?}", probe_mp4_metadata(clip));
        println!("{name}: {:?} {:?}", super::probe_mp4_audio_track_names(clip), super::probe_mp4_keyframe_times(clip).iter().take(6).collect::<Vec<_>>());
        for (what, spec) in &edits {
            let to = dir.join("out.mp4");
            let _ = std::fs::remove_file(&to);
            match edit_mp4_with_segments(clip, &to, spec) {
                Ok((meta, kept)) => println!("{name} / {what}: {} {:.3} s {kept:?}", number_of(&to), meta.duration_secs),
                Err(e) => println!("{name} / {what}: {e}"),
            }
        }
    }
}
