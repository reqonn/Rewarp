//! What a decoder has to know before a clip's first picture: its parameter sets. They are in
//! the file's header, and often once more in front of key frames. Pictures that are made again
//! can bring others, so here is found out whether they are the same.

use std::io::{Read, Seek, SeekFrom};

use super::mp4_boxes::VISUAL_ENTRY;
use super::mp4_parse::{be32, boxes};
use super::video_nals::{annex_b_nals, av1_sequence_header, nal_kind, push_nal, strip_av1_delimiters, unescape, NalKind};
use super::FileSample;
use crate::config::VideoCodec;

/// `stsd` begins with its own header, a version and a count, then comes the first entry.
const ENTRY: usize = 16;
/// Units in front of a picture. More than a few means that it is no picture.
const MOST_UNITS: usize = 32;
/// Where an AV1 key frame has its sequence header, if it has one.
const AV1_HEAD: u64 = 256;
/// A key frame is never larger. A damaged table may say so.
const LARGEST_KEY_FRAME: u32 = 64 << 20;

pub(super) struct Setup {
    pub codec: VideoCodec,
    /// VPS, SPS and PPS, or the sequence header of AV1.
    sets: Vec<Vec<u8>>,
}

/// How a key frame begins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct KeyHead {
    /// Nothing behind it needs anything before it.
    pub opens: bool,
    pub has_sets: bool,
}

impl Setup {
    /// `None` if the pictures cannot be made again: a format we do not write, more than
    /// 8 bits, or a header that is not as usual.
    pub fn read(stsd: &[u8]) -> Option<Self> {
        if be32(stsd, 12)? != 1 {
            return None;
        }
        let size = be32(stsd, ENTRY)? as usize;
        let entry = stsd.get(ENTRY..)?.get(..size)?;
        let (codec, tag) = match entry.get(4..8)? {
            b"avc1" | b"avc3" => (VideoCodec::H264, b"avcC"),
            b"hvc1" | b"hev1" => (VideoCodec::Hevc, b"hvcC"),
            b"av01" => (VideoCodec::Av1, b"av1C"),
            _ => return None,
        };
        let (_, config) = boxes(entry.get(8 + VISUAL_ENTRY..)?).find(|(found, _)| found == tag)?;
        let sets = match codec {
            VideoCodec::H264 => h264_sets(config)?,
            VideoCodec::Hevc => hevc_sets(config)?,
            VideoCodec::Av1 => av1_sets(config)?,
        };
        (!sets.is_empty()).then_some(Setup { codec, sets })
    }

    /// Whether the clip's own sets are right for a new key frame too. AV1 always has its
    /// own in front, which every decoder is used to.
    pub fn fits(&self, packet: &[u8]) -> bool {
        if self.codec == VideoCodec::Av1 {
            return true;
        }
        let same = |new: &[u8], own: &[u8]| without_level(self.codec, new) == without_level(self.codec, own);
        let new: Vec<&[u8]> = annex_b_nals(packet).into_iter().filter(|nal| self.is_set(nal)).collect();
        new.len() == self.sets.len() && new.iter().zip(&self.sets).all(|(new, own)| same(new, own))
    }

    fn is_set(&self, nal: &[u8]) -> bool {
        matches!(nal_kind(self.codec, nal[0]), NalKind::Vps | NalKind::Sps | NalKind::Pps)
    }

    /// A new packet as the file stores it. If the clip's own sets are right for it, they take
    /// the place of the ones it brings.
    pub fn stored(&self, packet: &[u8], fits: bool) -> Vec<u8> {
        if self.codec == VideoCodec::Av1 {
            return strip_av1_delimiters(packet);
        }
        let mut out = Vec::with_capacity(packet.len() + 64);
        let mut own = fits.then(|| self.in_front());
        for nal in annex_b_nals(packet) {
            if fits && self.is_set(nal) {
                out.extend(own.take().unwrap_or_default());
            } else {
                push_nal(&mut out, nal);
            }
        }
        out
    }

    /// The clip's sets as they stand in front of a key frame.
    fn in_front(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for set in &self.sets {
            match self.codec {
                VideoCodec::Av1 => out.extend(set),
                _ => push_nal(&mut out, set),
            }
        }
        out
    }

    /// A stored key frame with the clip's sets in front.
    pub fn with_sets(&self, frame: &[u8]) -> Vec<u8> {
        // A unit that only separates pictures has to stay the first one.
        let separator = match (self.codec, frame.get(4)) {
            (VideoCodec::H264, Some(first)) => first & 31 == 9,
            (VideoCodec::Hevc, Some(first)) => first >> 1 & 63 == 35,
            _ => false,
        };
        let at = if separator { be32(frame, 0).map_or(0, |len| (len as usize).saturating_add(4)).min(frame.len()) } else { 0 };
        [&frame[..at], &self.in_front(), &frame[at..]].concat()
    }

    /// Looks at a key frame in the file, only as far as its first picture. `None` if this is
    /// none.
    pub fn key_head(&self, file: &mut (impl Read + Seek), frame: &FileSample) -> Option<KeyHead> {
        if frame.size > LARGEST_KEY_FRAME {
            return None;
        }
        if self.codec == VideoCodec::Av1 {
            file.seek(SeekFrom::Start(frame.offset)).ok()?;
            let mut head = Vec::new();
            file.take(u64::from(frame.size).min(AV1_HEAD)).read_to_end(&mut head).ok()?;
            return Some(KeyHead { opens: true, has_sets: av1_sequence_header(&head).is_some() });
        }
        let end = frame.offset.checked_add(u64::from(frame.size))?;
        let (mut at, mut has_sets) = (frame.offset, false);
        for _ in 0..MOST_UNITS {
            let mut head = [0; 5];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut head).ok()?;
            at = at + 4 + u64::from(be32(&head, 0)?);
            if at > end {
                return None;
            }
            match nal_kind(self.codec, head[4]) {
                NalKind::Vps | NalKind::Sps | NalKind::Pps => has_sets = true,
                // Pictures of the kind 21 may be followed by some that build on earlier ones.
                NalKind::Key => {
                    let opens = self.codec == VideoCodec::H264 || head[4] >> 1 & 63 != 21;
                    return Some(KeyHead { opens, has_sets });
                }
                NalKind::Other if is_picture(self.codec, head[4]) => return Some(KeyHead { opens: false, has_sets }),
                NalKind::Other => {}
            }
        }
        None
    }
}

fn is_picture(codec: VideoCodec, first_byte: u8) -> bool {
    match codec {
        VideoCodec::H264 => (1..=5).contains(&(first_byte & 31)),
        _ => first_byte >> 1 & 63 < 32,
    }
}

/// Which level a stream is said to have depends on its bitrate, and changes nothing about how
/// it is decoded.
fn without_level(codec: VideoCodec, nal: &[u8]) -> Vec<u8> {
    let mut plain = unescape(nal);
    // Where the profile is, and how far behind it the level.
    let (profile, level) = match (codec, nal_kind(codec, nal[0])) {
        (VideoCodec::H264, NalKind::Sps) => (None, 3),
        (VideoCodec::Hevc, NalKind::Vps) => (Some(6), 17),
        (VideoCodec::Hevc, NalKind::Sps) => (Some(3), 14),
        _ => return plain,
    };
    if let Some(byte) = plain.get_mut(level) {
        *byte = 0;
    }
    // HEVC has two tiers of levels, said in one bit in front of the profile.
    if let Some(byte) = profile.and_then(|at: usize| plain.get_mut(at)) {
        *byte &= !0x20;
    }
    plain
}

/// `count` sets, each with its length in 16 bits, and what follows them.
fn read_sets(mut data: &[u8], count: usize) -> Option<(Vec<Vec<u8>>, &[u8])> {
    let mut sets = Vec::new();
    for _ in 0..count {
        let (len, rest) = data.split_first_chunk::<2>()?;
        let (set, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))?;
        if set.is_empty() {
            return None;
        }
        sets.push(set.to_vec());
        data = rest;
    }
    Some((sets, data))
}

fn h264_sets(config: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (&[_, profile, _, _, lengths, count], rest) = config.split_first_chunk::<6>()?;
    // Baseline, Main, Extended and High have 8 bits and ordinary colours.
    if ![66, 77, 88, 100].contains(&profile) || lengths & 3 != 3 {
        return None;
    }
    let (mut sets, rest) = read_sets(rest, usize::from(count & 31))?;
    let (&count, rest) = rest.split_first()?;
    let (pps, _) = read_sets(rest, usize::from(count))?;
    if sets.is_empty() || pps.is_empty() {
        return None;
    }
    sets.extend(pps);
    Some(sets)
}

fn hevc_sets(config: &[u8]) -> Option<Vec<Vec<u8>>> {
    // Profile 1 is Main: 8 bits and ordinary colours.
    if config.get(1)? & 31 != 1 || config.get(21)? & 3 != 3 {
        return None;
    }
    let mut rest = config.get(23..)?;
    let mut sets = Vec::new();
    for _ in 0..*config.get(22)? {
        let (&[kind, high, low], behind) = rest.split_first_chunk::<3>()?;
        let (found, behind) = read_sets(behind, usize::from(u16::from_be_bytes([high, low])))?;
        // Remarks can be in there too.
        if (32..=34).contains(&(kind & 63)) {
            sets.extend(found);
        }
        rest = behind;
    }
    let has = |kind: u8| sets.iter().any(|set| set[0] >> 1 & 63 == kind);
    (has(32) && has(33) && has(34)).then_some(sets)
}

fn av1_sets(config: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (&[_, profile, depth, _], header) = config.split_first_chunk::<4>()?;
    // Profile 0, 8 bits, both colours at half the size.
    if profile >> 5 != 0 || depth & 0x7C != 0x0C {
        return None;
    }
    Some(vec![av1_sequence_header(header)?])
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::super::mp4_boxes::{box_bytes, video_description, video_stsd};
    use super::super::tests::{frame_data, CODECS};
    use super::super::video_nals::ParamSets;
    use super::*;

    /// The header of a clip that begins with this packet.
    fn header(codec: VideoCodec, packet: &[u8]) -> Vec<u8> {
        let mut params = ParamSets::default();
        match codec {
            VideoCodec::Av1 => params.av1_header = av1_sequence_header(packet).unwrap(),
            _ => drop(params.convert(codec, packet)),
        }
        video_description(codec, 640, 360, &params)
    }

    fn setup(codec: VideoCodec) -> Setup {
        Setup::read(&header(codec, &frame_data(codec, true, 0))).unwrap()
    }

    fn head(setup: &Setup, data: &[u8]) -> Option<KeyHead> {
        let frame = FileSample { offset: 3, size: data.len() as u32, lasts: 1, shown_later: 0, is_key: true };
        setup.key_head(&mut Cursor::new([&[9; 3], data].concat()), &frame)
    }

    #[test]
    fn a_packet_of_the_same_encoder_fits() {
        for codec in CODECS {
            let setup = setup(codec);
            assert_eq!(setup.sets.len(), [1, 2, 3][usize::from(codec != VideoCodec::Av1) + usize::from(codec == VideoCodec::Hevc)]);
            assert!(setup.fits(&frame_data(codec, true, 5)));
            // AV1 always brings its own, so it never has to be the same.
            assert_eq!(setup.fits(&frame_data(codec, false, 5)), codec == VideoCodec::Av1);
        }
    }

    #[test]
    fn only_the_level_may_differ() {
        // Every byte of the sets changed on its own. For HEVC the level is behind the escapes.
        for (codec, sets, level) in [(VideoCodec::H264, 4..17, 7), (VideoCodec::Hevc, 4..37, 28)] {
            let setup = setup(codec);
            let packet = frame_data(codec, true, 5);
            for i in sets {
                let mut other = packet.clone();
                other[i] ^= 0x10;
                let same_units = annex_b_nals(&other).len() == annex_b_nals(&packet).len();
                if same_units {
                    assert_eq!(setup.fits(&other), i == level, "{codec:?} byte {i}");
                }
            }
        }
        let setup = setup(VideoCodec::H264);
        let mut packet = frame_data(VideoCodec::H264, true, 5);
        packet[7] = 0x33;
        assert!(setup.fits(&packet));
        let first = setup.stored(&packet, true);
        assert_eq!(first[4..8], [0x67, 0x64, 0, 0x2A], "the clip's own level");
        assert_eq!(setup.stored(&packet, false)[4..8], [0x67, 0x64, 0, 0x33]);
    }

    #[test]
    fn formats_that_cannot_be_made_again() {
        let avc = |config: &[u8]| video_stsd(VideoCodec::H264, 64, 64, &box_bytes(*b"avcC", config));
        let good = [1, 100, 0, 42, 0xFF, 0xE1, 0, 4, 0x67, 100, 0, 42, 1, 0, 2, 0x68, 1];
        assert!(Setup::read(&avc(&good)).is_some());
        for (at, value) in [(1, 110), (1, 244), (4, 0xFD), (5, 0xE0), (12, 0), (7, 0), (7, 200)] {
            let mut other = good;
            other[at] = value;
            assert!(Setup::read(&avc(&other)).is_none(), "byte {at}");
        }
        let hevc = header(VideoCodec::Hevc, &frame_data(VideoCodec::Hevc, true, 0));
        let config = hevc.windows(4).position(|w| w == b"hvcC").unwrap() + 4;
        // Main 10, and lengths of two bytes.
        for (at, value) in [(1, 2), (21, 0x0D)] {
            let mut other = hevc.clone();
            other[config + at] = value;
            assert!(Setup::read(&other).is_none());
        }
        let av1 = header(VideoCodec::Av1, &frame_data(VideoCodec::Av1, true, 0));
        let config = av1.windows(4).position(|w| w == b"av1C").unwrap() + 4;
        let mut ten_bits = av1.clone();
        ten_bits[config + 2] |= 0x40;
        assert!(Setup::read(&ten_bits).is_none());
        for whole in [hevc, av1, avc(&good)] {
            assert!(Setup::read(&whole).is_some());
            for cut in 0..whole.len() {
                assert!(Setup::read(&whole[..cut]).is_none());
            }
            // Nothing that is wrong in a header may panic.
            for at in 0..whole.len() {
                for value in [0, 1, 0x7F, 0xFF] {
                    let mut wrong = whole.clone();
                    wrong[at] = value;
                    if let Some(setup) = Setup::read(&wrong) {
                        setup.fits(&frame_data(setup.codec, true, 0));
                    }
                }
            }
        }
    }

    #[test]
    fn a_key_frame_tells_whether_it_opens() {
        for codec in CODECS {
            let setup = setup(codec);
            let packet = frame_data(codec, true, 5);
            let whole = setup.stored(&packet, false);
            assert_eq!(head(&setup, &whole), Some(KeyHead { opens: true, has_sets: true }));
            let bare = whole[setup.in_front().len()..].to_vec();
            assert_eq!(head(&setup, &bare), Some(KeyHead { opens: true, has_sets: false }));
            assert_eq!(setup.with_sets(&bare), whole);
        }
        // An open one, one with a unit in front that separates pictures, and no key frame.
        let setup = setup(VideoCodec::Hevc);
        let unit = |kind: u8| vec![0, 0, 0, 3, kind << 1, 1, 0x80];
        assert_eq!(head(&setup, &unit(21)), Some(KeyHead { opens: false, has_sets: false }));
        assert_eq!(head(&setup, &unit(1)), Some(KeyHead { opens: false, has_sets: false }));
        let separated = [unit(35), unit(19)].concat();
        assert_eq!(head(&setup, &separated), Some(KeyHead { opens: true, has_sets: false }));
        assert_eq!(setup.with_sets(&separated), [unit(35), setup.in_front(), unit(19)].concat());
        // Damaged ones.
        for broken in [&[][..], &[0, 0], &[0, 0, 0, 99, 38, 1], &[0xFF; 9], &unit(35).repeat(40)] {
            assert_eq!(head(&setup, broken), None);
            let _ = setup.with_sets(broken);
        }
    }
}
