//! Finished video packets: getting them out of the encoder and making sure
//! every key frame can start a clip.

use super::*;
use crate::mf;
use crate::ring_buffer::PacketTrack;
use std::borrow::Cow;
use std::ops::ControlFlow;
use windows::core::Result;
use windows::Win32::Foundation::E_UNEXPECTED;

const FIRST_BUFFER: u32 = 512 << 10;
const LARGEST_BUFFER: u32 = 32 << 20;
/// An encoder that changes its output more often than this is broken.
const MOST_FORMAT_CHANGES: u32 = 4;
/// Players do not like packets shorter than a millisecond.
const SHORTEST_100NS: i64 = 10_000;

/// Collects every packet the encoder has finished.
///
/// `times` are the capture times of the pictures inside the encoder, oldest
/// first. `ready` is how many packets an asynchronous encoder has announced;
/// `None` for a synchronous one, which is asked until it wants more pictures.
///
/// Safety: must run on the thread that feeds the encoder.
pub(super) unsafe fn drain_encoder(
    encoder: &mut HardwareEncoder,
    start_qpc: i64,
    duration: i64,
    times: &mut VecDeque<i64>,
    mut ready: Option<&mut usize>,
) -> Vec<EncodedPacket> {
    let mut packets = Vec::new();
    let mut output = Output::default();
    let mut format_changes = 0;

    while ready.as_deref() != Some(&0) {
        let flow = match output.pull(&encoder.mft) {
            Pulled::Finished(sample) => {
                count_down(&mut ready);
                let captured = times.pop_front();
                let got_one = sample.is_some();
                let clock = Clock { start_qpc, duration, captured };
                packets.extend(sample.and_then(|s| to_packet(&s, encoder, &clock)));
                // A synchronous encoder that "finishes" nothing could do so forever.
                keep_going(got_one || ready.is_some())
            }
            Pulled::WantsInput => {
                count_down(&mut ready);
                keep_going(ready.is_some())
            }
            Pulled::NewFormat => {
                format_changes += 1;
                keep_going(format_changes <= MOST_FORMAT_CHANGES && accept_format(encoder).is_ok())
            }
            Pulled::BufferTooSmall => keep_going(output.grow()),
            Pulled::NotReady => {
                // Some encoders (Intel) use up an announcement for a new format
                // and announce the packet again. Without this the count would
                // stay one too high for good.
                count_down(&mut ready);
                ControlFlow::Break(())
            }
            Pulled::Failed => ControlFlow::Break(()),
        };
        if flow.is_break() {
            break;
        }
    }
    packets
}

fn keep_going(yes: bool) -> ControlFlow<()> {
    if yes {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}

fn count_down(ready: &mut Option<&mut usize>) {
    if let Some(count) = ready {
        **count = count.saturating_sub(1);
    }
}

/// Takes the output format the encoder now offers.
///
/// Safety: as for `drain_encoder`.
unsafe fn accept_format(encoder: &mut HardwareEncoder) -> Result<()> {
    let format = encoder.mft.GetOutputAvailableType(0, 0)?;
    encoder.mft.SetOutputType(0, &format, 0)?;
    if let Some(units) = mf::sequence_header(&format) {
        encoder.setup.announced(units);
    }
    Ok(())
}

// ---- Asking the encoder ----

enum Pulled {
    Finished(Option<IMFSample>),
    WantsInput,
    NewFormat,
    BufferTooSmall,
    /// Asked although no packet was announced.
    NotReady,
    Failed,
}

/// Where the next packet goes, for encoders that do not bring their own memory.
#[derive(Default)]
struct Output {
    /// 0 = whatever the encoder asks for.
    size: u32,
}

impl Output {
    /// Safety: as for `drain_encoder`.
    unsafe fn pull(&mut self, mft: &IMFTransform) -> Pulled {
        let Ok(sample) = self.sample_for(mft) else {
            return Pulled::Failed;
        };
        let mut buffer = MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(sample), ..Default::default() };
        let mut status = 0;
        let result = mft.ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status);
        // Windows' struct releases nothing by itself: take both out always.
        let sample = ManuallyDrop::take(&mut buffer.pSample);
        drop(ManuallyDrop::take(&mut buffer.pEvents));

        let Err(e) = result else { return Pulled::Finished(sample) };
        match e.code() {
            MF_E_TRANSFORM_NEED_MORE_INPUT => Pulled::WantsInput,
            MF_E_TRANSFORM_STREAM_CHANGE => Pulled::NewFormat,
            MF_E_BUFFERTOOSMALL => Pulled::BufferTooSmall,
            E_UNEXPECTED => Pulled::NotReady,
            _ => {
                crate::log::warn_once("capture", &format!("the encoder failed: {e}"));
                Pulled::Failed
            }
        }
    }

    /// `None` if the encoder brings its own samples.
    ///
    /// Safety: as for `drain_encoder`.
    unsafe fn sample_for(&mut self, mft: &IMFTransform) -> Result<Option<IMFSample>> {
        let wants = mft.GetOutputStreamInfo(0)?;
        if wants.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0 {
            return Ok(None);
        }
        self.size = self.size.max(wants.cbSize).max(FIRST_BUFFER);
        let sample = MFCreateSample()?;
        sample.AddBuffer(&MFCreateMemoryBuffer(self.size)?)?;
        Ok(Some(sample))
    }

    /// False if the buffer is already as large as we allow.
    fn grow(&mut self) -> bool {
        let larger = self.size.saturating_mul(2).min(LARGEST_BUFFER);
        let grew = larger > self.size;
        self.size = self.size.max(larger);
        grew
    }
}

// ---- Making a packet ----

struct Clock {
    start_qpc: i64,
    duration: i64,
    /// When the picture was captured, if known.
    captured: Option<i64>,
}

/// `None` for an empty sample.
///
/// Safety: as for `drain_encoder`.
unsafe fn to_packet(
    sample: &IMFSample,
    encoder: &mut HardwareEncoder,
    clock: &Clock,
) -> Option<EncodedPacket> {
    let clean_point = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
    let (data, is_key) = with_bytes(sample, |bytes| {
        let (data, is_key) = finish_data(encoder.codec, bytes, clean_point, &mut encoder.setup);
        // The one copy: the encoder wants its memory back.
        (data.into_owned(), is_key)
    })?;
    let time = match sample.GetSampleTime() {
        Ok(time) if time >= 0 => clock.start_qpc + time,
        _ => clock.captured.unwrap_or_else(qpc_now_100ns),
    };
    let duration = sample.GetSampleDuration().unwrap_or(clock.duration);
    Some(EncodedPacket {
        track: PacketTrack::Video,
        pts_100ns: time,
        dts_100ns: time,
        duration_100ns: duration.max(SHORTEST_100NS),
        is_idr_keyframe: is_key,
        data: data.into(),
    })
}

/// Lets `read` look at the sample's memory; `None` if it holds nothing.
///
/// Safety: `sample` must not be written to by anyone else meanwhile.
unsafe fn with_bytes<T>(sample: &IMFSample, read: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let buffer = sample.ConvertToContiguousBuffer().ok()?;
    let (mut start, mut len) = (std::ptr::null_mut(), 0);
    buffer.Lock(&mut start, None, Some(&mut len)).ok()?;
    let result = (!start.is_null() && len > 0)
        // Valid until `Unlock`, and `read` cannot keep the slice.
        .then(|| read(std::slice::from_raw_parts(start, len as usize)));
    let _ = buffer.Unlock();
    result
}

/// The bytes to store, and whether they are a key frame.
///
/// A key frame without the whole decoder setup gets the known one in front,
/// because a clip can start at any key frame.
fn finish_data<'a>(
    codec: VideoCodec,
    bytes: &'a [u8],
    clean_point: bool,
    setup: &mut Setup,
) -> (Cow<'a, [u8]>, bool) {
    let bytes = if codec == VideoCodec::Av1 { without_ivf(bytes) } else { bytes };
    let found = read_stream(codec, bytes);
    let is_key = found.is_key || clean_point;
    let is_whole = if codec == VideoCodec::Av1 { av1_has_setup(bytes) } else { setup.learn(codec, &found.setup) };
    if !is_key || is_whole || setup.units.is_empty() {
        return (Cow::Borrowed(bytes), is_key);
    }
    (Cow::Owned([setup.units.as_slice(), bytes].concat()), is_key)
}

/// What a decoder has to know before the first picture: SPS and PPS, for HEVC
/// also the VPS, each with its start code.
#[derive(Default)]
pub(super) struct Setup {
    units: Vec<u8>,
    /// They come from the video itself.
    seen: bool,
}

impl Setup {
    /// What the encoder says about its format. The video counts more: AMD's
    /// can use another setup than the one it announced, and it leaves it out
    /// of later key frames.
    pub(super) fn announced(&mut self, units: Vec<u8>) {
        if !self.seen {
            self.units = units;
        }
    }

    /// Takes over what the video has. A kind that is not in `found` stays as it
    /// was. Returns whether `found` has everything.
    fn learn(&mut self, codec: VideoCodec, found: &[u8]) -> bool {
        let kinds: &[u8] = match codec {
            _ if found.is_empty() => return false,
            VideoCodec::H264 => &[7, 8],
            VideoCodec::Hevc => &[32, 33, 34],
            VideoCodec::Av1 => &[],
        };
        let mut all = Vec::with_capacity(self.units.len().max(found.len()));
        for kind in kinds {
            let before = all.len();
            for units in [found, &self.units] {
                if all.len() == before {
                    units_of(codec, *kind, units, &mut all);
                }
            }
        }
        (self.units, self.seen) = (all, true);
        self.units.len() == found.len()
    }
}

/// Adds all units of this kind to `out`.
fn units_of(codec: VideoCodec, kind: u8, data: &[u8], out: &mut Vec<u8>) {
    let mut next = start_code(data, 0);
    while let Some((begin, body)) = next {
        next = start_code(data, body);
        if data.get(body).is_some_and(|first| unit_type(codec, *first) == kind) {
            out.extend_from_slice(&data[begin..next.map_or(data.len(), |(begin, _)| begin)]);
        }
    }
}

// ---- Reading the bit stream ----

#[derive(Debug, Default, PartialEq)]
struct Found {
    is_key: bool,
    /// SPS, PPS (and VPS) with their start codes.
    setup: Vec<u8>,
}

enum Unit {
    Setup,
    Picture { key: bool },
    Other,
}

fn unit_type(codec: VideoCodec, first_byte: u8) -> u8 {
    if codec == VideoCodec::Hevc { (first_byte >> 1) & 0x3F } else { first_byte & 0x1F }
}

fn unit_kind(codec: VideoCodec, first_byte: u8) -> Unit {
    match (codec, unit_type(codec, first_byte)) {
        (VideoCodec::H264, 7 | 8) | (VideoCodec::Hevc, 32..=34) => Unit::Setup,
        (VideoCodec::H264, kind @ 1..=5) => Unit::Picture { key: kind == 5 },
        (VideoCodec::Hevc, kind @ 0..=31) => Unit::Picture { key: (19..=21).contains(&kind) },
        _ => Unit::Other,
    }
}

/// Reads H.264 or HEVC up to the first picture. The picture itself is nearly
/// all of the data, so it is never searched.
fn read_stream(codec: VideoCodec, data: &[u8]) -> Found {
    let mut found = Found::default();
    if codec == VideoCodec::Av1 {
        return found;
    }
    let mut next = start_code(data, 0);
    while let Some((begin, body)) = next {
        let Some(&first_byte) = data.get(body) else {
            break;
        };
        let kind = unit_kind(codec, first_byte);
        if let Unit::Picture { key } = kind {
            found.is_key = key;
            break;
        }
        next = start_code(data, body);
        if let Unit::Setup = kind {
            let end = next.map_or(data.len(), |(begin, _)| begin);
            found.setup.extend_from_slice(&data[begin..end]);
        }
    }
    found
}

/// The next `00 00 01` from `from` on: where it begins, counting one more zero
/// before it, and where the unit after it begins.
fn start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let at = from + data.get(from..)?.windows(3).position(|w| w == [0, 0, 1])?;
    let begin = if at > from && data[at - 1] == 0 { at - 1 } else { at };
    Some((begin, at + 3))
}

/// Intel's AV1 encoder wraps its output in IVF, a simple file format: a file
/// header before the first packet and a small header before each one. Inside
/// a clip they would be garbage.
fn without_ivf(data: &[u8]) -> &[u8] {
    const FILE_HEADER: usize = 32;
    const PACKET_HEADER: usize = 12;
    /// Every AV1 packet starts with this.
    const DELIMITER: [u8; 2] = [0x12, 0];
    let packet = if data.starts_with(b"DKIF") { data.get(FILE_HEADER..).unwrap_or(data) } else { data };
    match packet.split_at_checked(PACKET_HEADER) {
        Some(([a, b, c, d, ..], av1))
            if u32::from_le_bytes([*a, *b, *c, *d]) as usize == av1.len() && av1.starts_with(&DELIMITER) =>
        {
            av1
        }
        _ => data,
    }
}

/// Whether AV1 data has a sequence header before its first picture.
fn av1_has_setup(mut data: &[u8]) -> bool {
    const SEQUENCE_HEADER: u8 = 1;
    const TEMPORAL_DELIMITER: u8 = 2;
    while let Some(&first) = data.first() {
        match (first >> 3) & 0x0F {
            SEQUENCE_HEADER => return true,
            TEMPORAL_DELIMITER => {}
            _ => return false,
        }
        // Delimiters are empty; skip the head byte, its extension and the size.
        let head = 1 + usize::from(first & 0b100 != 0) + usize::from(first & 0b10 != 0);
        data = data.get(head..).unwrap_or_default();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_H264: &[u8] =
        &[0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 0, 0, 1, 0x67, 7];

    #[test]
    fn h264_key_frame_with_setup() {
        let found = read_stream(VideoCodec::H264, KEY_H264);
        assert!(found.is_key);
        assert_eq!(found.setup, &KEY_H264[..12]);
    }

    #[test]
    fn h264_ordinary_frame() {
        assert_eq!(read_stream(VideoCodec::H264, &[0, 0, 0, 1, 0x41, 5, 5]), Found::default());
    }

    #[test]
    fn hevc_key_frame_with_setup() {
        let found = read_stream(VideoCodec::Hevc, &[0, 0, 0, 1, 0x40, 1, 7, 0, 0, 1, 0x26, 1, 8]);
        assert!(found.is_key);
        assert_eq!(found.setup, [0, 0, 0, 1, 0x40, 1, 7]);
    }

    #[test]
    fn setup_alone_is_found_whole() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3];
        let found = read_stream(VideoCodec::H264, &data);
        assert!(!found.is_key);
        assert_eq!(found.setup, data);
    }

    #[test]
    fn av1_and_broken_data_find_nothing() {
        assert_eq!(read_stream(VideoCodec::Av1, KEY_H264), Found::default());
        for data in [&[][..], &[0], &[0, 0, 1], &[0, 0, 0, 0], &[1, 2, 3, 4]] {
            assert_eq!(read_stream(VideoCodec::H264, data), Found::default());
            assert!(!av1_has_setup(data));
        }
    }

    #[test]
    fn av1_setup_is_noticed() {
        assert!(av1_has_setup(&[0x12, 0, 0x0A, 3, 1, 2, 3]));
        assert!(!av1_has_setup(&[0x12, 0, 0x32, 3, 1, 2, 3]));
    }

    #[test]
    fn ivf_wrapping_is_removed() {
        let av1 = [0x12, 0, 0x0A, 1, 7];
        let packet = [&[5, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0], &av1[..]].concat();
        let mut first = [&b"DKIF"[..], &[0; 28]].concat();
        first.extend_from_slice(&packet);
        for data in [&av1[..], &packet, &first] {
            assert_eq!(without_ivf(data), av1);
        }
        for data in [&[][..], b"DKIF", &packet[..14]] {
            assert_eq!(without_ivf(data), data);
        }
        assert_eq!(finish_data(VideoCodec::Av1, &first, true, &mut Setup { units: vec![9], seen: false }), (Cow::Borrowed(&av1[..]), true));
    }

    #[test]
    fn key_frames_always_carry_setup() {
        let mut setup = Setup::default();
        let plain_key = [0, 0, 1, 0x65, 9];
        // Nothing known yet.
        assert_eq!(finish_data(VideoCodec::H264, &plain_key, false, &mut setup).0, &plain_key[..]);
        // Learned from the first packet that has it, which stays as it is.
        assert_eq!(finish_data(VideoCodec::H264, KEY_H264, false, &mut setup).0, KEY_H264);
        assert_eq!(setup.units, &KEY_H264[..12]);
        // From now on it is added to key frames only.
        let (data, key) = finish_data(VideoCodec::H264, &plain_key, false, &mut setup);
        assert!(key);
        assert_eq!(data, [&KEY_H264[..12], &plain_key].concat());
        let ordinary = [0, 0, 1, 0x41, 9];
        assert_eq!(finish_data(VideoCodec::H264, &ordinary, false, &mut setup).0, &ordinary[..]);
        // The encoder's own word counts too.
        assert!(finish_data(VideoCodec::H264, &ordinary, true, &mut setup).1);
    }

    #[test]
    fn the_setup_in_the_video_counts_more_than_the_announced_one() {
        let (sps, pps) = (|n: u8| vec![0, 0, 0, 1, 0x67, n], |n: u8| vec![0, 0, 0, 1, 0x68, n]);
        let key = vec![0, 0, 0, 1, 0x65, 9];
        let mut setup = Setup::default();
        setup.announced([sps(1), pps(1)].concat());
        let mut stored = |parts: &[&Vec<u8>]| {
            let bytes: Vec<u8> = parts.iter().flat_map(|part| part.iter().copied()).collect();
            finish_data(VideoCodec::H264, &bytes, false, &mut setup).0.into_owned()
        };
        assert_eq!(stored(&[&key]), [sps(1), pps(1), key.clone()].concat(), "nothing else is known");
        let first = [sps(2), pps(2), key.clone()].concat();
        assert_eq!(stored(&[&sps(2), &pps(2), &key]), first);
        assert_eq!(stored(&[&key]), first);
        // Only one of them is new: the other one is added.
        assert_eq!(stored(&[&pps(3), &key]), [sps(2), pps(3), pps(3), key.clone()].concat());
        assert_eq!(stored(&[&key]), [sps(2), pps(3), key.clone()].concat());
        // A new format does not bring the old mistake back.
        setup.announced([sps(1), pps(1)].concat());
        assert_eq!(setup.units, [sps(2), pps(3)].concat());
    }

    #[test]
    fn hevc_setup_keeps_its_order() {
        let unit = |kind: u8, n: u8| vec![0, 0, 1, kind << 1, 1, n];
        let mut setup = Setup::default();
        setup.announced([unit(32, 1), unit(33, 1), unit(34, 1)].concat());
        assert!(!setup.learn(VideoCodec::Hevc, &unit(33, 2)));
        assert_eq!(setup.units, [unit(32, 1), unit(33, 2), unit(34, 1)].concat());
        assert!(setup.learn(VideoCodec::Hevc, &[unit(32, 3), unit(33, 3), unit(34, 3), unit(34, 4)].concat()));
        assert!(!setup.learn(VideoCodec::Hevc, &[]));
        assert_eq!(setup.units.len(), 24);
    }

    #[test]
    fn buffer_grows_to_a_limit() {
        let mut output = Output { size: FIRST_BUFFER };
        let steps = std::iter::from_fn(|| output.grow().then_some(())).count();
        assert_eq!(steps, 6);
        assert_eq!(output.size, LARGEST_BUFFER);
    }

    /// Windows' own encoder needs no graphics card, so this one always runs.
    #[test]
    fn drains_a_real_encoder() {
        const FRAME: i64 = 10_000_000 / 30;
        let _com = mf::Com::start();
        mf::keep_running();
        let Some(found) = software_h264_encoders().into_iter().next() else {
            return; // Windows N without the media pack
        };
        // SAFETY: test only; sizes match the types set just before.
        unsafe {
            let mft: IMFTransform = found.ActivateObject().unwrap();
            let kind = |format: &GUID| {
                let t = MFCreateMediaType().unwrap();
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
                t.SetGUID(&MF_MT_SUBTYPE, format).unwrap();
                t.SetUINT64(&MF_MT_FRAME_SIZE, 320 << 32 | 240).unwrap();
                t.SetUINT64(&MF_MT_FRAME_RATE, 30 << 32 | 1).unwrap();
                t.SetUINT32(&MF_MT_INTERLACE_MODE, 2).unwrap();
                t.SetUINT32(&MF_MT_AVG_BITRATE, 1_000_000).unwrap();
                // Without B pictures, as in recordings: one packet per picture, in order.
                t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32).unwrap();
                t
            };
            mft.SetOutputType(0, &kind(&MFVideoFormat_H264), 0).unwrap();
            mft.SetInputType(0, &kind(&MFVideoFormat_NV12), 0).unwrap();
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).unwrap();
            let mut encoder = HardwareEncoder {
                mft,
                events: None,
                codec: VideoCodec::H264,
                id: None,
                nv12: true,
                full_range: false,
                setup: Setup::default(),
            };
            let (mut times, mut packets) = (VecDeque::new(), Vec::new());
            for i in 0..60 {
                let sample = MFCreateSample().unwrap();
                let buffer = MFCreateMemoryBuffer(320 * 240 * 3 / 2).unwrap();
                buffer.SetCurrentLength(320 * 240 * 3 / 2).unwrap();
                sample.AddBuffer(&buffer).unwrap();
                sample.SetSampleTime(i * FRAME).unwrap();
                sample.SetSampleDuration(FRAME).unwrap();
                times.push_back(1000 + i * FRAME);
                encoder.mft.ProcessInput(0, &sample, 0).unwrap();
                packets.extend(drain_encoder(&mut encoder, 1000, FRAME, &mut times, None));
            }
            encoder.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).unwrap();
            packets.extend(drain_encoder(&mut encoder, 1000, FRAME, &mut times, None));

            assert_eq!(packets.len(), 60);
            assert!(times.is_empty());
            assert!(packets[0].is_idr_keyframe);
            assert!(!encoder.setup.units.is_empty());
            for (i, packet) in packets.iter().enumerate() {
                assert_eq!(packet.pts_100ns, 1000 + i as i64 * FRAME);
                if packet.is_idr_keyframe {
                    assert!(!read_stream(VideoCodec::H264, &packet.data.read().unwrap()).setup.is_empty());
                }
            }
        }
    }

    /// Encodes pool pictures the way the worker does, on every card with an encoder.
    #[test]
    #[ignore = "needs a graphics card with an encoder"]
    fn drains_hardware_encoders() {
        let _com = mf::Com::start();
        mf::keep_running();
        for vendor in [gpu::NVIDIA, gpu::AMD, gpu::INTEL] {
            hardware::FORCE_CARD.set(Some(vendor));
            let (device, context, _) = hardware::open_recording_device("").unwrap();
            if gpu::vendor_of(&device) != vendor {
                continue;
            }
            for (codec, format) in [
                (VideoCodec::H264, MFVideoFormat_H264),
                (VideoCodec::Hevc, MFVideoFormat_HEVC),
                (VideoCodec::Av1, MFVideoFormat_AV1),
            ] {
                if let Some(found) = encoders(format, gpu::card_of(&device)).first() {
                    println!("{} {codec:?}", GpuVendor::label(classify_vendor(vendor)));
                    // SAFETY: test only; everything is on `device`.
                    unsafe { encode_60(&device, &context, found, codec, format) };
                }
            }
        }
        hardware::FORCE_CARD.set(None);
    }

    unsafe fn encode_60(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        found: &IMFActivate,
        codec: VideoCodec,
        format: GUID,
    ) {
        const FRAME: i64 = 10_000_000 / 60;
        let manager = gpu::share_with_media_foundation(device).unwrap();
        let mft: IMFTransform = found.ActivateObject().unwrap();
        mft.GetAttributes().unwrap().SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).unwrap();
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize).unwrap();
        for (subtype, output) in [(format, true), (MFVideoFormat_NV12, false)] {
            let t = MFCreateMediaType().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &subtype).unwrap();
            t.SetUINT64(&MF_MT_FRAME_SIZE, 1280 << 32 | 720).unwrap();
            t.SetUINT64(&MF_MT_FRAME_RATE, 60 << 32 | 1).unwrap();
            t.SetUINT32(&MF_MT_INTERLACE_MODE, 2).unwrap();
            t.SetUINT32(&MF_MT_AVG_BITRATE, 5_000_000).unwrap();
            let set = if output { mft.SetOutputType(0, &t, 0) } else { mft.SetInputType(0, &t, 0) };
            set.unwrap();
        }
        let scaling = Scaling { from: (640, 360), to: (1280, 720), shown: (1280, 720), fps: 60, nv12: true, full_range: false };
        let pool = Pool::new(device, context, scaling).unwrap();
        let black = surface::black_picture(device, context, (640, 360)).unwrap();
        let events: IMFMediaEventGenerator = mft.cast().unwrap();
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).unwrap();
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).unwrap();
        let mut encoder =
            HardwareEncoder { mft, events: None, codec, id: None, nv12: true, full_range: false, setup: Setup::default() };
        let (mut times, mut packets) = (VecDeque::new(), Vec::new());
        let (mut fed, mut ready) = (0, 0usize);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut drained = false;
        while !drained {
            assert!(std::time::Instant::now() < deadline, "only {} packets", packets.len());
            let Ok(event) = events.GetEvent(MF_EVENT_FLAG_NO_WAIT) else {
                thread::sleep(std::time::Duration::from_millis(1));
                continue;
            };
            let kind = event.GetType().unwrap() as i32;
            if kind == METransformHaveOutput.0 {
                ready += 1;
                packets.extend(drain_encoder(&mut encoder, 1000, FRAME, &mut times, Some(&mut ready)));
            } else if kind == METransformDrainComplete.0 {
                drained = true;
            } else if kind == METransformNeedInput.0 && fed < 60 {
                let tex = pool.fill(context, &black, fed as usize % pool.len()).unwrap();
                let sample = MFCreateSample().unwrap();
                let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &tex, 0, false).unwrap();
                sample.AddBuffer(&buffer).unwrap();
                sample.SetSampleTime(fed * FRAME).unwrap();
                sample.SetSampleDuration(FRAME).unwrap();
                encoder.mft.ProcessInput(0, &sample, 0).unwrap();
                times.push_back(1000 + fed * FRAME);
                fed += 1;
                if fed == 60 {
                    encoder.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0).unwrap();
                    encoder.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).unwrap();
                }
            }
        }
        assert_eq!(packets.len(), 60);
        assert!(packets[0].is_idr_keyframe);
        assert!(times.is_empty() && ready == 0);
        assert!(packets.windows(2).all(|p| p[0].pts_100ns < p[1].pts_100ns));
        let first = packets[0].data.read().unwrap();
        let has_setup = match codec {
            VideoCodec::Av1 => av1_has_setup(&first),
            _ => !read_stream(codec, &first).setup.is_empty(),
        };
        println!("  setup in key frame: {has_setup}, starts {:02x?}", &first[..first.len().min(12)]);
        assert!(has_setup);
        // NVIDIA's encoder has a thread of its own that may still be busy here;
        // released at once, it crashed in that thread now and then.
        thread::sleep(std::time::Duration::from_millis(50));
        let _ = found.ShutdownObject();
    }
}
