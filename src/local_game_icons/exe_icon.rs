//! Reads icons out of programs, libraries and icon files.

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use image::RgbaImage;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, 
    DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfoExW, PrivateExtractIconsW, HICON, ICONINFOEXW,
};

/// The most characters Windows takes here, with the 0 at the end.
const MAX_PATH: usize = 260;
const MAX_SIZE: i32 = 512;

/// `index` counts icons from 0; a negative one is a resource id. None if the
/// file has no icon of its own or nothing in it can be seen.
pub(super) fn read_icon(file: &Path, index: i32, size: i32) -> Option<RgbaImage> {
    let kind = file.extension()?;
    let known = ["exe", "dll", "ico"]
        .iter()
        .any(|known| kind.eq_ignore_ascii_case(known));
    if !known || !(1..=MAX_SIZE).contains(&size) {
        return None;
    }
    let icon = Icon::load(file, index, size)?;
    Some(read_loaded(icon.0)?.picture)
}

/// An icon that is loaded already.
pub(super) struct Loaded {
    pub(super) picture: RgbaImage,
    /// The file it is from, and its number there, as far as Windows knows them.
    pub(super) from: Option<(PathBuf, Option<u16>)>,
}

/// The icon stays with whoever loaded it. None if nothing in it can be seen.
pub(super) fn read_loaded(icon: HICON) -> Option<Loaded> {
    let mut info = ICONINFOEXW { cbSize: size_of::<ICONINFOEXW>() as u32, ..Default::default() };
    // SAFETY: a valid out-pointer; an icon that is gone gives an error.
    unsafe { GetIconInfoExW(icon, &mut info) }.ok().ok()?;
    // The two bitmaps are ours.
    let bitmaps = Bitmaps { colour: Bitmap(info.hbmColor), mask: Bitmap(info.hbmMask) };
    let picture = if bitmaps.colour.0.is_invalid() {
        black_and_white(&bitmaps.mask)?
    } else {
        coloured(&bitmaps)?
    };
    let visible = picture.pixels().any(|pixel| pixel.0[3] != 0);
    let file: Vec<u16> = info.szModName.into_iter().take_while(|unit| *unit != 0).collect();
    let from = (!file.is_empty()).then(|| (OsString::from_wide(&file).into(), (info.wResID != 0).then_some(info.wResID)));
    visible.then_some(Loaded { picture, from })
}

struct Icon(HICON);

impl Icon {
    fn load(file: &Path, index: i32, size: i32) -> Option<Self> {
        let mut path = [0u16; MAX_PATH];
        for (at, unit) in file.as_os_str().encode_wide().enumerate() {
            // The last place stays 0.
            if at + 1 >= MAX_PATH {
                return None;
            }
            *path.get_mut(at)? = unit;
        }
        let mut icons = [HICON::default()];
        // SAFETY: the path ends in 0 and there is room for one icon.
        let count =
            unsafe { PrivateExtractIconsW(&path, index, size, size, Some(&mut icons), None, 0) };
        let [icon] = icons;
        // u32::MAX means the file was not found.
        (count != u32::MAX && !icon.is_invalid()).then_some(Self(icon))
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: PrivateExtractIconsW made it for us.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

struct Bitmaps {
    colour: Bitmap,
    mask: Bitmap,
}

struct Bitmap(HBITMAP);

impl Bitmap {
    /// Width, height and the pixels as blue, green, red, alpha from the top.
    fn read(&self) -> Option<(u32, u32, Vec<[u8; 4]>)> {
        let mut shape = BITMAP::default();
        let length = size_of::<BITMAP>() as i32;
        // SAFETY: `shape` has room for `length` bytes.
        let got = unsafe { GetObjectW(self.0, length, Some((&raw mut shape).cast::<c_void>())) };
        let (width, height) = (shape.bmWidth, shape.bmHeight);
        // A black and white icon holds two pictures, one below the other.
        let fits = (1..=MAX_SIZE).contains(&width) && (1..=MAX_SIZE * 2).contains(&height);
        if got == 0 || !fits {
            return None;
        }
        let mut info = crate::canvas::top_down(width, height);
        let mut pixels = vec![[0u8; 4]; (width * height) as usize];
        let screen = Screen::new()?;
        // SAFETY: the buffer has four bytes for each pixel, as `info` says.
        let rows = unsafe {
            GetDIBits(
                screen.0,
                self.0,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        (rows == height).then_some((width as u32, height as u32, pixels))
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: GetIconInfoExW made it for us.
            let _ = unsafe { DeleteObject(self.0) };
        }
    }
}

struct Screen(HDC);

impl Screen {
    fn new() -> Option<Self> {
        // SAFETY: plain call.
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: made by `new`.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

fn coloured(bitmaps: &Bitmaps) -> Option<RgbaImage> {
    let (width, height, mut pixels) = bitmaps.colour.read()?;
    if height as i32 > MAX_SIZE {
        return None;
    }
    if pixels.iter().all(|pixel| pixel[3] == 0) {
        // An old icon: the mask is white where nothing shows.
        let (mask_width, mask_height, mask) = bitmaps.mask.read()?;
        if (mask_width, mask_height) != (width, height) {
            return None;
        }
        for (pixel, hidden) in pixels.iter_mut().zip(&mask) {
            pixel[3] = if hidden[0] == 0 { 255 } else { 0 };
        }
    }
    picture(width, height, &pixels)
}

/// The upper half of the mask says where nothing shows, the lower half what is
/// white.
fn black_and_white(mask: &Bitmap) -> Option<RgbaImage> {
    let (width, height, pixels) = mask.read()?;
    let height = height / 2;
    let (hidden, white) = pixels.split_at_checked((width * height) as usize)?;
    let pixels: Vec<[u8; 4]> = hidden
        .iter()
        .zip(white)
        .map(|(hidden, white)| {
            let alpha = if hidden[0] == 0 { 255 } else { 0 };
            [white[0], white[1], white[2], alpha]
        })
        .collect();
    picture(width, height, &pixels)
}

fn picture(width: u32, height: u32, pixels: &[[u8; 4]]) -> Option<RgbaImage> {
    let bytes = pixels.iter().flat_map(|&[b, g, r, a]| [r, g, b, a]);
    RgbaImage::from_raw(width, height, bytes.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::path::PathBuf;

    fn windows(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(name)
    }

    #[test]
    fn explorer_has_a_full_icon() {
        let icon = read_icon(&windows("explorer.exe"), 0, 128).unwrap();
        assert_eq!(icon.dimensions(), (128, 128));
        assert!(icon.pixels().any(|pixel| pixel.0[3] == 255));
        assert!(icon.pixels().any(|pixel| pixel.0[3] == 0));
    }

    #[test]
    fn files_without_an_own_icon_give_none() {
        assert!(read_icon(&windows(r"System32\cmd_not_there.exe"), 0, 128).is_none());
        assert!(read_icon(&windows("win.ini"), 0, 128).is_none());
        assert!(read_icon(&windows("explorer.exe"), 60_000, 128).is_none());
        assert!(read_icon(&windows("explorer.exe"), 0, 513).is_none());
        assert!(read_icon(&windows("explorer.exe"), 0, 0).is_none());
        let long = windows(&format!("{}.exe", "x".repeat(300)));
        assert!(read_icon(&long, 0, 128).is_none());
        // This test program has no icon.
        assert!(read_icon(&std::env::current_exe().unwrap(), 0, 128).is_none());
    }

    #[test]
    fn negative_index_is_a_resource_id() {
        assert!(read_icon(&windows(r"System32\shell32.dll"), -16, 32).is_some());
        assert!(read_icon(&windows(r"System32\shell32.dll"), -64_000, 32).is_none());
    }

    /// An icon file with one 8 × 8 picture. `rows` are the mask, from below.
    fn icon_file(bits: u16, colours: &[u8], rows: [u8; 8]) -> Vec<u8> {
        let mut dib = Vec::new();
        for value in [40u32, 8, 16] {
            dib.extend(value.to_le_bytes());
        }
        dib.extend(1u16.to_le_bytes());
        dib.extend(bits.to_le_bytes());
        dib.extend([0u8; 24]);
        dib.extend(colours);
        dib.extend(rows.iter().flat_map(|row| [*row, 0, 0, 0]));
        let mut file = vec![0, 0, 1, 0, 1, 0, 8, 8, 0, 0, 1, 0];
        file.extend(bits.to_le_bytes());
        file.extend((dib.len() as u32).to_le_bytes());
        file.extend(22u32.to_le_bytes());
        file.extend(dib);
        file
    }

    #[test]
    fn old_icons_use_their_mask() {
        let folder = TestDir::new("icons-mask");
        let red = [0u8, 0, 255].repeat(64);
        // The lower half (first four rows) is hidden.
        let half = [255, 255, 255, 255, 0, 0, 0, 0];
        let mut one_bit = vec![0u8, 0, 0, 0, 255, 255, 255, 0];
        one_bit.extend([255u8, 0, 0, 0].repeat(8));
        for (name, bits, colours, shown) in [
            ("red.ico", 24, red, [255, 0, 0, 255]),
            ("white.ico", 1, one_bit, [255, 255, 255, 255]),
        ] {
            let file = folder.join(name);
            std::fs::write(&file, icon_file(bits, &colours, half)).unwrap();
            let icon = read_icon(&file, 0, 8).unwrap();
            assert_eq!(icon.dimensions(), (8, 8));
            assert_eq!(icon.get_pixel(3, 1).0, shown, "{name}");
            assert_eq!(icon.get_pixel(3, 6).0[3], 0, "{name}");

            std::fs::write(&file, icon_file(bits, &colours, [255; 8])).unwrap();
            assert!(read_icon(&file, 0, 8).is_none(), "{name} is wholly hidden");
        }
    }
}
