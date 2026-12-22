//! The recorder's end of a spool: hands packets to the writer thread.

use super::writer::{Item, SpoolWriter};
use super::files::write_spool_meta;
use super::{SpoolMeta, LOG};
use crate::log;
use crate::ring_buffer::{EncodedPacket, StreamFormat};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub(super) const QUEUE_LEN: usize = 512;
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
}

impl RecordingSpooler {
    pub fn start(spool_path: PathBuf, meta: &SpoolMeta) -> Result<Self, String> {
        if let Some(folder) = spool_path.parent() {
            fs::create_dir_all(folder).map_err(|e| format!("create_dir_all failed: {e}"))?;
        }
        // Without them the recording could not be saved after a crash.
        write_spool_meta(&spool_path, meta).map_err(|e| format!("write details failed: {e}"))?;
        let file =
            File::create(&spool_path).map_err(|e| format!("create spool file failed: {e}"))?;
        Self::with_file(spool_path, file)
    }

    pub(super) fn with_file(path: PathBuf, file: File) -> Result<Self, String> {
        let almost_full = Arc::new(AtomicBool::new(false));
        let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let spool = SpoolWriter::new(file, folder, almost_full.clone());
        let (sender, receiver) = sync_channel(QUEUE_LEN);
        let writer = thread::Builder::new()
            .name("spool-writer".into())
            .spawn(move || spool.run(&receiver))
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

    /// Waits for room if it has to: without this record the video after it
    /// would be read in the wrong format.
    pub fn begin_stream(&self, format: StreamFormat) {
        if let Some(queue) = &self.queue {
            // Fails only when the writer is gone, which `trouble` reports.
            let _ = queue.send(Item::Format(format));
        }
    }

    /// Never waits. If the disk cannot keep up, the packet is lost.
    pub fn push(&self, pkt: EncodedPacket) {
        let Some(queue) = &self.queue else { return };
        let is_video = pkt.is_video();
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
