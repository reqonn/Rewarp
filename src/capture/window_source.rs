//! Pictures of one window or one screen, from Windows Graphics Capture.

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
const BUFFERS: i32 = 2;

pub(super) struct WgcCapture {
    session: GraphicsCaptureSession,
    frames: Direct3D11CaptureFramePool,
    device: IDirect3DDevice,
    /// Size of the pool's pictures.
    size: SizeInt32,
    /// Whether Windows still draws its yellow border.
    bordered: bool,
}

impl WgcCapture {
    pub(super) fn of_window(device: &ID3D11Device, hwnd: isize, cursor: bool) -> Option<Self> {
        if !supported() || !is_window_alive(hwnd) {
            return None;
        }
        // SAFETY: a window that closed meanwhile gives an error, nothing worse.
        let item = unsafe { maker().ok()?.CreateForWindow(HWND(hwnd as *mut _)) };
        Self::start(device, &item.ok()?, cursor).ok()?
    }

    /// `None` as monitor means the primary one.
    pub(super) fn of_monitor(device: &ID3D11Device, monitor: Option<HMONITOR>, cursor: bool) -> Option<Self> {
        let monitor = monitor.unwrap_or_else(primary_monitor);
        if !supported() || !monitor_exists(monitor) {
            return None;
        }
        // SAFETY: an unplugged monitor gives an error, nothing worse.
        let item = unsafe { maker().ok()?.CreateForMonitor(monitor) };
        Self::start(device, &item.ok()?, cursor).ok()?
    }

    /// `Ok(None)` if the item has no usable size.
    fn start(device: &ID3D11Device, item: &GraphicsCaptureItem, cursor: bool) -> Result<Option<Self>> {
        let size = item.Size()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Ok(None);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is live; the result is owned.
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let frames = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, BUFFERS, size)?;
        let session = match frames.CreateCaptureSession(item) {
            Ok(session) => session,
            Err(e) => {
                let _ = frames.Close();
                return Err(e);
            }
        };
        // From here on dropping `capture` closes both.
        let mut capture = Self { session, frames, device, size, bordered: true };
        // Older Windows builds lack some of these; recording works anyway.
        capture.hide_border();
        let _ = capture.session.SetIsCursorCaptureEnabled(cursor);
        let _ = capture.session.SetMinUpdateInterval(TimeSpan { Duration: 0 });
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

    pub(super) fn size(&self) -> (u32, u32) {
        (self.size.Width.max(0) as u32, self.size.Height.max(0) as u32)
    }

    /// Hands the newest picture to `use_it`; `None` if there is nothing new.
    /// The picture is only valid inside `use_it`.
    pub(super) fn latest<T>(&mut self, use_it: impl FnOnce(&ID3D11Texture2D) -> T) -> Option<T> {
        self.hide_border();
        let frame = self.newest_frame()?;
        let size = frame.0.ContentSize().ok();
        let result = frame.texture().ok().map(|tex| use_it(&tex));
        // Back to Windows before the pool changes.
        drop(frame);
        if let Some(size) = size {
            self.follow_size(size);
        }
        result
    }

    fn newest_frame(&self) -> Option<Frame> {
        let mut newest = None;
        // Closing older frames lets new ones arrive while we look, so stop
        // after a few instead of chasing a very fast game.
        for _ in 0..BUFFERS * 2 {
            let Ok(frame) = self.frames.TryGetNextFrame() else {
                break;
            };
            newest = Some(Frame(frame));
        }
        newest
    }

    /// Makes the next pictures as large as the window is now.
    fn follow_size(&mut self, size: SizeInt32) {
        let usable = size.Width >= MIN_SOURCE.0 as i32 && size.Height >= MIN_SOURCE.1 as i32;
        if size == self.size || !usable {
            return;
        }
        // On failure the old size stays, and the next picture tries again.
        if self.frames.Recreate(&self.device, FORMAT, BUFFERS, size).is_ok() {
            self.size = size;
        }
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.frames.Close();
    }
}

/// A frame that always goes back to Windows; it has only `BUFFERS` of them.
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
