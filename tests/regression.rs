use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use rewarp::config::{normalize_loaded_config, AppConfig, ClipLength, ContainerFormat, VideoCodec};
use rewarp::library::{import_external_clips, ClipLibrary};
use rewarp::remuxer::{
    edit_mp4_lossless, is_mix_track_name, mux_packets_to_file, mux_packets_to_mp4,
    probe_mp4_audio_track_names, probe_mp4_metadata, ClipEditSpec, Mp4Metadata, MIX_TRACK_NAME,
};
use rewarp::ring_buffer::{CompressedRingBuffer, EncodedPacket, PacketTrack};

#[path = "../src/test_dir.rs"]
mod test_dir;
use test_dir::TestDir;

fn make_h264_packet(frame_idx: usize, is_idr: bool, pts_100ns: i64, dur_100ns: i64) -> EncodedPacket {
    let mut data = if is_idr {
        vec![
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E, 0x9A, 0x74, 0x05, 0x01, 0xE8, 0x80,
            0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80,
            0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xA0,
        ]
    } else {
        vec![0, 0, 0, 1, 0x41, 0x9A]
    };
    data.extend_from_slice(&(frame_idx as u32).to_be_bytes());
    EncodedPacket {
        track: PacketTrack::Video,
        pts_100ns,
        dts_100ns: pts_100ns,
        duration_100ns: dur_100ns,
        is_idr_keyframe: is_idr,
        data: data.into(),
    }
}

fn build_two_second_fixture(dir: &std::path::Path) -> PathBuf {
    let fps = 30_u32;
    let frame_dur = 10_000_000_i64 / fps as i64;
    let mut packets = Vec::with_capacity(60);
    for i in 0..60_usize {
        let is_idr = i % 15 == 0;
        let pts = (i as i64) * frame_dur;
        packets.push(make_h264_packet(i, is_idr, pts, frame_dur));
    }
    let src_path = dir.join("fixture_2s.mp4");
    mux_packets_to_mp4(&src_path, &packets, 640, 360, fps, VideoCodec::H264, false)
        .expect("mux 2s fixture");
    src_path
}

#[test]
fn remuxer_trim_byte_identical_and_gop_boundaries() {
    let dir = TestDir::new("remux");
    let src = build_two_second_fixture(&dir);

    let out_a = dir.join("trim_a.mp4");
    let out_b = dir.join("trim_b.mp4");
    let spec_fixed = ClipEditSpec {
        start_secs: 0.5,
        end_secs: 1.5,
        ..Default::default()
    };
    edit_mp4_lossless(&src, &out_a, &spec_fixed).expect("trim a");
    edit_mp4_lossless(&src, &out_b, &spec_fixed).expect("trim b");
    assert_eq!(
        fs::read(&out_a).expect("read out_a"),
        fs::read(&out_b).expect("read out_b")
    );

    let out_mid_gop = dir.join("trim_mid_gop.mp4");
    let meta_mid = edit_mp4_lossless(
        &src,
        &out_mid_gop,
        &ClipEditSpec {
            start_secs: 0.7,
            end_secs: 1.4,
            ..Default::default()
        },
    )
    .expect("mid-GOP trim");
    assert!(meta_mid.duration_secs >= 0.9, "mid-GOP start should snap back to 0.5s IDR");

    let out_past_end = dir.join("trim_past_end.mp4");
    let meta_past = edit_mp4_lossless(
        &src,
        &out_past_end,
        &ClipEditSpec {
            start_secs: 1.0,
            end_secs: 3.0,
            ..Default::default()
        },
    )
    .expect("past-last-keyframe trim");
    assert!(meta_past.duration_secs >= 0.95);
    let probed = probe_mp4_metadata(&out_past_end).expect("probe past-end output");
    assert_eq!(probed.width, 640);
    assert_eq!(probed.height, 360);

    let out_cancel = dir.join("trim_cancel.mp4");
    let cancel = AtomicBool::new(true);
    let res = edit_mp4_lossless(
        &src,
        &out_cancel,
        &ClipEditSpec {
            start_secs: 0.0,
            end_secs: 2.0,
            cancel: Some(&cancel),
            ..Default::default()
        },
    );
    assert!(res.is_err());
    assert!(!out_cancel.exists());
    let leftovers: Vec<_> = fs::read_dir(&*dir)
        .expect("read dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("trim_cancel"))
        .collect();
    assert!(leftovers.is_empty(), "cancel must leave no partial file");
}

#[test]
fn ring_buffer_nearest_idr_and_eviction() {
    let mut ring = CompressedRingBuffer::new(10, 64 * 1024);
    for sec in 0..10_i64 {
        for sub in 0..2_i64 {
            let pts = (sec * 10_000_000) + (sub * 5_000_000);
            let is_idr = sub == 0;
            ring.push(make_h264_packet((sec * 2 + sub) as usize, is_idr, pts, 5_000_000));
        }
    }
    let mut parts = ring.footage().parts(3);
    assert_eq!(parts.len(), 1);
    let part = parts.remove(0);
    let secs = part.secs();
    let snap = part.packets;
    assert!(!snap.is_empty());
    assert!(snap[0].is_idr_keyframe, "snapshot must start on IDR");
    assert!((3.0..=4.0).contains(&secs), "{secs}");

    let mut tight = CompressedRingBuffer::new(30, 120);
    for i in 0..20_usize {
        let mut pkt = make_h264_packet(i, i % 2 == 0, (i as i64) * 1_000_000, 1_000_000);
        pkt.data = vec![i as u8; 40].into();
        tight.push(pkt);
    }
    assert!(tight.total_bytes() <= 120);
    let kept = tight.footage().parts(30).remove(0).packets;
    assert_eq!(kept.last().unwrap().data.read().unwrap()[0], 19, "newest packet must never be dropped");
}

#[test]
fn config_normalize_and_corrupt_toml_backup() {
    let cfg = AppConfig {
        max_storage_gb: 2,
        clip_post_buffer_secs: 7,
        voice_audio_volume: 250,
        music_audio_volume: 999,
        clip_length: ClipLength::Sec30,
        ..Default::default()
    };
    let norm = normalize_loaded_config(cfg);
    assert_eq!(norm.max_storage_gb, 10);
    assert_eq!(norm.clip_post_buffer_secs, 0);
    assert_eq!(norm.voice_audio_volume, 100);
    assert_eq!(norm.music_audio_volume, 100);
    assert!(norm.ring_buffer_budget_bytes() > 0);

    assert_eq!(AppConfig::default().max_storage_gb, 50);

    let dir = TestDir::new("corrupt_cfg");
    fs::write(dir.join("config.toml"), "not = [valid toml").expect("write corrupt toml");
    let loaded = AppConfig::load_from_dir(&dir);
    assert_eq!(loaded.max_storage_gb, AppConfig::default().max_storage_gb);
    assert!(AppConfig::take_last_load_warning().is_some());
    let has_bad = fs::read_dir(&*dir)
        .expect("read dir")
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().starts_with("config.toml.bad."));
    assert!(has_bad, "corrupt TOML must produce config.toml.bad.* backup");
}

#[test]
fn export_preset_config_roundtrips_through_toml() {
    let dir = TestDir::new("export_cfg");
    let cfg = AppConfig {
        compress_mb: 50,
        clips_folder: dir.join("clips").to_string_lossy().into_owned(),
        ..Default::default()
    };
    cfg.save_to_dir(&dir).expect("save config");
    let loaded = AppConfig::load_from_dir(&dir);
    assert_eq!(loaded.compress_mb, 50);
}

#[test]
fn library_unmounted_drive_breaker_negative_dims_and_quota_exclusion() {
    let dir = TestDir::new("lib_safety");
    let clips_root = dir.join("clips");
    fs::create_dir_all(&clips_root).expect("create clips root");
    let lib = ClipLibrary::open(&dir.join("clips.db")).expect("open db");

    let mut ids = Vec::new();
    for i in 0..6_usize {
        let p = clips_root.join(format!("clip_{i}.mp4"));
        fs::write(&p, vec![i as u8; 1024]).expect("write dummy clip");
        let rec = lib
            .register_clip(&p, &clips_root, &format!("Clip {i}"), "TestGame", &Mp4Metadata { duration_secs: 1.0, width: 1280, height: 720, fps: 60, codec: "H264".into(), track_count: 1 }, 100 + i as i64)
            .expect("register clip");
        ids.push(rec.id);
        let _ = fs::remove_file(&p);
    }
    let breaker = lib.sync_folder(&clips_root);
    assert!(breaker.is_err(), ">20% missing rows must trip circuit breaker");
    assert_eq!(lib.list_active_clips().expect("list").len(), 6);

    let unmounted = dir.join("missing_drive_root");
    let unmounted_res = lib.sync_folder(&unmounted);
    assert!(unmounted_res.is_err());
    assert!(!unmounted.exists(), "sync_folder must not create missing root");

    let neg_path = clips_root.join("neg.mp4");
    fs::write(&neg_path, b"dummy").expect("write neg");
    lib.register_clip(&neg_path, &clips_root, "Neg", "TestGame", &Mp4Metadata { duration_secs: 1.0, width: u32::MAX, height: 0, fps: 0, codec: "UNKNOWN".into(), track_count: 1 }, 200)
        .expect("register neg");
    let loaded = lib.list_active_clips().expect("list").into_iter().find(|c| c.title == "Neg").expect("find neg");
    assert_eq!(loaded.width, 0);
    assert_eq!(loaded.resolution_badge(), "unknown");

    let keep_id = ids[0];
    let _ = lib.enforce_quota(&clips_root, 1, true, Some(keep_id));
    assert!(lib.list_active_clips().expect("list").iter().any(|c| c.id == keep_id));

    let mut prev_missing = std::collections::HashSet::new();
    let first_pass = lib
        .prune_missing(&clips_root, Some(&mut prev_missing))
        .map_or(0, |found| found.0);
    assert_eq!(first_pass, 0);
}

#[test]
fn long_path_over_260_and_worker_catch_unwind() {
    let base = TestDir::new("longpath");
    let mut deep = base.to_path_buf();
    for i in 0..10 {
        deep = deep.join(format!("very_long_subdirectory_segment_{i:02}_padding"));
    }
    assert!(deep.to_string_lossy().len() > 280);
    let out = deep.join("deep_clip.mp4");
    let pkt = make_h264_packet(0, true, 0, 333_333);
    let pkt2 = make_h264_packet(1, false, 333_333, 333_333);
    mux_packets_to_file(&out, &[pkt, pkt2], 640, 360, 30, VideoCodec::H264, ContainerFormat::Mp4, false)
        .expect("mux to >280 char path");
    let v_out = rewarp::win_ffi::verbatim_path(&out);
    assert!(v_out.exists());

    let caught = std::panic::catch_unwind(|| {
        panic!("deliberate worker panic");
    });
    assert!(caught.is_err(), "panic=unwind must allow catch_unwind to catch");

    let _ = fs::remove_dir_all(rewarp::win_ffi::verbatim_path(&base));
}

fn inspect_audio_tkhd_flags_and_groups(mp4_bytes: &[u8]) -> Vec<(String, u8, u16)> {
    fn iter_boxes(buf: &[u8]) -> Vec<([u8; 4], &[u8])> {
        let mut out = Vec::new();
        let mut off = 0_usize;
        while off + 8 <= buf.len() {
            let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
            let tag = [buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]];
            if size32 < 8 || off + size32 > buf.len() {
                break;
            }
            out.push((tag, &buf[off + 8..off + size32]));
            off += size32;
        }
        out
    }
    let Some((_, moov)) = iter_boxes(mp4_bytes).into_iter().find(|(t, _)| t == b"moov") else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for (tag, trak) in iter_boxes(moov) {
        if tag != *b"trak" {
            continue;
        }
        let mut flags_byte = 0_u8;
        let mut alt_group = 0_u16;
        let mut is_audio = false;
        let mut handler_name = String::new();
        for (tt, tb) in iter_boxes(trak) {
            if tt == *b"tkhd" && tb.len() >= 36 {
                flags_byte = tb[3];
                alt_group = u16::from_be_bytes([tb[34], tb[35]]);
            } else if tt == *b"mdia" {
                for (mt, mb) in iter_boxes(tb) {
                    if mt == *b"hdlr" && mb.len() >= 24 {
                        is_audio = &mb[8..12] == b"soun";
                        let raw = &mb[24..];
                        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                        handler_name = String::from_utf8_lossy(&raw[..end]).into_owned();
                    }
                }
            }
        }
        if is_audio {
            result.push((handler_name, flags_byte, alt_group));
        }
    }
    result
}

#[test]
fn multitrack_mix_name_and_trim_keeps_stems_disabled() {
    assert!(is_mix_track_name("Master Mix"));
    assert!(is_mix_track_name(MIX_TRACK_NAME));
    assert!(is_mix_track_name("rewarp mix"));
    assert!(!is_mix_track_name("Game Audio"));

    let dir = TestDir::new("multitrack");
    let fps = 30_u32;
    let frame_dur = 10_000_000_i64 / fps as i64;
    let mut packets = Vec::new();
    for i in 0..60_usize {
        packets.push(make_h264_packet(i, i % 15 == 0, (i as i64) * frame_dur, frame_dur));
    }
    let pcm_1s = vec![0_u8; 48_000 * 4];
    for sec in 0..2_i64 {
        packets.push(EncodedPacket {
            track: PacketTrack::GameAudio,
            pts_100ns: sec * 10_000_000,
            dts_100ns: sec * 10_000_000,
            duration_100ns: 10_000_000,
            is_idr_keyframe: false,
            data: pcm_1s.clone().into(),
        });
        packets.push(EncodedPacket {
            track: PacketTrack::MicAudio,
            pts_100ns: sec * 10_000_000,
            dts_100ns: sec * 10_000_000,
            duration_100ns: 10_000_000,
            is_idr_keyframe: false,
            data: pcm_1s.clone().into(),
        });
    }

    let single_path = dir.join("single.mp4");
    mux_packets_to_mp4(&single_path, &packets, 640, 360, fps, VideoCodec::H264, false)
        .expect("mux single");
    assert_eq!(probe_mp4_audio_track_names(&single_path), vec!["Rewarp Mix"]);
    let single_trimmed = dir.join("single_trim.mp4");
    edit_mp4_lossless(
        &single_path,
        &single_trimmed,
        &ClipEditSpec {
            start_secs: 0.0,
            end_secs: 1.5,
            ..Default::default()
        },
    )
    .expect("trim single");
    let single_info = inspect_audio_tkhd_flags_and_groups(&fs::read(&single_trimmed).unwrap());
    assert_eq!(single_info.len(), 1);
    assert_eq!(single_info[0].1 & 0x01, 0x01);

    let multi_path = dir.join("multi.mp4");
    mux_packets_to_mp4(&multi_path, &packets, 640, 360, fps, VideoCodec::H264, true)
        .expect("mux multi");
    let multi_trimmed = dir.join("multi_trim.mp4");
    edit_mp4_lossless(
        &multi_path,
        &multi_trimmed,
        &ClipEditSpec {
            start_secs: 0.0,
            end_secs: 1.5,
            ..Default::default()
        },
    )
    .expect("trim multi");
    let multi_info = inspect_audio_tkhd_flags_and_groups(&fs::read(&multi_trimmed).unwrap());
    assert!(multi_info.len() >= 2);
    assert!(is_mix_track_name(&multi_info[0].0));
    assert_eq!(multi_info[0].1 & 0x01, 0x01);
    assert_eq!(multi_info[0].2, 0);
    for stem in &multi_info[1..] {
        assert_eq!(stem.1 & 0x01, 0x00, "stem {} must stay disabled", stem.0);
        assert_eq!(stem.2, 1, "stem {} must stay in alternate_group=1", stem.0);
    }
}

/// GitHub issue #10: recorders reuse file names, so a name and a size say
/// nothing; only the same contents make a duplicate.
#[test]
fn import_compares_contents_not_names() {
    let dir = TestDir::new("import_same_name");
    let (a, b, root) = (dir.join("a"), dir.join("b"), dir.join("clips"));
    for d in [&a, &b] {
        fs::create_dir_all(d).unwrap();
    }
    let mut data = vec![7_u8; 700_000];
    fs::write(a.join("Replay 1.mkv"), &data).unwrap();
    // Same name, same size, one byte different near the end.
    data[699_000] = 8;
    fs::write(b.join("Replay 1.mkv"), &data).unwrap();
    assert_eq!(import_external_clips(&[a.clone(), b.clone()], &root, false).unwrap(), (2, 0));
    // The same two again: both are here.
    assert_eq!(import_external_clips(&[a, b], &root, false).unwrap(), (0, 2));
}

/// Rewarp writes its info into a clip; that must not make it look new.
#[test]
fn import_knows_a_clip_that_was_tagged() {
    let dir = TestDir::new("import_tagged");
    let (src, root) = (dir.join("src"), dir.join("clips"));
    fs::create_dir_all(&src).unwrap();
    build_two_second_fixture(&src);
    assert_eq!(import_external_clips(std::slice::from_ref(&src), &root, false).unwrap(), (1, 0));
    let here = root.join("src").join("fixture_2s.mp4");
    let tag = rewarp::clip_tag::ClipTag { game: "Game".into(), title: "Ace".into(), ..Default::default() };
    rewarp::clip_tag::write(&here, &tag).expect("tag");
    fs::rename(&here, root.join("src").join("Ace.mp4")).unwrap();
    assert_eq!(import_external_clips(&[src], &root, false).unwrap(), (0, 1));
}

/// Settings survive a damaged config.toml: the second copy is used.
#[test]
fn damaged_toml_falls_back_to_the_json_copy() {
    let dir = TestDir::new("cfg_second_copy");
    let cfg = AppConfig {
        start_with_windows: true,
        clips_folder: dir.join("clips").to_string_lossy().into_owned(),
        ..Default::default()
    };
    cfg.save_to_dir(&dir).expect("save config");
    fs::write(dir.join("config.toml"), "start_with_win").unwrap();
    assert!(AppConfig::load_from_dir(&dir).start_with_windows);
}

/// The spare settings copy is hidden and can still be replaced.
#[test]
fn hidden_json_copy_is_saved_again() {
    use std::os::windows::fs::MetadataExt;
    let dir = TestDir::new("cfg_hidden_copy");
    let mut cfg = AppConfig { clips_folder: dir.join("clips").to_string_lossy().into_owned(), ..Default::default() };
    cfg.save_to_dir(&dir).expect("save config");
    cfg.start_with_windows = !cfg.start_with_windows;
    cfg.save_to_dir(&dir).expect("save config again");
    let hidden = fs::metadata(dir.join("config.json")).unwrap().file_attributes() & 0x2 != 0;
    assert!(hidden);
    fs::write(dir.join("config.toml"), "start_with_win").unwrap();
    assert_eq!(AppConfig::load_from_dir(&dir).start_with_windows, cfg.start_with_windows);
}
