//! The named pipe between the window and the recorder: one line of JSON for
//! each request and one for each answer.

mod access;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::core::{Error, Result as WinResult, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::{NoAnswer, Reply, Request};
use access::{is_trusted_program, own_folder, Access};

const MAX_LINE: usize = 64 * 1024 * 1024;
const PIECE: usize = 64 * 1024;
const OUT_BUFFER: u32 = 256 * 1024;
const IN_BUFFER: u32 = 64 * 1024;

const MAX_CONNECTIONS: usize = 8;
const REQUEST_WITHIN: Duration = Duration::from_secs(5);
const WRITE_WITHIN: Duration = Duration::from_secs(5);
const LOOK_AT_STOP: Duration = Duration::from_millis(100);
const CREATE_AGAIN: Duration = Duration::from_millis(50);

const OPEN_TRIES: u32 = 8;
const FREE_PIPE_MS: u32 = 150;
const OPEN_PAUSE: Duration = Duration::from_millis(30);

/// Answers requests on the pipe `name` until `stop`, then waits for the open
/// connections to finish.
pub fn answer_pipe(
    name: &str,
    stop: &AtomicBool,
    answer: impl Fn(Request) -> Reply + Sync,
) {
    let own_folder = own_folder();
    let is_trusted = |pipe: &Pipe| {
        pipe.client_program()
            .is_some_and(|program| is_trusted_program(&program, own_folder.as_deref()))
    };
    serve(name, stop, is_trusted, answer);
}

/// Sends one request and waits for its answer.
pub(super) fn ask(
    pipe_name: &str,
    request: &Request,
    at_most: Duration,
) -> Result<Reply, NoAnswer> {
    let none = |why: &str| NoAnswer { why: why.to_owned(), still_busy: false };
    let pipe = Pipe::open(pipe_name).ok_or_else(|| none("The recorder is not running"))?;
    let mut line = serde_json::to_vec(request).map_err(|e| none(&format!("This cannot be asked: {e}")))?;
    line.push(b'\n');
    pipe.write_all(&line, WRITE_WITHIN).ok_or_else(|| none("The recorder does not take the request"))?;
    let asked_at = Instant::now();
    let answer = LineReader::default().next(&pipe, at_most, None).ok_or_else(|| NoAnswer {
        // Sooner than that it has gone.
        still_busy: asked_at.elapsed() >= at_most,
        ..none("The recorder does not answer")
    })?;
    serde_json::from_slice(&answer).map_err(|e| none(&format!("The recorder's answer cannot be read: {e}")))
}

/// Whether the recorder at the other end belongs to another copy of Rewarp. It
/// does not answer this one.
pub(super) fn is_of_another_copy(pipe_name: &str) -> bool {
    let recorder = Pipe::open(pipe_name).and_then(|pipe| pipe.server_program());
    recorder.is_some_and(|program| !is_trusted_program(&program, own_folder().as_deref()))
}

// ---- Server ----

fn serve(
    name: &str,
    stop: &AtomicBool,
    is_trusted: impl Fn(&Pipe) -> bool + Sync,
    answer: impl Fn(Request) -> Reply + Sync,
) {
    let Some(access) = Access::this_user_only() else {
        crate::log::error("ipc", "Windows does not tell who the user is, so the window gets no answers");
        return;
    };
    let open = AtomicUsize::new(0);
    let (open, is_trusted, answer) = (&open, &is_trusted, &answer);
    std::thread::scope(|scope| {
        let mut listening: Option<Pipe> = None;
        while !stop.load(Ordering::Relaxed) {
            let Some(pipe) = listening.take() else {
                // With no pipe of ours left, the name must be claimed anew.
                let first = open.load(Ordering::Acquire) == 0;
                match Pipe::create(name, &access, first) {
                    Ok(pipe) => listening = Some(pipe),
                    Err(e) => {
                        crate::log::warn_once("ipc", &format!("the pipe for the window cannot be made: {e}"));
                        std::thread::sleep(CREATE_AGAIN);
                    }
                }
                continue;
            };
            let connected = pipe.wait_for_client(stop);
            // Listen again before letting go of this one, so the name never
            // becomes free for others.
            listening = Pipe::create(name, &access, false).ok();
            if !connected {
                continue;
            }
            let Some(place) = Place::take(open) else {
                continue;
            };
            let connection = Connection {
                pipe,
                _place: place,
            };
            // If no thread can be started, dropping the closure closes the pipe.
            let _ = std::thread::Builder::new()
                .name("ipc".to_owned())
                .spawn_scoped(scope, move || {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        connection.serve(is_trusted, stop, answer);
                    }));
                });
        }
    });
}

fn talk(pipe: &Pipe, stop: &AtomicBool, answer: &impl Fn(Request) -> Reply) {
    let mut lines = LineReader::default();
    while let Some(line) = lines.next(pipe, REQUEST_WITHIN, Some(stop)) {
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => answer(request),
            Err(e) => Reply::err(format!("The request cannot be read: {e}")),
        };
        drop(line);
        let Ok(mut bytes) = serde_json::to_vec(&response) else {
            return;
        };
        bytes.push(b'\n');
        // A request to stop comes over this pipe too, so its answer is still
        // written in full after `stop` is set.
        if pipe.write_all(&bytes, WRITE_WITHIN).is_none() {
            return;
        }
    }
}

/// A counted connection. The pipe closes before the count goes down.
struct Connection<'a> {
    pipe: Pipe,
    // Dropped after the pipe, since fields go in this order.
    _place: Place<'a>,
}

impl Connection<'_> {
    /// Strangers get no word. A method, so that a thread takes the whole
    /// connection and not just the pipe.
    fn serve(
        &self,
        is_trusted: &impl Fn(&Pipe) -> bool,
        stop: &AtomicBool,
        answer: &impl Fn(Request) -> Reply,
    ) {
        if is_trusted(&self.pipe) {
            talk(&self.pipe, stop, answer);
        } else {
            crate::log::warn_once("ipc", "a program that does not belong to Rewarp was turned away");
        }
    }
}

struct Place<'a>(&'a AtomicUsize);

impl<'a> Place<'a> {
    /// None if there are too many connections already.
    fn take(open: &'a AtomicUsize) -> Option<Self> {
        let place = Self(open);
        (open.fetch_add(1, Ordering::AcqRel) < MAX_CONNECTIONS).then_some(place)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

// ---- Lines ----

/// Cuts what arrives into lines and keeps the rest for the next one.
#[derive(Default)]
struct LineReader {
    pending: Vec<u8>,
    piece: Vec<u8>,
}

impl LineReader {
    /// The next line without its end. None if it is not there in time, is too
    /// long, the other side left, or `stop` was set.
    fn next(
        &mut self,
        pipe: &Pipe,
        at_most: Duration,
        stop: Option<&AtomicBool>,
    ) -> Option<Vec<u8>> {
        let until = Instant::now() + at_most;
        let mut searched = 0;
        loop {
            let unseen = self.pending.get(searched..)?;
            if let Some(at) = unseen.iter().position(|byte| *byte == b'\n') {
                let end = searched + at;
                let rest = self.pending.split_off(end + 1);
                let mut line = std::mem::replace(&mut self.pending, rest);
                line.truncate(end);
                return Some(line);
            }
            searched = self.pending.len();
            if searched > MAX_LINE {
                return None;
            }
            self.piece.resize(PIECE, 0);
            let count = pipe.read(&mut self.piece, until, stop)?;
            self.pending.extend_from_slice(self.piece.get(..count)?);
        }
    }
}

// ---- Pipe ----

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// One end of a connection. Used by one thread at a time.
struct Pipe {
    handle: Owned,
    /// Set by Windows when the running read, write or connect has ended.
    ended: Owned,
}

// SAFETY: both handles may be used from any thread.
unsafe impl Send for Pipe {}

impl Pipe {
    /// Closing a server end keeps what the client has not read yet, so the last
    /// answer arrives. FlushFileBuffers would wait without limit for a client
    /// that hangs, and only DisconnectNamedPipe throws unread data away.
    fn create(name: &str, access: &Access, first: bool) -> WinResult<Self> {
        let name = crate::win32::to_wide_null(name);
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: access.descriptor(),
            bInheritHandle: false.into(),
        };
        let mut open = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: the name ends in 0, and all pointers are valid for the call.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                open,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                OUT_BUFFER,
                IN_BUFFER,
                0,
                Some(&security),
            )
        };
        if handle.is_invalid() {
            return Err(Error::from_win32());
        }
        Self::from_handle(Owned(handle))
    }

    /// Opens the client end. A busy pipe is tried a few times.
    fn open(name: &str) -> Option<Self> {
        let wide = crate::win32::to_wide_null(name);
        let name = PCWSTR(wide.as_ptr());
        for attempt in 0..OPEN_TRIES {
            if attempt > 0 {
                std::thread::sleep(OPEN_PAUSE);
            }
            // The other end may learn who we are, but not act as us.
            // SAFETY: `wide` ends in 0 and outlives the calls.
            let opened = unsafe {
                CreateFileW(
                    name,
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            match opened {
                Ok(handle) => return Self::from_handle(Owned(handle)).ok(),
                Err(e) => {
                    let missing = e.code() == ERROR_FILE_NOT_FOUND.to_hresult();
                    if missing && !super::is_recorder_running() {
                        return None;
                    }
                }
            }
            // Returns at once if the pipe does not exist.
            // SAFETY: as above.
            let _ = unsafe { WaitNamedPipeW(name, FREE_PIPE_MS) };
        }
        None
    }

    fn from_handle(handle: Owned) -> WinResult<Self> {
        // SAFETY: plain call; the event is owned at once.
        let ended = Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?);
        Ok(Self { handle, ended })
    }

    /// The program at the other end, asked by the server.
    fn client_program(&self) -> Option<PathBuf> {
        let mut pid = 0u32;
        // SAFETY: valid handle and out-pointer.
        unsafe { GetNamedPipeClientProcessId(self.handle.0, &mut pid) }.ok()?;
        crate::game_finder::program_path(pid)
    }

    /// The program at the other end, asked by the client.
    fn server_program(&self) -> Option<PathBuf> {
        let mut pid = 0u32;
        // SAFETY: as above.
        unsafe { GetNamedPipeServerProcessId(self.handle.0, &mut pid) }.ok()?;
        crate::game_finder::program_path(pid)
    }

    /// True once a client is there; false after `stop` or a failure.
    fn wait_for_client(&self, stop: &AtomicBool) -> bool {
        self.run(None, Some(stop), |overlapped| {
            // SAFETY: `run` keeps `overlapped` until the call has ended.
            match unsafe { ConnectNamedPipe(self.handle.0, Some(overlapped)) } {
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Started::Finished,
                result => Started::from(result),
            }
        })
        .is_some()
    }

    /// Reads what is there, at least one byte.
    fn read(&self, into: &mut [u8], until: Instant, stop: Option<&AtomicBool>) -> Option<usize> {
        self.run(Some(until), stop, |overlapped| {
            // SAFETY: `run` returns only after the read has ended, and `into`
            // is borrowed for longer than that.
            unsafe { ReadFile(self.handle.0, Some(into), None, Some(overlapped)) }.into()
        })
        .filter(|count| *count > 0)
    }

    fn write_all(&self, bytes: &[u8], within: Duration) -> Option<()> {
        let until = Instant::now() + within;
        for piece in bytes.chunks(PIECE) {
            let mut left = piece;
            while !left.is_empty() {
                let count = self
                    .run(Some(until), None, |overlapped| {
                        // SAFETY: as in `read`.
                        unsafe { WriteFile(self.handle.0, Some(left), None, Some(overlapped)) }
                            .into()
                    })
                    .filter(|count| *count > 0)?;
                left = left.get(count..)?;
            }
        }
        Some(())
    }

    /// Runs one overlapped call to its end and gives the bytes it moved. When
    /// time is up or `stop` is set it is cancelled; either way Windows is done
    /// with its memory before this returns.
    fn run(
        &self,
        until: Option<Instant>,
        stop: Option<&AtomicBool>,
        start: impl FnOnce(*mut OVERLAPPED) -> Started,
    ) -> Option<usize> {
        // SAFETY: our own event.
        unsafe { ResetEvent(self.ended.0) }.ok()?;
        let mut overlapped = OVERLAPPED {
            hEvent: self.ended.0,
            ..Default::default()
        };
        let overlapped = &raw mut overlapped;
        match start(overlapped) {
            Started::Finished => return Some(0),
            Started::Failed => return None,
            Started::Running => {}
        }
        if !self.wait_until_ended(until, stop) {
            // SAFETY: cancels only this call. Failing means it has ended.
            let _ = unsafe { CancelIoEx(self.handle.0, Some(overlapped)) };
        }
        let mut count = 0u32;
        // Waits for the end, which is certain and near now. A call that made it
        // before it was cancelled still counts.
        // SAFETY: the call was started with this `overlapped`.
        unsafe { GetOverlappedResult(self.handle.0, overlapped, &mut count, true) }.ok()?;
        Some(count as usize)
    }

    fn wait_until_ended(&self, until: Option<Instant>, stop: Option<&AtomicBool>) -> bool {
        loop {
            let left = until.map_or(LOOK_AT_STOP, |until| {
                until.saturating_duration_since(Instant::now())
            });
            let wait = if stop.is_some() {
                left.min(LOOK_AT_STOP)
            } else {
                left
            };
            // Rounded up, so the last part of a millisecond is not spent spinning.
            let millis = wait.as_micros().div_ceil(1000).min(60_000) as u32;
            // SAFETY: our own event.
            match unsafe { WaitForSingleObject(self.ended.0, millis) } {
                WAIT_OBJECT_0 => return true,
                WAIT_TIMEOUT => {}
                _ => return false,
            }
            let stopped = stop.is_some_and(|stop| stop.load(Ordering::Relaxed));
            if stopped || until.is_some_and(|until| Instant::now() >= until) {
                return false;
            }
        }
    }
}

enum Started {
    Running,
    /// Done without anything to wait for.
    Finished,
    Failed,
}

impl From<WinResult<()>> for Started {
    fn from(result: WinResult<()>) -> Self {
        match result {
            // Also signals the event, so it is waited for like the others.
            Ok(()) => Self::Running,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => Self::Running,
            Err(_) => Self::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_name(name: &str) -> String {
        format!(r"\\.\pipe\rewarp-test-{}-{name}", std::process::id())
    }

    /// Both ends of one connection: server, client.
    fn pair(name: &str) -> (Pipe, Pipe) {
        let name = test_name(name);
        let access = Access::this_user_only().unwrap();
        let server = Pipe::create(&name, &access, true).unwrap();
        let client = Pipe::open(&name).unwrap();
        assert!(server.wait_for_client(&AtomicBool::new(false)));
        (server, client)
    }

    /// Runs `client` against a server that trusts everyone, then stops it.
    fn with_server<T>(
        name: &str,
        answer: impl Fn(Request) -> Reply + Send + Sync,
        client: impl FnOnce(&str) -> T,
    ) -> T {
        struct StopAtEnd<'a>(&'a AtomicBool);
        impl Drop for StopAtEnd<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let name = test_name(name);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _stop = StopAtEnd(&stop);
            scope.spawn(|| serve(&name, &stop, |_| true, answer));
            client(&name)
        })
    }

    /// The server may still be starting.
    fn open_soon(name: &str) -> Pipe {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(pipe) = Pipe::open(name) {
                return pipe;
            }
            assert!(Instant::now() < until, "no pipe");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn both_ends_know_the_other_program() {
        let (server, client) = pair("programs");
        let me = std::env::current_exe().unwrap();
        assert_eq!([server.client_program(), client.server_program()], [Some(me.clone()), Some(me)]);
        assert!(!is_of_another_copy(&test_name("nobody")), "no recorder at all");
    }

    #[test]
    fn long_lines_arrive_whole() {
        let (server, client) = pair("long");
        let long: Vec<u8> = (0..5_000_000u32).map(|i| b'a' + (i % 26) as u8).collect();
        std::thread::scope(|scope| {
            let long = &long;
            scope.spawn(move || {
                let mut bytes = long.clone();
                bytes.extend_from_slice(b"\nsecond\n");
                client.write_all(&bytes, SOON).unwrap();
            });
            let mut lines = LineReader::default();
            assert!(lines.next(&server, SOON, None).unwrap() == *long);
            assert_eq!(lines.next(&server, SOON, None).unwrap(), b"second");
        });
    }

    #[test]
    fn silence_ends_in_time_and_loses_nothing() {
        let (server, client) = pair("silence");
        let mut lines = LineReader::default();
        let start = Instant::now();
        assert!(lines
            .next(&server, Duration::from_millis(30), None)
            .is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
        client.write_all(b"late\n", SOON).unwrap();
        assert_eq!(lines.next(&server, SOON, None).unwrap(), b"late");
    }

    #[test]
    fn leaving_is_noticed() {
        let (server, client) = pair("leaving");
        drop(client);
        let start = Instant::now();
        assert!(LineReader::default().next(&server, SOON, None).is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn writing_to_someone_who_never_reads_ends() {
        let (server, _client) = pair("deaf");
        let start = Instant::now();
        let bytes = vec![b'x'; 2_000_000];
        assert!(server
            .write_all(&bytes, Duration::from_millis(100))
            .is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn last_answer_arrives_after_closing() {
        let (server, client) = pair("last");
        let mut answer = vec![b'x'; 200_000];
        answer.push(b'\n');
        server.write_all(&answer, SOON).unwrap();
        drop(server);
        std::thread::sleep(Duration::from_millis(100));
        let line = LineReader::default().next(&client, SOON, None).unwrap();
        assert_eq!(line.len(), 200_000);
    }

    #[test]
    fn name_can_be_claimed_only_once() {
        let name = test_name("claim");
        let access = Access::this_user_only().unwrap();
        let _held = Pipe::create(&name, &access, true).unwrap();
        assert!(Pipe::create(&name, &access, true).is_err());
        assert!(Pipe::create(&name, &access, false).is_ok());
    }

    #[test]
    fn strangers_get_no_answer() {
        let name = test_name("stranger");
        let stop = AtomicBool::new(false);
        let answered = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                answer_pipe(&name, &stop, |_| {
                    answered.store(true, Ordering::Relaxed);
                    Reply::err("answered".to_owned())
                })
            });
            drop(open_soon(&name));
            let result = ask(&name, &Request::State, Duration::from_secs(2));
            stop.store(true, Ordering::Relaxed);
            assert!(result.is_err());
        });
        assert!(!answered.load(Ordering::Relaxed));
    }

    #[test]
    fn asks_and_answers() {
        let answer = |_| Reply::err("hello".to_owned());
        with_server("ask", answer, |name| {
            drop(open_soon(name));
            for _ in 0..20 {
                let response = ask(name, &Request::State, SOON).unwrap();
                let text = serde_json::to_string(&response).unwrap();
                assert!(text.contains("hello"), "{text}");
            }
        });
    }

    /// A thread that died lets go of its pipe at once.
    #[test]
    fn busy_is_told_from_gone() {
        let slow = |_| {
            std::thread::sleep(Duration::from_millis(300));
            Reply::default()
        };
        let still_busy = |name: &str, at_most: u64| {
            drop(open_soon(name));
            ask(name, &Request::State, Duration::from_millis(at_most)).unwrap_err().still_busy
        };
        with_server("busy", slow, |name| assert!(still_busy(name, 50)));
        with_server("gone", |_| panic!("expected by the test"), |name| assert!(!still_busy(name, 5000)));
        assert!(!ask(&test_name("nobody"), &Request::State, SOON).unwrap_err().still_busy);
    }

    #[test]
    fn broken_json_is_answered_and_the_connection_stays() {
        let answer = |_| Reply::err("fine".to_owned());
        with_server("broken", answer, |name| {
            let pipe = open_soon(name);
            let mut lines = LineReader::default();
            pipe.write_all(b"{nonsense\n", SOON).unwrap();
            let first = lines.next(&pipe, SOON, None).unwrap();
            assert!(String::from_utf8_lossy(&first).contains("The request cannot be read: "));
            let mut request = serde_json::to_vec(&Request::State).unwrap();
            request.push(b'\n');
            pipe.write_all(&request, SOON).unwrap();
            let second = lines.next(&pipe, SOON, None).unwrap();
            assert!(String::from_utf8_lossy(&second).contains("fine"));
        });
    }

    #[test]
    fn panics_do_not_use_up_connections() {
        with_server(
            "panic",
            |_| panic!("expected by the test"),
            |name| {
                drop(open_soon(name));
                for _ in 0..MAX_CONNECTIONS + 2 {
                    assert!(ask(name, &Request::State, SOON).is_err());
                }
                // Broken JSON never reaches the panicking part.
                let pipe = open_soon(name);
                pipe.write_all(b"x\n", SOON).unwrap();
                assert!(LineReader::default().next(&pipe, SOON, None).is_some());
            },
        );
    }

    #[test]
    fn too_many_connections_are_closed() {
        let answer = |_| Reply::err("fine".to_owned());
        with_server("many", answer, |name| {
            let mut held = Vec::new();
            for _ in 0..MAX_CONNECTIONS {
                let pipe = open_soon(name);
                pipe.write_all(b"x\n", SOON).unwrap();
                assert!(LineReader::default().next(&pipe, SOON, None).is_some());
                held.push(pipe);
            }
            let extra = open_soon(name);
            let _ = extra.write_all(b"x\n", SOON);
            assert!(LineReader::default().next(&extra, SOON, None).is_none());
        });
    }
}
