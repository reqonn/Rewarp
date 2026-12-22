//! Reads the words in a picture with the text recognition built into Windows.
//! It runs on this PC and needs no internet.

use windows::core::{Error, Result};
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

use crate::screenshot::RawFrame;

/// A part of the screen, from 0 to 1. On wider screens the numbers mean the
/// 16:9 in the middle, where games put their messages.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    /// Left, top, right and bottom in a picture of this size, in pixels.
    pub fn in_pixels(&self, width: u32, height: u32) -> [u32; 4] {
        let wide = (height as f32 * 16.0 / 9.0).min(width as f32);
        let side = (width as f32 - wide) / 2.0;
        let x = |part: f32| ((side + part * wide).round() as u32).min(width);
        let y = |part: f32| ((part * height as f32).round() as u32).min(height);
        [x(self.left), y(self.top), x(self.right), y(self.bottom)]
    }
}

/// A picture in shades of grey, rows without padding.
pub struct Grey {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Grey {
    /// `part` of a picture that shows `whole`, made `height` pixels high.
    pub fn of(frame: &RawFrame, whole: Area, part: Area, height: u32) -> Option<Self> {
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        if fw == 0 || fh == 0 || frame.bgra.len() < fw * fh * 4 || height == 0 {
            return None;
        }
        let across = |x: f32| ((x - whole.left) / (whole.right - whole.left)).clamp(0.0, 1.0) * fw as f32;
        let down = |y: f32| ((y - whole.top) / (whole.bottom - whole.top)).clamp(0.0, 1.0) * fh as f32;
        let (left, top) = (across(part.left), down(part.top));
        let (from_w, from_h) = (across(part.right) - left, down(part.bottom) - top);
        if from_w < 1.0 || from_h < 1.0 {
            return None;
        }
        let step = from_h / height as f32;
        let width = (from_w / step).round() as u32;

        // Which two pixels each column lies between, and how far along, in 256ths.
        let place = |at: f32, size: usize| {
            let first = (at as usize).min(size - 1);
            (first, (first + 1).min(size - 1), (at.fract() * 256.0) as u32)
        };
        let columns: Vec<_> = (0..width).map(|column| place(left + column as f32 * step, fw)).collect();
        // One row of the picture in grey, at the new width.
        let shrink = |y: usize, out: &mut Vec<u32>| {
            let row = &frame.bgra[y * fw * 4..(y + 1) * fw * 4];
            let shade = |x: usize| {
                let pixel = &row[x * 4..x * 4 + 3];
                u32::from(pixel[2]) * 77 + u32::from(pixel[1]) * 150 + u32::from(pixel[0]) * 29
            };
            out.clear();
            out.extend(columns.iter().map(|&(x0, x1, dx)| (shade(x0) * (256 - dx) + shade(x1) * dx) >> 8));
        };
        // Neighbouring rows mostly come from the same two, so these are kept.
        let (mut above, mut below) = ((usize::MAX, Vec::new()), (usize::MAX, Vec::new()));
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for row in 0..height {
            let (y0, y1, dy) = place(top + row as f32 * step, fh);
            if above.0 != y0 && below.0 == y0 {
                std::mem::swap(&mut above, &mut below);
            }
            for (kept, y) in [(&mut above, y0), (&mut below, y1)] {
                if kept.0 != y {
                    shrink(y, &mut kept.1);
                    kept.0 = y;
                }
            }
            pixels.extend(above.1.iter().zip(&below.1).map(|(a, b)| ((a * (256 - dy) + b * dy) >> 16) as u8));
        }
        Some(Self { width, height, pixels })
    }
}

/// Windows Runtime on this thread, for as long as it lives.
struct Runtime(bool);

impl Runtime {
    fn start() -> Self {
        // SAFETY: undone in `drop` on the same thread. It fails when the thread
        // is set up in another way already, which works just as well.
        Self(unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the call in `start`.
            unsafe { RoUninitialize() };
        }
    }
}

/// Stays on the thread that made it.
pub struct TextReader {
    engine: OcrEngine,
    /// Last, so it goes after the engine.
    _runtime: Runtime,
}

impl TextReader {
    /// `None` when Windows cannot read any of the user's languages.
    pub fn new() -> Option<Self> {
        let runtime = Runtime::start();
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok()?;
        Some(Self { engine, _runtime: runtime })
    }

    /// The lines of text in a picture. Takes some hundredths of a second.
    pub fn read(&self, picture: &Grey) -> Result<Vec<String>> {
        let most = OcrEngine::MaxImageDimension()?;
        if picture.width == 0 || picture.width > most || picture.height > most {
            return Err(Error::from(E_INVALIDARG));
        }
        let bytes = DataWriter::new()?;
        bytes.WriteBytes(&picture.pixels)?;
        let (width, height) = (picture.width as i32, picture.height as i32);
        let bitmap =
            SoftwareBitmap::CreateCopyFromBuffer(&bytes.DetachBuffer()?, BitmapPixelFormat::Gray8, width, height)?;
        let found = self.engine.RecognizeAsync(&bitmap)?.get()?;
        // Given back now, not whenever the last reference goes.
        let _ = bitmap.Close();
        let _ = bytes.Close();
        found.Lines()?.into_iter().map(|line| Ok(line.Text()?.to_string_lossy())).collect()
    }
}

/// All text in a picture, line by line. `None` when there is none. Until the
/// models for all languages have arrived, Windows reads what it can.
pub fn words_in(frame: &RawFrame) -> Option<String> {
    crate::read_text::prepare();
    let rgb = frame.bgra.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    let picture = image::RgbImage::from_raw(frame.width, frame.height, rgb)?;
    crate::read_text::all_in(&picture).unwrap_or_else(|| words_by_windows(frame))
}

fn words_by_windows(frame: &RawFrame) -> Option<String> {
    let whole = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
    // Small letters are read better when they are larger.
    let long = frame.width.max(frame.height);
    let height = if long < 1_800 { frame.height * 2 } else { frame.height };
    let lines = TextReader::new()?.read(&Grey::of(frame, whole, whole, height)?).ok()?;
    (!lines.is_empty()).then(|| lines.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Area = Area { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };

    #[test]
    fn wide_screens_use_their_middle() {
        assert_eq!(ALL.in_pixels(1920, 1080), [0, 0, 1920, 1080]);
        assert_eq!(ALL.in_pixels(3440, 1440), [440, 0, 3000, 1440]);
        // 4:3 has less than 16:9; all of it counts.
        assert_eq!(ALL.in_pixels(1024, 768), [0, 0, 1024, 768]);
        assert_eq!(Area { left: 0.25, top: 0.5, ..ALL }.in_pixels(1920, 1080), [480, 540, 1920, 1080]);
    }

    #[test]
    fn a_part_is_cut_out_and_resized() {
        // Left half black, right half white.
        let row: Vec<u8> = [0_u8, 0, 0, 0, 255, 255, 255, 0].repeat(1);
        let frame = RawFrame { width: 2, height: 2, bgra: [row.clone(), row].concat() };
        let right = Grey::of(&frame, ALL, Area { left: 0.5, ..ALL }, 4).unwrap();
        assert_eq!((right.width, right.height), (2, 4));
        assert!(right.pixels.iter().all(|p| *p == 255));
        // Halfway between two pixels lies the shade halfway between them.
        let all = Grey::of(&frame, ALL, ALL, 4).unwrap();
        assert_eq!(all.pixels[..4], [0, 127, 255, 255]);
        assert!(Grey::of(&frame, ALL, Area { left: 1.0, ..ALL }, 4).is_none());
        let broken = RawFrame { width: 9, height: 9, bgra: vec![0; 4] };
        assert!(Grey::of(&broken, ALL, ALL, 4).is_none());
    }
}
