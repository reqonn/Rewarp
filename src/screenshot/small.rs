//! Small versions of screenshots, kept beside the settings. Reading a whole
//! one takes a tenth of a second, a small one next to nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use image::RgbaImage;

/// The longer side, in pixels.
pub const SIDE: u32 = 480;
/// Files kept. The oldest ones go first.
const MOST: usize = 1500;

fn folder() -> PathBuf {
    crate::config::AppConfig::rewarp_folder().join("small")
}

/// The small version of this picture. `None` when it cannot be read.
pub fn of(path: &Path) -> Option<RgbaImage> {
    of_in(&folder(), path)
}

fn of_in(folder: &Path, path: &Path) -> Option<RgbaImage> {
    let kept = folder.join(name_of(path)?);
    if let Some(small) = fs::read(&kept).ok().and_then(|bytes| image::load_from_memory(&bytes).ok()) {
        return Some(small.into_rgba8());
    }
    let mut picture = crate::picture_file::open(path).ok()?;
    if picture.width() > SIDE || picture.height() > SIDE {
        picture = picture.thumbnail(SIDE, SIDE);
    }
    let small = picture.into_rgba8();
    keep(folder, &kept, &small);
    Some(small)
}

/// Another one as soon as the file is another.
fn name_of(path: &Path) -> Option<String> {
    let about = fs::metadata(path).ok()?;
    let changed = about.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    // Older versions kept photos lying on their side.
    let turned = if path.extension().is_some_and(|end| end.eq_ignore_ascii_case("png")) { "" } else { "|turned" };
    let words = format!("{}|{}|{changed}{turned}", path.to_string_lossy().to_lowercase(), about.len());
    // FNV-1a: the same in every version of the app.
    let hash = words.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Some(format!("{hash:016x}.png"))
}

/// Not being able to is no harm: it is only slower the next time.
fn keep(folder: &Path, to: &Path, small: &RgbaImage) {
    let unfinished = to.with_extension("tmp");
    let written = fs::create_dir_all(folder).is_ok() && small.save_with_format(&unfinished, image::ImageFormat::Png).is_ok();
    if !written || fs::rename(&unfinished, to).is_err() {
        let _ = fs::remove_file(&unfinished);
    }
}

/// Removes the oldest ones when there are too many.
pub fn tidy() {
    tidy_in(&folder(), MOST);
}

fn tidy_in(folder: &Path, most: usize) {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    if files.len() <= most {
        return;
    }
    files.sort_unstable();
    for (_, old) in &files[..files.len() - most] {
        let _ = fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn a_small_one_is_kept_until_the_picture_changes() {
        let dir = TestDir::new("shot_small");
        let (folder, file) = (dir.join("small"), dir.join("a.png"));
        let save = |w: u32, color: [u8; 4]| RgbaImage::from_pixel(w, w / 2, image::Rgba(color)).save(&file).unwrap();
        let count = || fs::read_dir(&folder).unwrap().count();
        save(960, [200, 10, 10, 255]);
        let small = of_in(&folder, &file).unwrap();
        assert_eq!(small.dimensions(), (480, 240));
        assert_eq!(of_in(&folder, &file).unwrap(), small);
        assert_eq!(count(), 1);
        // Clear parts stay clear, and a tiny one stays as it is.
        save(100, [10, 200, 10, 0]);
        let other = of_in(&folder, &file).unwrap();
        assert_eq!((other.dimensions(), other.get_pixel(0, 0).0[3]), ((100, 50), 0));
        assert_eq!(count(), 2);
        tidy_in(&folder, 1);
        assert_eq!(count(), 1);
        assert!(of_in(&folder, &dir.join("gone.png")).is_none());
    }
}
