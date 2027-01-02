//! Reads picture files the way up they were taken. Phones save an upright photo
//! lying on its side, with a note that says how to turn it.

use std::io::{BufRead, Cursor, Seek};
use std::path::Path;

use image::metadata::Orientation::{self, *};
use image::{DynamicImage, ImageDecoder, ImageReader, ImageResult, Limits};

/// Goes by what is in the file, not by its ending.
pub fn open(path: &Path) -> ImageResult<DynamicImage> {
    open_turned(path, true)
}

/// `upright: false` leaves it as it lies in the file.
pub fn open_turned(path: &Path, upright: bool) -> ImageResult<DynamicImage> {
    read(ImageReader::open(path)?, upright)
}

pub fn from_bytes(bytes: &[u8]) -> ImageResult<DynamicImage> {
    read(ImageReader::new(Cursor::new(bytes)), true)
}

/// Width and height, without reading the picture itself.
pub fn size(path: &Path) -> ImageResult<(u32, u32)> {
    let (decoder, turn) = begin(ImageReader::open(path)?)?;
    let (w, h) = decoder.dimensions();
    Ok(if matches!(turn, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH) { (h, w) } else { (w, h) })
}

fn read<'a>(file: ImageReader<impl BufRead + Seek + 'a>, upright: bool) -> ImageResult<DynamicImage> {
    let (decoder, turn) = begin(file)?;
    // A file that claims to be huge must not take all the memory.
    Limits::default().reserve(decoder.total_bytes())?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    if upright {
        picture.apply_orientation(turn);
    }
    Ok(picture)
}

fn begin<'a>(file: ImageReader<impl BufRead + Seek + 'a>) -> ImageResult<(impl ImageDecoder + 'a, Orientation)> {
    let mut decoder = file.with_guessed_format()?.into_decoder()?;
    // A note that cannot be read is like none.
    let turn = decoder.orientation().unwrap_or(NoTransforms);
    Ok((decoder, turn))
}

/// A JPEG of 64x32, its left half red and its right half blue, with this note
/// (1 to 8, as in Exif).
#[cfg(test)]
pub(crate) fn photo(note: u8) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(64, 32, |x, _| image::Rgb(if x < 32 { [250, 0, 0] } else { [0, 0, 250] }));
    let mut jpeg = Cursor::new(Vec::new());
    picture.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
    let mut jpeg = jpeg.into_inner();
    // One entry, number 0x112, as a short.
    let exif = [b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(), &[note, 0, 0, 0, 0, 0, 0]].concat();
    let head = [&[0xFF, 0xE1], &(exif.len() as u16 + 2).to_be_bytes()[..]].concat();
    jpeg.splice(2..2, [head, exif].concat());
    jpeg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn photos_stand_the_way_they_were_taken() {
        let is_red = |picture: &DynamicImage, x, y| picture.to_rgb8().get_pixel(x, y).0[0] > 125;
        let lying = from_bytes(&photo(1)).unwrap();
        assert_eq!((lying.width(), lying.height()), (64, 32));
        assert!(is_red(&lying, 5, 16) && !is_red(&lying, 60, 16));
        // 6 is what a phone held upright writes: turn it to the right.
        let upright = from_bytes(&photo(6)).unwrap();
        assert_eq!((upright.width(), upright.height()), (32, 64));
        assert!(is_red(&upright, 16, 5) && !is_red(&upright, 16, 60));
        let other_way = from_bytes(&photo(8)).unwrap();
        assert!(!is_red(&other_way, 16, 5) && is_red(&other_way, 16, 60));
    }

    #[test]
    fn the_size_is_that_of_the_turned_picture() {
        let dir = TestDir::new("photo-size");
        for (note, size_then) in [(1, (64, 32)), (3, (64, 32)), (6, (32, 64)), (8, (32, 64)), (200, (64, 32))] {
            let path = dir.join(format!("{note}.jpg"));
            std::fs::write(&path, photo(note)).unwrap();
            let picture = open(&path).unwrap();
            assert_eq!((size(&path).unwrap(), (picture.width(), picture.height())), (size_then, size_then), "{note}");
            let lying = open_turned(&path, false).unwrap();
            assert_eq!((lying.width(), lying.height()), (64, 32), "{note}");
        }
        // The ending may be wrong.
        let path = dir.join("really a photo.png");
        std::fs::write(&path, photo(6)).unwrap();
        assert_eq!(size(&path).unwrap(), (32, 64));
        assert!(open(&path).is_ok() && open(&dir.join("none.jpg")).is_err());
    }
}
