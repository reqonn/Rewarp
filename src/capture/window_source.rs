//! Pictures of one window or one screen, from Windows Graphics Capture.

use std::time::{Duration, Instant};

use super::inside::{Cutter, Inside, Part};
use super::turns::Turns;
use super::*;
use crate::game_finder::window_exists;
use windows::core::Result;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

/// On an HDR screen as light, which has to be turned into colours here. Windows
/// does that only for ordinary windows: a game that shows HDR itself comes out
/// far too bright, and what is bright in it all white.
fn format(hdr: bool) -> DirectXPixelFormat {
    if hdr { DirectXPixelFormat::R16G16B16A16Float } else { DirectXPixelFormat::B8G8R8A8UIntNormalized }
}

/// After the pool changed, Windows gives the next picture that is drawn. None for
/// so long: nothing moves there.
const STANDS_STILL: Duration = Duration::from_millis(300);

pub(super) struct WindowCapture {
    session: Session,
    item: GraphicsCaptureItem,
    device: IDirect3DDevice,
    cursor: bool,
    of: Pool,
    /// Since when the pool is another one, until a picture comes.
    changed: Option<Instant>,
    turns: Turns<Frame>,
    /// `None` for a whole screen.
    cutter: Option<Cutter>,
    /// A picture nobody could cut yet. It is tried again until a newer one
    /// comes: a window that stands still draws no other.
    unclear: Option<Frame>,
}

/// Size of the pictures, how many there is room for, and whether they are light.
#[derive(Clone, Copy, PartialEq)]
struct Pool {
    size: SizeInt32,
    places: i32,
    hdr: bool,
}

/// The capture, if there is one. A failure is in the log, once for each kind.
fn told(made: Result<Option<WindowCapture>>) -> Option<WindowCapture> {
    made.inspect_err(|e| crate::log::warn_once("capture", &format!("window capture does not start: {e}"))).ok()?
}

impl WindowCapture {
    /// `rate`: how often a second a picture is wanted. `hdr`: its screen shows it.
    pub(super) fn of_window(device: &ID3D11Device, hwnd: isize, cursor: bool, rate: u32, hdr: bool) -> Option<Self> {
        if !supported() || !window_exists(hwnd) {
            return None;
        }
        // SAFETY: a window that closed meanwhile gives an error, nothing worse.
        let item = maker().and_then(|maker| unsafe { maker.CreateForWindow(HWND(hwnd as *mut _)) });
        let mut capture = told(item.and_then(|item| Self::start(device, &item, cursor, rate, hdr)))?;
        capture.cutter = Some(Cutter::new(hwnd));
        Some(capture)
    }

    /// `None` as monitor means the primary one.
    pub(super) fn of_monitor(device: &ID3D11Device, monitor: Option<HMONITOR>, cursor: bool, rate: u32, hdr: bool) -> Option<Self> {
        let monitor = monitor.unwrap_or_else(primary_monitor);
        if !supported() || !monitor_exists(monitor) {
            return None;
        }
        // SAFETY: an unplugged monitor gives an error, nothing worse.
        let item = maker().and_then(|maker| unsafe { maker.CreateForMonitor(monitor) });
        told(item.and_then(|item| Self::start(device, &item, cursor, rate, hdr)))
    }

    /// `Ok(None)` if the item has no usable size.
    fn start(device: &ID3D11Device, item: &GraphicsCaptureItem, cursor: bool, rate: u32, hdr: bool) -> Result<Option<Self>> {
        let size = item.Size()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Ok(None);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is live; the result is owned.
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let turns = Turns::new(rate);
        let of = Pool { size, places: turns.places(), hdr };
        let session = Session::start(&device, item, cursor, of)?;
        Ok(Some(Self { session, item: item.clone(), device, cursor, of, changed: None, turns, cutter: None, unclear: None }))
    }

    /// The size of what is recorded of it.
    pub(super) fn size(&self) -> (u32, u32) {
        let whole = in_pixels(self.of.size);
        self.cutter.as_ref().map_or(whole, |cutter| cutter.size_in(whole))
    }

    /// Hands the picture whose turn it is to `use_it`, with the part of it to
    /// record if that is not all; `None` if there is nothing new. To be called
    /// once for each picture that is wanted. The picture is only valid inside
    /// `use_it`. `hdr`: whether the screen shows it now, for the pictures after
    /// this one.
    pub(super) fn next<T>(&mut self, hdr: bool, use_it: impl FnOnce(&ID3D11Texture2D, Option<Part>) -> T) -> Option<T> {
        self.session.hide_border();
        let new = self.new_frames();
        if !new.is_empty() {
            self.changed = None;
        } else if self.changed.is_some_and(|since| since.elapsed() >= STANDS_STILL) {
            self.start_over();
        }
        let frame = self.turns.next(new).or_else(|| self.unclear.take())?;
        let size = frame.0.ContentSize().unwrap_or(self.of.size);
        let inside = self.cutter.as_mut().map_or(Inside::All, |cutter| cutter.cut(in_pixels(size)));
        let result = match inside {
            Inside::All => frame.texture().ok().map(|tex| use_it(&tex, None)),
            Inside::Part(part) => frame.texture().ok().map(|tex| use_it(&tex, Some(part))),
            Inside::NotNow => None,
        };
        // All others go back to Windows before the pool changes, and that waits for
        // one that is kept: there may be no other.
        self.unclear = (inside == Inside::NotNow).then_some(frame);
        if self.unclear.is_none() {
            self.fit_pool(size, hdr);
        }
        result
    }

    /// Takes all there is and uses none of it.
    pub(super) fn skip(&mut self) {
        self.give_back();
        drop(self.new_frames());
    }

    /// The pictures that were kept for later.
    fn give_back(&mut self) {
        self.turns.forget();
        self.unclear = None;
    }

    /// The oldest first.
    fn new_frames(&self) -> Vec<Frame> {
        (0..self.of.places).map_while(|_| self.session.frames.TryGetNextFrame().ok()).map(Frame).collect()
    }

    /// Makes the next pictures as large as the window is now and as its screen
    /// shows them, with room for as many as are needed.
    fn fit_pool(&mut self, size: SizeInt32, hdr: bool) {
        let of = Pool { size: if is_usable(size) { size } else { self.of.size }, places: self.turns.places(), hdr };
        if of == self.of {
            return;
        }
        // What was kept belongs to the old pool.
        self.give_back();
        // On failure the old one stays, and the next picture tries again.
        if self.session.frames.Recreate(&self.device, format(hdr), of.places, of.size).is_ok() {
            (self.of, self.changed) = (of, Some(Instant::now()));
        }
    }

    /// A new session begins with a picture, also of a window that stands still.
    /// The last one there is still has the size from before, and lacks what the
    /// window has become larger by.
    fn start_over(&mut self) {
        self.changed = None;
        let size = self.item.Size().ok().filter(|size| is_usable(*size)).unwrap_or(self.of.size);
        let of = Pool { size, ..self.of };
        if let Ok(session) = Session::start(&self.device, &self.item, self.cursor, of) {
            self.give_back();
            (self.session, self.of) = (session, of);
        }
    }
}

/// Windows Graphics Capture at work, until it is dropped.
struct Session {
    session: GraphicsCaptureSession,
    frames: Direct3D11CaptureFramePool,
    /// Whether Windows still draws its yellow border.
    bordered: bool,
}

impl Session {
    fn start(device: &IDirect3DDevice, item: &GraphicsCaptureItem, cursor: bool, of: Pool) -> Result<Self> {
        let frames = Direct3D11CaptureFramePool::CreateFreeThreaded(device, format(of.hdr), of.places, of.size)?;
        let session = match frames.CreateCaptureSession(item) {
            Ok(session) => session,
            Err(e) => {
                let _ = frames.Close();
                return Err(e);
            }
        };
        // From here on dropping it closes both.
        let mut made = Self { session, frames, bordered: true };
        // Older Windows builds lack some of these; recording works anyway.
        made.hide_border();
        let _ = made.session.SetIsCursorCaptureEnabled(cursor);
        // A picture whenever something changes. Some versions of Windows 11 only heed a 0
        // that comes after another number, and else give no more than 60 a second.
        for shortest in [10_000, 0] {
            let _ = made.session.SetMinUpdateInterval(TimeSpan { Duration: shortest });
        }
        made.session.StartCapture()?;
        Ok(made)
    }

    /// The user of the Store version may allow it only while this runs.
    fn hide_border(&mut self) {
        if self.bordered && crate::store::may_hide_border() {
            self.bordered = false;
            let _ = self.session.SetIsBorderRequired(false);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.frames.Close();
    }
}

fn is_usable(size: SizeInt32) -> bool {
    size.Width >= MIN_SOURCE.0 as i32 && size.Height >= MIN_SOURCE.1 as i32
}

fn in_pixels(size: SizeInt32) -> (u32, u32) {
    (size.Width.max(0) as u32, size.Height.max(0) as u32)
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        // Before the session ends, which is dropped after this.
        self.give_back();
    }
}

/// A frame that always goes back to Windows; it has only a few of them.
struct Frame(Direct3D11CaptureFrame);

impl Frame {
    fn texture(&self) -> Result<ID3D11Texture2D> {
        let access: IDirect3DDxgiInterfaceAccess = self.0.Surface()?.cast()?;
        // SAFETY: the surface of a frame is always a texture; else an error.
        unsafe { access.GetInterface() }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn supported() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

fn maker() -> Result<IGraphicsCaptureItemInterop> {
    windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
}

fn primary_monitor() -> HMONITOR {
    // SAFETY: no pointers involved.
    unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) }
}

fn monitor_exists(monitor: HMONITOR) -> bool {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` has its size set; a wrong handle only gives an error.
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::Pacer;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, WINDOW_STYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
    };

    /// Records a small white window for `secs` that draws nothing by itself, and
    /// makes it larger at `larger_at`. Nobody can say what its inside is. Tells
    /// when each picture came and how large it was.
    fn record_a_still_window(secs: f32, larger_at: Option<f32>) -> Vec<(f32, (u32, u32))> {
        // SAFETY: no pointers; fails harmlessly if the thread is set up already.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        // As the recorder does, for the tests after this one.
        crate::mf::keep_running();
        let (device, _) = gpu::create_device(None).unwrap();
        // White; Windows paints it.
        let style = WS_POPUP | WS_VISIBLE | WINDOW_STYLE(6);
        // SAFETY: a plain window of a class Windows has, used on this thread only.
        let window = unsafe {
            CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("Static"), None, style, 0, 0, 320, 240, None, None, None, None)
        }
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let mut capture = WindowCapture::of_window(&device, window.0 as isize, false, 60, false).expect("a capture");
        capture.cutter = Some(Cutter::new(0));
        let (begun, mut larger_at, mut seen) = (Instant::now(), larger_at, Vec::new());
        while begun.elapsed().as_secs_f32() < secs {
            if larger_at.take_if(|at| *at <= begun.elapsed().as_secs_f32()).is_some() {
                // SAFETY: made above.
                unsafe { SetWindowPos(window, None, 0, 0, 480, 360, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
            }
            let size = capture.next(false, |tex, part| {
                assert!(part.is_none());
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: only fills in `desc`.
                unsafe { tex.GetDesc(&mut desc) };
                (desc.Width, desc.Height)
            });
            seen.extend(size.map(|size| (begun.elapsed().as_secs_f32(), size)));
            std::thread::sleep(Duration::from_millis(16));
        }
        println!("pictures: {seen:?}");
        drop(capture);
        // SAFETY: made above.
        let _ = unsafe { DestroyWindow(window) };
        seen
    }

    /// Such a window draws one picture and no other.
    #[test]
    #[ignore = "opens a small window for a moment"]
    fn a_window_that_stands_still_is_recorded() {
        let seen = record_a_still_window(1.0, None);
        assert!(seen.first().is_some_and(|(at, size)| *at < 0.6 && *size == (320, 240)));
    }

    /// The same with another size before the first picture could be cut, and after it.
    #[test]
    #[ignore = "opens a small window for a moment"]
    fn a_window_that_stands_still_is_recorded_in_its_new_size() {
        for larger_at in [0.1, 0.6] {
            let seen = record_a_still_window(larger_at + 1.2, Some(larger_at));
            assert!(seen.first().is_some_and(|(at, _)| *at < 0.6), "larger at {larger_at} s");
            assert!(seen.last().is_some_and(|(at, size)| *at < larger_at + 0.9 && *size == (480, 360)), "larger at {larger_at} s");
            assert!(seen.len() < 6, "it starts over once");
        }
    }

    /// Counts what Windows gives of the screen, without looking at it. Shows no
    /// window; something should move on the screen meanwhile.
    #[test]
    #[ignore = "takes pictures of the screen for some seconds"]
    fn pictures_keep_coming_when_they_are_taken_in_turn() {
        // SAFETY: no pointers; fails harmlessly if the thread is set up already.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let _timer = crate::win32::FineClock::one_ms();
        let (device, _) = gpu::create_device(None).unwrap();
        for rate in [60, 120] {
            let mut capture = WindowCapture::of_monitor(&device, None, true, rate, false).expect("a capture");
            assert_eq!(capture.session.session.MinUpdateInterval().map(|shortest| shortest.Duration), Ok(0));
            let (mut pace, mut by_places) = (Pacer::new(rate), [(0, 0); 2]);
            for second in 0..8 {
                let (mut got, before) = (0, capture.of.places);
                for _ in 0..rate {
                    got += u32::from(capture.next(false, |_, _| ()).is_some());
                    pace.wait();
                }
                println!("{rate} a second, second {second}: {got} pictures, room for {before}, then {}", capture.of.places);
                if before == capture.of.places {
                    let sum = &mut by_places[(before - 2) as usize];
                    *sum = (sum.0 + got, sum.1 + 1);
                }
            }
            println!("  pictures and seconds with room for two {:?}, for three {:?}", by_places[0], by_places[1]);
            capture.skip();
            assert!(capture.turns.next(Vec::new()).is_none());
        }
    }
}
