//! Records a marked part of a screen: a thin red frame around it and a small
//! timer that stops it. Neither is seen in the video.

use std::cell::RefCell;
use std::thread;
use std::time::{Duration, Instant};

use rewarp::canvas::{Canvas, Font, Rgb};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, PostQuitMessage, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, ShowWindow, LWA_ALPHA, MA_NOACTIVATE,
    SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::super::core::{hold, Core, Phase, ScreenArea};
use super::super::recording::toggle_recording;
use super::sheet::{self, Motion, Sheet};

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
/// that is among all screens, `room` its screen beside the taskbar. `whole`:
/// everything on it is recorded.
pub(super) fn run(core: &Core, area: ScreenArea, frame: RECT, room: RECT, whole: bool, scale: f32) -> Result<(), String> {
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
    let shown = show(frame, room, whole, scale);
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
    sheet: Sheet,
    hwnd: HWND,
    at: POINT,
    motion: Motion,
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
            sheet: Sheet::new(px(WIDTH), px(HEIGHT), HEIGHT / 2.0 * scale, scale)?,
            hwnd: HWND::default(),
            at: POINT::default(),
            motion: Motion::new(),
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

fn show(frame: RECT, room: RECT, whole: bool, scale: f32) -> windows::core::Result<()> {
    super::forget_quit();
    let px = |points: f32| (points * scale).round() as i32;
    let lines = if whole { Vec::new() } else { lines_around(frame, px(FRAME).max(1)) };
    let _lines = Lines::open(&lines)?;
    let hwnd = sheet::open(w!("RewarpFilmBar"), Some(on_message))?;
    with_bar(|bar| {
        bar.hwnd = hwnd;
        bar.at = place_of_bar(frame, room, (px(WIDTH), px(HEIGHT)), px(12.0));
        bar.motion = Motion::new();
        bar.tick();
        bar.redraw();
    });
    // SAFETY: the window belongs to this thread.
    unsafe { SetTimer(hwnd, 1, 80, None) };
    sheet::run(|| with_bar(Bar::step).unwrap_or(false));
    // SAFETY: as above.
    let _ = unsafe { DestroyWindow(hwnd) };
    Ok(())
}

/// Four thin strips around the area. One window as large as the screen would
/// make Windows hide the taskbar.
fn lines_around(f: RECT, thick: i32) -> Vec<RECT> {
    vec![
        RECT { left: f.left - thick, top: f.top - thick, right: f.right + thick, bottom: f.top },
        RECT { left: f.left - thick, top: f.bottom, right: f.right + thick, bottom: f.bottom + thick },
        RECT { left: f.left - thick, top: f.top, right: f.left, bottom: f.bottom },
        RECT { left: f.right, top: f.top, right: f.right + thick, bottom: f.bottom },
    ]
}

struct Lines(Vec<HWND>);

impl Lines {
    fn open(places: &[RECT]) -> windows::core::Result<Self> {
        let mut lines = Self(Vec::new());
        // SAFETY: the strings are constant, the window procedure lives as long
        // as the program, and the windows are ended on this thread by `drop`.
        unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(None)?);
            let class = w!("RewarpFilmFrame");
            let description = WNDCLASSW {
                lpfnWndProc: Some(on_line_message),
                hInstance: instance,
                hbrBackground: CreateSolidBrush(COLORREF(u32::from_le_bytes([RED[0], RED[1], RED[2], 0]))),
                lpszClassName: class,
                ..Default::default()
            };
            // Fails if the class is there already, which is fine.
            if RegisterClassW(&description) == 0 {
                let _ = DeleteObject(description.hbrBackground);
            }
            let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
            for r in places {
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let hwnd = CreateWindowExW(style, class, w!("Rewarp"), WS_POPUP, r.left, r.top, w, h, None, None, instance, None)?;
                lines.0.push(hwnd);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(lines)
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        for hwnd in &self.0 {
            // SAFETY: made by `open` on this thread.
            let _ = unsafe { DestroyWindow(*hwnd) };
        }
    }
}

impl Bar {
    fn redraw(&mut self) {
        self.compose();
        self.sheet.take(&mut self.canvas);
        self.show();
    }

    fn show(&self) {
        let (there, _) = self.motion.now();
        let rise = ((1.0 - there) * 10.0 * self.scale) as i32;
        self.sheet.show(self.hwnd, POINT { x: self.at.x, y: self.at.y + rise }, there);
    }

    fn step(&mut self) -> bool {
        if self.motion.is_gone() {
            // SAFETY: takes a number only.
            unsafe { PostQuitMessage(0) };
            return false;
        }
        let moves = self.motion.now().1;
        if moves {
            self.show();
        }
        moves
    }

    fn tick(&mut self) {
        let mut p = POINT::default();
        // SAFETY: the out parameter outlives the call.
        let _ = unsafe { GetCursorPos(&mut p) };
        let size = self.canvas.whole();
        let under = (0..size.right).contains(&(p.x - self.at.x)) && (0..size.bottom).contains(&(p.y - self.at.y));
        let (phase, secs, wanted) = {
            let c = hold(&self.core);
            (c.phase, c.recording_secs(), c.recording_wanted())
        };
        if !wanted {
            // Stopped, with this or a key or in the app.
            self.motion.leave();
            return;
        }
        let words = words_for(phase, secs);
        if (under, &words) != (self.under, &self.words) {
            (self.under, self.words) = (under, words);
            self.redraw();
        }
    }
}

/// Taken out meanwhile: what it does may send us messages.
fn with_bar<T>(job: impl FnOnce(&mut Bar) -> T) -> Option<T> {
    let mut bar = OPEN.take()?;
    let result = job(&mut bar);
    OPEN.set(Some(bar));
    Some(result)
}

unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            with_bar(Bar::tick);
        }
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

unsafe extern "system" fn on_line_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: passes on what we got; Windows fills it with the brush.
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
                c.hardware = rewarp::capture::detect_hardware("");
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
                move || run(&core, area, away, away, false, 1.0)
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
    fn the_lines_lie_around_the_area() {
        let f = RECT { left: 100, top: 100, right: 300, bottom: 200 };
        for line in lines_around(f, 2) {
            assert!(line.right > line.left && line.bottom > line.top);
            assert_eq!(super::super::choice::overlap(line, f), None);
        }
    }

    #[test]
    fn the_words() {
        assert_eq!(words_for(Phase::Countdown { id: 1, left: 3 }, 0), "3");
        assert_eq!(words_for(Phase::Idle, 84), "01:24");
        assert_eq!(words_for(Phase::Idle, 6000), "100:00");
    }
}
