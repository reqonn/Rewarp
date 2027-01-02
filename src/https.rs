//! Web requests with Windows' own WinHTTP: no other program is started for
//! them. Only https, also after a redirect, and with the proxy of the PC.
//! `line` is for a server that is asked many things, like cloud storage.

mod line;
pub use line::{Answer, Ask, Line};

use std::ffi::c_void;
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_IPV6_FAST_FALLBACK, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const PORT: u16 = 443;
/// An answer kept in memory; larger ones go into a file.
const MOST_IN_MEMORY: usize = 4 * 1024 * 1024;
/// For each address of the server.
const CONNECT_MS: i32 = 10_000;
/// Read at once. Windows waits until all of it is there, so it is little enough
/// to notice a download that has stalled.
const CHUNK: usize = 8 * 1024;
/// A download that brings less than this in a minute has stalled.
const LEAST_PER_MINUTE: u64 = 60_000;
const MINUTE: Duration = Duration::from_secs(60);
const BETWEEN_TRIES: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    /// The server answered, but not with what was asked for.
    Status(u32),
    /// An error of WinHTTP. Windows has no words for them.
    Windows(u32),
    /// Whoever wanted it does not want it any more.
    Stopped,
    Other(String),
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Status(status) => write!(f, "The server answered {status}"),
            Self::Windows(code) => write!(f, "error {code}"),
            Self::Stopped => f.write_str("Stopped"),
            Self::Other(why) => f.write_str(why.trim()),
        }
    }
}

impl From<windows::core::Error> for Fail {
    fn from(e: windows::core::Error) -> Self {
        match e.message() {
            words if words.trim().is_empty() => Self::Windows((e.code().0 & 0xffff) as u32),
            words => Self::Other(words),
        }
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

impl Fail {
    /// Whether it may work a moment later.
    fn passes(&self) -> bool {
        match self {
            Self::Status(status) => matches!(status, 408 | 429 | 500 | 502 | 503 | 504),
            Self::Windows(_) | Self::Other(_) => true,
            Self::Stopped => false,
        }
    }
}

/// How long one try may take, and how often to try again.
#[derive(Clone, Copy)]
pub struct Patience {
    pub secs: u64,
    pub retries: u32,
}

/// The answer to a GET. `headers` are lines such as `Accept: text/plain`.
pub fn get(url: &str, headers: &str, patience: Patience) -> Result<Vec<u8>, Fail> {
    keep_trying(patience, || {
        let mut answer = Vec::new();
        request(url, headers, None, patience.secs, &mut |part| {
            if answer.len() + part.len() > MOST_IN_MEMORY {
                return Err(Fail::Other("The answer is too big".into()));
            }
            answer.extend_from_slice(part);
            Ok(())
        })?;
        Ok(answer)
    })
}

/// Puts the answer into a file, which is made anew for every try.
pub fn download(url: &str, to: &Path, patience: Patience) -> Result<(), Fail> {
    keep_trying(patience, || {
        let mut file = File::create(to)?;
        request(url, "", None, patience.secs, &mut |part| Ok(file.write_all(part)?))
    })
}

/// Sends `body` once. Never follows a redirect, so it goes nowhere else.
pub fn post_json(url: &str, body: &[u8], secs: u64) -> Result<(), Fail> {
    request(url, "Content-Type: application/json", Some(body), secs, &mut |_| Ok(()))
}

fn keep_trying<T>(patience: Patience, mut attempt: impl FnMut() -> Result<T, Fail>) -> Result<T, Fail> {
    let mut left = patience.retries;
    loop {
        match attempt() {
            Err(fail) if left > 0 && fail.passes() => {
                left -= 1;
                std::thread::sleep(BETWEEN_TRIES);
            }
            result => return result,
        }
    }
}

/// The host and the path. Nothing that could mean another host is taken.
fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let fine = !host.is_empty() && host.chars().all(plain) && path.chars().all(|c| c.is_ascii_graphic());
    fine.then_some((host, if path.is_empty() { "/" } else { path }))
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle WinHTTP gave us, closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn handle(raw: *mut c_void) -> Result<Handle, Fail> {
    if raw.is_null() { Err(windows::core::Error::from_win32().into()) } else { Ok(Handle(raw)) }
}

struct Server<'a> {
    host: &'a str,
    port: u16,
    flags: WINHTTP_OPEN_REQUEST_FLAGS,
}

type Take<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), Fail>;

fn request(url: &str, headers: &str, body: Option<&[u8]>, secs: u64, take: Take) -> Result<(), Fail> {
    let (host, path) = split(url).ok_or_else(|| Fail::Other("Not an https address".into()))?;
    ask(&Server { host, port: PORT, flags: WINHTTP_FLAG_SECURE }, path, headers, body, secs, take)
}

fn ask(server: &Server, path: &str, headers: &str, body: Option<&[u8]>, secs: u64, take: Take) -> Result<(), Fail> {
    let began = Instant::now();
    let in_time = || if began.elapsed().as_secs() < secs { Ok(()) } else { Err(Fail::Other("Timed out".into())) };
    let each = i32::try_from(secs.min(60) * 1000).unwrap_or(60_000);
    let headers: Vec<u16> = headers.encode_utf16().collect();
    let size = body.map_or(Ok(0), |body| u32::try_from(body.len())).map_err(|_| Fail::Other("Too big to send".into()))?;
    // SAFETY: the handles are checked, and closed in the opposite order they
    // are made in; strings and buffers outlive the calls that use them.
    unsafe {
        let session = handle(WinHttpOpen(w!("Rewarp"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        // Without it, a PC whose IPv6 leads nowhere waits for that first.
        let on = 1_u32.to_ne_bytes();
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_IPV6_FAST_FALLBACK, Some(&on));
        WinHttpSetTimeouts(session.0, each, each.min(CONNECT_MS), each, each)?;
        let connection = handle(WinHttpConnect(session.0, &HSTRING::from(server.host), server.port, 0))?;
        let verb = if body.is_some() { w!("POST") } else { w!("GET") };
        let request = handle(WinHttpOpenRequest(
            connection.0,
            verb,
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            server.flags,
        ))?;
        if body.is_some() {
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&WINHTTP_DISABLE_REDIRECTS.to_ne_bytes()))?;
        }
        let headers = (!headers.is_empty()).then_some(headers.as_slice());
        WinHttpSendRequest(request.0, headers, body.map(|body| body.as_ptr().cast()), size, size, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let number = |header: u32| -> windows::core::Result<u32> {
            let (mut number, mut len) = (0_u32, size_of::<u32>() as u32);
            let to = Some(std::ptr::from_mut(&mut number).cast());
            let header = header | WINHTTP_QUERY_FLAG_NUMBER;
            WinHttpQueryHeaders(request.0, header, PCWSTR::null(), to, &mut len, std::ptr::null_mut())?;
            Ok(number)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE)?;
        if !(200..300).contains(&status) {
            return Err(Fail::Status(status));
        }
        if body.is_some() {
            // It has arrived, however long that took.
            return Ok(());
        }

        // Not every answer says how long it is.
        let whole = number(WINHTTP_QUERY_CONTENT_LENGTH).map_or(0, u64::from);
        let mut buffer = vec![0_u8; CHUNK];
        let mut here = 0_u64;
        let (mut minute, mut brought) = (Instant::now(), 0_u64);
        loop {
            in_time()?;
            let mut read = 0_u32;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), CHUNK as u32, &mut read)?;
            if read == 0 {
                // Windows takes a lost connection for the end of the answer.
                return if here < whole { Err(Fail::Other("The connection was lost".into())) } else { Ok(()) };
            }
            take(&buffer[..read as usize])?;
            here += u64::from(read);
            brought += u64::from(read);
            if minute.elapsed() >= MINUTE {
                if brought < LEAST_PER_MINUTE {
                    return Err(Fail::Other("The download has stalled".into()));
                }
                (minute, brought) = (Instant::now(), 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_addresses_are_used() {
        assert_eq!(split("https://rewarp.app"), Some(("rewarp.app", "/")));
        assert_eq!(split("https://github.com/a/b?c=1"), Some(("github.com", "/a/b?c=1")));
        for wrong in ["http://github.com/a", "github.com", "https://", "https://a@b.com/", "https://a.com:99/", "https://a.com/b c", "https://a.com\\@b.com/"] {
            assert_eq!(split(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn it_tries_again_only_where_that_can_help() {
        let tries = |retries, fail: fn() -> Fail| {
            let mut n = 0;
            let _ = keep_trying::<()>(Patience { secs: 1, retries }, || { n += 1; Err(fail()) });
            n
        };
        assert_eq!(tries(1, || Fail::Status(503)), 2);
        assert_eq!(tries(3, || Fail::Status(404)), 1);
        assert_eq!(tries(0, || Fail::Other("x".into())), 1);
    }

    /// Asks a server on this PC that gives this answer, and then waits.
    fn answered(answer: &'static str, body: Option<&[u8]>, wait: Duration) -> Result<Vec<u8>, Fail> {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let end: &[u8] = body.map_or(b"\r\n\r\n", |_| b"{}");
        let server = std::thread::spawn(move || {
            let (mut line, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(end) {
                let mut part = [0; 1024];
                let n = line.read(&mut part).unwrap();
                asked.extend_from_slice(&part[..n]);
            }
            line.write_all(answer.as_bytes()).unwrap();
            std::thread::sleep(wait);
        });
        let mut all = Vec::new();
        let here = Server { host: "127.0.0.1", port, flags: WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let result = ask(&here, "/", "", body, 2, &mut |part| {
            all.extend_from_slice(part);
            Ok(())
        });
        server.join().unwrap();
        result.map(|()| all)
    }

    #[test]
    fn a_download_that_is_cut_is_noticed() {
        let get = |answer| answered(answer, None, Duration::ZERO);
        assert_eq!(get("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nwhole"), Ok(b"whole".to_vec()));
        assert_eq!(get("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nno length"), Ok(b"no length".to_vec()));
        assert_eq!(get("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\ncut"), Err(Fail::Other("The connection was lost".into())));
        assert_eq!(get("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"), Err(Fail::Status(404)));
    }

    #[test]
    fn a_report_has_arrived_once_the_server_says_so() {
        let slow = Duration::from_secs(3);
        assert_eq!(answered("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n", Some(b"{}"), slow), Ok(Vec::new()));
        assert_eq!(answered("HTTP/1.1 500 Error\r\nContent-Length: 0\r\n\r\n", Some(b"{}"), Duration::ZERO), Err(Fail::Status(500)));
    }

    #[test]
    #[ignore = "uses the internet"]
    fn github_answers() {
        let began = Instant::now();
        let once = Patience { secs: 60, retries: 0 };
        let json = get("https://api.github.com/repos/reqonn/Rewarp/releases/latest", "Accept: application/vnd.github+json", once).unwrap();
        assert!(String::from_utf8(json).unwrap().contains("tag_name"));
        println!("first answer after {:?}", began.elapsed());
        let dir = crate::test_dir::TestDir::new("https");
        let file = dir.join("list.txt");
        // Moves to another host on the way.
        let list = "https://github.com/reqonn/Rewarp/releases/latest/download/Rewarp-Setup-x64.exe.sha256";
        download(list, &file, once).unwrap();
        let words = std::fs::read_to_string(&file).unwrap();
        assert!(words.contains("Rewarp-Setup-x64.exe"), "{words}");
        assert_eq!(get("https://github.com/reqonn/Rewarp/nothing-here", "", once), Err(Fail::Status(404)));
        assert!(get("https://expired.badssl.com/", "", once).is_err(), "a certificate that is over");
    }
}
