//! What the tests share. No test here records, plays or opens anything.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use std::{env, fs};

use rewarp::config::{AppConfig, VideoCodec};
use rewarp::game_detector::DetectedGame;
use rewarp::remuxer::Mp4Metadata;
use rewarp::ring_buffer::{EncodedPacket, PacketTrack, StreamFormat};
use rewarp::win_ffi::qpc_now_100ns;

use super::core::{hold, Core, DaemonCore, TICKS_PER_SEC};

/// A folder of its own for each test, removed afterwards.
pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("rewarp-recorder-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A recorder state in a folder of its own.
pub(crate) struct TestCore {
    core: Core,
    dir: TestDir,
}

impl TestCore {
    pub(crate) fn new() -> Self {
        let dir = TestDir::new();
        Self { core: Arc::new(Mutex::new(DaemonCore::for_tests(dir.path()))), dir }
    }

    pub(crate) fn hold(&self) -> MutexGuard<'_, DaemonCore> {
        hold(&self.core)
    }

    pub(crate) fn arc(&self) -> Core {
        self.core.clone()
    }

    pub(crate) fn clips_folder(&self) -> PathBuf {
        self.dir.path().join("clips")
    }

    /// `secs` seconds of video that end now, two pictures a second.
    pub(crate) fn fill_buffer(&self, secs: i64) {
        self.fill_buffer_with(&[(format(1080), secs)]);
    }

    /// Stretches of video, one after the other, that end now.
    pub(crate) fn fill_buffer_with(&self, stretches: &[(StreamFormat, i64)]) {
        let c = self.hold();
        let mut sink = hold(&c.packet_sink);
        let total: i64 = stretches.iter().map(|(_, secs)| secs).sum();
        let mut time = qpc_now_100ns() - total * TICKS_PER_SEC;
        for &(format, secs) in stretches {
            sink.ring_buffer.begin_stream(format);
            for picture in video(time, secs) {
                sink.ring_buffer.push(picture);
            }
            time += secs * TICKS_PER_SEC;
            sink.format = Some(format);
        }
        sink.sync_stats();
    }

    /// One more second, from `start` on.
    pub(crate) fn push_second(&self, start: i64) {
        let c = self.hold();
        let mut sink = hold(&c.packet_sink);
        for picture in video(start, 1) {
            sink.ring_buffer.push(picture);
        }
    }

    pub(crate) fn add_clip(&self, title: &str, bytes: usize) -> i64 {
        let root = self.clips_folder();
        fs::create_dir_all(&root).unwrap();
        let file = root.join(format!("{title}.mp4"));
        fs::write(&file, vec![0; bytes]).unwrap();
        let meta = Mp4Metadata {
            duration_secs: 1.0,
            width: 1920,
            height: 1080,
            fps: 60,
            codec: "HEVC".into(),
            track_count: 1,
        };
        self.hold().library.register_clip(&file, &root, title, "Quake", &meta, 1).unwrap().id
    }

    pub(crate) fn events(&self) -> Vec<String> {
        self.hold().snapshot().recorder.events.into_iter().map(|e| e.message).collect()
    }

    pub(crate) fn wait_for_saves(&self) {
        let background = self.hold().background.clone();
        assert!(background.wait_idle(Duration::from_secs(20)));
    }

    /// The settings as they are on the disk.
    pub(crate) fn saved_settings(&self) -> AppConfig {
        AppConfig::load_from_dir(&self.dir.path().join("data"))
    }
}

impl Drop for TestCore {
    /// Settings still being written would bring the folder back.
    fn drop(&mut self) {
        let background = self.hold().background.clone();
        background.wait_idle(Duration::from_secs(20));
    }
}

pub(crate) fn game(hwnd: isize, name: &str) -> DetectedGame {
    DetectedGame { hwnd, exe_name: format!("{name}.exe"), display_name: name.into() }
}

pub(crate) fn format(height: u32) -> StreamFormat {
    StreamFormat { width: height * 16 / 9, height, fps: 60, codec: VideoCodec::H264 }
}

/// H.264 pictures, two a second and each on its own. Nothing decodes them.
pub(crate) fn video(from_100ns: i64, secs: i64) -> Vec<EncodedPacket> {
    const SETUP: [u8; 35] = [
        0, 0, 0, 1, 0x67, 0x42, 0xC0, 0x1E, 0xD9, 0x00, 0xA0, 0x2F, 0xF9, 0x70, 0x11, 0x00, 0x00,
        0x03, 0x00, 0x01, 0x00, 0x00, 0x03, 0x00, 0x3C, 0x0F, 0x16, 0, 0, 0, 1, 0x68, 0xCB, 0x83,
        0xCB,
    ];
    const PICTURE: [u8; 9] = [0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xA0];
    let picture = |n: i64| {
        let time = from_100ns + n * TICKS_PER_SEC / 2;
        EncodedPacket {
            track: PacketTrack::Video,
            pts_100ns: time,
            dts_100ns: time,
            duration_100ns: TICKS_PER_SEC / 2,
            is_idr_keyframe: true,
            data: [&SETUP[..], &PICTURE[..]].concat().into(),
        }
    };
    (0..secs * 2).map(picture).collect()
}

/// Recording and saving use flags of the whole program, so tests of them take
/// turns.
pub(crate) fn one_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    hold(&TURN)
}
