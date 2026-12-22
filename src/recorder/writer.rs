//! The writing end of a spool. Runs on its own thread, where a slow disk
//! disturbs nobody.

use super::{HEADER_LEN, KINDS, KIND_FORMAT, LOG, MOST_DATA};
use crate::ring_buffer::{EncodedPacket, StreamFormat};
use crate::{library, log};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SAVE_EVERY: Duration = Duration::from_secs(2);
const BUFFER_LEN: usize = 256 * 1024;
/// Sound that may turn out to belong to the first picture.
const MOST_HELD_SOUND: usize = 64;
const SPARE_DISK_SPACE: u64 = 1024 * 1024 * 1024;

pub(super) enum Item {
    Packet(EncodedPacket),
    Format(StreamFormat),
}

pub(super) struct SpoolWriter {
    file: BufWriter<File>,
    folder: PathBuf,
    almost_full: Arc<AtomicBool>,
    written: u64,
    /// Whether the first key frame has come.
    started: bool,
    held_sound: VecDeque<EncodedPacket>,
    last_save: Instant,
    unsaved: bool,
}

impl SpoolWriter {
    pub(super) fn new(file: File, folder: PathBuf, almost_full: Arc<AtomicBool>) -> Self {
        Self {
            file: BufWriter::with_capacity(BUFFER_LEN, file),
            folder,
            almost_full,
            written: 0,
            started: false,
            held_sound: VecDeque::new(),
            last_save: Instant::now(),
            unsaved: false,
        }
    }

    /// Writes until the other end of the queue is closed.
    pub(super) fn run(mut self, queue: &Receiver<Item>) -> Result<(), String> {
        loop {
            // Waking up without news saves what came just before a pause.
            match queue.recv_timeout(SAVE_EVERY) {
                Ok(Item::Packet(packet)) => self.packet(packet)?,
                Ok(Item::Format(format)) => self.format(format)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.save(),
            }
            if self.last_save.elapsed() >= SAVE_EVERY {
                self.save()?;
                self.check_space();
            }
        }
    }

    fn packet(&mut self, packet: EncodedPacket) -> Result<(), String> {
        if self.started {
            return self.write_packet(&packet);
        }
        if packet.opens_video() {
            return self.start_with(&packet);
        }
        // Video before the first key frame cannot be shown.
        if !packet.is_video() {
            if self.held_sound.len() == MOST_HELD_SOUND {
                self.held_sound.pop_front();
            }
            self.held_sound.push_back(packet);
        }
        Ok(())
    }

    /// The encoder needs longer than the sound, so the first sound arrives
    /// before the picture it belongs to.
    fn start_with(&mut self, key_frame: &EncodedPacket) -> Result<(), String> {
        self.started = true;
        for sound in std::mem::take(&mut self.held_sound) {
            if sound.pts_100ns >= key_frame.pts_100ns {
                self.write_packet(&sound)?;
            }
        }
        self.write_packet(key_frame)
    }

    fn write_packet(&mut self, packet: &EncodedPacket) -> Result<(), String> {
        // An empty record looks like damage to the reader, which would give up
        // everything after it. So does one that is too long.
        if packet.data.is_empty() {
            return Ok(());
        }
        if packet.data.len() > MOST_DATA as usize {
            log::warn(LOG, "packet too large for the recording; left out");
            return Ok(());
        }
        let Some(&(kind, _)) = KINDS.iter().find(|(_, track)| *track == packet.track) else {
            return Ok(());
        };
        let times = [packet.pts_100ns, packet.dts_100ns, packet.duration_100ns];
        let data = packet.data.read()?;
        self.write_record(kind, times, packet.is_idr_keyframe, &data)
    }

    fn format(&mut self, format: StreamFormat) -> Result<(), String> {
        let json = serde_json::to_vec(&format).map_err(|e| e.to_string())?;
        self.write_record(KIND_FORMAT, [0; 3], false, &json)
    }

    fn write_record(
        &mut self,
        kind: u8,
        [pts, dts, duration]: [i64; 3],
        is_key: bool,
        data: &[u8],
    ) -> Result<(), String> {
        let mut header = [0; HEADER_LEN];
        header[0] = kind;
        header[1..9].copy_from_slice(&pts.to_le_bytes());
        header[9..17].copy_from_slice(&dts.to_le_bytes());
        header[17..25].copy_from_slice(&duration.to_le_bytes());
        header[25] = u8::from(is_key);
        header[26..].copy_from_slice(&(data.len() as u32).to_le_bytes());

        let result = self.file.write_all(&header);
        result
            .and_then(|()| self.file.write_all(data))
            .map_err(|e| format!("write spool failed: {e}"))?;
        self.written += (HEADER_LEN + data.len()) as u64;
        self.unsaved = true;
        Ok(())
    }

    /// Down to the disk itself, so that a power cut cannot take it.
    fn save(&mut self) -> Result<(), String> {
        if self.unsaved {
            let flushed = self.file.flush();
            flushed
                .and_then(|()| self.file.get_ref().sync_data())
                .map_err(|e| format!("save spool failed: {e}"))?;
            self.unsaved = false;
        }
        self.last_save = Instant::now();
        Ok(())
    }

    fn check_space(&self) {
        let free = library::free_disk_space_bytes(&self.folder);
        if free.is_some_and(|free| is_almost_full(free, self.written)) {
            self.almost_full.store(true, Ordering::Relaxed);
        }
    }
}

/// Saving writes everything a second time, while the spool is still there.
pub(super) fn is_almost_full(free: u64, written: u64) -> bool {
    free < written.saturating_add(SPARE_DISK_SPACE)
}
