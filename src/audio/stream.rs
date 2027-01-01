//! One sound being recorded: everything on a device, one program, or a
//! microphone. Windows converts all of them to 48 kHz.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use windows::core::Result;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::{IAudioClient, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};

use super::devices::{by_id, wanted, with_enumerator, Way};
use super::gate::Gate;
use super::limiter::to_i16;
use super::listener::{Batch, Listener, Opened};
use super::pending::Pending;
use super::program::activate_program;
use super::sides::Sides;
use crate::win_ffi::qpc_now_100ns;

/// Below this it is silence in 16 bit.
const QUIETEST: f32 = 0.5 / 32_768.0;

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
    /// The recorded program (the root of its tree); 0 for a device.
    pub(super) program: u32,
    /// That program, and not everything but it.
    pub(super) only: bool,
    /// It had a sound since somebody last asked.
    pub(super) heard: bool,
    /// Read but not yet mixed with the other streams of the track.
    pub(super) pending: Pending,
    listener: Listener,
    /// Of a microphone.
    sides: Option<Sides>,
    /// What was read last, as it came and converted.
    came: Batch,
    out: Vec<u8>,
}

impl SoundStream {
    /// Everything that plays on the output device with this id.
    pub(super) fn of_output(id: &str) -> Option<Self> {
        let device = id.to_owned();
        // SAFETY: these run on the thread that listens, which has COM.
        Self::listen("output", id, None, move || unsafe { open_output(&device) })
    }

    /// The microphone with this name, or the default one, always open.
    pub fn of_chosen_microphone(name: &str) -> Option<Self> {
        Self::of_microphone(&wanted(Way::In, name)?, None)
    }

    /// The microphone with this id.
    pub(super) fn of_microphone(id: &str, gate: Option<Gate>) -> Option<Self> {
        let device = id.to_owned();
        let stream = Self::listen("microphone", id, gate, move || unsafe { open_microphone(&device) })?;
        Some(Self { sides: Some(Sides::default()), ..stream })
    }

    /// One program and those it started, or everything but those.
    pub(super) fn of_program(pid: u32, only: bool) -> Option<Self> {
        if pid == 0 {
            return None;
        }
        let open = move || unsafe {
            Opened::start(activate_program(pid, only)?, 2, AUDCLNT_STREAMFLAGS_LOOPBACK, true)
        };
        let id = format!("program {pid} only={only}");
        let name = crate::game_detector::resolve_pid_exe_name(pid).unwrap_or_else(|| "a program that is gone".to_owned());
        let what = if only { name } else { format!("everything but {name}") };
        let stream = Self::listen(&what, &id, None, open)?;
        Some(Self { program: pid, only, ..stream })
    }

    fn listen(what: &str, id: &str, gate: Option<Gate>, open: impl FnOnce() -> Result<Opened> + Send + 'static) -> Option<Self> {
        let listener = logged(what, Listener::start(id, gate, open))?;
        Some(Self {
            lost: false,
            program: 0,
            only: false,
            heard: false,
            pending: Pending::default(),
            listener,
            sides: None,
            came: Batch::default(),
            out: Vec::new(),
        })
    }

    /// Everything on a device, and not a program.
    pub(super) fn is_device(&self) -> bool {
        self.program == 0
    }

    /// What has come since the last call: 48 kHz, stereo, 16 bit. Also when it
    /// ended, in 100 ns. If nothing came that is now.
    pub fn read(&mut self, gain: f32) -> (&[u8], i64) {
        self.fetch();
        self.out.clear();
        self.out.extend(stereo(&self.came.samples, self.listener.channels(), gain).flat_map(|v| to_i16(v).to_le_bytes()));
        if let Some(sides) = &mut self.sides {
            sides.even_out(&mut self.out);
        }
        let ended = if self.out.is_empty() { qpc_now_100ns() } else { self.came.ended };
        (&self.out, ended)
    }

    /// The same, but put aside until the other streams of the track have as
    /// much. It is not cut to 16 bit yet: programs can be louder than that.
    pub(super) fn read_to_pending(&mut self, gain: f32) {
        self.fetch();
        if !self.came.samples.is_empty() {
            self.pending.add(stereo(&self.came.samples, self.listener.channels(), gain), self.came.ended);
        }
    }

    /// Some of what has come is still waiting to be read.
    pub(super) fn has_more(&self) -> bool {
        self.came.more
    }

    fn fetch(&mut self) {
        self.lost |= !self.listener.fetch(&mut self.came);
        // A device with nothing to play has pauses, not gaps.
        if self.came.dropped && (self.program != 0 || self.sides.is_some()) {
            let what = if self.sides.is_some() { "microphone" } else if self.only { "one program" } else { "everything but a program" };
            skipped(what, "Windows dropped it before it was read");
        }
        self.heard = self.heard || self.came.samples.iter().any(|v| v.abs() > QUIETEST);
    }
}

unsafe fn open(id: &str) -> Result<IAudioClient> {
    with_enumerator(|e| Some(by_id(e, id)?.Activate(CLSCTX_ALL, None))).unwrap_or(Err(E_FAIL.into()))
}

unsafe fn open_output(id: &str) -> Result<Opened> {
    Opened::start(open(id)?, 2, AUDCLNT_STREAMFLAGS_LOOPBACK, false)
}

unsafe fn open_microphone(id: &str) -> Result<Opened> {
    // A one-channel microphone is copied to both sides by us; Windows would
    // make it quieter.
    let mono = channels_of(&open(id)?) == 1;
    Opened::start(open(id)?, if mono { 1 } else { 2 }, 0, false)
        .or_else(|_| Opened::start(open(id)?, if mono { 2 } else { 1 }, 0, false))
}

/// Sound that went missing, in the log so a report shows it. At most one line
/// in ten seconds, with how often it happened since the last one.
pub(super) fn skipped(what: &str, why: &str) {
    static SEEN: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));
    let Ok(mut seen) = SEEN.try_lock() else { return };
    seen.1 += 1;
    let secs = seen.0.map(|t| t.elapsed().as_secs());
    if secs.is_none_or(|secs| secs >= 10) {
        let time = secs.map_or_else(String::new, |secs| format!(" in {secs} s"));
        crate::log::warn("sound", &format!("sound skipped {}x{time}: {what}, {why}", seen.1));
        *seen = (Some(Instant::now()), 0);
    }
}

fn logged(what: &str, listener: Result<Listener>) -> Option<Listener> {
    /// The last line about each source, while there are not too many.
    static LAST: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    const MOST: usize = 64;
    let line = match &listener {
        Ok(_) => format!("recording {what}"),
        Err(e) => format!("{what} could not be recorded: {e}"),
    };
    // It is tried again every few seconds; once in the log is enough.
    if let Ok(mut last) = LAST.lock() {
        let last = last.get_or_insert_with(HashMap::new);
        if last.get(what) != Some(&line) {
            crate::log::info("sound", &line);
            if last.len() >= MOST {
                last.clear();
            }
            last.insert(what.to_owned(), line);
        }
    }
    listener.ok()
}

unsafe fn channels_of(client: &IAudioClient) -> u16 {
    let Ok(format) = client.GetMixFormat() else { return 2 };
    let channels = (*format).nChannels;
    CoTaskMemFree(Some(format.cast()));
    channels
}

/// Left and right in turn, with values as high as they are in 16 bit.
fn stereo(samples: &[f32], channels: usize, gain: f32) -> impl Iterator<Item = f32> + '_ {
    samples.chunks_exact(channels).flat_map(move |frame| [frame[0], frame[channels - 1]].map(|v| v * gain * 32_767.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_is_converted_without_wrapping_around() {
        let converted = |samples: &[f32], channels, gain| -> Vec<i16> { stereo(samples, channels, gain).map(to_i16).collect() };
        // Not a number becomes 0.
        assert_eq!(converted(&[1.0, -1.0, 2.0, f32::NAN], 2, 1.0), [32_767, -32_767, i16::MAX, 0]);
        assert_eq!(converted(&[0.5], 1, 0.5), [8192, 8192]);
    }

    #[test]
    #[ignore = "opens every microphone for a moment"]
    fn a_stream_is_on_the_device_it_is_for() {
        use crate::audio::devices::{enumerate_input_devices, enumerate_output_devices};
        use windows::core::Interface;
        use windows::Win32::Media::Audio::{IAudioSessionControl, IAudioSessionControl2};
        let _com = crate::mf::Com::start();
        for (way, names) in [(Way::Out, enumerate_output_devices()), (Way::In, enumerate_input_devices())] {
            for name in names {
                let id = wanted(way, &name).unwrap();
                let stream = unsafe { if way == Way::Out { open_output(&id) } else { open_microphone(&id) } };
                let session: IAudioSessionControl = unsafe { stream.unwrap().client.GetService() }.unwrap();
                let told = unsafe { session.cast::<IAudioSessionControl2>().unwrap().GetSessionIdentifier().unwrap().to_string() };
                assert!(told.unwrap().starts_with(&id), "{name}");
            }
        }
    }

    /// Keeps nothing of what it hears.
    /// `cargo test --lib nothing_is_lost_while -- --ignored --nocapture`
    #[test]
    #[ignore = "listens to all programs and keeps every core busy for some seconds"]
    fn nothing_is_lost_while_the_pc_is_busy() {
        use std::time::{Duration, Instant};
        let mut stream = SoundStream::of_program(std::process::id(), false).unwrap();
        // Windows takes a moment to begin.
        std::thread::sleep(Duration::from_millis(500));
        stream.read(1.0);
        let until = Instant::now() + Duration::from_secs(6);
        let cores = std::thread::available_parallelism().map_or(8, usize::from);
        for _ in 0..cores * 2 {
            std::thread::spawn(move || while Instant::now() < until {});
        }
        let (mut all, mut began) = (0, None);
        for wait in [100, 10, 300, 1_000, 1_700, 0, 10, 2_500, 0, 0, 20] {
            std::thread::sleep(Duration::from_millis(wait));
            let (pcm, ended) = stream.read(1.0);
            let (frames, late) = (pcm.len() / 4, (qpc_now_100ns() - ended) / 10_000);
            println!("after {wait} ms: {} ms of sound that ended {late} ms ago", frames / 48);
            all += frames;
            // Every piece ends where its length says.
            let from = *began.get_or_insert(ended - frames as i64 * 10_000 / 48);
            let off = (ended - from) as f64 / 10_000.0 - all as f64 / 48.0;
            assert!(off.abs() < 12.0 && !stream.came.dropped, "{off} ms are missing");
        }
        assert!(!stream.lost && all > 48 * 5_500, "{} ms", all / 48);
    }
}
