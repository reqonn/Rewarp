//! Reads a spool back. The file may end anywhere: that is what a crash leaves.

use super::files::{is_live, sound_path};
use super::{SpoolMeta, HEADER_LEN, KINDS, KIND_ENCODED, KIND_END, KIND_FORMAT, KIND_PICTURE, LOG, MOST_DATA, SHORTEST};
use crate::log;
use crate::clip_file::live::head_len;
use crate::replay_buffer::{useful_parts, MediaPacket, Footage, FootagePart, PacketData, MediaTrack};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::Arc;

/// A hard disk reads everything in the time it takes to look for each header.
const WALK_BUFFER: usize = 8 << 20;
/// Longer format records are not ours.
const FORMAT_LIMIT: u32 = 1024;

/// The parts of a recording that are worth a clip. The packets only point into
/// the file, so its length does not matter for the memory.
pub fn read_spool_parts(path: &Path, meta: &SpoolMeta) -> Result<Vec<FootagePart>, String> {
    let mut parts = read_footage(path, meta)?.all_parts();
    if parts.iter().any(|part| part.len_100ns() >= SHORTEST) {
        parts.retain(|part| part.len_100ns() >= SHORTEST);
        return Ok(parts);
    }
    Ok(useful_parts(parts))
}

fn read_footage(path: &Path, meta: &SpoolMeta) -> Result<Footage, String> {
    let mut footage = Footage::default();
    footage.begin_stream(meta.format());
    read_records(path, &mut footage)?;
    let sound = sound_path(path);
    if is_live(path) && sound.exists() {
        read_records(&sound, &mut footage)?;
    }
    Ok(footage)
}

fn read_records(path: &Path, footage: &mut Footage) -> Result<(), String> {
    let open = || File::open(path).map_err(|e| format!("open spool failed: {e}"));
    let file = open()?;
    let stat = file.metadata();
    let file_len = stat.map_err(|e| format!("stat spool failed: {e}"))?.len();
    let mut walk = BufReader::with_capacity(WALK_BUFFER, file);
    // Not asked from the file, whose beginning may be damaged.
    let mut offset = if is_live(path) { head_len().min(file_len) } else { 0 };
    walk.seek_relative(offset as i64).map_err(read_failed)?;
    // A handle of its own: on Windows, reading packet data moves the position
    // of the handle it goes through.
    let packet_file = Arc::new(open()?);

    while offset < file_len {
        let Some(header) = next_header(&mut walk, file_len - offset)? else {
            log::warn(
                LOG,
                &format!("spool ends early at offset {offset}; keeping what is before it"),
            );
            break;
        };
        if header.kind == KIND_END {
            break;
        }
        let (file, place, len) = (packet_file.clone(), offset + HEADER_LEN as u64, header.len);
        let data = match header.kind {
            KIND_PICTURE => PacketData::Lengths { file, offset: place, len },
            _ => PacketData::File { file, offset: place, len },
        };
        if let Some(packet) = header.packet(data) {
            footage.push(packet);
            skip(&mut walk, header.len)?;
        } else if header.kind == KIND_FORMAT && header.len < FORMAT_LIMIT {
            let mut json = vec![0; header.len as usize];
            walk.read_exact(&mut json).map_err(read_failed)?;
            if let Ok(format) = serde_json::from_slice(&json) {
                footage.begin_stream(format);
            }
        } else if header.kind == KIND_ENCODED {
            skip(&mut walk, header.len)?;
        } else {
            log::warn(
                LOG,
                &format!("unknown record in the spool at offset {offset}; skipped"),
            );
            skip(&mut walk, header.len)?;
        }
        offset += header.record_len();
    }
    Ok(())
}

fn read_failed(e: std::io::Error) -> String {
    format!("read spool failed: {e}")
}

fn skip(walk: &mut BufReader<File>, len: u32) -> Result<(), String> {
    walk.seek_relative(i64::from(len)).map_err(read_failed)
}

struct Header {
    kind: u8,
    pts: i64,
    dts: i64,
    duration: i64,
    is_key: bool,
    len: u32,
}

/// `None` when no whole record follows.
fn next_header(walk: &mut impl Read, bytes_left: u64) -> Result<Option<Header>, String> {
    if bytes_left < HEADER_LEN as u64 {
        return Ok(None);
    }
    let mut bytes = [0; HEADER_LEN];
    walk.read_exact(&mut bytes)
        .map_err(|e| format!("read spool header failed: {e}"))?;
    let header = Header::parse(&bytes);
    // After a power cut a file can have grown without its data: only zeros.
    let is_blank = header.len == 0 && header.duration == 0;
    let is_whole = header.len <= MOST_DATA && header.record_len() <= bytes_left;
    Ok((is_whole && !is_blank).then_some(header))
}

impl Header {
    fn parse(bytes: &[u8; HEADER_LEN]) -> Self {
        let number = |at: usize| {
            let mut raw = [0; 8];
            raw.copy_from_slice(&bytes[at..at + 8]);
            i64::from_le_bytes(raw)
        };
        Self {
            kind: bytes[0],
            pts: number(1),
            dts: number(9),
            duration: number(17),
            is_key: bytes[25] != 0,
            len: u32::from_le_bytes([bytes[26], bytes[27], bytes[28], bytes[29]]),
        }
    }

    fn record_len(&self) -> u64 {
        HEADER_LEN as u64 + u64::from(self.len)
    }

    /// `None` for records that are not packets.
    fn packet(&self, data: PacketData) -> Option<MediaPacket> {
        let track = match self.kind {
            KIND_PICTURE => MediaTrack::Video,
            kind => KINDS.iter().find(|(known, _)| *known == kind)?.1,
        };
        Some(MediaPacket {
            track,
            at_100ns: self.pts,
            decode_at_100ns: self.dts,
            lasts_100ns: self.duration,
            is_key: self.is_key,
            data,
        })
    }
}
