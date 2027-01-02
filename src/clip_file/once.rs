//! Reads a long recording from front to back only once while it is saved. A
//! hard disk needs many minutes per hour of recording to look for every packet,
//! and again for every sound track. So the file is read in big pieces, and its
//! sound is put aside into a small file on the way.

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use super::{TempFile, WRITE_BUFFER};
use crate::replay_buffer::{MediaPacket, PacketData};

const PIECE: usize = 16 << 20;
const SPARE_SPACE: u64 = 1 << 30;

/// The packets of a recording file one after the other.
#[derive(Default)]
pub(super) struct Reader {
    file: Option<Arc<File>>,
    start: u64,
    piece: Vec<u8>,
}

impl Reader {
    pub fn bytes<'a>(&'a mut self, data: &'a PacketData) -> Result<Cow<'a, [u8]>, String> {
        let (PacketData::File { file, offset, len } | PacketData::Lengths { file, offset, len }) = data else {
            return data.read();
        };
        let same = self.file.as_ref().is_some_and(|known| Arc::ptr_eq(known, file));
        // Going back for a single packet must not cost a whole piece.
        let behind = same && *offset < self.start;
        if !behind && self.place(same, *offset, *len).is_none() {
            // An unreadable spot elsewhere in the piece is no harm to this packet.
            self.piece.resize(PIECE, 0);
            let got = data.read_on(&mut self.piece).unwrap_or(0);
            self.piece.truncate(got);
            (self.file, self.start) = (Some(file.clone()), *offset);
        }
        match self.place(!behind, *offset, *len) {
            Some(place) if matches!(data, PacketData::Lengths { .. }) => {
                let mut bytes = self.piece[place].to_vec();
                super::to_start_codes(&mut bytes);
                Ok(Cow::Owned(bytes))
            }
            Some(place) => Ok(Cow::Borrowed(&self.piece[place])),
            None => data.read(),
        }
    }

    fn place(&self, same: bool, offset: u64, len: u32) -> Option<std::ops::Range<usize>> {
        let from = usize::try_from(offset.checked_sub(self.start)?).ok()?;
        let to = from.checked_add(len as usize)?;
        (same && to <= self.piece.len()).then_some(from..to)
    }
}

/// The sound of a recording on its way into a file of its own.
pub(super) struct SoundAside {
    /// All sound packets in their order. Those that were put aside point there.
    packets: Vec<MediaPacket>,
    /// Which of them come next, by their place in the recording.
    order: Vec<usize>,
    next: usize,
    w: BufWriter<File>,
    made: Arc<File>,
    end: u64,
    /// Goes when the sound is no longer needed.
    _temp: TempFile,
}

fn in_one_file(packets: &[MediaPacket]) -> bool {
    let mut files = packets.iter().filter_map(|p| match &p.data {
        PacketData::File { file, .. } | PacketData::Lengths { file, .. } => Some(file),
        PacketData::Memory(_) => None,
    });
    let first = files.next();
    files.all(|file| first.is_some_and(|first| Arc::ptr_eq(first, file)))
}

fn place_of(packet: &MediaPacket) -> u64 {
    match packet.data {
        PacketData::File { offset, .. } | PacketData::Lengths { offset, .. } => offset,
        PacketData::Memory(_) => 0,
    }
}

impl SoundAside {
    /// `None` when there is nothing to gain or no room for it: then the sound
    /// is read where it is.
    pub fn begin(packets: &[MediaPacket], clip: &Path, ending: &str) -> Option<Self> {
        let in_file = |p: &MediaPacket| matches!(p.data, PacketData::File { .. });
        // A long instant replay is in several files, each with places of its own.
        if !packets.iter().any(|p| !p.is_video() && in_file(p)) || !in_one_file(packets) {
            return None;
        }
        // The sound counts twice: put aside, and as the tracks made of it.
        let room = |p: &MediaPacket| p.data.len() as u64 * if p.is_video() { 1 } else { 2 };
        let all: u64 = packets.iter().map(room).sum();
        let free = clip.parent().and_then(crate::library::room_on_drive);
        if free.is_some_and(|free| free < all.saturating_add(SPARE_SPACE)) {
            return None;
        }
        // Never one that is there: it would belong to somebody else.
        let file = File::create_new(clip.with_extension(ending)).ok()?;
        let temp = TempFile::beside(clip, ending);
        let made = Arc::new(File::open(&temp.path).ok()?);
        let packets: Vec<_> = packets.iter().filter(|p| !p.is_video()).cloned().collect();
        let mut order: Vec<_> = (0..packets.len()).filter(|&i| in_file(&packets[i])).collect();
        order.sort_by_key(|&i| place_of(&packets[i]));
        let w = BufWriter::with_capacity(WRITE_BUFFER, file);
        Some(Self { packets, order, next: 0, w, made, end: 0, _temp: temp })
    }

    /// Puts aside all sound that lies before this packet in the recording.
    pub fn until(&mut self, packet: &MediaPacket, reader: &mut Reader) -> Result<(), String> {
        self.until_place(place_of(packet), reader)
    }

    fn until_place(&mut self, place: u64, reader: &mut Reader) -> Result<(), String> {
        while let Some(&index) = self.order.get(self.next) {
            let packet = &mut self.packets[index];
            if place_of(packet) >= place {
                break;
            }
            let bytes = reader.bytes(&packet.data)?;
            let data = if let Some(silence) = PacketData::silence(&bytes) {
                silence
            } else {
                self.w.write_all(&bytes).map_err(|e| format!("put sound aside: {e}"))?;
                let len = bytes.len() as u32;
                self.end += u64::from(len);
                PacketData::File { file: self.made.clone(), offset: self.end - u64::from(len), len }
            };
            packet.data = data;
            self.next += 1;
        }
        Ok(())
    }

    /// Puts the rest aside too. From now on the packets can be read.
    pub fn finish(&mut self, reader: &mut Reader) -> Result<(), String> {
        self.until_place(u64::MAX, reader)?;
        self.w.flush().map_err(|e| format!("put sound aside: {e}"))
    }

    pub fn packets(&self) -> &[MediaPacket] {
        &self.packets
    }
}

/// Without it the sound is read where it is, so a failure only costs time.
pub(super) fn or_without(aside: &mut Option<SoundAside>, step: impl FnOnce(&mut SoundAside) -> Result<(), String>) {
    if let Some(Err(e)) = aside.as_mut().map(step) {
        crate::log::warn("save", &format!("saving takes longer: {e}"));
        *aside = None;
    }
}

#[cfg(test)]
mod unit {
    use super::super::sound_track_names;
    use super::super::tests::{recording, save};
    use super::*;
    use crate::config::VideoCodec;
    use crate::replay_buffer::MediaTrack;
    use crate::test_dir::TestDir;

    /// The same packets, but in a file with something between them.
    fn in_a_file(path: &Path, packets: &[MediaPacket]) -> Vec<MediaPacket> {
        let mut bytes = Vec::new();
        let places: Vec<u64> = packets
            .iter()
            .map(|p| {
                bytes.extend([7; 30]);
                bytes.extend_from_slice(&p.data.read().unwrap());
                (bytes.len() - p.data.len()) as u64
            })
            .collect();
        std::fs::write(path, bytes).unwrap();
        let file = Arc::new(File::open(path).unwrap());
        let moved = |(p, offset): (&MediaPacket, u64)| MediaPacket {
            data: PacketData::File { file: file.clone(), offset, len: p.data.len() as u32 },
            ..p.clone()
        };
        packets.iter().zip(places).map(moved).collect()
    }

    #[test]
    fn a_recording_file_makes_the_same_clip_as_memory() {
        let dir = TestDir::new("read-once");
        let mut packets = recording(VideoCodec::H264);
        // Side by side, like in a real one.
        packets.sort_by_key(|p| p.at_100ns);
        let filed = in_a_file(&dir.join("spool"), &packets);
        for ending in ["mp4", "mkv"] {
            let saved = |name: &str, packets: &[MediaPacket]| {
                let path = dir.join(format!("{name}.{ending}"));
                save(&path, packets, VideoCodec::H264, true);
                assert!(sound_track_names(&path).len() > 1);
                std::fs::read(path).unwrap()
            };
            assert!(saved("memory", &packets) == saved("file", &filed), "{ending}");
        }
        let left: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 5, "no temporary files stay: {left:?}");
    }

    #[test]
    fn sound_put_aside_stays_the_same_in_any_order() {
        let dir = TestDir::new("aside");
        let mut packets = in_a_file(&dir.join("spool"), &recording(VideoCodec::H264));
        packets.reverse();
        let mut aside = SoundAside::begin(&packets, &dir.join("clip.mp4"), "sound.mp4.tmp").unwrap();
        let mut reader = Reader::default();
        for picture in packets.iter().filter(|p| p.is_video()) {
            aside.until(picture, &mut reader).unwrap();
            assert_eq!(reader.bytes(&picture.data).unwrap(), picture.data.read().unwrap());
        }
        aside.finish(&mut reader).unwrap();
        let sounds: Vec<_> = packets.iter().filter(|p| !p.is_video()).collect();
        assert_eq!(aside.packets().len(), sounds.len());
        for (kept, sound) in aside.packets().iter().zip(sounds) {
            assert_eq!((kept.track, kept.at_100ns), (sound.track, sound.at_100ns));
            assert!(kept.data.read().unwrap() == sound.data.read().unwrap());
        }
    }

    #[test]
    fn a_file_that_ends_early_is_an_error_only_at_its_end() {
        let dir = TestDir::new("cut-off");
        let path = dir.join("spool");
        std::fs::write(&path, [5; 100]).unwrap();
        let file = Arc::new(File::open(&path).unwrap());
        let data = |offset, len| PacketData::File { file: file.clone(), offset, len };
        let mut reader = Reader::default();
        assert_eq!(&*reader.bytes(&data(10, 90)).unwrap(), [5; 90]);
        assert_eq!(&*reader.bytes(&data(0, 10)).unwrap(), [5; 10]);
        assert!(reader.bytes(&data(50, 51)).is_err());
        assert_eq!(&*reader.bytes(&data(99, 1)).unwrap(), [5]);
        assert!(reader.bytes(&data(1000, 1)).is_err());
    }

    #[test]
    fn several_files_make_the_same_clip_as_memory() {
        let dir = TestDir::new("replay-files");
        let mut packets = recording(VideoCodec::H264);
        packets.sort_by_key(|p| p.at_100ns);
        let (first, second) = packets.split_at(packets.len() / 2);
        let mut filed = in_a_file(&dir.join("one"), first);
        filed.extend(in_a_file(&dir.join("two"), second));
        assert!(SoundAside::begin(&filed, &dir.join("x.mp4"), "x.tmp").is_none());
        let saved = |name: &str, packets: &[MediaPacket]| {
            save(&dir.join(name), packets, VideoCodec::H264, true);
            std::fs::read(dir.join(name)).unwrap()
        };
        assert!(saved("memory.mp4", &packets) == saved("files.mp4", &filed));
    }

    #[test]
    fn a_file_of_that_name_is_left_alone() {
        let dir = TestDir::new("aside-taken");
        let packets = in_a_file(&dir.join("spool"), &recording(VideoCodec::H264));
        std::fs::write(dir.join("clip.x.tmp"), "mine").unwrap();
        assert!(SoundAside::begin(&packets, &dir.join("clip.mp4"), "x.tmp").is_none());
        assert_eq!(std::fs::read(dir.join("clip.x.tmp")).unwrap(), b"mine");
    }

    #[test]
    fn clips_from_memory_need_no_file() {
        let packets = recording(VideoCodec::H264);
        assert!(packets.iter().any(|p| p.track != MediaTrack::Video));
        assert!(SoundAside::begin(&packets, Path::new("nowhere.mp4"), "x").is_none());
    }
}
