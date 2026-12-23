//! What a packet is, and where its bytes live.

use crate::config::VideoCodec;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fs::File;
use std::io::ErrorKind;
use std::os::windows::fs::FileExt;
use std::sync::{Arc, OnceLock};

/// One second on the capture clock, which counts in 100 ns steps.
pub(crate) const SECOND: i64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketTrack {
    Video,
    GameAudio,
    /// The program in this slot of the settings.
    AppAudio(u8),
    MicAudio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
}

/// One encoded picture or one piece of encoded sound.
#[derive(Debug, Clone)]
pub struct EncodedPacket {
    pub track: PacketTrack,
    pub pts_100ns: i64,
    pub dts_100ns: i64,
    pub duration_100ns: i64,
    pub is_idr_keyframe: bool,
    pub data: PacketData,
}

impl EncodedPacket {
    pub(crate) fn is_video(&self) -> bool {
        self.track == PacketTrack::Video
    }

    /// A player can start here. An empty key frame shows nothing, so it does
    /// not count.
    pub(crate) fn opens_video(&self) -> bool {
        self.is_video() && self.is_idr_keyframe && !self.data.is_empty()
    }

    /// Times can come from a damaged file, so they must not be able to overflow.
    pub(crate) fn end_100ns(&self) -> i64 {
        self.pts_100ns.saturating_add(self.duration_100ns.max(0))
    }
}

/// The bytes of a packet: shared memory, or a place in a recording file.
#[derive(Debug, Clone)]
pub enum PacketData {
    Memory(Arc<[u8]>),
    File {
        file: Arc<File>,
        offset: u64,
        len: u32,
    },
}

impl PacketData {
    /// For sound: silence is in memory only once. A track of a program that
    /// plays nothing would otherwise take as much as one full of music.
    pub fn sound(pcm: Vec<u8>) -> Self {
        /// 10 ms of 48 kHz stereo with 16 bits, which nearly every packet is.
        const USUAL: usize = 1920;
        static SILENCE: OnceLock<Arc<[u8]>> = OnceLock::new();
        if pcm.len() == USUAL && pcm.iter().all(|b| *b == 0) {
            return Self::Memory(SILENCE.get_or_init(|| pcm.into()).clone());
        }
        pcm.into()
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Memory(bytes) => bytes.len(),
            Self::File { len, .. } => *len as usize,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn read(&self) -> Result<Cow<'_, [u8]>, String> {
        match self {
            Self::Memory(bytes) => Ok(Cow::Borrowed(bytes)),
            Self::File { file, offset, len } => {
                let mut bytes = vec![0; *len as usize];
                read_fully_at(file, *offset, &mut bytes)?;
                Ok(Cow::Owned(bytes))
            }
        }
    }
}

/// Every read names its own place, so packets of one file can be read from
/// several threads without disturbing each other.
fn read_fully_at(file: &File, offset: u64, bytes: &mut [u8]) -> Result<(), String> {
    let mut done = 0;
    while done < bytes.len() {
        match file.seek_read(&mut bytes[done..], offset.saturating_add(done as u64)) {
            Ok(0) => return Err("recording file is cut off".into()),
            Ok(count) => done += count,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("read recording: {e}")),
        }
    }
    Ok(())
}

impl From<Vec<u8>> for PacketData {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Memory(bytes.into())
    }
}

impl From<Arc<[u8]>> for PacketData {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self::Memory(bytes)
    }
}

impl From<&[u8]> for PacketData {
    fn from(bytes: &[u8]) -> Self {
        Self::Memory(bytes.into())
    }
}
