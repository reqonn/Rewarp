//! Pictures of one window or one screen, from Windows Graphics Capture.

use super::inside::{Cutter, Inside, Part};
use super::turns::Turns;
use super::*;
use crate::game_detector::is_window_alive;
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

/// Also right for HDR screens: Windows converts the pictures itself.
const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub(super) struct WgcCapture {
    session: GraphicsCaptureSession,
    frames: Direct3D11CaptureFramePool,
    device: IDirect3DDevice,
    /// Size of the pool's pictures, and how many it has.
    size: SizeInt32,
    places: i32,
    turns: Turns<Frame>,
    /// `None` for a whole screen.
    cutter: Option<Cutter>,
    /// Whether Windows still draws its yellow border.
    bordered: bool,
}

/// The capture, if there is one. A failure is in the log, once for each kind.
fn told(made: Result<Option<WgcCapture>>) -> Option<WgcCapture> {
    made.inspect_err(|e| crate::log::warn_once("capture", &format!("window capture does not start: {e}"))).ok()?
}

impl WgcCapture {
    /// `rate`: how often a second a picture is wanted.
    pub(super) fn of_window(device: &ID3D11Device, hwnd: isize, cursor: bool, rate: u32) -> Option<Self> {
        if !supported() || !is_window_alive(hwnd) {
            return None;
        }
        // SAFETY: a window that closed meanwhile gives an error, nothing worse.
        let item = maker().and_then(|maker| unsafe { maker.CreateForWindow(HWND(hwnd as *mut _)) });
        let mut capture = told(item.and_then(|item| Self::start(device, &item, cursor, rate)))?;
        capture.cutter = Some(Cutter::new(hwnd));
        Some(capture)
    }

    /// `None` as monitor means the primary one.
    pub(super) fn of_monitor(device: &ID3D11Device, monitor: Option<HMONITOR>, cursor: bool, rate: u32) -> Option<Self> {
        let monitor = monitor.unwrap_or_else(primary_monitor);
        if !supported() || !monitor_exists(monitor) {
            return None;
        }
        // SAFETY: an unplugged monitor gives an error, nothing worse.
        let item = maker().and_then(|maker| unsafe { maker.CreateForMonitor(monitor) });
        told(item.and_then(|item| Self::start(device, &item, cursor, rate)))
    }

    /// `Ok(None)` if the item has no usable size.
    fn start(device: &ID3D11Device, item: &GraphicsCaptureItem, cursor: bool, rate: u32) -> Result<Option<Self>> {
        let size = item.Size()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Ok(None);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is live; the result is owned.
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let turns = Turns::new(rate);
        let places = turns.places();
        let frames = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, places, size)?;
        let session = match frames.CreateCaptureSession(item) {
            Ok(session) => session,
            Err(e) => {
                let _ = frames.Close();
                return Err(e);
            }
        };
        // From here on dropping `capture` closes both.
        let mut capture = Self { session, frames, device, size, places, turns, cutter: None, bordered: true };
        // Older Windows builds lack some of these; recording works anyway.
        capture.hide_border();
        let _ = capture.session.SetIsCursorCaptureEnabled(cursor);
        // A picture whenever something changes. Some versions of Windows 11 only heed a 0
        // that comes after another number, and else give no more than 60 a second.
        for shortest in [10_000, 0] {
            let _ = capture.session.SetMinUpdateInterval(TimeSpan { Duration: shortest });
        }
        capture.session.StartCapture()?;
        Ok(Some(capture))
    }

    /// The user of the Store version may allow it only while this runs.
    fn hide_border(&mut self) {
        if self.bordered && crate::store::may_hide_border() {
            self.bordered = false;
            let _ = self.session.SetIsBorderRequired(false);
        }
    }

    /// The size of what is recorded of it.
    pub(super) fn size(&self) -> (u32, u32) {
        let whole = in_pixels(self.size);
        self.cutter.as_ref().map_or(whole, |cutter| cutter.size_in(whole))
    }

    /// Hands the picture whose turn it is to `use_it`, with the part of it to
    /// record if that is not all; `None` if there is nothing new. To be called
    /// once for each picture that is wanted. The picture is only valid inside
    /// `use_it`.
    pub(super) fn next<T>(&mut self, use_it: impl FnOnce(&ID3D11Texture2D, Option<Part>) -> T) -> Option<T> {
        self.hide_border();
        let new = self.new_frames();
        let frame = self.turns.next(new)?;
        let size = frame.0.ContentSize().unwrap_or(self.size);
        let inside = self.cutter.as_mut().map_or(Inside::All, |cutter| cutter.cut(in_pixels(size)));
        let result = match inside {
            Inside::All => frame.texture().ok().map(|tex| use_it(&tex, None)),
            Inside::Part(part) => frame.texture().ok().map(|tex| use_it(&tex, Some(part))),
            Inside::NotNow => None,
        };
        // Back to Windows before the pool changes.
        drop(frame);
        self.fit_pool(size);
        result
    }

    /// Takes all there is and uses none of it.
    pub(super) fn skip(&mut self) {
        self.turns.forget();
        drop(self.new_frames());
    }

    /// The oldest first.
    fn new_frames(&self) -> Vec<Frame> {
        (0..self.places).map_while(|_| self.frames.TryGetNextFrame().ok()).map(Frame).collect()
    }

    /// Makes the next pictures as large as the window is now, with room for as
    /// many as are needed.
    fn fit_pool(&mut self, size: SizeInt32) {
        let usable = size.Width >= MIN_SOURCE.0 as i32 && size.Height >= MIN_SOURCE.1 as i32;
        let size = if usable { size } else { self.size };
        let places = self.turns.places();
        if (size, places) == (self.size, self.places) {
            return;
        }
        // The one that waits belongs to the old pool.
        self.turns.forget();
        // On failure the old one stays, and the next picture tries again.
        if self.frames.Recreate(&self.device, FORMAT, places, size).is_ok() {
            (self.size, self.places) = (size, places);
        }
    }
}

fn in_pixels(size: SizeInt32) -> (u32, u32) {
    (size.Width.max(0) as u32, size.Height.max(0) as u32)
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        self.turns.forget();
        let _ = self.session.Close();
        let _ = self.frames.Close();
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

    /// Counts what Windows gives of the screen, without looking at it. Shows no
    /// window; something should move on the screen meanwhile.
    #[test]
    #[ignore = "takes pictures of the screen for some seconds"]
    fn pictures_keep_coming_when_they_are_taken_in_turn() {
        // SAFETY: no pointers; fails harmlessly if the thread is set up already.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
        let (device, _) = gpu::create_device(None).unwrap();
        for rate in [60, 120] {
            let mut capture = WgcCapture::of_monitor(&device, None, true, rate).expect("a capture");
            assert_eq!(capture.session.MinUpdateInterval().map(|shortest| shortest.Duration), Ok(0));
            let (mut pace, mut by_places) = (Pacer::new(rate), [(0, 0); 2]);
            for second in 0..8 {
                let (mut got, before) = (0, capture.places);
                for _ in 0..rate {
                    got += u32::from(capture.next(|_, _| ()).is_some());
                    pace.wait();
                }
                println!("{rate} a second, second {second}: {got} pictures, room for {before}, then {}", capture.places);
                if before == capture.places {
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
