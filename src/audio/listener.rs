//! Takes sound from Windows the moment it is there. Of a program Windows keeps
//! no more than 30 ms, however much it is asked for, so every stream has a
//! thread that does nothing else: whatever keeps the rest of the recorder busy,
//! nothing gets lost.

use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, TryLockError, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{w, Result};
use windows::Win32::Foundation::{CloseHandle, ERROR_TIMEOUT, E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, GetCurrentThread, SetEvent, SetThreadPriority,
    WaitForSingleObject, THREAD_PRIORITY_TIME_CRITICAL,
};

use super::gate::Gate;
use super::stream::f32_48k;
use super::track::length;
use crate::mf::Com;
use crate::win32::now_100ns;

const RATE: usize = 48_000;
/// How much Windows is asked to keep, in 100 ns: 1 s. Devices do.
const BUFFER: i64 = 10_000_000;
/// Frames that wait at most until somebody fetches them, and how many are
/// handed over at once.
const KEPT: usize = 10 * RATE;
const PART: usize = RATE;
/// How long a stream may take to open and to close. A driver can hang when its
/// device is pulled out, and the other streams must not wait for that.
const OPENS_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5_000 });
const CLOSES_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2_000 });

/// Sound that has come in.
#[derive(Default)]
pub(super) struct Batch {
    /// 48 kHz, the channels of a frame next to each other.
    pub(super) samples: Vec<f32>,
    /// When the last of it came, in 100 ns.
    pub(super) ended: i64,
    /// Windows dropped some. There is silence in its place.
    pub(super) dropped: bool,
    /// It was too much to fetch at once.
    pub(super) more: bool,
}

/// A stream that runs. Only for the thread that opened it.
pub(super) struct Opened {
    pub(super) client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: Event,
    channels: usize,
    of_program: bool,
}

impl Opened {
    pub(super) unsafe fn start(client: IAudioClient, channels: u16, flags: u32, of_program: bool) -> Result<Self> {
        let flags = flags
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &f32_48k(channels), None)?;
        let ready = Event::new()?;
        client.SetEventHandle(ready.0 .0)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Self { client, capture, ready, channels: channels.into(), of_program })
    }

    /// Adds all there is right now to `batch`.
    unsafe fn take(&self, batch: &mut Batch, follow: &mut Follow) -> Result<()> {
        while self.capture.GetNextPacketSize()? > 0 {
            let (mut data, mut got, mut flags, mut at, mut began) = (std::ptr::null_mut(), 0, 0, 0, 0);
            self.capture.GetBuffer(&mut data, &mut got, &mut flags, Some(&mut at), Some(&mut began))?;
            if got == 0 {
                break;
            }
            let (now, flagged) = (now_100ns(), |flag: i32| flags & flag as u32 != 0);
            let missing = if self.of_program {
                follow.by_time(began, got, now)
            } else {
                follow.by_place(at, got, flagged(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0))
            };
            // Silence in its place, or the rest would come too early.
            batch.dropped |= missing > 0;
            let from = batch.samples.len() + missing * self.channels;
            batch.samples.resize(from, 0.0);
            let count = got as usize * self.channels;
            if flagged(AUDCLNT_BUFFERFLAGS_SILENT.0) || data.is_null() {
                batch.samples.resize(from + count, 0.0);
            } else {
                // SAFETY: Windows hands over this many until they are given back.
                batch.samples.extend_from_slice(std::slice::from_raw_parts(data.cast::<f32>(), count));
            }
            batch.ended = now;
            self.capture.ReleaseBuffer(got)?;
        }
        Ok(())
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Listens to a stream until it goes out of scope.
pub(super) struct Listener {
    id: String,
    shared: Arc<Shared>,
    ready: Event,
    channels: usize,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    came: Mutex<Batch>,
    stop: AtomicBool,
    /// Nothing more will come. Closing the stream can still take a while.
    over: AtomicBool,
}

/// Those whose driver hangs, and what their thread still holds on to.
static STUCK: Mutex<Vec<(String, Weak<Shared>)>> = Mutex::new(Vec::new());

fn give_up(id: &str, shared: &Arc<Shared>) {
    crate::log::warn("sound", &format!("no answer from {id}"));
    // It ends by itself once the driver comes back.
    shared.stop.store(true, Ordering::Relaxed);
    STUCK.lock().unwrap_or_else(|e| e.into_inner()).push((id.to_owned(), Arc::downgrade(shared)));
}

fn is_stuck(id: &str) -> bool {
    let mut stuck = STUCK.lock().unwrap_or_else(|e| e.into_inner());
    stuck.retain(|(_, held)| held.strong_count() > 0);
    stuck.iter().any(|(stuck, _)| stuck == id)
}

impl Listener {
    /// `open` runs on the thread that listens, which has COM. `id` tells which
    /// device or program it is: one that still hangs is not tried again.
    pub(super) fn start(id: &str, gate: Option<Gate>, open: impl FnOnce() -> Result<Opened> + Send + 'static) -> Result<Self> {
        if is_stuck(id) {
            return Err(ERROR_TIMEOUT.into());
        }
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let (tell, told) = channel();
        let listen = move || {
            let _com = Com::start();
            match open() {
                Ok(stream) => {
                    let _ = tell.send(Ok((stream.ready.clone(), stream.channels)));
                    listen(&stream, &theirs, gate);
                    theirs.over.store(true, Ordering::Release);
                }
                Err(e) => {
                    let _ = tell.send(Err(e.code()));
                }
            }
        };
        let thread = std::thread::Builder::new().name("sound".into()).spawn(listen).map_err(|_| E_FAIL)?;
        let (ready, channels) = match told.recv_timeout(OPENS_WITHIN) {
            Ok(opened) => opened?,
            Err(RecvTimeoutError::Disconnected) => return Err(E_FAIL.into()),
            Err(RecvTimeoutError::Timeout) => {
                give_up(id, &shared);
                return Err(ERROR_TIMEOUT.into());
            }
        };
        Ok(Self { id: id.to_owned(), shared, ready, channels, thread: Some(thread) })
    }

    pub(super) fn channels(&self) -> usize {
        self.channels
    }

    /// Everything since the last call, but only a second at a time. False once
    /// the device is gone and nothing is left of it.
    pub(super) fn fetch(&self, into: &mut Batch) -> bool {
        // Asked first: what it had is handed over before it ends.
        let ended = self.thread.as_ref().is_none_or(JoinHandle::is_finished);
        let listens = !ended && !self.shared.over.load(Ordering::Acquire);
        let mut came = self.shared.came.lock().unwrap_or_else(|e| e.into_inner());
        into.samples.clear();
        let most = PART * self.channels;
        if came.samples.len() <= most {
            std::mem::swap(&mut came.samples, &mut into.samples);
        } else {
            into.samples.extend(came.samples.drain(..most));
        }
        let left = came.samples.len() / self.channels;
        into.ended = came.ended - length(left);
        into.dropped = std::mem::take(&mut came.dropped);
        into.more = left > 0;
        listens || left > 0
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.ready.set();
        // Some drivers allow only one stream at a time: this one has to be
        // closed before the next is opened.
        if let Some(thread) = self.thread.take() {
            // SAFETY: the thread is held until after this.
            let ended = unsafe { WaitForSingleObject(HANDLE(thread.as_raw_handle()), CLOSES_WITHIN.as_millis() as u32) };
            if ended != WAIT_OBJECT_0 {
                give_up(&self.id, &self.shared);
            }
        }
    }
}

fn listen(stream: &Opened, shared: &Shared, mut gate: Option<Gate>) {
    let _priority = ProAudio::start();
    let (mut batch, mut follow) = (Batch::default(), Follow::default());
    let mut works = true;
    while works && !shared.stop.load(Ordering::Relaxed) {
        // A device that is gone gives no signal, so it is looked at anyway.
        stream.ready.wait(200);
        let before = batch.samples.len();
        // SAFETY: it was opened on this thread.
        works = unsafe { stream.take(&mut batch, &mut follow) }.is_ok();
        if let Some(gate) = &mut gate {
            gate.apply(&mut batch.samples[before..], stream.channels);
        }
        if !batch.samples.is_empty() {
            shared.hand_over(&mut batch, stream.channels, !works);
        }
    }
}

impl Shared {
    /// If somebody fetches right now it is not waited for: the next time will
    /// do, unless this is the `last`.
    fn hand_over(&self, batch: &mut Batch, channels: usize, last: bool) {
        let came = if last { self.came.lock().map_err(TryLockError::from) } else { self.came.try_lock() };
        let mut came = match came {
            Ok(came) => came,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        // Nobody has fetched for ages.
        if came.samples.len() > KEPT * channels {
            came.samples.clear();
            came.dropped = true;
        }
        came.samples.append(&mut batch.samples);
        came.ended = batch.ended;
        came.dropped |= std::mem::take(&mut batch.dropped);
    }
}

/// Notices sound that Windows dropped because it was not taken in time.
#[derive(Default)]
struct Follow {
    /// The frame at which the next packet should begin.
    next: Option<u64>,
    /// When the last one was taken.
    taken: i64,
}

impl Follow {
    /// Frames missing before a packet of a device: Windows tells where it
    /// belongs, and that there is a gap.
    fn by_place(&mut self, at: u64, got: u32, flagged: bool) -> usize {
        let expected = self.next.replace(at + u64::from(got));
        expected.filter(|_| flagged).map_or(0, |next| gap(next, at))
    }

    /// Frames missing before a packet of a program. All there is to go by is
    /// the time when it began, in 100 ns. A jump in it counts only if the
    /// packets waited for longer than Windows keeps them.
    fn by_time(&mut self, began: u64, got: u32, now: i64) -> usize {
        const KEPT_BY_WINDOWS: i64 = 300_000;
        let waited = now - std::mem::replace(&mut self.taken, now);
        if began == 0 {
            self.next = None;
            return 0;
        }
        let at = began * 48 / 10_000;
        let expected = self.next.replace(at + u64::from(got));
        expected.filter(|_| waited > KEPT_BY_WINDOWS).map_or(0, |next| gap(next, at))
    }
}

/// How many frames are missing between two pieces. Windows also reports a step
/// of a single one, with which it sets its clock right; nobody hears that.
fn gap(expected: u64, at: u64) -> usize {
    /// 5 ms.
    const HEARD: usize = RATE / 200;
    let missing = usize::try_from(at.saturating_sub(expected)).unwrap_or(0);
    if missing < HEARD { 0 } else { missing.min(2 * RATE) }
}

/// Has Windows treat this thread as one that must not miss a beat, until it
/// goes out of scope.
struct ProAudio(Option<HANDLE>);

impl ProAudio {
    fn start() -> Self {
        let mut task = 0;
        // SAFETY: a plain call.
        let given = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
        if let Err(e) = &given {
            // The service that does it can be switched off. This comes close,
            // and the thread ends together with its sound.
            // SAFETY: as above.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
            crate::log::warn_once("sound", &format!("Windows does not put sound first on this PC: {e}"));
        }
        Self(given.ok())
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        if let Some(h) = self.0 {
            // SAFETY: undoes the call above on the same thread.
            let _ = unsafe { AvRevertMmThreadCharacteristics(h) };
        }
    }
}

/// Something one thread waits for and another one tells. Clones of it are the
/// same event.
#[derive(Clone)]
pub(super) struct Event(Arc<Handle>);

struct Handle(HANDLE);
// SAFETY: events may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Event {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: the handle goes straight into the value that closes it.
        unsafe { CreateEventW(None, false, false, None) }.map(|h| Self(Arc::new(Handle(h))))
    }

    pub(super) fn set(&self) {
        // SAFETY: it is open as long as somebody has it.
        let _ = unsafe { SetEvent(self.0 .0) };
    }

    /// False if the time was over first.
    pub(super) fn wait(&self, at_most_ms: u32) -> bool {
        // SAFETY: as in `set`.
        unsafe { WaitForSingleObject(self.0 .0, at_most_ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: nobody else has it any more.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const MS: i64 = 10_000;

    #[test]
    fn a_device_that_sets_its_clock_right_has_no_gap() {
        assert_eq!(gap(48_000, 48_000), 0);
        assert_eq!(gap(48_000, 48_001), 0);
        assert_eq!(gap(48_000, 0), 0, "it started over");
        assert_eq!(gap(48_000, 48_480), 480);
        assert_eq!(gap(48_000, u64::MAX), 2 * RATE);
        // Without a word from Windows a jump is none either.
        let mut follow = Follow::default();
        let missing = [(0, true), (480, false), (1_440, true), (2_400, false)].map(|(at, flagged)| follow.by_place(at, 480, flagged));
        assert_eq!(missing, [0, 0, 480, 0]);
    }

    #[test]
    fn a_driver_that_hangs_holds_up_nobody() {
        let (come_back, wait) = channel::<()>();
        let started = Instant::now();
        let hangs = move || {
            let _ = wait.recv();
            Err(E_FAIL.into())
        };
        assert!(Listener::start("hangs", None, hangs).is_err());
        assert!(is_stuck("hangs") && !is_stuck("works"), "only that one is not tried again");
        assert!(Listener::start("hangs", None, || unreachable!()).is_err());
        assert!(started.elapsed() < OPENS_WITHIN * 3);
        drop(come_back);
        let mut looks = (0..200).map(|_| std::thread::sleep(Duration::from_millis(10)));
        assert!(looks.any(|()| !is_stuck("hangs")), "until it is back");
    }

    #[test]
    fn after_a_long_wait_a_second_comes_at_a_time() {
        let came = Batch { samples: vec![0.5; 5 * RATE], ended: 9_000 * MS, dropped: true, more: false };
        let shared = Arc::new(Shared { came: Mutex::new(came), ..Shared::default() });
        let gone = Listener { id: String::new(), shared, ready: Event::new().unwrap(), channels: 2, thread: None };
        let mut into = Batch::default();
        for (ended, len, more) in [(7_500, 2 * RATE, true), (8_500, 2 * RATE, true), (9_000, RATE, false)] {
            // Its device is gone, but only the last time nothing is left.
            assert_eq!(gone.fetch(&mut into), more);
            assert_eq!((into.ended, into.samples.len(), into.more), (ended * MS, len, more));
            assert_eq!(into.dropped, ended == 7_500);
        }
    }

    /// Packets of 10 ms: when each began and when it was taken, in ms.
    fn missing(packets: &[(i64, i64)]) -> Vec<usize> {
        let mut follow = Follow::default();
        packets.iter().map(|(began, taken)| follow.by_time((began * MS) as u64, 480, taken * MS) / 48).collect()
    }

    #[test]
    fn a_gap_in_the_sound_of_a_program_is_found() {
        // Taken in time, however uneven its times are.
        assert_eq!(missing(&[(1_000, 1_010), (1_010, 1_020), (1_027, 1_030), (1_030, 1_059)]), [0; 4]);
        // Too late: the last three are there, those before are not.
        assert_eq!(missing(&[(1_000, 1_010), (1_280, 1_310), (1_290, 1_310), (1_300, 1_310)]), [0, 270, 0, 0]);
        // Late, but nothing is missing.
        assert_eq!(missing(&[(1_000, 1_010), (1_010, 1_044), (1_020, 1_044)]), [0; 3]);
        // Times that are not told.
        assert_eq!(missing(&[(0, 1_010), (0, 1_900), (1_890, 1_950)]), [0; 3]);
    }
}
