//! Still pictures: read back from the graphics card without waiting for it,
//! or copied from the screen with GDI, and saved as PNG.

use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use crate::screen_text::Area;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush,
    GetDC, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
    DIB_RGB_COLORS, HBITMAP, HDC, SRCCOPY,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetSystemMetrics, IsIconic, IsWindow, SM_CXSCREEN, SM_CYSCREEN,
};

/// Give up on a picture the card has not finished after this many looks.
const MAX_POLLS: u32 = 120;

const BYTES_PER_PIXEL: usize = 4;

/// A picture as blue, green, red, unused. Rows have no padding, top row first.
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Where a finished picture goes. When it is dropped without a picture the
/// receiver falls back to GDI.
pub type FrameSender = Sender<RawFrame>;

/// A copy the graphics card is still working on.
pub struct GpuReadback {
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
    polls: u32,
    tx: FrameSender,
}

pub enum ReadbackPoll {
    Pending(GpuReadback),
    Done,
}

/// Starts copying `src`, or a part of it, to memory the processor can read. `None` when the
/// picture is not plain 8-bit BGRA (HDR) or the copy cannot be made.
///
/// # Safety
/// `context` must be the immediate context of `device`, `src` must belong to
/// it, and the caller must be the thread that uses the context.
pub unsafe fn begin_readback(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src: &ID3D11Texture2D,
    part: Option<Area>,
    tx: FrameSender,
) -> Option<GpuReadback> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` outlives the call.
    unsafe { src.GetDesc(&mut desc) };
    let readable = matches!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)
        && desc.SampleDesc.Count == 1
        && desc.Width > 0
        && desc.Height > 0;
    if !readable {
        return None;
    }
    let [left, top, right, bottom] =
        part.map_or([0, 0, desc.Width, desc.Height], |part| part.in_pixels(desc.Width, desc.Height));
    let (width, height) = (right.saturating_sub(left), bottom.saturating_sub(top));
    if width == 0 || height == 0 {
        return None;
    }
    let area = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
    let copy = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging = None;
    // SAFETY: the caller vouches for device, context and source; both textures
    // have the same format, and the area fits into both.
    unsafe {
        device.CreateTexture2D(&copy, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, src, 0, Some(&area));
        // Without this the copy may sit in the queue while the screen is still.
        context.Flush();
        Some(GpuReadback { staging, width, height, polls: 0, tx })
    }
}

impl GpuReadback {
    /// Looks whether the copy is ready, without waiting, and sends it if so.
    ///
    /// # Safety
    /// `context` must be the one given to [`begin_readback`], on its thread.
    pub unsafe fn poll(mut self, context: &ID3D11DeviceContext) -> ReadbackPoll {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging texture was made readable and is not mapped yet.
        let result = unsafe {
            context.Map(
                &self.staging,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        };
        match result {
            Ok(()) => {
                let pitch = mapped.RowPitch as usize;
                let row = self.width as usize * BYTES_PER_PIXEL;
                let rows = self.height as usize;
                let bgra = (!mapped.pData.is_null() && pitch >= row).then(|| {
                    // SAFETY: a mapped texture has `rows` rows `pitch` bytes
                    // apart, and the last one holds at least `row` bytes.
                    let bytes = unsafe {
                        std::slice::from_raw_parts(
                            mapped.pData.cast::<u8>().cast_const(),
                            pitch * (rows - 1) + row,
                        )
                    };
                    pack_rows(bytes, pitch, row)
                });
                // SAFETY: mapped just above, and `bgra` is its own memory.
                unsafe { context.Unmap(&self.staging, 0) };
                if let Some(bgra) = bgra {
                    // The receiver may have stopped waiting.
                    let _ = self.tx.send(RawFrame { width: self.width, height: self.height, bgra });
                }
                ReadbackPoll::Done
            }
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                self.polls += 1;
                if self.polls < MAX_POLLS {
                    ReadbackPoll::Pending(self)
                } else {
                    ReadbackPoll::Done
                }
            }
            Err(_) => ReadbackPoll::Done,
        }
    }
}

/// Drops the padding the graphics card puts after each row.
fn pack_rows(bytes: &[u8], pitch: usize, row: usize) -> Vec<u8> {
    if pitch == row {
        return bytes.to_vec();
    }
    let mut packed = Vec::with_capacity(bytes.len().div_ceil(pitch) * row);
    for line in bytes.chunks(pitch) {
        packed.extend_from_slice(&line[..row]);
    }
    packed
}

/// Copies what is on the screen: the inside of `hwnd`, or the main screen when
/// there is no such window or it is minimised.
pub fn capture_gdi(hwnd: Option<isize>) -> Result<RawFrame, String> {
    let (origin, width, height) = area_to_copy(hwnd)?;
    if width <= 0 || height <= 0 {
        return Err("Nothing to capture (zero-size area)".into());
    }
    let screen = ScreenDc::get()?;
    let canvas = Canvas::new(&screen, width, height)?;
    // SAFETY: both contexts are alive until the end of this function.
    unsafe {
        BitBlt(canvas.dc, 0, 0, width, height, screen.0, origin.x, origin.y, SRCCOPY | CAPTUREBLT)
            .map_err(|_| CAPTURE_FAILED)?;
        // GDI may still be drawing; the pixels are read directly below.
        let _ = GdiFlush();
    }
    let size = width as usize * height as usize * BYTES_PER_PIXEL;
    // SAFETY: a 32-bit bitmap has no row padding, so it is exactly `size`
    // bytes, and it lives as long as `canvas`.
    let bgra = unsafe { std::slice::from_raw_parts(canvas.pixels, size) }.to_vec();
    Ok(RawFrame { width: width as u32, height: height as u32, bgra })
}

const CAPTURE_FAILED: &str = "Screen capture failed";

fn area_to_copy(hwnd: Option<isize>) -> Result<(POINT, i32, i32), String> {
    let mut origin = POINT::default();
    let window = hwnd.map(|h| HWND(h as *mut c_void));
    // SAFETY: these calls accept any handle value, also of a closed window,
    // and the out parameters outlive them.
    unsafe {
        match window.filter(|&w| IsWindow(w).as_bool() && !IsIconic(w).as_bool()) {
            Some(window) => {
                let mut area = RECT::default();
                GetClientRect(window, &mut area).map_err(|e| format!("GetClientRect: {e}"))?;
                if !ClientToScreen(window, &mut origin).as_bool() {
                    return Err(CAPTURE_FAILED.into());
                }
                Ok((origin, area.right - area.left, area.bottom - area.top))
            }
            None => Ok((origin, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))),
        }
    }
}

/// The screen's drawing context, given back when dropped.
struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Result<Self, String> {
        // SAFETY: no window means the whole screen.
        let dc = unsafe { GetDC(HWND::default()) };
        if dc.is_invalid() {
            return Err("GetDC failed".into());
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: the context came from `GetDC` with the same window.
        unsafe { ReleaseDC(HWND::default(), self.0) };
    }
}

/// A bitmap in our memory with a context to draw into it.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    pixels: *const u8,
}

impl Canvas {
    fn new(screen: &ScreenDc, width: i32, height: i32) -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negative: top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the screen context is valid. `canvas` owns what was made so
        // far, so an early return frees it.
        unsafe {
            let dc = CreateCompatibleDC(screen.0);
            if dc.is_invalid() {
                return Err(CAPTURE_FAILED.into());
            }
            let mut canvas = Self { dc, bitmap: HBITMAP::default(), pixels: std::ptr::null() };
            let mut pixels = std::ptr::null_mut();
            canvas.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, None, 0)
                .map_err(|_| CAPTURE_FAILED)?;
            if pixels.is_null() || SelectObject(dc, canvas.bitmap).is_invalid() {
                return Err(CAPTURE_FAILED.into());
            }
            canvas.pixels = pixels.cast::<u8>();
            Ok(canvas)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: both were made by `new`. Deleting the context first lets go
        // of the bitmap, which can then be deleted.
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

pub fn local_time_now() -> LocalTime {
    // SAFETY: takes nothing and cannot fail.
    let now = unsafe { GetLocalTime() };
    LocalTime {
        year: now.wYear,
        month: now.wMonth,
        day: now.wDay,
        hour: now.wHour,
        minute: now.wMinute,
        second: now.wSecond,
    }
}

pub fn screenshot_file_name(game: &str, t: LocalTime) -> String {
    format!(
        "{} {:04}-{:02}-{:02} {:02}-{:02}-{:02}.png",
        crate::library::sanitize_filename(game),
        t.year,
        t.month,
        t.day,
        t.hour,
        t.minute,
        t.second
    )
}

/// `file_name` in `dir`, with a number before the ending if it is taken.
pub fn unique_screenshot_path(dir: &Path, file_name: &str) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let stem = file_name.strip_suffix(".png").unwrap_or(file_name);
    (2..=999)
        .map(|n| dir.join(format!("{stem} ({n}).png")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

/// Writes the picture under a temporary name first, so a half-written file
/// never carries the real name.
pub fn save_png(path: &Path, frame: RawFrame) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("create folder: {e}"))?;
    }
    let mut unfinished = path.as_os_str().to_owned();
    unfinished.push(".tmp");
    let unfinished = PathBuf::from(unfinished);

    let result = write_png(&unfinished, frame)
        .and_then(|()| fs::rename(&unfinished, path).map_err(|e| format!("rename png: {e}")));
    if result.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    result
}

fn write_png(path: &Path, frame: RawFrame) -> Result<(), String> {
    let RawFrame { width, height, bgra } = frame;
    // The encoder panics on a wrong length.
    if bgra.len() as u64 != u64::from(width) * u64::from(height) * BYTES_PER_PIXEL as u64 {
        return Err("encode png: the picture is incomplete".into());
    }
    let encode_error = |e: &dyn std::fmt::Display| format!("encode png: {e}");
    let mut out = BufWriter::new(File::create(path).map_err(|e| format!("create file: {e}"))?);
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&into_rgba(bgra), width, height, ExtendedColorType::Rgba8)
        .map_err(|e| encode_error(&e))?;
    out.flush().map_err(|e| encode_error(&e))
}

/// Swaps blue and red in place and makes every pixel opaque: the sources
/// leave the fourth byte at 0.
fn into_rgba(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for each test, removed afterwards.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rewarp-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TIME: LocalTime =
        LocalTime { year: 2026, month: 3, day: 7, hour: 9, minute: 5, second: 2 };

    #[test]
    fn pixels_become_opaque_rgba() {
        assert_eq!(into_rgba(vec![1, 2, 3, 0]), [3, 2, 1, 255]);
    }

    #[test]
    fn row_padding_is_dropped() {
        // Two rows of 4 bytes, 6 apart; the last one has no padding.
        assert_eq!(pack_rows(&[1, 2, 3, 4, 0, 0, 5, 6, 7, 8], 6, 4), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(pack_rows(&[1, 2, 3, 4], 2, 2), [1, 2, 3, 4]);
    }

    #[test]
    fn names_carry_game_and_time() {
        assert_eq!(screenshot_file_name("Elden Ring", TIME), "Elden Ring 2026-03-07 09-05-02.png");
        assert!(screenshot_file_name("A:B/C", TIME).starts_with("A_B_C "));
    }

    #[test]
    fn the_second_file_of_a_second_gets_a_number() {
        let dir = TestDir::new("shot-names");
        assert_eq!(unique_screenshot_path(dir.path(), "a.png"), dir.path().join("a.png"));
        fs::write(dir.path().join("a.png"), "x").unwrap();
        assert_eq!(unique_screenshot_path(dir.path(), "a.png"), dir.path().join("a (2).png"));
        fs::write(dir.path().join("a (2).png"), "x").unwrap();
        assert_eq!(unique_screenshot_path(dir.path(), "a.png"), dir.path().join("a (3).png"));
    }

    #[test]
    fn a_picture_survives_being_saved() {
        let dir = TestDir::new("shot-save");
        let path = dir.path().join("new folder").join("p.png");
        let bgra = vec![255, 0, 0, 0, 0, 0, 255, 0]; // blue, red
        save_png(&path, RawFrame { width: 2, height: 1, bgra }).unwrap();

        let read = image::open(&path).unwrap().to_rgba8();
        assert_eq!(read.dimensions(), (2, 1));
        assert_eq!(read.into_raw(), [0, 0, 255, 255, 255, 0, 0, 255]);
        assert!(!dir.path().join("new folder").join("p.png.tmp").exists());
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let dir = TestDir::new("shot-fail");
        let path = dir.path().join("p.png");
        let short = RawFrame { width: 2, height: 2, bgra: vec![0; 4] };
        assert!(save_png(&path, short).unwrap_err().starts_with("encode png: "));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        // A folder is in the way of the final name.
        fs::create_dir(&path).unwrap();
        let fine = RawFrame { width: 1, height: 1, bgra: vec![0; 4] };
        assert!(save_png(&path, fine).unwrap_err().starts_with("rename png: "));
        assert!(!dir.path().join("p.png.tmp").exists());
    }
}
