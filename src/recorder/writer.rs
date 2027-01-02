//! The writing end of a spool. Runs on its own thread, where a slow disk
//! disturbs nobody.

use super::files::{update_spool_meta, write_spool_meta};
use super::live_file::LiveFile;
use super::{SpoolMark, SpoolMeta, HEADER_LEN, KINDS, KIND_FORMAT, LOG, MOST_DATA};
use crate::replay_buffer::{MediaPacket, StreamFormat};
use crate::{library, log};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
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
    Packet(MediaPacket),
    Format(StreamFormat),
    Mark(SpoolMark),
}

pub(super) struct SpoolWriter {
    file: BufWriter<File>,
    spool: PathBuf,
    /// As they are beside the file.
    details: Option<SpoolMeta>,
    almost_full: Arc<AtomicBool>,
    written: u64,
    /// Whether the first key frame has come.
    started: bool,
    held_sound: VecDeque<MediaPacket>,
    last_save: Instant,
    unsaved: bool,
    /// The recording is an MP4 already while it runs.
    live: Option<LiveFile>,
}

impl SpoolWriter {
    pub(super) fn new(
        file: File,
        spool: PathBuf,
        details: Option<SpoolMeta>,
        almost_full: Arc<AtomicBool>,
        live: Option<LiveFile>,
    ) -> Self {
        Self {
            file: BufWriter::with_capacity(BUFFER_LEN, file),
            spool,
            details,
            almost_full,
            written: 0,
            started: false,
            held_sound: VecDeque::new(),
            last_save: Instant::now(),
            unsaved: false,
            live,
        }
    }

    /// Writes until the other end of the queue is closed.
    pub(super) fn run(mut self, queue: &Receiver<Item>) -> Result<(), String> {
        if let Some(live) = &mut self.live {
            self.written = live.begin(&mut self.file)?;
        }
        loop {
            // Waking up without news saves what came just before a pause.
            match queue.recv_timeout(SAVE_EVERY) {
                Ok(Item::Packet(packet)) => self.packet(packet)?,
                Ok(Item::Format(format)) => self.format(format)?,
                Ok(Item::Mark(mark)) => self.mark(mark),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.end(),
            }
            if self.live.as_ref().is_some_and(LiveFile::is_over) {
                self.almost_full.store(true, Ordering::Relaxed);
            }
            if self.last_save.elapsed() >= SAVE_EVERY {
                self.save()?;
                self.check_space();
            }
        }
    }

    fn packet(&mut self, packet: MediaPacket) -> Result<(), String> {
        if self.started {
            return self.put_packet(&packet);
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

    /// Everything is on the disk before the tables are made: they are only
    /// what makes it a file that needs no saving.
    fn end(&mut self) -> Result<(), String> {
        self.save()?;
        let ready = match &mut self.live {
            Some(live) => live.end(&mut self.file, self.written)?,
            None => None,
        };
        let (Some(details), true) = (&mut self.details, ready.is_some()) else { return Ok(()) };
        details.ready = ready;
        write_spool_meta(&self.spool, details).map_err(|e| format!("write details failed: {e}"))
    }

    /// Into the details at once: a recording can be cut off at any time.
    fn mark(&mut self, mark: SpoolMark) {
        let Some(details) = &mut self.details else { return };
        match details.marks.last_mut() {
            // The same moment, which turned out to be more than that.
            Some(last) if last.clock_100ns == mark.clock_100ns => *last = mark,
            _ => details.marks.push(mark),
        }
        update_spool_meta(&self.spool, details);
    }

    /// The encoder needs longer than the sound, so the first sound arrives
    /// before the picture it belongs to.
    fn start_with(&mut self, key_frame: &MediaPacket) -> Result<(), String> {
        self.started = true;
        if self.live.is_some() {
            // The clip begins with this picture.
            self.put_packet(key_frame)?;
        }
        for sound in std::mem::take(&mut self.held_sound) {
            if sound.at_100ns >= key_frame.at_100ns {
                self.put_packet(&sound)?;
            }
        }
        match self.live {
            Some(_) => Ok(()),
            None => self.put_packet(key_frame),
        }
    }

    fn put_packet(&mut self, packet: &MediaPacket) -> Result<(), String> {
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
        let times = [packet.at_100ns, packet.decode_at_100ns, packet.lasts_100ns];
        let data = packet.data.read()?;
        if let Some(live) = &mut self.live {
            self.unsaved = true;
            self.written = live.packet(&mut self.file, self.written, packet, kind, &data)?;
            return Ok(());
        }
        self.write_record(kind, times, packet.is_key, &data)
    }

    fn format(&mut self, format: StreamFormat) -> Result<(), String> {
        let json = serde_json::to_vec(&format).map_err(|e| e.to_string())?;
        if let Some(live) = &mut self.live {
            live.format(format);
        }
        self.write_record(KIND_FORMAT, [0; 3], false, &json)
    }

    fn write_record(
        &mut self,
        kind: u8,
        [pts, dts, duration]: [i64; 3],
        is_key: bool,
        data: &[u8],
    ) -> Result<(), String> {
        self.written += put_record(&mut self.file, kind, [pts, dts, duration], is_key, data)?;
        self.unsaved = true;
        Ok(())
    }

    /// Down to the disk itself, so that a power cut cannot take it.
    fn save(&mut self) -> Result<(), String> {
        if self.unsaved {
            let flushed = self.file.flush();
            flushed
                .and_then(|()| self.file.get_ref().sync_data())
                .and_then(|()| self.live.as_mut().map_or(Ok(()), LiveFile::save))
                .map_err(|e| format!("save the recording: {e}"))?;
            self.unsaved = false;
        }
        self.last_save = Instant::now();
        Ok(())
    }

    /// The recording has to stop while it can still be saved.
    fn check_space(&mut self) {
        let Some(free) = library::room_on_drive(self.spool.parent().unwrap_or(Path::new(""))) else { return };
        let has_to_stop = match &mut self.live {
            Some(live) => live.has_to_stop(free, self.written),
            None => is_almost_full(free, self.written),
        };
        if has_to_stop {
            self.almost_full.store(true, Ordering::Relaxed);
        }
    }
}

/// Writes one record. Gives its length.
pub(super) fn put_record(
    file: &mut BufWriter<File>,
    kind: u8,
    [pts, dts, duration]: [i64; 3],
    is_key: bool,
    data: &[u8],
) -> Result<u64, String> {
    let mut header = [0; HEADER_LEN];
    header[0] = kind;
    header[1..9].copy_from_slice(&pts.to_le_bytes());
    header[9..17].copy_from_slice(&dts.to_le_bytes());
    header[17..25].copy_from_slice(&duration.to_le_bytes());
    header[25] = u8::from(is_key);
    header[26..].copy_from_slice(&(data.len() as u32).to_le_bytes());

    let result = file.write_all(&header);
    result.and_then(|()| file.write_all(data)).map_err(|e| format!("write the recording: {e}"))?;
    Ok((HEADER_LEN + data.len()) as u64)
}

/// `again`: what saving will write a second time, while the spool is still there.
pub(super) fn is_almost_full(free: u64, again: u64) -> bool {
    free < again.saturating_add(SPARE_DISK_SPACE)
}
