//! Recordings. While one runs, every packet goes straight into a "spool" file;
//! the clips are made from it afterwards. The spool stays until every clip is
//! saved, so a crash or a full disk costs the last two seconds at most.

mod files;
#[cfg(test)]
mod mp4_tests;
mod reader;
mod spooler;
#[cfg(test)]
mod tests;
mod writer;

pub(crate) use files::recording_folder;
pub use files::{
    clips_root_of, leftover_spools, read_spool_meta, remove_spool, spool_dir, update_spool_meta, SpoolMeta, put_aside_spools_without_details,
};
pub use reader::read_spool_parts;
pub use spooler::RecordingSpooler;

use crate::ring_buffer::{EncodedPacket, PacketTrack, ROUNDING, SECOND};

const LOG: &str = "recorder";

pub const RECORDING_TOO_SHORT_MSG: &str = "Recording too short, not saved";

/// Anything shorter than a second is not worth a clip.
const SHORTEST: i64 = SECOND - ROUNDING;

/// Every record starts with: kind (1 byte), PTS, DTS, duration (8 each), key
/// frame (1), data length (4). All little-endian, the data follows.
const HEADER_LEN: usize = 30;
/// No real packet is bigger, so a bigger length means damage.
const MOST_DATA: u32 = 64 * 1024 * 1024;

const KIND_VIDEO: u8 = 0;
const KIND_FORMAT: u8 = 5;

/// The numbers are part of the file format and do not follow the enum's order.
const KINDS: [(u8, PacketTrack); 7] = [
    (KIND_VIDEO, PacketTrack::Video),
    (1, PacketTrack::GameAudio),
    (2, PacketTrack::MicAudio),
    (3, PacketTrack::AppAudio(0)),
    (4, PacketTrack::AppAudio(1)),
    // 5 is the format.
    (6, PacketTrack::AppAudio(2)),
    (7, PacketTrack::AppAudio(3)),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingCheck {
    Ok,
    NoKeyframe,
    TooShort,
}

/// Whether there is enough video for a clip. Sound alone never is.
pub fn check_recording_packets(packets: &[EncodedPacket]) -> RecordingCheck {
    let Some(first) = packets.iter().position(EncodedPacket::opens_video) else {
        return RecordingCheck::NoKeyframe;
    };
    let start = packets[first].pts_100ns;
    let video = packets[first..].iter().filter(|packet| packet.is_video());
    let end = video.map(EncodedPacket::end_100ns).max().unwrap_or(start);
    if end.saturating_sub(start) < SHORTEST {
        RecordingCheck::TooShort
    } else {
        RecordingCheck::Ok
    }
}
