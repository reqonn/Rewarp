//! One sound being recorded: everything on a device, one program, or a
//! microphone. Windows converts all of them to 48 kHz.

use std::sync::{Arc, Mutex};

use windows::core::{implement, Interface, HRESULT, PROPVARIANT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY,
    AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoTaskMemFree, IAgileObject, IAgileObject_Impl, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

use super::devices::{by_id, wanted, with_enumerator, Way};
use crate::mf::Com;

/// How much Windows keeps for us, in 100 ns: 200 ms, for when the PC is busy.
const BUFFER: i64 = 2_000_000;

/// 48 kHz, 32-bit float.
pub(crate) fn f32_48k(channels: u16) -> WAVEFORMATEX {
    const IEEE_FLOAT: u16 = 3;
    WAVEFORMATEX {
        wFormatTag: IEEE_FLOAT,
        nChannels: channels,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 48_000 * 4 * channels as u32,
        nBlockAlign: 4 * channels,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

pub struct SoundStream {
    /// The device is gone; open a new one.
    pub lost: bool,
    /// Where the next sound begins; `None` until there was some.
    next: Option<u64>,
    /// The recorded program (the root of its tree); 0 for a device.
    pub(super) program: u32,
    /// That program, and not everything but it.
    pub(super) only: bool,
    /// It had a sound since somebody last asked.
    pub(super) heard: bool,
    /// Read but not yet mixed with the other streams of the track.
    pub(super) pending: Vec<u8>,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: Event,
    channels: usize,
    is_mic: bool,
    out: Vec<u8>,
    /// Last, so it goes after the two clients.
    _com: Com,
}

impl SoundStream {
    /// Everything that plays on the output device with this id.
    pub(super) fn of_output(id: &str) -> Option<Self> {
        with_enumerator(|e| unsafe {
            let client = by_id(e, id)?.Activate(CLSCTX_ALL, None).ok()?;
            logged("output", Self::start(client, 2, AUDCLNT_STREAMFLAGS_LOOPBACK))
        })
    }

    /// The microphone with this name, or the default one.
    pub fn of_chosen_microphone(name: &str) -> Option<Self> {
        Self::of_microphone(&wanted(Way::In, name)?)
    }

    /// The microphone with this id.
    pub(super) fn of_microphone(id: &str) -> Option<Self> {
        with_enumerator(|e| unsafe {
            let device = by_id(e, id)?;
            let open = || device.Activate::<IAudioClient>(CLSCTX_ALL, None).ok();
            // A one-channel microphone is copied to both sides by us; Windows
            // would make it quieter.
            let mono = channels_of(&open()?) == 1;
            let stream = Self::start(open()?, if mono { 1 } else { 2 }, 0)
                .or_else(|first| Self::start(open().ok_or(first)?, if mono { 2 } else { 1 }, 0));
            let mut stream = logged("microphone", stream)?;
            stream.is_mic = true;
            Some(stream)
        })
    }

    /// One program and those it started, or everything but those.
    pub(super) fn of_program(pid: u32, only: bool) -> Option<Self> {
        if pid == 0 {
            return None;
        }
        let _com = Com::start();
        let stream = unsafe {
            activate_program(pid, only).and_then(|c| Self::start(c, 2, AUDCLNT_STREAMFLAGS_LOOPBACK))
        };
        let mut stream = logged(&format!("program {pid} only={only}"), stream)?;
        stream.program = pid;
        stream.only = only;
        Some(stream)
    }

    unsafe fn start(client: IAudioClient, channels: u16, flags: u32) -> windows::core::Result<Self> {
        let flags = flags
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &f32_48k(channels), None)?;
        let ready = Event::new()?;
        client.SetEventHandle(ready.0)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Self {
            lost: false,
            next: None,
            program: 0,
            only: false,
            heard: false,
            pending: Vec::new(),
            client,
            capture,
            ready,
            channels: channels as usize,
            is_mic: false,
            out: Vec::new(),
            _com: Com::start(),
        })
    }

    /// Signalled when there is new sound.
    pub(super) fn event(&self) -> HANDLE {
        self.ready.0
    }

    /// Everything since the last call: 48 kHz, stereo, 16 bit.
    pub fn read(&mut self, gain: f32) -> &[u8] {
        self.out.clear();
        // SAFETY: Windows hands over `frames` frames at `data` until they are
        // given back.
        unsafe {
            while let Some(frames) = self.next_packet() {
                let (mut data, mut got, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                if frames == 0 {
                    break;
                }
                if self.capture.GetBuffer(&mut data, &mut got, &mut flags, Some(&mut at), None).is_err() {
                    self.lost = true;
                    break;
                }
                let frames = got as usize;
                let expected = self.next.replace(at + u64::from(got));
                let flagged = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                if flagged && expected.is_some_and(|next| is_gap(next, at)) {
                    skipped("Windows dropped sound before it was read");
                }
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.out.resize(self.out.len() + frames * 4, 0);
                } else {
                    let samples = std::slice::from_raw_parts(data.cast::<f32>(), frames * self.channels);
                    to_stereo_i16(samples, self.channels, gain, &mut self.out);
                }
                let _ = self.capture.ReleaseBuffer(got);
            }
        }
        if self.is_mic {
            fill_dead_side(&mut self.out);
        }
        self.heard = self.heard || super::has_sound(&self.out);
        &self.out
    }

    unsafe fn next_packet(&mut self) -> Option<u32> {
        let size = self.capture.GetNextPacketSize().ok();
        self.lost |= size.is_none();
        size
    }

    /// `read`, put aside until the other streams have as much.
    pub(super) fn read_to_pending(&mut self, gain: f32, at_most: usize) {
        self.read(gain);
        self.pending.extend_from_slice(&self.out);
        let too_much = self.pending.len().saturating_sub(at_most) & !3;
        self.pending.drain(..too_much);
    }
}

impl Drop for SoundStream {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Whether sound is missing between two pieces. Windows also reports a step of
/// a single sample, with which it sets its clock right; nobody hears that.
fn is_gap(expected: u64, at: u64) -> bool {
    /// 5 ms.
    const HEARD: u64 = 240;
    at.saturating_sub(expected) >= HEARD
}

/// Sound that went missing, in the log so a report shows it. At most one line
/// in ten seconds, with how often it happened.
pub fn skipped(why: &str) {
    static SEEN: Mutex<(Option<std::time::Instant>, u32)> = Mutex::new((None, 0));
    let Ok(mut seen) = SEEN.try_lock() else { return };
    seen.1 += 1;
    if seen.0.is_none_or(|t| t.elapsed().as_secs() >= 10) {
        crate::log::warn("sound", &format!("sound skipped {}x: {why}", seen.1));
        *seen = (Some(std::time::Instant::now()), 0);
    }
}

fn logged(what: &str, stream: windows::core::Result<SoundStream>) -> Option<SoundStream> {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let line = match &stream {
        Ok(_) => format!("recording {what}"),
        Err(e) => format!("{what} could not be recorded: {e}"),
    };
    // It is tried again every few seconds; once in the log is enough.
    if let Ok(mut last) = LAST.lock() {
        if *last != line {
            crate::log::info("sound", &line);
            *last = line;
        }
    }
    stream.ok()
}

unsafe fn channels_of(client: &IAudioClient) -> u16 {
    let Ok(format) = client.GetMixFormat() else { return 2 };
    let channels = (*format).nChannels;
    CoTaskMemFree(Some(format.cast()));
    channels
}

fn to_stereo_i16(samples: &[f32], channels: usize, gain: f32, out: &mut Vec<u8>) {
    out.reserve(samples.len() / channels * 4);
    for frame in samples.chunks_exact(channels) {
        // Not a number becomes 0.
        let int = |v: f32| ((v * gain * 32_767.0).round() as i16).to_le_bytes();
        let (l, r) = (int(frame[0]), int(frame[channels - 1]));
        out.extend_from_slice(&[l[0], l[1], r[0], r[1]]);
    }
}

/// Some microphones deliver two sides and use only one: copy it to the other.
fn fill_dead_side(pcm: &mut [u8]) {
    let mut peak = [0_u16; 2];
    for s in pcm.as_chunks::<4>().0 {
        peak[0] = peak[0].max(i16::from_le_bytes([s[0], s[1]]).unsigned_abs());
        peak[1] = peak[1].max(i16::from_le_bytes([s[2], s[3]]).unsigned_abs());
    }
    let (from, to) = match peak {
        [l, 0] if l > 64 => (0, 2),
        [0, r] if r > 64 => (2, 0),
        _ => return,
    };
    for s in pcm.as_chunks_mut::<4>().0 {
        s.copy_within(from..from + 2, to);
    }
}

struct Event(HANDLE);
// SAFETY: events may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: closed in `drop`.
        unsafe { CreateEventW(None, false, false, None).map(Self) }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Where Windows leaves the stream of a program, from a thread of its own.
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Activated {
    done: Arc<Event>,
    client: Arc<Mutex<Option<IAudioClient>>>,
}

impl IAgileObject_Impl for Activated_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, op: Option<&IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let (mut result, mut found) = (HRESULT(0), None);
        unsafe {
            if op.is_some_and(|op| op.GetActivateResult(&mut result, &mut found).is_ok()) && result.is_ok() {
                if let Ok(mut client) = self.client.lock() {
                    *client = found.and_then(|f| f.cast().ok());
                }
            }
            let _ = SetEvent(self.done.0);
        }
        Ok(())
    }
}

/// A PROPVARIANT that points to some bytes (VT_BLOB).
#[repr(C)]
struct Blob {
    kind: u16,
    reserved: [u16; 3],
    size: u32,
    data: *mut AUDIOCLIENT_ACTIVATION_PARAMS,
}

unsafe fn activate_program(pid: u32, only: bool) -> windows::core::Result<IAudioClient> {
    let done = Arc::new(Event::new()?);
    // Windows hands it over on a thread of its own, and the audio client may be
    // used on any thread.
    #[allow(clippy::arc_with_non_send_sync)]
    let client = Arc::new(Mutex::new(None));
    let handler: IActivateAudioInterfaceCompletionHandler =
        Activated { done: done.clone(), client: client.clone() }.into();
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if only {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                } else {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };
    let blob = Blob {
        kind: 65,
        reserved: [0; 3],
        size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &mut params,
    };
    let _op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some((&blob as *const Blob).cast::<PROPVARIANT>()),
        &handler,
    )?;
    let answered = WaitForSingleObject(done.0, 3_000) == WAIT_OBJECT_0;
    let client = client.lock().ok().and_then(|mut c| c.take()).filter(|_| answered);
    client.ok_or_else(|| windows::Win32::Foundation::E_FAIL.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn sound_is_converted_without_wrapping_around() {
        let mut out = Vec::new();
        to_stereo_i16(&[1.0, -1.0, 2.0, f32::NAN], 2, 1.0, &mut out);
        assert_eq!(out, pcm(&[32_767, -32_767, i16::MAX, 0]));
        out.clear();
        to_stereo_i16(&[0.5], 1, 0.5, &mut out);
        assert_eq!(out, pcm(&[8192, 8192]));
    }

    #[test]
    #[ignore = "opens every microphone for a moment"]
    fn a_stream_is_on_the_device_it_is_for() {
        use crate::audio::devices::{enumerate_input_devices, enumerate_output_devices};
        use windows::core::Interface;
        use windows::Win32::Media::Audio::{IAudioSessionControl, IAudioSessionControl2};
        for (way, names) in [(Way::Out, enumerate_output_devices()), (Way::In, enumerate_input_devices())] {
            for name in names {
                let id = wanted(way, &name).unwrap();
                let stream = if way == Way::Out { SoundStream::of_output(&id) } else { SoundStream::of_microphone(&id) };
                let session: IAudioSessionControl = unsafe { stream.unwrap().client.GetService() }.unwrap();
                let told = unsafe { session.cast::<IAudioSessionControl2>().unwrap().GetSessionIdentifier().unwrap().to_string() };
                assert!(told.unwrap().starts_with(&id), "{name}");
            }
        }
    }

    #[test]
    fn a_clock_set_right_is_no_gap() {
        assert!(!is_gap(48_000, 48_000));
        assert!(!is_gap(48_000, 48_001));
        assert!(!is_gap(48_000, 0), "the device started over");
        assert!(is_gap(48_000, 48_480));
    }

    #[test]
    fn a_dead_side_is_filled_and_real_stereo_kept() {
        let mut one = pcm(&[500, 0, -300, 0]);
        fill_dead_side(&mut one);
        assert_eq!(one, pcm(&[500, 500, -300, -300]));
        let mut both = pcm(&[500, 2, -300, 0]);
        fill_dead_side(&mut both);
        assert_eq!(both, pcm(&[500, 2, -300, 0]));
    }
}
