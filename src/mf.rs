//! Keeps COM and Media Foundation (Windows' video and sound system) running for
//! as long as a thread works with them.

use std::path::Path;

use windows::core::{Interface, GUID, PCWSTR, PROPVARIANT, PWSTR};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};

use crate::turn::Turn;

/// COM on this thread. Let go of everything that uses it first.
pub struct Com(bool);

impl Com {
    pub fn start() -> Self {
        // SAFETY: balanced in `drop`, and only if it succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: started in `start`.
            unsafe { CoUninitialize() };
        }
    }
}

/// COM and Media Foundation on this thread. In a struct it has to be the last
/// field, so that readers and encoders are gone before it.
pub struct MediaFoundation {
    _com: Com,
}

impl MediaFoundation {
    pub fn start() -> Result<Self, String> {
        let com = Com::start();
        // SAFETY: balanced in `drop`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }
            .map_err(|e| format!("Media Foundation: {e}"))?;
        Ok(Self { _com: com })
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: started in `start`; COM goes after it.
        let _ = unsafe { MFShutdown() };
    }
}

/// Starts Media Foundation once for the whole process and leaves it running.
pub fn keep_running() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    // SAFETY: never shut down, so anything may use it from here on.
    STARTED.call_once(|| unsafe {
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
            crate::log::warn("video", &format!("Media Foundation did not start: {e}"));
        }
    });
}

/// The decoder setup an encoder wrote into its output format.
pub fn sequence_header(format: &IMFMediaType) -> Option<Vec<u8>> {
    let mut data: *mut u8 = std::ptr::null_mut();
    let mut len = 0_u32;
    // SAFETY: Windows hands over `len` bytes at `data`, which are copied and freed.
    unsafe {
        format.GetAllocatedBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut data, &mut len).ok()?;
        if data.is_null() {
            return None;
        }
        let header = std::slice::from_raw_parts(data, len as usize).to_vec();
        CoTaskMemFree(Some(data.cast()));
        (!header.is_empty()).then_some(header)
    }
}

/// The encoders or decoders Windows has for this, best ones first.
pub fn transforms(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    takes: Option<MFT_REGISTER_TYPE_INFO>,
    makes: Option<MFT_REGISTER_TYPE_INFO>,
) -> Vec<IMFActivate> {
    let as_ptr = |t: &Option<MFT_REGISTER_TYPE_INFO>| t.as_ref().map(std::ptr::from_ref);
    let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
    // SAFETY: the list is ours to free, as well as what is in it.
    unsafe {
        let flags = flags | MFT_ENUM_FLAG_SORTANDFILTER;
        if MFTEnumEx(category, flags, as_ptr(&takes), as_ptr(&makes), &mut list, &mut count).is_err() || list.is_null() {
            return Vec::new();
        }
        let found = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
        CoTaskMemFree(Some(list.cast_const().cast()));
        found
    }
}

/// A text Windows keeps about something, such as its name.
pub fn text(about: &IMFAttributes, key: &GUID) -> Option<String> {
    let (mut text, mut len) = (PWSTR::null(), 0);
    // SAFETY: Windows hands over `len` letters, which are copied and freed.
    unsafe {
        about.GetAllocatedString(key, &mut text, &mut len).ok()?;
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

/// Opens a clip for reading; its streams still have to be chosen.
pub fn open_reader(path: &Path, how: Option<&IMFAttributes>) -> Result<IMFSourceReader, String> {
    let wide = crate::win32::to_wide_null(&path.to_string_lossy());
    // SAFETY: the path outlives the call.
    unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), how) }.map_err(|e| format!("open clip: {e}"))
}

/// Moves a reader to a time in 100 ns units (the key frame before it).
pub fn seek(reader: &IMFSourceReader, at: i64) -> windows::core::Result<()> {
    // SAFETY: a plain call.
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(at)) }
}

/// What a reader gave. At the end of a stream there is no sample.
#[derive(Default)]
pub struct Given {
    flags: u32,
    /// The time of the sample in 100 ns units.
    pub at: i64,
    pub sample: Option<IMFSample>,
}

impl Given {
    pub fn is_end(&self) -> bool {
        self.says(MF_SOURCE_READERF_ENDOFSTREAM)
    }

    pub fn is_broken(&self) -> bool {
        self.says(MF_SOURCE_READERF_ERROR)
    }

    /// From this sample on the format may be another one.
    pub fn has_new_format(&self) -> bool {
        self.says(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) || self.says(MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED)
    }

    fn says(&self, flag: MF_SOURCE_READER_FLAG) -> bool {
        self.flags & flag.0 as u32 != 0
    }
}

/// The next sample of a stream.
pub fn read_on(reader: &IMFSourceReader, stream: u32) -> windows::core::Result<Given> {
    let mut given = Given::default();
    let Given { flags, at, sample } = &mut given;
    // SAFETY: a plain call with room for its answers.
    unsafe { reader.ReadSample(stream, 0, None, Some(flags), Some(at), Some(sample)) }?;
    Ok(given)
}

/// Lets `look` at the bytes of a sample.
pub fn with_bytes<R>(sample: &IMFSample, look: impl FnOnce(&[u8]) -> R) -> windows::core::Result<R> {
    // SAFETY: the bytes stay there until the buffer is unlocked, as many as it says.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut first, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut first, None, Some(&mut len))?;
        let seen = (!first.is_null()).then(|| look(std::slice::from_raw_parts(first, len as usize)));
        let _ = buffer.Unlock();
        seen.ok_or_else(|| E_POINTER.into())
    }
}

/// The texture with the picture of a sample, and which part of it that is. An
/// error when the picture is not on the graphics card.
pub fn texture_of(sample: &IMFSample) -> windows::core::Result<(ID3D11Texture2D, u32)> {
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: what comes back in place of `None` is ours.
    unsafe {
        let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
        buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
        Ok((texture.ok_or(E_POINTER)?, buffer.GetSubresourceIndex()?))
    }
}

/// Tells an encoder that something comes now. Some know neither message, and
/// work all the same.
pub fn begin(encoder: &IMFTransform) {
    for message in [MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM] {
        // SAFETY: a plain call.
        let _ = unsafe { encoder.ProcessMessage(message, 0) };
    }
}

/// Sound that is off by less than this, in samples, just follows on: 30 ms. Nobody
/// notices that, but everybody hears the clicks of sound that is torn or cut.
const UNEVEN: i64 = 1_440;

/// The sample at 48 kHz that a piece of decoded sound begins with. `at`: its own
/// time, in 100 ns units. `end`: where the sound before it ends, if there is any.
pub fn sound_begins(at: i64, end: Option<i64>) -> i64 {
    let begins = at.saturating_mul(48).saturating_add(5_000).div_euclid(10_000);
    end.filter(|end| (begins - end).abs() < UNEVEN).unwrap_or(begins)
}

/// Two numbers kept in one, as Media Foundation does with sizes and rates.
pub fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

/// The visible part of the stored picture: x, y, width, height. Encoders
/// store a 1080p frame as 1088 lines.
pub fn visible(t: &IMFMediaType) -> Option<(u32, u32, u32, u32)> {
    const SIZE: usize = size_of::<MFVideoArea>();
    [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE].into_iter().find_map(|key| {
        let mut b = [0_u8; SIZE];
        // SAFETY: as many bytes as the struct has, and any bytes make one.
        let a: MFVideoArea = unsafe {
            t.GetBlob(key, &mut b, None).ok()?;
            std::ptr::read_unaligned(b.as_ptr().cast())
        };
        let (w, h) = (a.Area.cx, a.Area.cy);
        (w > 0 && h > 0).then(|| (a.OffsetX.value.max(0) as u32, a.OffsetY.value.max(0) as u32, w as u32, h as u32))
    })
}

/// Whether pictures of this size are stored like that: in whole blocks, so with a
/// little more at the right and below. Else the clip has another size by now than
/// at its beginning.
pub fn is_stored_as(size: (u32, u32), stored: (u32, u32)) -> bool {
    const BLOCK: u32 = 128;
    (size.0..size.0 + BLOCK).contains(&stored.0) && (size.1..size.1 + BLOCK).contains(&stored.1)
}

/// How the pictures of a clip have to be turned. Only the format in the file
/// says so, not the one a decoder makes of it.
pub fn turn(in_file: &IMFMediaType) -> Turn {
    // SAFETY: only reads a number.
    Turn::by_degrees(unsafe { in_file.GetUINT32(&MF_MT_VIDEO_ROTATION) }.unwrap_or(0))
}

/// 48 kHz, stereo, 16 bit: what goes into the AAC encoder and comes out of it.
///
/// # Safety
/// Media Foundation must be running.
pub unsafe fn sound_type(kind: &GUID, bytes_per_sec: u32) -> windows::core::Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
    t.SetGUID(&MF_MT_SUBTYPE, kind)?;
    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
    t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec)?;
    if *kind == MFAudioFormat_PCM {
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_that_grows_is_not_cut_to_the_size_it_had() {
        // Blocks of 16, 64 and 128 pixels.
        for stored in [(1920, 1080), (1920, 1088), (1984, 1152)] {
            assert!(is_stored_as((1920, 1080), stored), "{stored:?}");
        }
        assert!(is_stored_as((1300, 720), (1408, 768)));
        for (size, stored) in [((1280, 720), (1920, 1088)), ((1920, 1080), (1280, 720)), ((1080, 1920), (1920, 1088))] {
            assert!(!is_stored_as(size, stored), "{size:?} {stored:?}");
        }
    }

    #[test]
    fn sound_follows_on_unless_there_is_a_pause() {
        let time = |samples: i64| samples * 10_000 / 48;
        // The first one begins where it says, also before the clip.
        assert_eq!([-1_024, 0, 300].map(|at| sound_begins(time(at), None)), [-1_024, 0, 300]);
        // Times that are rounded or a little uneven do not tear it.
        for off in [-900, -1, 0, 1, 900] {
            assert_eq!(sound_begins(time(48_000 + off), Some(48_000)), 48_000, "{off} samples off");
        }
        // A pause, and something that was there already.
        assert_eq!([72_000, 40_000].map(|at| sound_begins(time(at), Some(48_000))), [72_000, 40_000]);
        assert!(sound_begins(i64::MAX, Some(0)) > 0 && sound_begins(i64::MIN, Some(0)) < 0);
    }
}
