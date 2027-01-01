//! A recording that is an MP4 while it runs. The records are the same as in a
//! spool, only that pictures lie in them the way an MP4 wants them. The sound
//! goes into the file encoded, and as it came into a second file. So when the
//! MP4 cannot be finished, or after a crash, nothing is missing to save the
//! recording from its packets.

use super::files::{create_new, sound_path, sum_of};
use super::writer::put_record;
use super::{ReadyClip, SpoolMeta, HEADER_LEN, KIND_ENCODED, KIND_END, KIND_PICTURE, LOG, SECOND, SHORTEST};
use crate::config::AppNames;
use crate::log;
use crate::remuxer::live::{begin_file, has_lengths, Batch, LiveClip};
use crate::remuxer::to_lengths;
use crate::ring_buffer::{EncodedPacket, StreamFormat};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

const SOUND_BUFFER: usize = 256 * 1024;
/// 48 kHz, stereo, 16 bits.
const SOUND_PER_SEC: u64 = 192_000;

/// What can still go to another thread.
pub(super) struct NewLive {
    format: StreamFormat,
    separate: Option<AppNames>,
    sound: File,
}

impl NewLive {
    pub fn new(path: &Path, meta: &SpoolMeta) -> io::Result<Self> {
        let separate = meta.separate_audio.then(|| meta.app_names.clone());
        Ok(Self { format: meta.format(), separate, sound: create_new(&sound_path(path))? })
    }
}

pub(super) struct LiveFile {
    format: StreamFormat,
    /// The names of the programs with their own track. `None`: one track only.
    separate: Option<AppNames>,
    sound: BufWriter<File>,
    mdat: u64,
    /// `None` once it was given up. Lives only on the writer's thread.
    clip: Option<LiveClip>,
    /// When the recording began and how far it is.
    span: Option<(i64, i64)>,
    sounds: Vec<u8>,
}

impl From<NewLive> for LiveFile {
    fn from(NewLive { format, separate, sound }: NewLive) -> Self {
        let sound = BufWriter::with_capacity(SOUND_BUFFER, sound);
        Self { format, separate, sound, mdat: 0, clip: None, span: None, sounds: Vec::new() }
    }
}

impl LiveFile {
    /// Gives how long the file is so far. Must run on the writer's thread.
    pub fn begin(&mut self, file: &mut BufWriter<File>) -> Result<u64, String> {
        self.mdat = begin_file(file).map_err(|e| format!("write spool failed: {e}"))?;
        self.clip = LiveClip::new(self.format, self.separate.clone());
        Ok(self.mdat + crate::remuxer::live::GAP)
    }

    /// The most room that the sound takes when the recording is saved from its
    /// packets: as it came, if Windows cannot encode it, in tracks as long as
    /// the video, with the mix as one more.
    pub fn room_for_sound(&self) -> u64 {
        let tracks = if self.separate.is_some() { self.sounds.len() + 1 } else { 1 };
        let secs = self.span.map_or(0, |(from, to)| to.saturating_sub(from).max(0) / SECOND + 1);
        if self.sounds.is_empty() { 0 } else { secs as u64 * SOUND_PER_SEC * tracks as u64 }
    }

    /// Hands the clip on. It is given up at the first thing that does not fit.
    fn with<T>(&mut self, step: impl FnOnce(&mut LiveClip) -> Result<T, &'static str>) -> Option<T> {
        match step(self.clip.as_mut()?) {
            Ok(done) => Some(done),
            Err(why) => {
                log::info(LOG, &format!("this recording is saved from its packets: {why}"));
                self.clip = None;
                None
            }
        }
    }

    pub fn format(&mut self, format: StreamFormat) {
        self.format = format;
        self.with(|clip| clip.begin_stream(format));
    }

    /// Writes a packet to the end of the file, which is `at`. Gives the new end.
    pub fn packet(
        &mut self,
        file: &mut BufWriter<File>,
        mut at: u64,
        packet: &EncodedPacket,
        kind: u8,
        data: &[u8],
    ) -> Result<u64, String> {
        let times = [packet.pts_100ns, packet.dts_100ns, packet.duration_100ns];
        if !packet.is_video() {
            if !self.sounds.contains(&kind) {
                self.sounds.push(kind);
            }
            put_record(&mut self.sound, kind, times, packet.is_idr_keyframe, data)?;
            self.with(|clip| clip.sound(packet));
            return Ok(at);
        }
        self.span = Some((self.span.map_or(packet.pts_100ns, |(from, _)| from), packet.pts_100ns));
        let place = at + HEADER_LEN as u64;
        let batches = if has_lengths(self.format.codec) {
            let stored = to_lengths(data);
            if stored.is_empty() {
                return Ok(at);
            }
            at += put_record(file, KIND_PICTURE, times, packet.is_idr_keyframe, &stored)?;
            self.with(|clip| clip.picture(packet, &stored, place))
        } else {
            at += put_record(file, kind, times, packet.is_idr_keyframe, data)?;
            self.with(|clip| clip.picture(packet, data, place))
        };
        self.put_batches(file, at, &batches.unwrap_or_default())
    }

    fn put_batches(&mut self, file: &mut BufWriter<File>, mut at: u64, batches: &[Batch]) -> Result<u64, String> {
        for batch in batches {
            let len = put_record(file, KIND_ENCODED, [0, 0, 1], false, &batch.bytes)?;
            if let Some(clip) = &mut self.clip {
                clip.placed(batch, at + HEADER_LEN as u64);
            }
            at += len;
        }
        Ok(at)
    }

    pub fn save(&mut self) -> io::Result<()> {
        self.sound.flush()?;
        self.sound.get_ref().sync_data()
    }

    /// Makes the file an MP4, if it can be one. It is one once the details say so.
    pub fn end(&mut self, file: &mut BufWriter<File>, at: u64) -> Result<Option<ReadyClip>, String> {
        let Some(batches) = self.with(LiveClip::last_sound) else { return Ok(None) };
        let at = self.put_batches(file, at, &batches)?;
        let Some(done) = self.clip.take().and_then(LiveClip::finish) else { return Ok(None) };
        if done.end_100ns.saturating_sub(done.start_100ns) < SHORTEST {
            return Ok(None);
        }
        // Whoever reads the records stops here.
        let mut header = [0; HEADER_LEN];
        header[0] = KIND_END;
        header[17] = 1;
        file.write_all(&header).map_err(|e| format!("write spool failed: {e}"))?;
        done.write_tables(file, self.mdat)?;
        file.flush().and_then(|()| file.get_ref().sync_all()).map_err(|e| format!("save spool failed: {e}"))?;
        let whole = at + HEADER_LEN as u64 + done.moov.len() as u64;
        if file.get_ref().metadata().map(|m| m.len()).ok() != Some(whole) {
            return Err("the finished recording has the wrong length".into());
        }
        Ok(Some(ReadyClip {
            format: done.format,
            start_100ns: done.start_100ns,
            end_100ns: done.end_100ns,
            tracks: done.tracks,
            bytes: whole,
            tables: done.moov.len() as u64,
            tables_sum: sum_of(&done.moov),
        }))
    }
}
