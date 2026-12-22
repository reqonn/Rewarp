//! Records a marked part of a screen: a thin red frame around it and a small
//! timer that stops it. Neither is seen in the video.

use std::cell::RefCell;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font, Rgb};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CombineRgn, CreateRectRgn, DeleteObject, EndPaint, InvalidateRect,
    SetWindowRgn, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, PAINTSTRUCT, RGN_DIFF, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowRect, LoadCursorW, PostQuitMessage, RegisterClassW, SetTimer, SetWindowDisplayAffinity,
    ShowWindow, IDC_HAND, MA_NOACTIVATE, MSG, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};

use super::super::core::{hold, Core, Phase, ScreenArea};
use super::super::recording::toggle_recording;

const BACK: Rgb = [30, 30, 33];
const HOVER: Rgb = [48, 48, 53];
const RED: Rgb = [235, 60, 60];
const TEXT: Rgb = [236, 236, 239];

/// In points.
const WIDTH: f32 = 128.0;
const HEIGHT: f32 = 40.0;
const FRAME: f32 = 2.0;
/// The capture is opened anew for the area.
const OPENS_WITHIN: Duration = Duration::from_secs(5);
/// For what is still on its way from the capture before.
const SETTLES: Duration = Duration::from_millis(200);

/// Records `area` until the user stops it, however they do. `frame` is where
/// that is among all screens, `room` its whole screen.
pub(super) fn run(core: &Core, area: ScreenArea, frame: RECT, room: RECT, scale: f32) -> Result<(), String> {
    hold(core).begin_area(area)?;
    let _ends = AreaEnds(core);
    let since = Instant::now();
    while !hold(core).area_is_captured() {
        if since.elapsed() > OPENS_WITHIN {
            return Err("This part of the screen cannot be recorded".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(SETTLES);
    toggle_recording(core)?;
    OPEN.set(Some(Bar::new(core.clone(), scale)?));
    let shown = show(frame, room, scale);
    OPEN.set(None);
    if let Err(e) = shown {
        rewarp::log::warn("screenshot", &format!("no timer for the recording: {e}"));
        while hold(core).recording_wanted() {
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Goes back to what was recorded before, whatever happens.
struct AreaEnds<'a>(&'a Core);

impl Drop for AreaEnds<'_> {
    fn drop(&mut self) {
        hold(self.0).end_area();
    }
}

struct Bar {
    core: Core,
    canvas: Canvas,
    font: Font,
    scale: f32,
    words: String,
    under: bool,
}

impl Bar {
    fn new(core: Core, scale: f32) -> Result<Self, String> {
        let px = |points: f32| (points * scale).round() as i32;
        Ok(Self {
            core,
            canvas: Canvas::new(px(WIDTH), px(HEIGHT))?,
            font: Font::new(px(14.0)),
            scale,
            words: String::new(),
            under: false,
        })
    }

    fn compose(&mut self) {
        let whole = self.canvas.whole();
        let px = |points: f32| (points * self.scale).round() as i32;
        self.canvas.fill(whole, 0.0, if self.under { HOVER } else { BACK }, 1.0);
        let middle = whole.bottom / 2;
        let (dot, left) = (px(5.0), px(16.0));
        let round = RECT { left, top: middle - dot, right: left + dot * 2, bottom: middle + dot };
        self.canvas.fill(round, dot as f32, RED, 1.0);
        let place = RECT { left: px(26.0), right: whole.right - px(34.0), ..whole };
        self.canvas.write(&self.words, &self.font, place, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, TEXT);
        // A square: click to stop.
        let half = px(6.0);
        let x = whole.right - px(22.0);
        let stop = RECT { left: x - half, top: middle - half, right: x + half, bottom: middle + half };
        self.canvas.fill(stop, 2.5 * self.scale, TEXT, 1.0);
    }
}

/// "3" while it counts down, then "01:24".
fn words_for(phase: Phase, secs: u64) -> String {
    match phase {
        Phase::Countdown { left, .. } => left.to_string(),
        _ => format!("{:02}:{:02}", secs / 60, secs % 60),
    }
}

thread_local! {
    static OPEN: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

/// Below the area if there is room, else above it, else inside.
fn place_of_bar(frame: RECT, room: RECT, size: (i32, i32), gap: i32) -> POINT {
    let x = ((frame.left + frame.right - size.0) / 2).clamp(room.left, (room.right - size.0).max(room.left));
    let y = if frame.bottom + gap + size.1 <= room.bottom {
        frame.bottom + gap
    } else if frame.top - gap - size.1 >= room.top {
        frame.top - gap - size.1
    } else {
        room.bottom.min(frame.bottom) - gap - size.1
    };
    POINT { x, y }
}

fn show(frame: RECT, room: RECT, scale: f32) -> windows::core::Result<()> {
    super::forget_quit();
    let px = |points: f32| (points * scale).round() as i32;
    let size = (px(WIDTH), px(HEIGHT));
    let at = place_of_bar(frame, room, size, px(10.0));
    // SAFETY: the strings are constant, the window procedures live as long as
    // the program, and the windows are made, used and ended on this thread.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        for (class, procedure) in [
            (w!("RewarpFilmBar"), on_message as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            (w!("RewarpFilmFrame"), on_frame_message),
        ] {
            let description = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_HAND)?,
                lpszClassName: class,
                ..Default::default()
            };
            // Fails if the class is there already, which is fine.
            RegisterClassW(&description);
        }
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;

        let thick = px(FRAME).max(1);
        let (w, h) = (frame.right - frame.left + thick * 2, frame.bottom - frame.top + thick * 2);
        let through = style | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        let (x, y) = (frame.left - thick, frame.top - thick);
        let outline = CreateWindowExW(through, w!("RewarpFilmFrame"), w!("Rewarp"), WS_POPUP, x, y, w, h, None, None, instance, None)?;
        let (outer, inner) = (CreateRectRgn(0, 0, w, h), CreateRectRgn(thick, thick, w - thick, h - thick));
        CombineRgn(outer, outer, inner, RGN_DIFF);
        let _ = DeleteObject(inner);
        // Belongs to the window from here on.
        SetWindowRgn(outline, outer, false);
        let _ = SetLayeredWindowAttributes(outline, COLORREF(0), 255, LWA_ALPHA);
        let _ = SetWindowDisplayAffinity(outline, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(outline, SW_SHOWNOACTIVATE);

        let bar = CreateWindowExW(style, w!("RewarpFilmBar"), w!("Rewarp"), WS_POPUP, at.x, at.y, size.0, size.1, None, None, instance, None);
        let Ok(bar) = bar else {
            let _ = DestroyWindow(outline);
            return bar.map(|_| ());
        };
        let round = DWMWCP_ROUND;
        // Windows 10 has no round corners.
        let _ = DwmSetWindowAttribute(bar, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of_val(&round) as u32);
        let _ = SetWindowDisplayAffinity(bar, WDA_EXCLUDEFROMCAPTURE);
        tick(bar);
        let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
        SetTimer(bar, 1, 100, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        let _ = DestroyWindow(bar);
        let _ = DestroyWindow(outline);
    }
    Ok(())
}

fn tick(hwnd: HWND) {
    let (mut at, mut place) = (POINT::default(), RECT::default());
    // SAFETY: the out parameters outlive the calls.
    unsafe {
        let _ = GetCursorPos(&mut at);
        let _ = GetWindowRect(hwnd, &mut place);
    }
    let under = (place.left..place.right).contains(&at.x) && (place.top..place.bottom).contains(&at.y);
    OPEN.with_borrow_mut(|open| {
        let Some(bar) = open else { return };
        let (phase, secs, wanted) = {
            let c = hold(&bar.core);
            (c.phase, c.recording_secs(), c.recording_wanted())
        };
        if !wanted {
            // Stopped, with this or a key or in the app.
            // SAFETY: takes a number only.
            unsafe { PostQuitMessage(0) };
        }
        let words = words_for(phase, secs);
        if (under, &words) != (bar.under, &bar.words) {
            (bar.under, bar.words) = (under, words);
            // SAFETY: only asks for a new painting.
            let _ = unsafe { InvalidateRect(hwnd, None, false) };
        }
    });
}

fn paint(hwnd: HWND) {
    let mut job = PAINTSTRUCT::default();
    // SAFETY: called for WM_PAINT; begin and end belong together.
    let dc = unsafe { BeginPaint(hwnd, &mut job) };
    OPEN.with_borrow_mut(|open| {
        let Some(bar) = open else { return };
        bar.compose();
        let size = bar.canvas.whole();
        // SAFETY: both contexts are valid until the end of this function.
        let _ = unsafe { BitBlt(dc, 0, 0, size.right, size.bottom, bar.canvas.dc(), 0, 0, SRCCOPY) };
    });
    // SAFETY: as above.
    let _ = unsafe { EndPaint(hwnd, &job) };
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => tick(hwnd),
        WM_LBUTTONUP => {
            let core = OPEN.with_borrow(|open| open.as_ref().map(|bar| bar.core.clone()));
            if let Some(core) = core {
                // Stops it, or ends the countdown. The next tick sees that.
                drop(toggle_recording(&core));
            }
        }
        WM_CLOSE => {}
        // SAFETY: passes on what we got.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

unsafe extern "system" fn on_frame_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_PAINT {
        use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect};
        let mut job = PAINTSTRUCT::default();
        // SAFETY: begin and end belong together, and the brush is freed.
        unsafe {
            let dc = BeginPaint(hwnd, &mut job);
            let red = CreateSolidBrush(COLORREF(u32::from_le_bytes([RED[0], RED[1], RED[2], 0])));
            FillRect(dc, &job.rcPaint, red);
            let _ = DeleteObject(red);
            let _ = EndPaint(hwnd, &job);
        }
        return LRESULT(0);
    }
    // SAFETY: passes on what we got.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_finds_a_place_on_the_screen() {
        let room = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let place = |frame| {
            let p = place_of_bar(frame, room, (128, 40), 10);
            (p.x, p.y)
        };
        assert_eq!(place(RECT { left: 100, top: 100, right: 500, bottom: 400 }), (236, 410));
        assert_eq!(place(RECT { left: 100, top: 100, right: 500, bottom: 1070 }), (236, 50));
        assert_eq!(place(room), (896, 1030));
        assert_eq!(place(RECT { left: 0, top: 0, right: 20, bottom: 20 }).0, 0);
    }

    /// Records a part of the main screen for real, in both formats. The frame
    /// and the timer stay far away from every screen. The videos go to
    /// `REWARP_DUMP_DIR`.
    #[test]
    #[ignore = "records the screen"]
    fn a_marked_area_becomes_a_video() {
        use super::super::super::{capture_loop::run_capture_loop, testing::TestCore};
        use rewarp::config::VideoCodec;
        use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
        for codec in [VideoCodec::H264, VideoCodec::Hevc] {
            let core = TestCore::new();
            {
                let mut c = core.hold();
                c.config.video.codec = codec;
                c.config.replay.on = false;
                c.config.replay.countdown_secs = 1;
                c.hardware = rewarp::capture::detect_hardware();
            }
            let stop = Arc::new(AtomicBool::new(false));
            let capture = thread::spawn({
                let (core, stop) = (core.arc(), stop.clone());
                move || run_capture_loop(&core, &stop)
            });
            let screen = rewarp::win_ffi::monitors().remove(0).name;
            let area = ScreenArea { screen, rect: [200, 100, 1000, 550] };
            let away = RECT { left: -9000, top: -9000, right: -8200, bottom: -8550 };
            let film = thread::spawn({
                let core = core.arc();
                move || run(&core, area, away, away, 1.0)
            });
            while !core.hold().is_recording() {
                assert!(!film.is_finished(), "{:?}", core.events());
                thread::sleep(Duration::from_millis(20));
            }
            thread::sleep(Duration::from_secs(3));
            assert_eq!(core.hold().capture_dims, (800, 450));
            assert_eq!(core.hold().capture_codec, Some(codec));
            toggle_recording(&core.arc()).unwrap();
            film.join().unwrap().unwrap();
            assert!(core.hold().area.is_none());
            core.wait_for_saves();
            println!("{:?}", core.events());
            stop.store(true, Ordering::Release);
            capture.join().unwrap();
            let videos: Vec<_> = walk(&core.clips_folder());
            assert_eq!(videos.len(), 1, "{videos:?}");
            let to = std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join(format!("film_{codec:?}.mp4"));
            std::fs::copy(&videos[0], to).unwrap();
        }
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path());
        entries.flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] }).filter(|p| p.extension().is_some_and(|e| e == "mp4")).collect()
    }

    /// Dev aid: how the timer looks.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn timer_looks() {
        let core = super::super::super::testing::TestCore::new();
        let mut bar = Bar::new(core.arc(), 1.5).unwrap();
        bar.words = "01:24".into();
        bar.compose();
        let size = bar.canvas.whole();
        let frame = rewarp::screenshot::RawFrame { width: size.right as u32, height: size.bottom as u32, bgra: bar.canvas.pixels().to_vec() };
        let to = std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join("timer.png");
        rewarp::screenshot::save_png(&to, frame).unwrap();
    }

    #[test]
    fn the_words() {
        assert_eq!(words_for(Phase::Countdown { id: 1, left: 3 }, 0), "3");
        assert_eq!(words_for(Phase::Idle, 84), "01:24");
        assert_eq!(words_for(Phase::Idle, 6000), "100:00");
    }
}
