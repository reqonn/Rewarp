//! Footage that has no room in memory waits in files. They are Windows' own
//! temporary kind: gone as soon as nobody needs them, also after a crash.

use super::{CompressedRingBuffer, PacketData};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// A file goes once the last packet in it has expired, so small files give
/// their space back sooner.
const FILE_BYTES: u64 = 64 << 20;
/// Moved at once. Few enough that a slow drive cannot hold things up for long.
const STEP: usize = 8 << 20;
/// Left alone on the drive.
const RESERVE: u64 = 2 << 30;
const ENDING: &str = "replay";

pub struct Overflow {
    folder: PathBuf,
    file: Option<(Arc<File>, u64)>,
    made: u64,
}

impl Overflow {
    /// Clears away what a power cut has left in `folder`.
    pub fn new(folder: PathBuf) -> Self {
        for old in std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path()) {
            if old.extension().is_some_and(|e| e == ENDING) {
                let _ = std::fs::remove_file(old);
            }
        }
        Self { folder, file: None, made: 0 }
    }

    /// Moves the oldest footage out of memory until it is within its limit.
    /// The lock is only held to look and to swap, never while writing.
    pub fn relieve<T>(&mut self, buffer: &Mutex<T>, ring: impl Fn(&mut T) -> &mut CompressedRingBuffer) -> Result<(), String> {
        let lock = || buffer.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let Some((first, packets)) = ring(&mut lock()).too_much(STEP) else { return Ok(()) };
            let moved = self.store(&packets)?;
            drop(packets);
            // Giving back memory takes a moment, so that waits until after the lock.
            let old = ring(&mut lock()).moved(first, moved);
            drop(old);
        }
    }

    /// Lets go of the file that is being filled, as when the replay is off.
    pub fn rest(&mut self) {
        self.file = None;
    }

    pub(super) fn store(&mut self, packets: &[PacketData]) -> Result<Vec<PacketData>, String> {
        let (file, from) = self.current()?;
        let mut bytes = Vec::with_capacity(packets.iter().map(PacketData::len).sum());
        let mut places = Vec::with_capacity(packets.len());
        for packet in packets {
            let data = packet.read()?;
            places.push(PacketData::File { file: file.clone(), offset: from + bytes.len() as u64, len: data.len() as u32 });
            bytes.extend_from_slice(&data);
        }
        if let Err(e) = write_at(&file, &bytes, from) {
            self.file = None;
            return Err(format!("write replay: {e}"));
        }
        self.file = Some((file, from + bytes.len() as u64));
        Ok(places)
    }

    fn current(&mut self) -> Result<(Arc<File>, u64), String> {
        if let Some((file, len)) = &self.file {
            if *len < FILE_BYTES {
                return Ok((file.clone(), *len));
            }
        }
        std::fs::create_dir_all(&self.folder).map_err(|e| format!("replay folder: {e}"))?;
        if crate::library::free_disk_space_bytes(&self.folder).is_some_and(|free| free < RESERVE) {
            return Err("the drive is almost full".into());
        }
        self.made += 1;
        let path = self.folder.join(format!("{}.{ENDING}", self.made));
        let file = open(&path).map_err(|e| format!("replay file: {e}"))?;
        Ok((Arc::new(file), 0))
    }
}

fn open(path: &Path) -> std::io::Result<File> {
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const NOT_INDEXED: u32 = 0x2000;
    const SHARE_DELETE: u32 = 4;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(SHARE_DELETE)
        .attributes(NOT_INDEXED)
        .custom_flags(DELETE_ON_CLOSE)
        .open(path)
}

fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let done = file.seek_write(bytes, at)?;
        if done == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[done..];
        at += done as u64;
    }
    Ok(())
}
