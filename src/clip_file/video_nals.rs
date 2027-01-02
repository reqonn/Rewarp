//! Turns what video encoders deliver into what MP4 and MKV store.

use super::once::Reader;
use crate::config::VideoCodec;
use crate::replay_buffer::MediaPacket;

const OBU_SEQUENCE_HEADER: u8 = 1;
const OBU_TEMPORAL_DELIMITER: u8 = 2;

// ---- H.264 and HEVC ----

/// Position of the next `00 00 01` at or after `from`.
fn find_start_code(data: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(&[a, b, c]) = data.get(at..at + 3) {
        match (a, b, c) {
            (0, 0, 1) => return Some(at),
            // No start code can begin at any of these three bytes.
            (_, _, 2..) => at += 3,
            _ => at += 1,
        }
    }
    None
}

/// The NALs between the start codes, without empty ones.
pub(crate) fn annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut code = find_start_code(data, 0);
    while let Some(at) = code {
        let begin = at + 3;
        code = find_start_code(data, begin);
        let mut nal = &data[begin..code.unwrap_or(data.len())];
        if code.is_some() {
            // That zero belongs to the four-byte start code behind this NAL.
            nal = nal.strip_suffix(&[0]).unwrap_or(nal);
        }
        if !nal.is_empty() {
            nals.push(nal);
        }
    }
    nals
}

/// Takes out the 3 of every `00 00 03`, which only keeps start codes from appearing in data.
pub(super) fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &byte in nal {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

pub(super) enum NalKind {
    Vps,
    Sps,
    Pps,
    Key,
    Other,
}

pub(super) fn nal_kind(codec: VideoCodec, first_byte: u8) -> NalKind {
    match codec {
        VideoCodec::H264 => match first_byte & 31 {
            7 => NalKind::Sps,
            8 => NalKind::Pps,
            5 => NalKind::Key,
            _ => NalKind::Other,
        },
        _ => match (first_byte >> 1) & 63 {
            32 => NalKind::Vps,
            33 => NalKind::Sps,
            34 => NalKind::Pps,
            19..=21 => NalKind::Key,
            _ => NalKind::Other,
        },
    }
}

/// The parameter sets for the file header, collected while frames are converted.
#[derive(Default)]
pub(super) struct ParamSets {
    pub vps: Vec<Vec<u8>>,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    pub av1_header: Vec<u8>,
    /// Leave out later sets that equal the remembered one.
    pub drop_repeats: bool,
}

impl ParamSets {
    /// Data with a length before each NAL, and whether it is a key frame. AV1 stays as it is.
    pub fn convert(&mut self, codec: VideoCodec, data: &[u8]) -> (Vec<u8>, bool) {
        if matches!(codec, VideoCodec::Av1) {
            return (data.to_vec(), false);
        }
        let mut out = Vec::with_capacity(data.len() + 16);
        if find_start_code(data, 0).is_none() {
            if !data.is_empty() {
                push_nal(&mut out, data);
            }
            return (out, false);
        }
        let mut key = false;
        for nal in annex_b_nals(data) {
            let kind = nal_kind(codec, nal[0]);
            key |= matches!(kind, NalKind::Key);
            if !self.belongs_in_header(kind, nal) {
                push_nal(&mut out, nal);
            }
        }
        (out, key)
    }

    /// Remembers the first set of each kind. Later ones may differ, so they stay in the frame.
    fn belongs_in_header(&mut self, kind: NalKind, nal: &[u8]) -> bool {
        let sets = match kind {
            NalKind::Vps => &mut self.vps,
            NalKind::Sps => &mut self.sps,
            NalKind::Pps => &mut self.pps,
            NalKind::Key | NalKind::Other => return false,
        };
        match sets.first() {
            None => {
                sets.push(nal.to_vec());
                true
            }
            Some(first) => self.drop_repeats && first == nal,
        }
    }

    /// A recorded packet as a file stores it, and whether it is a key frame. The data is
    /// empty if the packet held nothing but parameter sets.
    pub fn convert_packet(
        &mut self,
        codec: VideoCodec,
        packet: &MediaPacket,
        reader: &mut Reader,
    ) -> Result<(Vec<u8>, bool), String> {
        let data = reader.bytes(&packet.data)?;
        Ok(self.convert_packet_data(codec, packet, &data))
    }

    pub fn convert_packet_data(&mut self, codec: VideoCodec, packet: &MediaPacket, data: &[u8]) -> (Vec<u8>, bool) {
        let (converted, key) = match codec {
            VideoCodec::Av1 => {
                if self.av1_header.is_empty() {
                    self.av1_header = av1_sequence_header(data).unwrap_or_default();
                }
                (strip_av1_delimiters(data), false)
            }
            _ => self.convert(codec, data),
        };
        (converted, key || packet.is_key)
    }

    /// Whether everything a file header of this codec needs has been seen.
    pub fn complete(&self, codec: VideoCodec) -> bool {
        let both = !self.sps.is_empty() && !self.pps.is_empty();
        match codec {
            VideoCodec::H264 => both,
            VideoCodec::Hevc => both && !self.vps.is_empty(),
            VideoCodec::Av1 => !self.av1_header.is_empty(),
        }
    }
}

/// Everything that is in there, with a length before each piece.
pub(crate) fn to_lengths(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let nals = annex_b_nals(data);
    if nals.is_empty() && find_start_code(data, 0).is_none() {
        push_nal(&mut out, data);
    }
    nals.into_iter().for_each(|nal| push_nal(&mut out, nal));
    out
}

/// The way back. A length takes as much room as a start code.
pub(crate) fn to_start_codes(data: &mut [u8]) {
    let mut rest = data;
    while let Some((head, behind)) = rest.split_first_chunk_mut::<4>() {
        let len = u32::from_be_bytes(*head) as usize;
        if len > behind.len() {
            break;
        }
        *head = [0, 0, 0, 1];
        rest = &mut behind[len..];
    }
}

pub(super) fn push_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend((nal.len() as u32).to_be_bytes());
    out.extend(nal);
}

// ---- AV1 ----

struct Obu {
    kind: u8,
    header_len: usize,
    /// As written in the data; may point beyond its end.
    contents_len: usize,
}

/// The unit at the start of `data`; `None` if its header is cut off or makes no sense.
fn read_obu(data: &[u8]) -> Option<Obu> {
    let first = *data.first()?;
    let mut header_len = if first & 0x04 != 0 { 2 } else { 1 };
    let kind = (first >> 3) & 15;
    let rest = data.get(header_len..)?;
    let has_size = first & 0x02 != 0;
    let contents_len = if has_size {
        let (value, bytes) = read_leb128(rest)?;
        header_len += bytes;
        usize::try_from(value).unwrap_or(usize::MAX)
    } else {
        rest.len()
    };
    Some(Obu { kind, header_len, contents_len })
}

/// The number and how many bytes it takes.
fn read_leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// The first sequence header in its plainest form: `0A`, size, contents.
pub(crate) fn av1_sequence_header(data: &[u8]) -> Option<Vec<u8>> {
    let mut rest = data;
    loop {
        let obu = read_obu(rest)?;
        let contents = rest.get(obu.header_len..)?;
        let (contents, behind) = contents.split_at_checked(obu.contents_len)?;
        if obu.kind == OBU_SEQUENCE_HEADER {
            // The size has to fit in one byte.
            let size = u8::try_from(contents.len()).ok().filter(|size| *size < 128)?;
            return Some([&[0x0A, size], contents].concat());
        }
        rest = behind;
    }
}

/// The data without temporal delimiters, which MP4 and MKV forbid.
pub(super) fn strip_av1_delimiters(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut rest = data;
    while !rest.is_empty() {
        let Some(obu) = read_obu(rest) else {
            // Unknown bytes are the decoder's business, not a reason to lose them.
            out.extend(rest);
            break;
        };
        let end = obu.header_len.saturating_add(obu.contents_len).min(rest.len());
        let (unit, behind) = rest.split_at(end);
        if obu.kind != OBU_TEMPORAL_DELIMITER {
            out.extend(unit);
        }
        rest = behind;
    }
    out
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn nals_are_split_at_both_kinds_of_start_code() {
        let data = [0, 0, 0, 1, 0x67, 0xAA, 0, 0, 1, 0x68, 0xBB];
        assert_eq!(annex_b_nals(&data), [[0x67, 0xAA], [0x68, 0xBB]]);
        assert!(annex_b_nals(&[1, 2, 3, 4]).is_empty());
        assert!(annex_b_nals(&[0, 0, 1, 0, 0, 0, 1]).is_empty());
        assert_eq!(annex_b_nals(&[0, 0, 1, 9, 0, 0, 0, 1, 8]), [[9], [8]]);
        assert!(annex_b_nals(&[0, 0]).is_empty());
    }

    #[test]
    fn first_sets_go_to_the_header_and_later_ones_stay() {
        let mut sets = ParamSets::default();
        let first = [0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2];
        assert_eq!(sets.convert(VideoCodec::H264, &first), (vec![], false));
        assert!(sets.complete(VideoCodec::H264));

        let key = [0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 7];
        let expected = vec![0, 0, 0, 2, 0x67, 1, 0, 0, 0, 2, 0x65, 7];
        assert_eq!(sets.convert(VideoCodec::H264, &key), (expected, true));

        sets.drop_repeats = true;
        assert_eq!(sets.convert(VideoCodec::H264, &key).0, [0, 0, 0, 2, 0x65, 7]);
        let changed = [0, 0, 1, 0x67, 9];
        assert_eq!(sets.convert(VideoCodec::H264, &changed).0, [0, 0, 0, 2, 0x67, 9]);
    }

    #[test]
    fn hevc_key_frames_and_plain_data() {
        let mut sets = ParamSets::default();
        for (kind, key) in [(18, false), (19, true), (20, true), (21, true), (22, false)] {
            assert_eq!(sets.convert(VideoCodec::Hevc, &[0, 0, 1, kind << 1, 1]).1, key);
        }
        let plain = sets.convert(VideoCodec::H264, &[0x65, 1, 2]);
        assert_eq!(plain, (vec![0, 0, 0, 3, 0x65, 1, 2], false));
        assert_eq!(sets.convert(VideoCodec::Av1, &[0, 0, 1, 5]), (vec![0, 0, 1, 5], false));
    }

    #[test]
    fn escape_bytes_are_removed() {
        assert_eq!(unescape(&[1, 0, 0, 3, 0, 0, 3, 1]), [1, 0, 0, 0, 0, 1]);
        assert_eq!(unescape(&[0, 3, 0, 0]), [0, 3, 0, 0]);
    }

    #[test]
    fn av1_headers_and_delimiters() {
        let delimiter = [0x12, 0];
        let header = [0x0A, 2, 7, 8];
        let frame = [0x32, 3, 1, 2, 3];
        let data = [&delimiter[..], &header, &frame].concat();
        assert_eq!(av1_sequence_header(&data).unwrap(), header);
        assert_eq!(strip_av1_delimiters(&data), [&header[..], &frame].concat());

        // Extension byte, a size in two bytes, no size at all.
        assert_eq!(av1_sequence_header(&[0x0E, 0, 0x82, 0, 7, 8]).unwrap(), header);
        assert_eq!(av1_sequence_header(&[0x08, 7, 8]).unwrap(), header);
        // Missing, too long, cut off, endless size.
        assert_eq!(av1_sequence_header(&frame), None);
        assert_eq!(av1_sequence_header(&[&[0x08][..], &[0; 128]].concat()), None);
        assert_eq!(av1_sequence_header(&header[..3]), None);
        assert_eq!(av1_sequence_header(&[0x0A, 255, 255, 255, 255, 255, 255, 255, 255, 1]), None);

        for cut in 0..data.len() {
            strip_av1_delimiters(&data[..cut]);
            av1_sequence_header(&data[..cut]);
        }
        assert_eq!(strip_av1_delimiters(&[0x32, 9, 1]), [0x32, 9, 1]);
        assert!(strip_av1_delimiters(&[0x12, 9, 1]).is_empty());
    }
}
