//! Still pictures: read back from the graphics card, or copied from the screen
//! with GDI, and saved as PNG.

pub mod app;
pub mod copy;
pub mod original;
pub mod small;
pub mod trash;

use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use crate::canvas::{Canvas, ScreenDc};
use windows::Win32::Graphics::Gdi::{BitBlt, ClientToScreen, DeleteObject, CAPTUREBLT, SRCCOPY};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetClientRect, GetCursorInfo, GetIconInfo, GetSystemMetrics, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO, IsIconic, IsWindow, SM_CXSCREEN, SM_CYSCREEN,
};

const BYTES_PER_PIXEL: usize = 4;

/// A picture as blue, green, red, unused. Rows have no padding, top row first.
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Copies what is on the screen: the inside of `hwnd`, or the main screen when
/// there is no such window or it is minimised.
pub fn capture_gdi(hwnd: Option<isize>) -> Result<RawFrame, String> {
    let (origin, width, height) = area_to_copy(hwnd)?;
    if width <= 0 || height <= 0 {
        return Err("Nothing to capture (zero-size area)".into());
    }
    capture_area(origin.x, origin.y, width, height)
}

/// Copies a part of the screens. Left and top may be negative: the main
/// screen begins at 0, others lie around it.
pub fn capture_area(left: i32, top: i32, width: i32, height: i32) -> Result<RawFrame, String> {
    capture_screens(left, top, width, height, false)
}

/// The same, with the mouse pointer if wanted.
pub fn capture_screens(left: i32, top: i32, width: i32, height: i32, pointer: bool) -> Result<RawFrame, String> {
    let screen = ScreenDc::get()?;
    let mut canvas = Canvas::new(width, height)?;
    // SAFETY: both contexts are alive until the end of this function.
    unsafe { BitBlt(canvas.dc(), 0, 0, width, height, screen.0, left, top, SRCCOPY | CAPTUREBLT) }
        .map_err(|_| CAPTURE_FAILED)?;
    if pointer {
        draw_pointer(&canvas, left, top);
    }
    Ok(RawFrame { width: width as u32, height: height as u32, bgra: canvas.pixels().to_vec() })
}

/// Windows leaves the pointer out of copies of the screen.
fn draw_pointer(on: &Canvas, left: i32, top: i32) {
    let mut now = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    let mut icon = ICONINFO::default();
    // SAFETY: the out parameters are as large as told; the two bitmaps that
    // come with the icon are ours to free.
    unsafe {
        if GetCursorInfo(&mut now).is_err() || now.flags != CURSOR_SHOWING || GetIconInfo(now.hCursor, &mut icon).is_err() {
            return;
        }
        let (x, y) = (now.ptScreenPos.x - left - icon.xHotspot as i32, now.ptScreenPos.y - top - icon.yHotspot as i32);
        let _ = DrawIconEx(on.dc(), x, y, now.hCursor, 0, 0, 0, None, DI_NORMAL);
        let _ = DeleteObject(icon.hbmMask);
        let _ = DeleteObject(icon.hbmColor);
    }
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
    let (stem, ending) = file_name.rsplit_once('.').unwrap_or((file_name, "png"));
    (2..=999)
        .map(|n| dir.join(format!("{stem} ({n}).{ending}")))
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
        // One that somebody put there.
        fs::write(dir.path().join("v1.5.jpg"), "x").unwrap();
        assert_eq!(unique_screenshot_path(dir.path(), "v1.5.jpg"), dir.path().join("v1.5 (2).jpg"));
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
