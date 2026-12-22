//! Window icons made from plain pixels.

use super::find_own_main_hwnd;
use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, LPARAM, TRUE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM,
    GET_CLASS_LONG_INDEX, HICON, ICONINFO, ICON_BIG, ICON_SMALL, WM_SETICON,
};

const BYTES_PER_PIXEL: usize = 4;

/// A bitmap deleted with the value. Icons keep their own copy, so the ones
/// used to build them must always go.
struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: we own the bitmap and it is not selected anywhere.
        let _ = unsafe { DeleteObject(self.0) };
    }
}

/// Makes an icon from red, green, blue, alpha bytes, top row first.
///
/// `None` when the size is 0 or too big, there are too few bytes, or Windows
/// refuses. Free the icon with [`destroy_hicon`].
pub fn create_hicon_from_rgba(rgba: &[u8], width: u32, height: u32) -> Option<HICON> {
    let pixels = rgba.get(..byte_count(width, height)?)?;
    let (w, h) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
    let color = color_bitmap(pixels, w, h)?;
    let mask = empty_mask(w, h)?;
    let info = ICONINFO {
        fIcon: TRUE,
        hbmMask: mask.0,
        hbmColor: color.0,
        ..Default::default()
    };
    // SAFETY: both bitmaps live until the end of the function and Windows
    // copies them.
    unsafe { CreateIconIndirect(&info) }.ok()
}

/// Bytes a picture of this size needs, or `None` for an impossible size.
fn byte_count(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(BYTES_PER_PIXEL)
}

/// `pixels` must hold exactly `w * h` pixels.
fn color_bitmap(pixels: &[u8], w: i32, h: i32) -> Option<Bitmap> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative: the first row is the top one.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` and `bits` outlive the call. No device is needed because
    // the format has no palette.
    let bitmap =
        unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    let bitmap = Bitmap(bitmap);
    if bits.is_null() {
        return None;
    }
    // SAFETY: Windows made room for `w * h` pixels of 4 bytes, which is the
    // length of `pixels`. The memory is ours until the bitmap is deleted.
    let target = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), pixels.len()) };
    copy_as_bgra(pixels, target);
    Some(bitmap)
}

/// Windows stores blue first, our pictures red.
fn copy_as_bgra(rgba: &[u8], bgra: &mut [u8]) {
    let (from, _) = rgba.as_chunks::<BYTES_PER_PIXEL>();
    let (to, _) = bgra.as_chunks_mut::<BYTES_PER_PIXEL>();
    for (&[red, green, blue, alpha], target) in from.iter().zip(to) {
        *target = [blue, green, red, alpha];
    }
}

/// The mask every icon must have. All zero, since alpha does the work.
fn empty_mask(w: i32, h: i32) -> Option<Bitmap> {
    // One bit per pixel, each row filled up to 16 bits.
    let row_bytes = (w as usize).div_ceil(16) * 2;
    let zeros = vec![0u8; row_bytes.checked_mul(h as usize)?];
    // SAFETY: `zeros` holds every row Windows reads, and it is copied.
    let mask = unsafe { CreateBitmap(w, h, 1, 1, Some(zeros.as_ptr().cast())) };
    (!mask.is_invalid()).then_some(Bitmap(mask))
}

/// Frees an icon. An invalid one is ignored.
pub fn destroy_hicon(icon: HICON) {
    if !icon.is_invalid() {
        // SAFETY: the caller gives the icon up. Windows checks the handle.
        let _ = unsafe { DestroyIcon(icon) };
    }
}

/// Gives our window its small icon (title bar) and big icon (taskbar).
///
/// False only when there is no window yet; try again later then. The icons are
/// never freed, because Windows shows them until the program ends.
pub fn set_window_icon(small: &[u8], small_px: u32, big: &[u8], big_px: u32) -> bool {
    let Some(hwnd) = find_own_main_hwnd() else {
        return false;
    };
    if let Some(icon) = create_hicon_from_rgba(small, small_px, small_px) {
        apply_icon(hwnd, icon, GCLP_HICONSM, ICON_SMALL);
    }
    if let Some(icon) = create_hicon_from_rgba(big, big_px, big_px) {
        apply_icon(hwnd, icon, GCLP_HICON, ICON_BIG);
    }
    true
}

/// Sets the icon for the window and for its class, as parts of the taskbar
/// look at one and parts at the other.
fn apply_icon(hwnd: HWND, icon: HICON, class_slot: GET_CLASS_LONG_INDEX, kind: u32) {
    let value = icon.0 as isize;
    // SAFETY: the window belongs to this thread and the icon is never freed, so
    // neither the class nor the window ends up with a dead handle.
    unsafe {
        SetClassLongPtrW(hwnd, class_slot, value);
        SendMessageW(hwnd, WM_SETICON, WPARAM(kind as usize), LPARAM(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_needs_a_size_and_enough_bytes() {
        let pixels = [200u8; 1030];
        let icon = create_hicon_from_rgba(&pixels[..1024], 16, 16).expect("icon");
        destroy_hicon(icon);
        let icon = create_hicon_from_rgba(&pixels, 16, 16).expect("extra bytes are ignored");
        destroy_hicon(icon);
        assert!(create_hicon_from_rgba(&pixels[..1023], 16, 16).is_none());
        assert!(create_hicon_from_rgba(&pixels, 0, 16).is_none());
        assert!(create_hicon_from_rgba(&pixels, 16, 0).is_none());
        assert!(create_hicon_from_rgba(&pixels, u32::MAX, u32::MAX).is_none());
    }

    #[test]
    fn invalid_icons_are_ignored() {
        destroy_hicon(HICON::default());
        destroy_hicon(HICON(-1isize as *mut c_void));
    }

    #[test]
    fn red_and_blue_change_places() {
        let mut out = [0u8; 8];
        copy_as_bgra(&[1, 2, 3, 4, 5, 6, 7, 8], &mut out);
        assert_eq!(out, [3, 2, 1, 4, 7, 6, 5, 8]);
    }

    #[test]
    fn there_is_no_window_to_decorate_in_tests() {
        assert!(!set_window_icon(&[], 0, &[], 0));
    }
}
