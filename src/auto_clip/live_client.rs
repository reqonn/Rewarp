//! Reads League's Live Client Data over HTTPS with Windows' own WinHTTP, so
//! no extra crate is needed. The game signs it with its own certificate, so
//! certificate errors are ignored, but only for this fixed address on this
//! PC: the host is not a parameter, proxies and redirects are off.

use std::ffi::c_void;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts, SECURITY_FLAG_IGNORE_CERT_CN_INVALID, SECURITY_FLAG_IGNORE_CERT_DATE_INVALID,
    SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE, SECURITY_FLAG_IGNORE_UNKNOWN_CA, WINHTTP_ACCESS_TYPE_NO_PROXY,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_SECURITY_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const HOST: PCWSTR = w!("127.0.0.1");
const PORT: u16 = 2999;
/// The event list of a long match is well under this.
const MAX_BODY: usize = 4 * 1024 * 1024;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle WinHTTP gave us, closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn handle(raw: *mut c_void) -> Result<Handle, String> {
    if raw.is_null() {
        Err(windows::core::Error::from_win32().message())
    } else {
        Ok(Handle(raw))
    }
}

/// A connection to the game's Live Client Data. Kept for a match and used
/// from one thread.
pub struct LiveClient {
    // Dropped in this order: the connection before its session.
    connect: Handle,
    _session: Handle,
}

impl LiveClient {
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain WinHTTP calls with valid strings; handles are checked.
        unsafe {
            let session = handle(WinHttpOpen(w!("Rewarp"), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            // Short: the game answers at once or is not in a match.
            WinHttpSetTimeouts(session.0, 300, 300, 500, 800).map_err(|e| e.message())?;
            let connect = handle(WinHttpConnect(session.0, HOST, PORT, 0))?;
            Ok(Self { connect, _session: session })
        }
    }

    /// The body of a GET of `path`, when the game answers 200.
    pub fn get(&self, path: &str) -> Result<String, String> {
        let path = HSTRING::from(path);
        // SAFETY: as above; buffers outlive the calls that fill them.
        unsafe {
            let req = handle(WinHttpOpenRequest(
                self.connect.0,
                w!("GET"),
                &path,
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let ignore = SECURITY_FLAG_IGNORE_UNKNOWN_CA
                | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
                | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID
                | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_SECURITY_FLAGS, Some(&ignore.to_ne_bytes())).map_err(|e| e.message())?;
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&WINHTTP_DISABLE_REDIRECTS.to_ne_bytes()))
                .map_err(|e| e.message())?;
            WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(|e| e.message())?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|e| e.message())?;

            let mut status = 0_u32;
            let mut len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(std::ptr::from_mut(&mut status).cast()),
                &mut len,
                std::ptr::null_mut(),
            )
            .map_err(|e| e.message())?;
            if status != 200 {
                return Err(format!("status {status}"));
            }

            let mut body = Vec::new();
            loop {
                let mut available = 0_u32;
                WinHttpQueryDataAvailable(req.0, &mut available).map_err(|e| e.message())?;
                if available == 0 {
                    break;
                }
                let start = body.len();
                if start + available as usize > MAX_BODY {
                    return Err("answer too big".to_owned());
                }
                body.resize(start + available as usize, 0);
                let mut read = 0_u32;
                WinHttpReadData(req.0, body[start..].as_mut_ptr().cast(), available, &mut read).map_err(|e| e.message())?;
                body.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
            }
            String::from_utf8(body).map_err(|_| "not text".to_owned())
        }
    }
}
