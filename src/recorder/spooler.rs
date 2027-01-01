//! The recorder's end of a spool: hands packets to the writer thread.

use super::writer::{Item, SpoolWriter};
use super::files::{create_new, is_live, remove_spool, write_spool_meta};
use super::live_file::{LiveFile, NewLive};
use super::{SpoolMark, SpoolMeta, LOG};
use crate::log;
use crate::ring_buffer::{EncodedPacket, StreamFormat};
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

/// Several seconds of all tracks: a hard disk can stop for a moment. Only then
/// it takes memory.
pub(super) const QUEUE_LEN: usize = 2048;
const WARN_EVERY: u64 = 60;

/// A running recording. Dropping it keeps the files, so that a recording cut
/// off by a shutdown is found at the next start.
pub struct RecordingSpooler {
    path: PathBuf,
    /// `None` once closed, which is what ends the writer.
    pub(super) queue: Option<SyncSender<Item>>,
    writer: Option<JoinHandle<Result<(), String>>>,
    almost_full: Arc<AtomicBool>,
    pub(super) lost: AtomicU64,
    /// A picture is missing, so the ones after it are garbage up to the next
    /// key frame.
    skipping_video: AtomicBool,
    /// Without this record the packets after it would be read in the wrong
    /// format. It waits here while there is no room for it.
    next_format: Mutex<Option<StreamFormat>>,
}

impl RecordingSpooler {
    pub fn start(spool_path: PathBuf, meta: &SpoolMeta) -> Result<Self, String> {
        if let Some(folder) = spool_path.parent() {
            fs::create_dir_all(folder).map_err(|e| format!("create_dir_all failed: {e}"))?;
        }
        // First of all: whoever makes this one owns everything of that name. Another
        // PC with the same clips folder may have had the same idea.
        let file = create_new(&spool_path).map_err(|e| format!("create spool file failed: {e}"))?;
        // Without them the recording could not be saved after a crash.
        let noted = write_spool_meta(&spool_path, meta).map_err(|e| format!("write details failed: {e}"));
        let started = noted.and_then(|()| Self::with_writer(spool_path.clone(), file, Some(meta.clone())));
        started.inspect_err(|_| remove_spool(&spool_path))
    }

    #[cfg(test)]
    pub(super) fn with_file(path: PathBuf, file: File) -> Result<Self, String> {
        Self::with_writer(path, file, None)
    }

    fn with_writer(path: PathBuf, file: File, details: Option<SpoolMeta>) -> Result<Self, String> {
        let almost_full = Arc::new(AtomicBool::new(false));
        let live = details.as_ref().filter(|_| is_live(&path)).map(|details| NewLive::new(&path, details));
        let live = live.transpose().map_err(|e| format!("create sound file failed: {e}"))?;
        let (sender, receiver) = sync_channel(QUEUE_LEN);
        let (spool, full) = (path.clone(), almost_full.clone());
        let writer = thread::Builder::new()
            .name("spool-writer".into())
            .spawn(move || SpoolWriter::new(file, spool, details, full, live.map(LiveFile::from)).run(&receiver))
            .map_err(|e| format!("start spool writer failed: {e}"))?;
        Ok(Self::with_queue(path, sender, Some(writer), almost_full))
    }

    pub(super) fn with_queue(
        path: PathBuf,
        queue: SyncSender<Item>,
        writer: Option<JoinHandle<Result<(), String>>>,
        almost_full: Arc<AtomicBool>,
    ) -> Self {
        Self {
            path,
            queue: Some(queue),
            writer,
            almost_full,
            lost: AtomicU64::new(0),
            skipping_video: AtomicBool::new(false),
            next_format: Mutex::new(None),
        }
    }

    /// Why the recording has to stop now. What it has can still be saved.
    pub fn trouble(&self) -> Option<&'static str> {
        if self.almost_full.load(Ordering::Relaxed) {
            return Some("the disk is almost full");
        }
        // While the queue is open, only an error can end the writer.
        let ended = self.writer.as_ref().is_some_and(JoinHandle::is_finished);
        ended.then_some("the disk could not be written")
    }

    /// Never waits either: the recorder stands still as long as this takes.
    pub fn begin_stream(&self, format: StreamFormat) {
        *self.next_format() = Some(format);
        if let Some(queue) = &self.queue {
            self.format_is_told(queue);
        }
    }

    fn next_format(&self) -> std::sync::MutexGuard<'_, Option<StreamFormat>> {
        self.next_format.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Passes a new format on. False when there is no room for it yet.
    fn format_is_told(&self, queue: &SyncSender<Item>) -> bool {
        let mut next = self.next_format();
        let Some(format) = *next else { return true };
        // An error means the writer is gone, which `trouble` reports.
        let full = matches!(queue.try_send(Item::Format(format)), Err(TrySendError::Full(_)));
        if !full {
            *next = None;
        }
        !full
    }

    /// Never waits. If the disk cannot keep up, the packet is lost.
    pub fn push(&self, pkt: EncodedPacket) {
        let Some(queue) = &self.queue else { return };
        let is_video = pkt.is_video();
        if !self.format_is_told(queue) {
            self.skipping_video.fetch_or(is_video, Ordering::Relaxed);
            self.count_lost();
            return;
        }
        if is_video && self.skipping_video.load(Ordering::Relaxed) && !pkt.opens_video() {
            self.count_lost();
            return;
        }
        let full = matches!(
            queue.try_send(Item::Packet(pkt)),
            Err(TrySendError::Full(_))
        );
        if full {
            self.count_lost();
        }
        if is_video {
            self.skipping_video.store(full, Ordering::Relaxed);
        }
    }

    /// Notes a bookmark beside the recording, as after a crash nobody else knows
    /// it. Never waits.
    pub fn mark(&self, mark: SpoolMark) {
        if let Some(queue) = &self.queue {
            let _ = queue.try_send(Item::Mark(mark));
        }
    }

    /// Waits for room, as tests bring hours at once.
    #[cfg(test)]
    pub(crate) fn push_patiently(&self, pkt: EncodedPacket) {
        let Some(queue) = &self.queue else { return };
        while !self.format_is_told(queue) {
            thread::sleep(std::time::Duration::from_millis(1));
        }
        let _ = queue.send(Item::Packet(pkt));
    }

    fn count_lost(&self) {
        let lost = self.lost.fetch_add(1, Ordering::Relaxed) + 1;
        if lost == 1 || lost.is_multiple_of(WARN_EVERY) {
            log::warn(
                LOG,
                &format!("recording spool full; dropped {lost} packet(s)"),
            );
        }
    }

    /// Waits until everything is on the disk. The caller removes the files
    /// once the clips are saved.
    pub fn finish(mut self) -> PathBuf {
        self.close();
        std::mem::take(&mut self.path)
    }

    fn close(&mut self) {
        if self.queue.take().is_none() {
            return;
        }
        // Whatever went wrong, the part that was written can still be used.
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => log::warn(LOG, &format!("spool writer error (recovering): {e}")),
            Some(Err(_)) => log::error(LOG, "spool writer thread panicked (recovering)"),
            _ => {}
        }
        let lost = self.lost.load(Ordering::Relaxed);
        if lost > 0 {
            log::warn(
                LOG,
                &format!("recording spool dropped {lost} packet(s) under disk backpressure"),
            );
        }
    }
}

impl Drop for RecordingSpooler {
    fn drop(&mut self) {
        self.close();
    }
}
