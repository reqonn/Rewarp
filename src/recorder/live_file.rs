//! A recording that is an MP4 while it runs. The records are the same as in a
//! spool, only that pictures lie in them the way an MP4 wants them. The sound
//! goes into the file encoded, and as it came into a second file. So when the
//! MP4 cannot be finished, or after a crash, nothing is missing to save the
//! recording from its packets.

use super::files::{create_new, sound_path, sum_of};
use super::writer::{is_almost_full, put_record};
use super::{ReadyClip, SpoolMeta, HEADER_LEN, KIND_ENCODED, KIND_END, KIND_PICTURE, LOG, SECOND, SHORTEST};
use crate::clip_file::live::{begin_file, has_lengths, Batch, LiveClip};
use crate::clip_file::to_lengths;
use crate::config::AppNames;
use crate::log;
use crate::replay_buffer::{MediaPacket, StreamFormat};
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
    /// Whether the drive has room to save it from its packets.
    copy_fits: bool,
    /// The clip ends with what it has: see [`Self::with`].
    is_over: bool,
}

impl From<NewLive> for LiveFile {
    fn from(NewLive { format, separate, sound }: NewLive) -> Self {
        let sound = BufWriter::with_capacity(SOUND_BUFFER, sound);
        Self { format, separate, sound, mdat: 0, clip: None, span: None, sounds: Vec::new(), copy_fits: true, is_over: false }
    }
}

impl LiveFile {
    /// Gives how long the file is so far. Must run on the writer's thread.
    pub fn begin(&mut self, file: &mut BufWriter<File>) -> Result<u64, String> {
        self.mdat = begin_file(file).map_err(|e| format!("write the recording: {e}"))?;
        self.clip = LiveClip::new(self.format, self.separate.clone());
        Ok(self.mdat + crate::clip_file::live::GAP)
    }

    /// The most room that the sound takes when the recording is saved from its
    /// packets: as it came, if Windows cannot encode it, in tracks as long as
    /// the video, with the mix as one more.
    fn room_for_sound(&self) -> u64 {
        let tracks = if self.separate.is_some() { self.sounds.len() + 1 } else { 1 };
        let secs = self.span.map_or(0, |(from, to)| to.saturating_sub(from).max(0) / SECOND + 1);
        if self.sounds.is_empty() { 0 } else { secs as u64 * SOUND_PER_SEC * tracks as u64 }
    }

    /// Whether the recording has to stop now, with `free` bytes left on the drive.
    /// A finished MP4 needs no more of them. What is saved from its packets needs as
    /// much room again as the `written` bytes took.
    pub fn has_to_stop(&mut self, free: u64, written: u64) -> bool {
        self.copy_fits = !is_almost_full(free, written.saturating_add(self.room_for_sound()));
        self.is_over || if self.clip.is_some() { is_almost_full(free, 0) } else { !self.copy_fits }
    }

    pub fn is_over(&self) -> bool {
        self.is_over
    }

    /// Hands the clip on. At the first thing that does not fit it is given up. But
    /// without room to save it from its packets it ends right there: better a clip
    /// that is too short than none.
    fn with<T>(&mut self, step: impl FnOnce(&mut LiveClip) -> Result<T, &'static str>) -> Option<T> {
        if self.is_over {
            return None;
        }
        let why = match step(self.clip.as_mut()?) {
            Ok(done) => return Some(done),
            Err(why) => why,
        };
        if self.copy_fits {
            log::info(LOG, &format!("this recording is saved from its packets: {why}"));
            self.clip = None;
        } else {
            log::info(LOG, &format!("this recording ends here, there is no room to save it from its packets: {why}"));
            self.is_over = true;
        }
        None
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
        packet: &MediaPacket,
        kind: u8,
        data: &[u8],
    ) -> Result<u64, String> {
        let times = [packet.at_100ns, packet.decode_at_100ns, packet.lasts_100ns];
        if !packet.is_video() {
            if !self.sounds.contains(&kind) {
                self.sounds.push(kind);
            }
            put_record(&mut self.sound, kind, times, packet.is_key, data)?;
            self.with(|clip| clip.sound(packet));
            return Ok(at);
        }
        self.span = Some((self.span.map_or(packet.at_100ns, |(from, _)| from), packet.at_100ns));
        let place = at + HEADER_LEN as u64;
        let batches = if has_lengths(self.format.codec) {
            let stored = to_lengths(data);
            if stored.is_empty() {
                return Ok(at);
            }
            at += put_record(file, KIND_PICTURE, times, packet.is_key, &stored)?;
            self.with(|clip| clip.picture(packet, &stored, place))
        } else {
            at += put_record(file, kind, times, packet.is_key, data)?;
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
        self.is_over = false;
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
        file.write_all(&header).map_err(|e| format!("write the recording: {e}"))?;
        done.write_tables(file, self.mdat)?;
        file.flush().and_then(|()| file.get_ref().sync_all()).map_err(|e| format!("save the recording: {e}"))?;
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

#[cfg(test)]
mod tests {
    use super::super::tests::{frame, meta};
    use super::*;
    use crate::test_dir::TestDir;

    const GB: u64 = 1 << 30;

    struct Recorded {
        live: LiveFile,
        file: BufWriter<File>,
        at: u64,
    }

    impl Recorded {
        fn new(dir: &TestDir) -> Self {
            let path = dir.join("a.rec");
            let mut live = LiveFile::from(NewLive::new(&path, &meta()).unwrap());
            let mut file = BufWriter::new(create_new(&path).unwrap());
            let at = live.begin(&mut file).unwrap();
            Self { live, file, at }
        }

        fn pictures(&mut self, range: std::ops::Range<i64>) {
            for n in range.clone() {
                let picture = frame(n, n == range.start, 500);
                let data = picture.data.read().unwrap();
                self.at = self.live.packet(&mut self.file, self.at, &picture, 0, &data).unwrap();
            }
        }

        fn end(&mut self) -> Option<ReadyClip> {
            self.live.end(&mut self.file, self.at).unwrap()
        }
    }

    /// It was stopped once it had taken half of what was free on the drive.
    #[test]
    fn a_recording_stops_only_when_the_drive_is_almost_full() {
        let dir = TestDir::new("live-room");
        let mut r = Recorded::new(&dir);
        r.pictures(0..125);
        assert!(!r.live.has_to_stop(8 * GB, 12 * GB), "it needs no room for a second copy");
        assert!(r.live.has_to_stop(GB - 1, 12 * GB));
        assert!(!r.live.has_to_stop(8 * GB, 12 * GB) && r.end().is_some());
    }

    #[test]
    fn one_that_is_saved_from_its_packets_keeps_the_room_for_it() {
        let dir = TestDir::new("live-copy");
        let mut r = Recorded::new(&dir);
        r.pictures(0..125);
        assert!(!r.live.has_to_stop(20 * GB, 12 * GB));
        r.live.format(StreamFormat { width: 1280, height: 720, ..meta().format() });
        assert!(!r.live.is_over() && !r.live.has_to_stop(20 * GB, 12 * GB));
        assert!(r.live.has_to_stop(12 * GB, 12 * GB));
        assert!(r.end().is_none());
    }

    #[test]
    fn without_that_room_it_ends_where_the_picture_changes() {
        let dir = TestDir::new("live-no-copy");
        let mut r = Recorded::new(&dir);
        r.pictures(0..125);
        assert!(!r.live.has_to_stop(8 * GB, 12 * GB));
        r.live.format(StreamFormat { width: 1280, height: 720, ..meta().format() });
        assert!(r.live.is_over() && r.live.has_to_stop(8 * GB, 12 * GB));
        // Some more come until the recorder has noticed.
        r.pictures(125..140);
        let ready = r.end().expect("what it had is a clip");
        assert_eq!((ready.format, ready.end_100ns - ready.start_100ns), (meta().format(), 125 * super::super::tests::FRAME));
    }
}
