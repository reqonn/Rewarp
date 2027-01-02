//! Encodes sound to AAC with Windows' own encoder. Knows nothing of files.

use crate::mf::{self, transforms, MediaFoundation};
use std::mem::ManuallyDrop;

use windows::core::GUID;
#[cfg(test)]
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::MediaFoundation::*;

/// One AAC packet's worth of input: 1024 stereo s16 samples.
const PACKET_BYTES: usize = 4096;
/// 192 kbit/s, the best that Windows' encoder has.
pub(super) const BEST_BYTES_PER_SEC: u32 = 24_000;
/// Samples in a packet.
const PACKET_SAMPLES: u64 = 1024;
/// The decoder setup for 48 kHz stereo.
const USUAL_SETUP: [u8; 2] = [0x11, 0x90];
/// Microsoft's own AAC encoder. Other programs can add theirs.
const MICROSOFTS: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

#[cfg(test)]
thread_local! {
    /// The encoder takes this many packets and refuses the rest.
    pub(super) static BREAKS_AFTER: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

/// The packets of a whole sound. `None` when Windows has no encoder.
pub(super) fn packets_of(pcm: &[u8]) -> Option<Vec<Vec<u8>>> {
    let _mf = MediaFoundation::start().ok()?;
    let mut encoder = AacEncoder::new(BEST_BYTES_PER_SEC)?;
    let mut packets = Vec::new();
    encoder.push(pcm, &mut packets);
    encoder.finish(&mut packets);
    Some(packets)
}

/// A packet that is silent wherever it is put.
pub(super) fn silent_aac_packet() -> Option<Vec<u8>> {
    packets_of(&[0; PACKET_BYTES * 4])?.pop()
}

/// Encodes 48 kHz stereo s16 sound to AAC packets of 1024 samples, as it comes
/// in. Media Foundation must be running on this thread for as long as it lives.
pub(crate) struct AacEncoder {
    mft: IMFTransform,
    /// Sound not yet making up a full packet.
    rest: Vec<u8>,
    at_100ns: i64,
    /// Samples it was given, and packets that came out.
    given: u64,
    made: u64,
    /// The decoder setup for the file header.
    pub(crate) config: Vec<u8>,
}

impl AacEncoder {
    /// The encoder knows 12000, 16000, 20000 and 24000 bytes per second.
    pub(crate) fn new(bytes_per_sec: u32) -> Option<Self> {
        // SAFETY: plain COM calls.
        unsafe { encoders() }.iter().find_map(|found| Self::open(found, bytes_per_sec))
    }

    fn open(found: &IMFActivate, bytes_per_sec: u32) -> Option<Self> {
        // SAFETY: COM calls with checked results.
        unsafe {
            let mft: IMFTransform = found.ActivateObject().ok()?;
            mft.SetInputType(0, &mf::sound_type(&MFAudioFormat_PCM, 48_000 * 4).ok()?, 0).ok()?;
            let aac = mf::sound_type(&MFAudioFormat_AAC, bytes_per_sec).ok()?;
            aac.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).ok()?;
            mft.SetOutputType(0, &aac, 0).ok()?;
            let config = decoder_setup(&mft).unwrap_or_else(|| USUAL_SETUP.to_vec());
            mf::begin(&mft);
            Some(Self { mft, rest: Vec::new(), at_100ns: 0, given: 0, made: 0, config })
        }
    }

    /// Whether the packets hold all of the sound. To be asked after `finish`.
    pub(crate) fn is_whole(&self) -> bool {
        // Some begin or end with a packet less.
        let most_missing = (self.given / 10).clamp(2 * PACKET_SAMPLES, 24_000);
        self.made * PACKET_SAMPLES + most_missing >= self.given
    }

    pub(crate) fn push(&mut self, pcm: &[u8], out: &mut Vec<Vec<u8>>) {
        self.rest.extend_from_slice(pcm);
        let full = self.rest.len() - self.rest.len() % PACKET_BYTES;
        let rest = self.rest.split_off(full);
        for chunk in std::mem::replace(&mut self.rest, rest).chunks(PACKET_BYTES) {
            self.feed(chunk, out);
        }
    }

    /// Encodes what is left and returns the last packets.
    pub(crate) fn finish(&mut self, out: &mut Vec<Vec<u8>>) {
        let rest = std::mem::take(&mut self.rest);
        if rest.len() >= 4 {
            self.feed(&rest, out);
        }
        // SAFETY: a plain call.
        let _ = unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) };
        self.take_packets(out);
    }

    /// Takes every packet that is ready.
    fn take_packets(&mut self, out: &mut Vec<Vec<u8>>) {
        // SAFETY: plain calls on the encoder of this thread.
        while let Some(sample) = unsafe { next_sample(&self.mft) } {
            let packet = mf::with_bytes(&sample, <[u8]>::to_vec).unwrap_or_default();
            if !packet.is_empty() {
                self.made += 1;
                out.push(packet);
            }
        }
    }

    fn give(&self, sample: &IMFSample) -> windows::core::Result<()> {
        #[cfg(test)]
        if self.given > BREAKS_AFTER.get().saturating_mul(PACKET_SAMPLES) {
            return Err(E_FAIL.into());
        }
        // SAFETY: a plain call.
        unsafe { self.mft.ProcessInput(0, sample, 0) }
    }

    fn feed(&mut self, pcm: &[u8], out: &mut Vec<Vec<u8>>) {
        const LENGTH: i64 = 1024 * 10_000_000 / 48_000;
        let sample = || -> windows::core::Result<IMFSample> {
            // SAFETY: as many bytes are copied as the buffer was made for.
            unsafe {
                let buffer = MFCreateMemoryBuffer(pcm.len() as u32)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None)?;
                std::ptr::copy_nonoverlapping(pcm.as_ptr(), data, pcm.len());
                buffer.Unlock()?;
                buffer.SetCurrentLength(pcm.len() as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(self.at_100ns)?;
                sample.SetSampleDuration(LENGTH)?;
                Ok(sample)
            }
        };
        self.given += (pcm.len() / 4) as u64;
        let Ok(sample) = sample() else { return };
        self.at_100ns += LENGTH;
        if self.give(&sample).is_err_and(|e| e.code() == MF_E_NOTACCEPTING) {
            // It wants to get rid of something first.
            self.take_packets(out);
            let _ = self.give(&sample);
        }
        self.take_packets(out);
    }
}

/// Every AAC encoder on this PC, Microsoft's first.
unsafe fn encoders() -> Vec<IMFActivate> {
    let aac = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Audio, guidSubtype: MFAudioFormat_AAC };
    let mut found = transforms(MFT_CATEGORY_AUDIO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT, None, Some(aac));
    found.sort_by_key(|a| a.GetGUID(&MFT_TRANSFORM_CLSID_Attribute).ok() != Some(MICROSOFTS));
    found
}

/// What a decoder has to know; Windows puts 12 bytes of its own in front.
unsafe fn decoder_setup(mft: &IMFTransform) -> Option<Vec<u8>> {
    let mut blob = [0_u8; 256];
    let mut len = 0;
    mft.GetOutputCurrentType(0).ok()?.GetBlob(&MF_MT_USER_DATA, &mut blob, Some(&mut len)).ok()?;
    blob.get(12..len as usize).filter(|setup| !setup.is_empty()).map(<[u8]>::to_vec)
}

/// What the encoder has ready. `None` is the end for now: usually it "needs more
/// sound".
unsafe fn next_sample(encoder: &IMFTransform) -> Option<IMFSample> {
    let wants = encoder.GetOutputStreamInfo(0).ok()?;
    let mut place = [MFT_OUTPUT_DATA_BUFFER::default()];
    if wants.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
        let sample = MFCreateSample().ok()?;
        sample.AddBuffer(&MFCreateMemoryBuffer(wants.cbSize.max(8192)).ok()?).ok()?;
        place[0].pSample = ManuallyDrop::new(Some(sample));
    }
    let made = encoder.ProcessOutput(0, &mut place, &mut 0);
    let [MFT_OUTPUT_DATA_BUFFER { pSample, pEvents, .. }] = place;
    drop(ManuallyDrop::into_inner(pEvents));
    ManuallyDrop::into_inner(pSample).filter(|_| made.is_ok())
}
