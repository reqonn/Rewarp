use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::config::{ContainerFormat, VideoCodec};
use crate::ring_buffer::{build_parts, useful_parts, EncodedPacket, FootagePart, PacketData, PacketTrack, StreamFormat};

/// What is needed to turn a spool back into a video if Rewarp or the PC
/// crashes mid-recording. Written next to the spool when recording starts.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpoolMeta {
    pub target: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
    pub container: ContainerFormat,
    pub separate_audio: bool,
    pub started_unix: i64,
    /// Parts that are in the library already; saving was interrupted after them.
    #[serde(default)]
    pub parts_saved: usize,
}

impl SpoolMeta {
    pub fn format(&self) -> StreamFormat {
        StreamFormat { width: self.width, height: self.height, fps: self.fps, codec: self.codec }
    }
}

/// `.recording_X.spool` -> `.recording_X.json`.
pub fn spool_meta_path(spool: &Path) -> PathBuf {
    spool.with_extension("json")
}

pub fn read_spool_meta(spool: &Path) -> Option<SpoolMeta> {
    let text = fs::read_to_string(spool_meta_path(spool)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn update_spool_meta(spool: &Path, meta: &SpoolMeta) {
    if let Ok(json) = serde_json::to_string(meta) {
        let _ = fs::write(spool_meta_path(spool), json);
    }
}

/// Removes a spool and its details file.
pub fn remove_spool(spool: &Path) {
    let _ = fs::remove_file(spool);
    let _ = fs::remove_file(spool_meta_path(spool));
}

/// Where a recording is written until it is finished: a hidden folder inside
/// the clips folder, so it is on the same drive but out of sight.
pub fn spool_dir(clips_root: &Path) -> PathBuf {
    let dir = crate::backup::backup_dir(clips_root).with_file_name("recording");
    if fs::create_dir_all(&dir).is_ok() {
        if let Some(hidden) = dir.parent() {
            crate::win_ffi::hide_path(hidden);
        }
    }
    dir
}

/// Spools left by a recording that never finished. Older versions wrote
/// them straight into the clips folder.
pub fn leftover_spools(clips_root: &Path) -> Vec<PathBuf> {
    let in_dir = |dir: &Path| {
        let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.starts_with(".recording_") && n.ends_with(".spool"))
            })
            .collect::<Vec<_>>()
    };
    let mut found = in_dir(clips_root);
    found.extend(in_dir(&spool_dir(clips_root)));
    found
}

/// While recording, data is pushed to the disk this often, so a power cut or
/// PC crash loses at most this much.
const SPOOL_SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

const SPOOL_CHANNEL_CAPACITY: usize = 512;
const MAX_SPOOL_PACKET_BYTES: usize = 64 * 1024 * 1024;
/// Marks a format change in the spool: no packet, but what follows in it.
const FORMAT_RECORD: u8 = 5;
/// A recording is stopped while this much more than the finished file needs is
/// still free, so it can always be saved.
const SPARE_BYTES: u64 = 1024 * 1024 * 1024;

enum SpoolItem {
    Packet(EncodedPacket),
    Format(StreamFormat),
}

pub struct RecordingSpooler {
    spool_path: PathBuf,
    tx: Option<SyncSender<SpoolItem>>,
    writer_handle: Option<JoinHandle<Result<u64, String>>>,
    dropped_packets: Arc<AtomicU64>,
    /// A packet was lost: skip video up to the next keyframe, or it would be
    /// garbage.
    wait_for_key: AtomicBool,
    trouble: Arc<Mutex<Option<&'static str>>>,
}

impl RecordingSpooler {
    pub fn start(spool_path: PathBuf, meta: &SpoolMeta) -> Result<Self, String> {
        if let Some(parent) = spool_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
        }
        update_spool_meta(&spool_path, meta);
        let file =
            File::create(&spool_path).map_err(|e| format!("create spool file failed: {e}"))?;
        let (tx, rx) = mpsc::sync_channel::<SpoolItem>(SPOOL_CHANNEL_CAPACITY);
        let trouble = Arc::new(Mutex::new(None));
        let note = trouble.clone();
        let dir = spool_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let writer_handle = thread::spawn(move || {
            let res = write_spool(file, &rx, &dir, &note);
            if res.is_err() {
                set_trouble(&note, "the disk could not be written");
            }
            res
        });

        Ok(Self {
            spool_path,
            tx: Some(tx),
            writer_handle: Some(writer_handle),
            dropped_packets: Arc::new(AtomicU64::new(0)),
            wait_for_key: AtomicBool::new(false),
            trouble,
        })
    }

    /// Why this recording has to be stopped now, if it does: what is recorded
    /// so far can still be saved.
    pub fn trouble(&self) -> Option<&'static str> {
        self.trouble.lock().ok().and_then(|t| *t)
    }

    /// The video that follows has this format.
    pub fn begin_stream(&self, format: StreamFormat) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(SpoolItem::Format(format));
        }
    }

    pub fn push(&self, pkt: EncodedPacket) {
        let Some(tx) = &self.tx else { return };
        let is_video = pkt.track == PacketTrack::Video;
        if is_video && self.wait_for_key.load(Ordering::Relaxed) {
            if !pkt.is_idr_keyframe {
                return;
            }
            self.wait_for_key.store(false, Ordering::Relaxed);
        }
        if let Err(TrySendError::Full(_)) = tx.try_send(SpoolItem::Packet(pkt)) {
            if is_video {
                self.wait_for_key.store(true, Ordering::Relaxed);
            }
            let prev = self.dropped_packets.fetch_add(1, Ordering::Relaxed);
            if prev == 0 || prev.is_multiple_of(60) {
                crate::log::warn(
                    "recorder",
                    &format!("recording spool full; dropped {} packet(s)", prev + 1),
                );
            }
        }
    }

    /// Ends the recording and returns its file, to be read with
    /// [`read_spool_parts`]. The file stays until the clip is saved: remove it
    /// with [`remove_spool`] then, and not before.
    pub fn finish(mut self) -> PathBuf {
        self.close();
        let dropped = self.dropped_packets.load(Ordering::Relaxed);
        if dropped > 0 {
            crate::log::warn(
                "recorder",
                &format!("recording spool dropped {dropped} packet(s) under disk backpressure"),
            );
        }
        self.spool_path.clone()
    }

    fn close(&mut self) {
        drop(self.tx.take());
        match self.writer_handle.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => crate::log::warn("recorder", &format!("spool writer error (recovering): {e}")),
            Some(Err(_)) => crate::log::error("recorder", "spool writer thread panicked (recovering)"),
            _ => {}
        }
    }
}

impl Drop for RecordingSpooler {
    fn drop(&mut self) {
        // Not finished normally (daemon shutting down mid-recording): flush and
        // keep the spool, so the next start recovers it as a clip.
        self.close();
    }
}

fn set_trouble(slot: &Mutex<Option<&'static str>>, why: &'static str) {
    if let Ok(mut t) = slot.lock() {
        t.get_or_insert(why);
    }
}

/// Writes everything that comes in, from the first keyframe on. Returns the
/// number of packets.
fn write_spool(
    file: File,
    rx: &mpsc::Receiver<SpoolItem>,
    dir: &Path,
    trouble: &Mutex<Option<&'static str>>,
) -> Result<u64, String> {
    let mut w = BufWriter::with_capacity(256 * 1024, file);
    let mut seen_idr = false;
    let mut pre_idr_audio: VecDeque<EncodedPacket> = VecDeque::with_capacity(64);
    let (mut count, mut bytes) = (0_u64, 0_u64);
    let mut last_sync = std::time::Instant::now();
    while let Ok(item) = rx.recv() {
        if last_sync.elapsed() >= SPOOL_SYNC_EVERY {
            last_sync = std::time::Instant::now();
            if w.flush().is_ok() {
                let _ = w.get_ref().sync_data();
            }
            // Saving writes the recording a second time.
            if crate::library::free_disk_space_bytes(dir).is_some_and(|free| free < bytes + SPARE_BYTES) {
                set_trouble(trouble, "the disk is almost full");
            }
        }
        let pkt = match item {
            SpoolItem::Format(f) => {
                let json = serde_json::to_vec(&f).map_err(|e| e.to_string())?;
                write_record(&mut w, FORMAT_RECORD, [0; 3], false, &json)?;
                continue;
            }
            SpoolItem::Packet(p) => p,
        };
        if !seen_idr {
            if pkt.track != PacketTrack::Video {
                if pre_idr_audio.len() >= 64 {
                    pre_idr_audio.pop_front();
                }
                pre_idr_audio.push_back(pkt);
                continue;
            }
            if !pkt.is_idr_keyframe {
                continue;
            }
            seen_idr = true;
            for ap in pre_idr_audio.drain(..).filter(|a| a.pts_100ns >= pkt.pts_100ns) {
                write_packet(&mut w, &ap)?;
                count += 1;
            }
        }
        bytes += pkt.data.len() as u64 + 30;
        write_packet(&mut w, &pkt)?;
        count += 1;
    }
    w.flush().map_err(|e| format!("flush spool failed: {e}"))?;
    let _ = w.get_ref().sync_data();
    Ok(count)
}

fn write_packet(w: &mut BufWriter<File>, pkt: &EncodedPacket) -> Result<(), String> {
    let track_byte: u8 = match pkt.track {
        PacketTrack::Video => 0,
        PacketTrack::GameAudio => 1,
        PacketTrack::MicAudio => 2,
        PacketTrack::VoiceAudio => 3,
        PacketTrack::MusicAudio => 4,
    };
    let times = [pkt.pts_100ns, pkt.dts_100ns, pkt.duration_100ns];
    write_record(w, track_byte, times, pkt.is_idr_keyframe, &pkt.data.read()?)
}

fn write_record(w: &mut BufWriter<File>, kind: u8, times: [i64; 3], key: bool, data: &[u8]) -> Result<(), String> {
    let len_u32 = u32::try_from(data.len()).map_err(|_| "Packet too large".to_owned())?;
    let mut hdr = [0_u8; 30];
    hdr[0] = kind;
    hdr[1..9].copy_from_slice(&times[0].to_le_bytes());
    hdr[9..17].copy_from_slice(&times[1].to_le_bytes());
    hdr[17..25].copy_from_slice(&times[2].to_le_bytes());
    hdr[25] = u8::from(key);
    hdr[26..30].copy_from_slice(&len_u32.to_le_bytes());
    w.write_all(&hdr)
        .and_then(|_| w.write_all(data))
        .map_err(|e| format!("write spool packet failed: {e}"))
}


/// A recording's video, in stretches of one format, and everything else in it.
type SpoolContents = (Vec<(StreamFormat, Vec<EncodedPacket>)>, Vec<EncodedPacket>);

/// Reads what is in a spool; the packets' bytes stay in the file until they
/// are needed. Keeps every whole packet when the end is cut off.
fn read_spool(path: &Path, first_format: StreamFormat) -> Result<SpoolContents, String> {
    let file = Arc::new(File::open(path).map_err(|e| format!("open spool failed: {e}"))?);
    let file_len = file.metadata().map_err(|e| format!("stat spool failed: {e}"))?.len();
    // A handle of its own: reading a packet through `file` moves that handle's
    // position on Windows, and what follows here would be garbage.
    let own = File::open(path).map_err(|e| format!("open spool failed: {e}"))?;
    let mut r = BufReader::with_capacity(64 * 1024, own);
    let mut runs: Vec<(StreamFormat, Vec<EncodedPacket>)> = vec![(first_format, Vec::new())];
    let mut audio = Vec::new();
    let mut hdr = [0_u8; 30];
    let mut pos = 0_u64;
    loop {
        match r.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("read spool header failed: {e}")),
        }
        pos += 30;
        let num = |at: usize| i64::from_le_bytes(std::array::from_fn(|i| hdr[at + i]));
        let len = u32::from_le_bytes([hdr[26], hdr[27], hdr[28], hdr[29]]);
        // Past the end: cut off. Zeroes: the file grew, but the data never
        // reached the disk before the power went.
        if len as usize > MAX_SPOOL_PACKET_BYTES || pos + u64::from(len) > file_len || (len == 0 && num(17) == 0) {
            crate::log::warn("recorder", &format!("spool ends early at offset {pos}; keeping what is before it"));
            break;
        }
        let track = match hdr[0] {
            0 => Some(PacketTrack::Video),
            1 => Some(PacketTrack::GameAudio),
            2 => Some(PacketTrack::MicAudio),
            3 => Some(PacketTrack::VoiceAudio),
            4 => Some(PacketTrack::MusicAudio),
            _ => None,
        };
        if let Some(track) = track {
            let packet = EncodedPacket {
                track,
                pts_100ns: num(1),
                dts_100ns: num(9),
                duration_100ns: num(17),
                is_idr_keyframe: hdr[25] != 0,
                data: PacketData::File { file: file.clone(), offset: pos, len },
            };
            if track != PacketTrack::Video {
                audio.push(packet);
            } else if let Some(run) = runs.last_mut() {
                run.1.push(packet);
            }
        } else if hdr[0] == FORMAT_RECORD && len < 1024 {
            let data = PacketData::File { file: file.clone(), offset: pos, len };
            if let Some(f) = data.read().ok().and_then(|d| serde_json::from_slice(&d).ok()) {
                runs.push((f, Vec::new()));
            }
        } else {
            crate::log::warn("recorder", &format!("unknown record in the spool at offset {pos}; skipped"));
        }
        r.seek_relative(i64::from(len)).map_err(|e| format!("read spool failed: {e}"))?;
        pos += u64::from(len);
    }
    Ok((runs, audio))
}

/// The clips a recording gives, oldest first: one, or several when its format
/// changed on the way. Their bytes are read from the spool as they are needed.
pub fn read_spool_parts(path: &Path, meta: &SpoolMeta) -> Result<Vec<FootagePart>, String> {
    let (runs, audio) = read_spool(path, meta.format())?;
    let mut parts = build_parts(runs, audio, |_| i64::MIN);
    // Every part counts here: somebody recorded this on purpose.
    if parts.iter().any(|p| p.secs() >= MIN_RECORDING_SECS) {
        parts.retain(|p| p.secs() >= MIN_RECORDING_SECS);
    } else {
        parts = useful_parts(parts);
    }
    Ok(parts)
}

/// Manual recordings shorter than this are discarded instead of saved.
pub const MIN_RECORDING_SECS: f64 = 1.0;

/// Message shown when a manual recording is discarded by
/// [`check_recording_packets`].
pub const RECORDING_TOO_SHORT_MSG: &str = "Recording too short, not saved";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingCheck {
    Ok,
    /// No complete video keyframe, so the file would not decode.
    NoKeyframe,
    /// Video spans less than [`MIN_RECORDING_SECS`].
    TooShort,
}

/// Decides whether spooled recording packets make a playable clip: there must
/// be a video keyframe, and the video from that keyframe on must span at
/// least [`MIN_RECORDING_SECS`].
pub fn check_recording_packets(packets: &[EncodedPacket]) -> RecordingCheck {
    let mut video = packets.iter().filter(|p| p.track == PacketTrack::Video);
    let Some(first_key) = video
        .by_ref()
        .find(|p| p.is_idr_keyframe && !p.data.is_empty())
    else {
        return RecordingCheck::NoKeyframe;
    };
    let start = first_key.pts_100ns;
    let mut end = start + first_key.duration_100ns.max(0);
    for p in video {
        end = end.max(p.pts_100ns + p.duration_100ns.max(0));
    }
    let span_secs = (end - start) as f64 / 10_000_000.0;
    if span_secs + 1e-6 < MIN_RECORDING_SECS {
        RecordingCheck::TooShort
    } else {
        RecordingCheck::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(track: PacketTrack, pts_ms: i64, key: bool) -> EncodedPacket {
        EncodedPacket {
            track,
            pts_100ns: pts_ms * 10_000,
            dts_100ns: pts_ms * 10_000,
            duration_100ns: 166_666,
            is_idr_keyframe: key,
            data: vec![0_u8, 0, 0, 1, 0x65].into(),
        }
    }

    fn video_run(start_ms: i64, frames: i64, key_at: Option<i64>) -> Vec<EncodedPacket> {
        (0..frames)
            .map(|i| pkt(PacketTrack::Video, start_ms + i * 16, key_at == Some(i)))
            .collect()
    }

    #[test]
    fn no_packets_has_no_keyframe() {
        assert_eq!(check_recording_packets(&[]), RecordingCheck::NoKeyframe);
    }

    #[test]
    fn audio_only_has_no_keyframe() {
        let pkts = vec![pkt(PacketTrack::GameAudio, 0, false); 100];
        assert_eq!(check_recording_packets(&pkts), RecordingCheck::NoKeyframe);
    }

    #[test]
    fn video_without_idr_has_no_keyframe() {
        let pkts = video_run(0, 120, None);
        assert_eq!(check_recording_packets(&pkts), RecordingCheck::NoKeyframe);
    }

    #[test]
    fn short_recording_is_rejected() {
        // ~0.5 s of 60 fps video.
        let pkts = video_run(0, 30, Some(0));
        assert_eq!(check_recording_packets(&pkts), RecordingCheck::TooShort);
    }

    #[test]
    fn span_counts_from_first_keyframe() {
        // 2 s of video, but the keyframe only arrives 1.6 s in.
        let pkts = video_run(0, 125, Some(100));
        assert_eq!(check_recording_packets(&pkts), RecordingCheck::TooShort);
    }

    #[test]
    fn spools_hide_but_old_ones_are_still_found() {
        let root = std::env::temp_dir().join(format!("rewarp_spool_dir_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let hidden = spool_dir(&root);
        assert_eq!(hidden, root.join(".rewarp").join("recording"));
        fs::write(hidden.join(".recording_5_0.spool"), b"").unwrap();
        fs::write(root.join(".recording_4_0.spool"), b"").unwrap();
        fs::write(root.join("clip.mp4"), b"").unwrap();
        let mut found = leftover_spools(&root);
        found.sort();
        assert_eq!(found, vec![root.join(".recording_4_0.spool"), hidden.join(".recording_5_0.spool")]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unfinished_recording_survives_for_recovery() {
        let dir = std::env::temp_dir().join(format!("rewarp_spool_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let spool = dir.join(".recording_1_0.spool");
        let meta = SpoolMeta {
            target: "Valorant".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            codec: VideoCodec::Hevc,
            container: ContainerFormat::Mp4,
            separate_audio: false,
            started_unix: 1,
            parts_saved: 0,
        };
        {
            let s = RecordingSpooler::start(spool.clone(), &meta).unwrap();
            for p in video_run(0, 90, Some(0)) {
                s.push(p);
            }
            // Dropped without finish(), as when the daemon goes down.
        }
        assert_eq!(leftover_spools(&dir), vec![spool.clone()]);
        assert_eq!(read_spool_meta(&spool).map(|m| m.target), Some("Valorant".to_owned()));
        let parts = read_spool_parts(&spool, &meta).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(check_recording_packets(&parts[0].packets), RecordingCheck::Ok);
        drop(parts);
        remove_spool(&spool);
        assert!(leftover_spools(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A window that changes size while recording gives two playable files,
    /// each in its own size, and a full disk costs nothing but the rest.
    #[test]
    fn a_format_change_splits_the_recording() {
        let dir = std::env::temp_dir().join(format!("rewarp_spool_split_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let spool = dir.join(".recording_2_0.spool");
        let meta = SpoolMeta {
            target: "Game".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            codec: VideoCodec::H264,
            container: ContainerFormat::Mp4,
            separate_audio: false,
            started_unix: 1,
            parts_saved: 0,
        };
        let s = RecordingSpooler::start(spool.clone(), &meta).unwrap();
        video_run(0, 125, Some(0)).into_iter().for_each(|p| s.push(p));
        let small = StreamFormat { width: 1280, height: 720, ..meta.format() };
        s.begin_stream(small);
        video_run(2_000, 190, Some(0)).into_iter().for_each(|p| s.push(p));
        assert_eq!(s.trouble(), None);
        assert_eq!(s.finish(), spool);
        assert!(spool.exists(), "the spool stays until the clip is saved");
        let parts = read_spool_parts(&spool, &meta).unwrap();
        let sizes: Vec<(u32, usize)> = parts.iter().map(|p| (p.format.width, p.packets.len())).collect();
        assert_eq!(sizes, [(1920, 125), (1280, 190)]);
        for (i, p) in parts.iter().enumerate() {
            let out = dir.join(format!("{i}.mp4"));
            let f = p.format;
            crate::remuxer::mux_packets_to_mp4(&out, &p.packets, f.width, f.height, f.fps, f.codec, false).unwrap();
            let m = crate::remuxer::probe_mp4_metadata(&out).unwrap();
            assert_eq!(m.width, f.width);
            assert!((f64::from(m.duration_secs) - p.secs()).abs() < 0.05);
        }
        drop(parts);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Real recordings are far bigger than the read buffer, and start with a
    /// format record.
    #[test]
    fn a_big_recording_is_read_to_its_end() {
        let dir = std::env::temp_dir().join(format!("rewarp_spool_big_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let spool = dir.join(".recording_3_0.spool");
        let meta = SpoolMeta {
            target: "Game".into(),
            width: 1920,
            height: 1080,
            fps: 60,
            codec: VideoCodec::H264,
            container: ContainerFormat::Mp4,
            separate_audio: false,
            started_unix: 1,
            parts_saved: 0,
        };
        let s = RecordingSpooler::start(spool.clone(), &meta).unwrap();
        s.begin_stream(meta.format());
        for mut p in video_run(0, 190, Some(0)) {
            p.data = vec![7_u8; 9_000].into();
            s.push(p);
        }
        s.finish();
        let parts = read_spool_parts(&spool, &meta).unwrap();
        assert_eq!(parts.iter().map(|p| p.packets.len()).collect::<Vec<_>>(), [190]);
        drop(parts);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_second_recording_is_kept() {
        let pkts = video_run(0, 64, Some(0));
        assert_eq!(check_recording_packets(&pkts), RecordingCheck::Ok);
    }
}
