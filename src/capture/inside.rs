//! The inside of a window: a game in a window is recorded without its title bar
//! and borders.

use std::time::{Duration, Instant};

use super::sizes::{size_of_area, usable};
use super::*;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic};

/// Left, top, right and bottom in a picture.
pub(super) type Part = [u32; 4];

/// For so long the pictures may not fit to the window. It is no longer just
/// changing then. Not a number of pictures: some windows draw only a few a
/// second, and when none came for a whole one the screen is copied instead.
const PATIENCE: Duration = Duration::from_millis(250);

/// What to record of a picture of a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inside {
    /// There is no title bar.
    All,
    Part(Part),
    /// The window has just changed, and nobody knows what is where in this one.
    NotNow,
}

/// Cuts the pictures of one window, one after the other.
pub(super) struct Cutter {
    hwnd: isize,
    /// What was found last, and for pictures of which size.
    last: Option<((u32, u32), Inside)>,
    /// The first picture came that fits to nothing.
    unclear: Option<Instant>,
}

impl Cutter {
    pub(super) fn new(hwnd: isize) -> Self {
        Self { hwnd, last: None, unclear: None }
    }

    /// Asks Windows each time. That takes a few millionths of a second.
    pub(super) fn cut(&mut self, picture: (u32, u32)) -> Inside {
        self.cut_by(picture, places(self.hwnd), Instant::now())
    }

    fn cut_by(&mut self, picture: (u32, u32), places: Option<(RECT, RECT)>, now: Instant) -> Inside {
        let found = places.and_then(|(whole, inside)| part_of(picture, whole, inside));
        let before = || self.last.filter(|(size, _)| *size == picture).map(|(_, before)| before);
        if let Some(inside) = found.or_else(before) {
            (self.last, self.unclear) = (Some((picture, inside)), None);
            return inside;
        }
        let waited = now.duration_since(*self.unclear.get_or_insert(now));
        if waited < PATIENCE { Inside::NotNow } else { Inside::All }
    }

    /// How much of a picture of this size is recorded, before there is one.
    pub(super) fn size_in(&self, picture: (u32, u32)) -> (u32, u32) {
        match places(self.hwnd).and_then(|(whole, inside)| part_of(picture, whole, inside)) {
            Some(Inside::Part(part)) => size_of_area(part),
            _ => picture,
        }
    }
}

/// `None` if the picture shows the window when it had another size.
fn part_of(picture: (u32, u32), whole: RECT, inside: RECT) -> Option<Inside> {
    if (whole.right - whole.left, whole.bottom - whole.top) != (picture.0 as i32, picture.1 as i32) {
        return None;
    }
    let within = |at: i32, from: i32, most: u32| (at - from).clamp(0, most as i32) as u32;
    let (left, right) = (within(inside.left, whole.left, picture.0), within(inside.right, whole.left, picture.0));
    let (top, bottom) = (within(inside.top, whole.top, picture.1), within(inside.bottom, whole.top, picture.1));
    // Videos have even sides. Leaving out a line keeps the others sharp.
    let (width, height) = (right.saturating_sub(left) & !1, bottom.saturating_sub(top) & !1);
    let all = width + 1 >= picture.0 && height + 1 >= picture.1;
    let part = Inside::Part([left, top, left + width, top + height]);
    // Some programs draw without telling Windows about an inside.
    Some(if all || !usable((width, height)) { Inside::All } else { part })
}

/// Where the window is on the screen, without the invisible border, and its
/// inside. `None` while it is minimised or gone.
fn places(hwnd: isize) -> Option<(RECT, RECT)> {
    let hwnd = HWND(hwnd as *mut _);
    let (mut whole, mut inside) = (RECT::default(), RECT::default());
    // SAFETY: made for windows that may be gone; the places to fill have the
    // sizes that are told.
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut whole).cast(), size_of::<RECT>() as u32).ok()?;
        GetClientRect(hwnd, &mut inside).ok()?;
        let mut corners = [POINT { x: 0, y: 0 }, POINT { x: inside.right, y: inside.bottom }];
        let found = corners.iter_mut().all(|corner| ClientToScreen(hwnd, corner).as_bool());
        // Asked last: what was read while it became small counts for nothing.
        if !found || IsIconic(hwnd).as_bool() {
            return None;
        }
        // Left and right are the other way round in some languages.
        let [a, b] = corners;
        inside = RECT { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x), bottom: a.y.max(b.y) };
    }
    Some((whole, inside))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::factory;
    use windows::Graphics::Capture::GraphicsCaptureItem;
    use windows::Win32::Foundation::{BOOL, LPARAM};
    use windows::Win32::Graphics::Dwm::DWMWA_CLOAKED;
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, IsWindowVisible};

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn the_title_bar_and_the_borders_go() {
        // Maximised, as Roblox is played, and on a second screen to the left.
        let maximised = (rect(0, 0, 1920, 1032), rect(0, 23, 1920, 1032));
        assert_eq!(part_of((1920, 1032), maximised.0, maximised.1), Some(Inside::Part([0, 23, 1920, 1031])));
        let other = (rect(-2560, -250, -1278, 501), rect(-2559, -219, -1279, 501));
        assert_eq!(part_of((1282, 751), other.0, other.1), Some(Inside::Part([1, 31, 1281, 751])));
        // The inside can reach over the edge of a maximised window.
        let over = (rect(-2560, -250, 0, 1255), rect(-2561, -251, 1, 1255));
        assert_eq!(part_of((2560, 1505), over.0, over.1), Some(Inside::All));
    }

    #[test]
    fn what_has_no_title_bar_stays_whole() {
        for (w, h) in [(1920, 1080), (1366, 767), (853, 481)] {
            let all = rect(0, 0, w, h);
            assert_eq!(part_of((w as u32, h as u32), all, all), Some(Inside::All), "{w}x{h}");
        }
        // No inside worth the name.
        assert_eq!(part_of((1280, 720), rect(0, 0, 1280, 720), rect(8, 31, 8, 31)), Some(Inside::All));
    }

    #[test]
    fn a_window_that_just_changes_waits_for_the_next_picture() {
        let (small, small_inside) = (rect(0, 0, 1282, 752), rect(1, 31, 1281, 751));
        let full = rect(0, 0, 1920, 1080);
        let (mut cutter, begun) = (Cutter::new(0), Instant::now());
        let mut cut = |picture, places, ms| cutter.cut_by(picture, places, begun + Duration::from_millis(ms));
        let part = Inside::Part([1, 31, 1281, 751]);
        assert_eq!(cut((1282, 752), Some((small, small_inside)), 0), part);
        // The window is ahead of its pictures, and minimised ones have no place.
        assert_eq!(cut((1282, 752), Some((full, full)), 10), part);
        assert_eq!(cut((1282, 752), None, 20), part);
        assert_eq!(cut((1920, 1080), Some((full, full)), 30), Inside::All);
        // The other way round nobody knows, but not forever. It counts from the
        // first of them, and begins anew with the next change.
        for (at, then) in [(5000, Inside::NotNow), (5010, Inside::NotNow), (5240, Inside::NotNow), (5250, Inside::All)] {
            assert_eq!(cut((1282, 752), Some((full, full)), at), then, "{at} ms");
        }
        assert_eq!(cut((1282, 752), Some((small, small_inside)), 5260), part);
        assert_eq!(cut((1920, 1080), Some((small, small_inside)), 9000), Inside::NotNow);
    }

    /// Ten pictures a second and a size that Windows never tells: before the
    /// second is over in which the screen would be copied instead.
    #[test]
    fn a_window_that_draws_slowly_is_recorded_in_time() {
        let (mut cutter, begun) = (Cutter::new(0), Instant::now());
        let odd = rect(0, 0, 1290, 760);
        let first = (0..).find(|n| cutter.cut_by((1282, 752), Some((odd, odd)), begun + Duration::from_millis(n * 100)) == Inside::All);
        assert!(first.is_some_and(|n| n * 100 < 500), "{first:?}");
    }

    unsafe extern "system" fn note(hwnd: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the list below, and the call ends before it goes.
        unsafe { (*(all.0 as *mut Vec<isize>)).push(hwnd.0 as isize) };
        BOOL(1)
    }

    #[test]
    #[ignore = "looks at the windows that are open"]
    fn pictures_of_windows_have_the_size_windows_tells() {
        crate::win_ffi::enable_per_monitor_dpi_awareness();
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let mut all = Vec::<isize>::new();
        unsafe { EnumWindows(Some(note), LPARAM(&raw mut all as isize)).unwrap() };
        let maker = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().unwrap();
        for hwnd in all {
            let window = HWND(hwnd as *mut _);
            let (mut hidden, mut class) = (0u32, [0u16; 128]);
            unsafe {
                let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut hidden).cast(), 4);
                if !IsWindowVisible(window).as_bool() || hidden != 0 {
                    continue;
                }
            }
            let letters = unsafe { GetClassNameW(window, &mut class) } as usize;
            let class = String::from_utf16_lossy(&class[..letters]);
            let Ok(item) = (unsafe { maker.CreateForWindow::<_, GraphicsCaptureItem>(window) }) else { continue };
            let size = item.Size().unwrap();
            let start = std::time::Instant::now();
            let found = places(hwnd);
            let took = start.elapsed();
            let size = (size.Width as u32, size.Height as u32);
            let Some((whole, inside)) = found else { continue };
            println!("{class}: {size:?}, {:?}, {took:?}", part_of(size, whole, inside));
            assert!(part_of(size, whole, inside).is_some(), "{whole:?}");
        }
    }
}
