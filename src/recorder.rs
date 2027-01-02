//! Recordings. While one runs, every packet goes straight into a "spool" file;
//! the clips are made from it afterwards. The spool stays until every clip is
//! saved, so a crash or a full disk costs the last two seconds at most.

mod files;
#[cfg(test)]
mod mp4_tests;
mod live_file;
mod reader;
mod spooler;
#[cfg(test)]
mod tests;
mod writer;

pub(crate) use files::recording_folder;
pub use files::{
    clips_root_of, is_in_use, keep_spool, leftover_spools, put_aside_spools_without_details, put_spool_aside,
    read_spool_meta, remove_spool, spool_dir, update_spool_meta, ReadyClip, SpoolMark, SpoolMeta,
};
pub use reader::read_spool_parts;
pub use spooler::RunningRecording;

use crate::replay_buffer::{MediaPacket, MediaTrack, ROUNDING, SECOND};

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
const KINDS: [(u8, MediaTrack); 8] = [
    (KIND_VIDEO, MediaTrack::Video),
    (1, MediaTrack::GameAudio),
    (2, MediaTrack::MicAudio),
    (3, MediaTrack::AppAudio(0)),
    (4, MediaTrack::AppAudio(1)),
    // 5 is the format.
    (6, MediaTrack::AppAudio(2)),
    (7, MediaTrack::AppAudio(3)),
    (8, MediaTrack::OtherAudio),
];

/// Only in recordings that are an MP4 (see `writer`). Encoded sound, which is
/// of no use to anybody but the finished file.
const KIND_ENCODED: u8 = 9;
/// The tables of the MP4 follow, and no more records.
const KIND_END: u8 = 10;
/// A picture with lengths instead of start codes.
const KIND_PICTURE: u8 = 11;

/// The ending of a recording that is an MP4. Older versions leave it alone.
pub const LIVE: &str = "rec";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingCheck {
    Ok,
    NoKeyframe,
    TooShort,
}

/// Whether there is enough video for a clip. Sound alone never is.
pub fn check_recording_packets(packets: &[MediaPacket]) -> RecordingCheck {
    let Some(first) = packets.iter().position(MediaPacket::opens_video) else {
        return RecordingCheck::NoKeyframe;
    };
    let start = packets[first].at_100ns;
    let video = packets[first..].iter().filter(|packet| packet.is_video());
    let end = video.map(MediaPacket::end_100ns).max().unwrap_or(start);
    if end.saturating_sub(start) < SHORTEST {
        RecordingCheck::TooShort
    } else {
        RecordingCheck::Ok
    }
}
