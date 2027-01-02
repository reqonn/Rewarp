//! Time of day.

use super::*;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// A unix time as local (year, month, day, hour, minute, second).
pub fn local_datetime_parts(unix: i64) -> Option<(u16, u16, u16, u16, u16, u16)> {
    let mut t = SYSTEMTIME::default();
    // SAFETY: reads and writes the two structures only.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &utc(unix)?, &mut t) }.ok()?;
    Some((t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond))
}

/// Like `local_datetime_parts`, but the same everywhere in the world.
pub fn utc_datetime_parts(unix: i64) -> Option<(u16, u16, u16, u16, u16, u16)> {
    let t = utc(unix)?;
    Some((t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond))
}

fn utc(unix: i64) -> Option<SYSTEMTIME> {
    // Windows counts 100 ns steps since 1601.
    let ticks = (unix.max(0) as u64 + 11_644_473_600).checked_mul(10_000_000)?;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: reads and writes the two structures only.
    unsafe { FileTimeToSystemTime(&file_time, &mut utc) }.ok()?;
    Some(utc)
}

/// A unix time as local date and time, e.g. "19 Dec 2026, 14:05".
pub fn format_local_datetime(unix: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let Some((year, month, day, hour, minute, _)) = local_datetime_parts(unix) else { return String::new() };
    let month = MONTHS.get(usize::from(month).wrapping_sub(1)).copied().unwrap_or("");
    format!("{day} {month} {year}, {hour:02}:{minute:02}")
}

/// Which day it is there and then, counted from 1 January 1970.
pub fn local_day(unix: i64) -> i64 {
    let Some((year, month, day, ..)) = local_datetime_parts(unix) else { return unix.div_euclid(86_400) };
    // Years are counted from March, so that a leap day is the last of its year.
    let (month, day) = (i64::from(month), i64::from(day));
    let year = i64::from(year) - i64::from(month < 3);
    let before = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + before - 719_468
}

pub fn unix_time() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The clock recordings go by, in 100 ns steps.
pub fn now_100ns() -> i64 {
    static STEPS_PER_SEC: OnceLock<i64> = OnceLock::new();
    let per_sec = *STEPS_PER_SEC.get_or_init(|| {
        let mut f = 0;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1)
    });
    let mut now = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
    }
    (i128::from(now) * 10_000_000 / i128::from(per_sec)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_readable() {
        // Any time zone: at most 14 hours from 14 November 2023, 22:13:20.
        let shown = format_local_datetime(1_700_000_000);
        assert!(shown.starts_with("14 Nov 2023, ") || shown.starts_with("15 Nov 2023, "), "{shown}");
        assert_eq!(local_datetime_parts(1_700_000_000).map(|t| t.5), Some(20));
        assert_eq!(local_datetime_parts(i64::MAX), None);
    }
}
