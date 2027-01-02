//! Everything Rewarp asks of Windows directly.
//!
//! The rest of the program calls `win32::name` and never needs to know which
//! file a helper lives in. This file holds the small process-wide helpers; the
//! submodules hold one subject each.

mod checksum;
mod clock;
mod curtain;
mod dialogs;
mod files;
mod icons;
mod instance;
mod keys;
mod monitors;
mod raw_input;
mod registry;
mod startup;
mod timer;
mod window;

pub use checksum::{hex, hmac_sha256, sha256};
pub use clock::*;
pub use curtain::Curtain;
pub use dialogs::*;
pub use files::*;
pub use icons::*;
pub use instance::*;
pub use keys::*;
pub use monitors::*;
pub use raw_input::*;
pub use registry::*;
pub(crate) use startup::entry_is_on as startup_entry_is_on;
pub use startup::{is_start_with_windows_enabled, set_start_with_windows};
pub use timer::*;
pub use window::*;

// `clock`, `instance` and `monitors` take their names from here with
// `use super::*`, so some of these imports have no user in this file.
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::WaitForSingleObject;

use std::ffi::{c_void, OsStr, OsString};
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessHandleCount, GetProcessTimes, GetThreadPriority,
    GetThreadTimes, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// Paths of this many bytes and more get the long-path prefix. Below the real
/// limit of 260, so a file name added by Windows (`.tmp` and the like) fits.
const LONG_PATH_BYTES: usize = 240;

/// Used when Windows does not say how many threads the processor has.
const FALLBACK_CPU_COUNT: usize = 4;

/// `PROCESS_MEMORY_COUNTERS`, declared here because the `windows` feature that
/// has it is not enabled.
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    size: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    /// Pool numbers, which nobody here reads.
    pools: [usize; 4],
    /// Memory that is ours alone, in RAM or not.
    private: usize,
    peak_private: usize,
}

/// `SYSTEM_POWER_STATUS`, declared here for the same reason.
#[repr(C)]
#[derive(Default)]
struct PowerStatus {
    ac_line: u8,
    battery_flag: u8,
    battery_percent: u8,
    system_flag: u8,
    seconds_left: u32,
    seconds_full: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn K32GetProcessMemoryInfo(process: *mut c_void, out: *mut MemoryCounters, size: u32) -> i32;
    fn GetSystemPowerStatus(out: *mut PowerStatus) -> i32;
}

/// COM made ready on this thread, for as long as the value lives.
///
/// Shell calls need it, and they run both on threads that already have COM and
/// on fresh ones. Only an initialisation that worked is undone, so a thread
/// that was set up differently before is left as it was.
struct ComApartment {
    initialised: bool,
    /// COM belongs to a thread, so this must not move to another one.
    _this_thread: PhantomData<*const ()>,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: no pointers are passed; a success is balanced in `drop`.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            initialised: result.is_ok(),
            _this_thread: PhantomData,
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialised {
            // SAFETY: undoes the successful call in `enter`, on the same
            // thread because the type cannot be sent to another.
            unsafe { CoUninitialize() };
        }
    }
}

/// Text as Windows wants it: UTF-16 with one closing zero.
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Like [`to_wide_null`], but keeps file names that are not valid Unicode.
fn os_to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// Text from a buffer Windows filled: up to the first zero, or all of it.
pub fn text_of_wide(slice: &[u16]) -> String {
    let text = slice.split(|&unit| unit == 0).next().unwrap_or_default();
    String::from_utf16_lossy(text)
}

/// The path in a form that also works when it is longer than 260 characters.
///
/// Short, relative and already prefixed paths come back unchanged.
pub fn long_path(path: &Path) -> PathBuf {
    if path.as_os_str().len() < LONG_PATH_BYTES || !path.is_absolute() {
        return path.to_path_buf();
    }
    // After the prefix Windows takes the path literally, so forward slashes and
    // `..` have to be resolved first. This does not touch the disk.
    let Ok(clean) = std::path::absolute(path) else {
        return path.to_path_buf();
    };
    let (prefix, skip) = match clean.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(_) => (r"\\?\", 0),
            // The two backslashes in front of the server are in the prefix.
            Prefix::UNC(..) => (r"\\?\UNC\", 2),
            _ => return path.to_path_buf(),
        },
        _ => return path.to_path_buf(),
    };
    let wide: Vec<u16> = prefix
        .encode_utf16()
        .chain(clean.as_os_str().encode_wide().skip(skip))
        .collect();
    OsString::from_wide(&wide).into()
}

/// Memory this process has in RAM, in MiB; 0.0 if Windows does not say.
pub fn current_process_ram_mb() -> f32 {
    memory_counters().map_or(0.0, |c| (c.working_set as f64 / (1024.0 * 1024.0)) as f32)
}

/// Memory that belongs to this process alone, in MiB; 0 if unknown.
pub fn private_memory_mb() -> u64 {
    memory_counters().map_or(0, |c| c.private as u64 >> 20)
}

/// Memory of the PC that is free, in MiB; 0 if unknown.
pub fn free_memory_mb() -> u64 {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the struct is writable and carries its own size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.map_or(0, |()| status.ullAvailPhys >> 20)
}

fn memory_counters() -> Option<MemoryCounters> {
    let size = size_of::<MemoryCounters>() as u32;
    let mut counters = MemoryCounters {
        size,
        ..Default::default()
    };
    // SAFETY: the struct has the layout Windows expects, is writable, and its
    // true size is passed along.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess().0, &mut counters, size) };
    (ok != 0).then_some(counters)
}

/// Lets the calling thread give way to others, such as the game's.
pub fn lower_thread_priority() {
    set_current_thread_priority(THREAD_PRIORITY_BELOW_NORMAL);
}

/// Lasts until the thread ends. Failure only costs speed, so it is ignored.
fn set_current_thread_priority(priority: THREAD_PRIORITY) {
    // SAFETY: the pseudo handle of the calling thread is always valid.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), priority) };
}

pub(crate) fn current_thread_priority() -> THREAD_PRIORITY {
    // SAFETY: the pseudo handle of the calling thread is always valid.
    THREAD_PRIORITY(unsafe { GetThreadPriority(GetCurrentThread()) })
}

/// The process a window belongs to, or `None` when there is no such window.
pub fn window_pid(hwnd: isize) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: Windows checks the handle itself, so a stale one is harmless, and
    // `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Milliseconds since Windows created this process; 0.0 if unknown.
///
/// Counts the loading before `main` too, which a clock started in `main`
/// would miss.
pub fn process_age_ms() -> f64 {
    let Some(created) = process_creation_ticks() else {
        return 0.0;
    };
    let now = unix_now().as_nanos() as i128 / 100 + TICKS_1601_TO_1970;
    (now - i128::from(created)).max(0) as f64 / 10_000.0
}

/// Steps of 100 ns between the start of Windows' calendar and the Unix one.
const TICKS_1601_TO_1970: i128 = 11_644_473_600 * 10_000_000;

/// When this process was created, in 100 ns steps since 1601.
fn process_creation_ticks() -> Option<u64> {
    process_times().map(|times| times[0])
}

/// How long the processor has worked for this process, all cores together.
pub fn processor_time() -> Duration {
    process_times().map_or(Duration::ZERO, |[_, _, kernel, user]| Duration::from_nanos((kernel + user) * 100))
}

/// Created, ended, time in Windows and time in our own code, in 100 ns steps.
fn process_times() -> Option<[u64; 4]> {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: four separate writable structs that outlive the call.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) }.ok()?;
    Some(times.map(in_100ns))
}

fn in_100ns(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

/// How long the processor has worked for a thread. Zero if Windows does not say.
pub fn thread_time(thread: HANDLE) -> Duration {
    let (mut created, mut ended, mut kernel, mut user) = Default::default();
    // SAFETY: four separate writable structs that outlive the call.
    let told = unsafe { GetThreadTimes(thread, &mut created, &mut ended, &mut kernel, &mut user) };
    told.map_or(Duration::ZERO, |()| Duration::from_nanos((in_100ns(kernel) + in_100ns(user)) * 100))
}

/// Windows' objects this process has open; 0 if unknown.
pub fn handle_count() -> u32 {
    let mut count = 0;
    // SAFETY: `count` is writable and outlives the call.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }.map_or(0, |()| count)
}

/// From now on, loads DLLs named without a path from System32 only.
///
/// Otherwise a DLL dropped next to our program, for example in the Downloads
/// folder, would be loaded and run. Call this before anything else.
pub fn harden_dll_search_order() {
    // SAFETY: only sets a flag of this process.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Makes Windows report real pixels on every screen instead of scaled ones.
///
/// Must run before the first window exists.
pub fn enable_per_monitor_dpi_awareness() {
    // SAFETY: takes one of Windows' own constants, no memory of ours.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Whether to go easy on power: unplugged, or battery saver is on.
///
/// False when Windows can't tell, as on a desktop PC.
pub fn is_on_battery_or_power_saver() -> bool {
    let mut status = PowerStatus::default();
    // SAFETY: the struct has the layout Windows expects and is writable.
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    ok != 0 && should_save_power(&status)
}

fn should_save_power(status: &PowerStatus) -> bool {
    status.ac_line == 0 || status.system_flag & 1 != 0
}

/// Threads this process may run at the same time.
pub fn logical_cpu_count() -> usize {
    std::thread::available_parallelism().map_or(FALLBACK_CPU_COUNT, |count| count.get())
}

/// Built-in memory in bytes, 0 if unknown. It can't change while we run, so
/// Windows is asked only once.
pub fn physical_memory_bytes() -> u64 {
    static TOTAL: OnceLock<u64> = OnceLock::new();
    *TOTAL.get_or_init(|| {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: the struct is writable and carries its own size.
        match unsafe { GlobalMemoryStatusEx(&mut status) } {
            Ok(()) => status.ullTotalPhys,
            Err(_) => 0,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `start` filled up with `x` to exactly `len` bytes.
    fn padded(start: &str, len: usize) -> String {
        format!("{start}{}", "x".repeat(len - start.len()))
    }

    #[test]
    fn wide_text_both_ways() {
        assert_eq!(to_wide_null("ab"), [97, 98, 0]);
        assert_eq!(to_wide_null(""), [0]);
        assert_eq!(text_of_wide(&[72, 105, 0, 88]), "Hi");
        assert_eq!(text_of_wide(&[72, 105]), "Hi");
        assert_eq!(text_of_wide(&[]), "");
        assert_eq!(text_of_wide(&[0xD800]), "\u{FFFD}");
    }

    #[test]
    fn only_long_absolute_paths_get_the_prefix() {
        let short = padded(r"C:\", 239);
        assert_eq!(long_path(Path::new(&short)), Path::new(&short));
        let long = padded(r"C:\", 240);
        let expected = format!(r"\\?\{long}");
        assert_eq!(long_path(Path::new(&long)).to_str(), Some(&*expected));
        for unchanged in [
            padded("dir/", 300),
            padded(r"\\?\C:\", 300),
            padded(r"\\.\", 300),
        ] {
            assert_eq!(
                long_path(Path::new(&unchanged)).to_str(),
                Some(&*unchanged)
            );
        }
    }

    #[test]
    fn long_network_and_forward_slash_paths() {
        let tail = "x".repeat(240);
        let cases = [
            (
                format!(r"\\server\share\{tail}"),
                format!(r"\\?\UNC\server\share\{tail}"),
            ),
            (
                format!("//server/share/{tail}"),
                format!(r"\\?\UNC\server\share\{tail}"),
            ),
            (
                format!("C:/clips/a/../{tail}"),
                format!(r"\\?\C:\clips\{tail}"),
            ),
        ];
        for (given, expected) in cases {
            assert_eq!(long_path(Path::new(&given)).to_str(), Some(&*expected));
        }
    }

    #[test]
    fn power_status_is_read_as_documented() {
        let status = |ac_line, system_flag| PowerStatus {
            ac_line,
            system_flag,
            ..Default::default()
        };
        assert!(should_save_power(&status(0, 0)));
        assert!(should_save_power(&status(1, 1)));
        assert!(!should_save_power(&status(1, 0)));
        assert!(!should_save_power(&status(255, 0)));
        assert_eq!(size_of::<PowerStatus>(), 12);
    }

    #[test]
    fn numbers_about_this_process_and_pc_are_plausible() {
        assert!(current_process_ram_mb() > 0.1);
        assert!(process_age_ms() > 0.0 && process_age_ms() < 3_600_000.0);
        assert!(physical_memory_bytes() > 256 * 1024 * 1024);
        assert!(logical_cpu_count() >= 1);
    }

    #[test]
    fn no_window_has_no_process() {
        assert_eq!(window_pid(0), None);
    }
}
