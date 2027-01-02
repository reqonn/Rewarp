//! Disk space and files: what is free, what the clips take, what lies in a
//! folder.

use std::fs::Metadata;
use std::os::windows::fs::MetadataExt;

use super::*;

/// Free and total bytes of the drive `path` is on.
pub fn drive_space(path: &Path) -> Option<(u64, u64)> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide = crate::win32::to_wide_null(&path.to_string_lossy());
    let (mut free, mut total) = (0_u64, 0_u64);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((free, total))
}

pub fn room_on_drive(path: &Path) -> Option<u64> {
    drive_space(path).map(|(free, _)| free)
}

/// Stays free next to a new clip, so that Windows and the recorder can go on.
pub const ROOM_TO_SPARE: u64 = 500 << 20;

/// Whether `needed` bytes fit where this much is `free`. If that is not known,
/// it is no reason to lose a clip.
pub fn check_room(free: Option<u64>, needed: u64) -> Result<(), String> {
    const MB: u64 = 1 << 20;
    match free {
        Some(free) if free < needed => {
            Err(format!("Not enough space on the drive: {} MB free, {} MB needed", free / MB, needed.div_ceil(MB)))
        }
        _ => Ok(()),
    }
}

/// Every file in `dir` and below, except in hidden folders (".thumbnails"),
/// those of Windows (the Recycle Bin of a drive) and behind links, which may
/// lead anywhere or in circles.
pub(super) fn each_file(dir: &Path, visit: &mut dyn FnMut(PathBuf, &Metadata)) {
    const IS_LINK: u32 = 0x400;
    const HIDDEN_AND_SYSTEM: u32 = 0x2 | 0x4;
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        // Comes with the listing: no extra look at the disk.
        let Ok(meta) = entry.metadata() else { continue };
        if meta.file_attributes() & IS_LINK != 0 {
            continue;
        }
        if !meta.is_dir() {
            visit(entry.path(), &meta);
            continue;
        }
        let of_windows = meta.file_attributes() & HIDDEN_AND_SYSTEM == HIDDEN_AND_SYSTEM;
        if !of_windows && !entry.file_name().to_string_lossy().starts_with('.') {
            each_file(&entry.path(), visit);
        }
    }
}

/// The folder for clips when the user chose `folder`. A whole drive is none:
/// every video on it would count as a clip, those of games too. So the clips get
/// a folder there, unless a drive has clips of Rewarp already.
pub fn clips_folder_in(folder: &Path) -> PathBuf {
    let text = plain_text(folder);
    if !text.ends_with(':') || has_own_clips(folder) {
        return folder.to_path_buf();
    }
    PathBuf::from(format!(r"{text}\Rewarp"))
}

/// Whether clips of Rewarp lie in a folder or one below. Only the first files
/// are looked at, as there may be very many.
fn has_own_clips(dir: &Path) -> bool {
    const MOST: usize = 300;
    let list = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    if list(&dir.join(PICTURES)).iter().any(|file| is_own_picture(file)) {
        return true;
    }
    let (below, files): (Vec<_>, Vec<_>) = list(dir).into_iter().partition(|path| path.is_dir());
    let all = files.into_iter().chain(below.iter().flat_map(|dir| list(dir)));
    let clips = all.filter(|file| file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4")));
    clips.take(MOST).any(|file| crate::clip_tag::read(&file).is_some())
}

/// Removes files that were being written when Rewarp or the PC crashed. Only
/// those untouched for a while: another one may be in the works right now.
pub fn remove_unfinished_files(dir: &Path) {
    each_file(dir, &mut |file, meta| {
        let age = meta.modified().ok().and_then(|t| t.elapsed().ok());
        if is_unfinished_one_of_ours(&file) && age.is_some_and(|t| t.as_secs() > 3600) {
            let _ = fs::remove_file(&file);
        }
    });
}

/// Other programs call theirs "ace.mp4.tmp" as well, and that may be all there is
/// of a video. So did we up to 2.6, but what was recorded has the time in its name.
fn is_unfinished_one_of_ours(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if name.ends_with(&format!(".{UNFINISHED}")) || name.ends_with(".mp4.trimtmp") {
        return true;
    }
    let digits_as_0 = || name.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect::<String>();
    (name.ends_with(".mp4.tmp") || name.ends_with(".mkv.tmp")) && digits_as_0().contains(" 0000-00-00 00-00-00")
}

/// What counts towards the size limit: the clips in the clips folder, also
/// those in the Trash. With other files in it, the limit would cost the user
/// every clip.
pub fn counted_bytes<'a>(root: &Path, clips: impl Iterator<Item = &'a SavedClip>) -> u64 {
    clips.filter(|clip| is_inside(root, Path::new(&clip.file))).map(|clip| clip.bytes).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn hide(dir: &Path, like_windows: bool) {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
        let system = if like_windows { FILE_ATTRIBUTE_SYSTEM } else { Default::default() };
        // SAFETY: only changes the attributes of a folder made by this test.
        unsafe { SetFileAttributesW(&HSTRING::from(dir), FILE_ATTRIBUTE_HIDDEN | system) }.unwrap();
    }

    #[test]
    fn a_full_drive_is_noticed_before_anything_is_written() {
        let mb = 1 << 20;
        assert!(check_room(None, u64::MAX).is_ok(), "nobody knows");
        assert!(check_room(Some(600 * mb), 600 * mb).is_ok());
        let told = check_room(Some(599 * mb + 5), 599 * mb + 6).unwrap_err();
        assert_eq!(told, "Not enough space on the drive: 599 MB free, 600 MB needed");
    }

    #[test]
    fn what_windows_keeps_for_itself_is_not_looked_through() {
        let dir = TestDir::new("disk-system");
        for folder in ["Hades", "$RECYCLE.BIN", "Put away", ".thumbnails"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
            fs::write(dir.join(folder).join("a.mp4"), "clip").unwrap();
        }
        hide(&dir.join("$RECYCLE.BIN"), true);
        // Only hidden: by the user.
        hide(&dir.join("Put away"), false);
        let mut found = Vec::new();
        each_file(&dir, &mut |file, _| found.push(file));
        found.sort();
        assert_eq!(found, [dir.join("Hades").join("a.mp4"), dir.join("Put away").join("a.mp4")]);
    }

    #[test]
    fn only_our_own_unfinished_files_are_removed() {
        let dir = TestDir::new("disk-unfinished");
        let ours = [
            "ace.mp4.rewarptmp", "Ace.aside.mp4.REWARPTMP", "b.sound.mkv.rewarptmp", "ace.mp4.trimtmp",
            "Hades 2026-12-31 23-59-59.mp4.tmp", "Hades Recording 2026-12-31 23-59-59 (2).rewarp-sound.mkv.tmp",
        ];
        let others = ["film.mp4.tmp", "2026-12-31 23-59-59.mkv.tmp", "Hades 2026-12-31 23-59-59.mp4", "a.tmp", "Hades 2026-12-31.mp4.tmp"];
        let hours_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
        for name in ours.iter().chain(&others) {
            fs::write(dir.join(name), "half").unwrap();
            fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(hours_ago).unwrap();
        }
        // This one is being written right now.
        fs::write(dir.join("new.mp4.rewarptmp"), "half").unwrap();
        remove_unfinished_files(&dir);
        assert_eq!(ours.map(|name| dir.join(name).exists()), [false; 6]);
        assert_eq!(others.map(|name| dir.join(name).exists()), [true; 5]);
        assert!(dir.join("new.mp4.rewarptmp").exists());
    }

    #[test]
    fn a_whole_drive_is_no_clips_folder() {
        let free = ('D'..='Z').map(|d| PathBuf::from(format!("{d}:\\"))).find(|d| !d.exists()).unwrap();
        assert_eq!(clips_folder_in(&free), free.join("Rewarp"));
        for folder in [r"D:\Clips", r"D:\Clips\", r"\\nas\clips", r"\\nas\share\Clips"] {
            assert_eq!(clips_folder_in(Path::new(folder)), Path::new(folder));
        }
    }

    #[test]
    fn clips_of_rewarp_are_known_by_what_is_in_them() {
        let dir = TestDir::new("disk-own");
        fs::create_dir_all(dir.join("Hades")).unwrap();
        let file = dir.join("Hades").join("a.mp4");
        fs::write(&file, [&12_u32.to_be_bytes()[..], b"ftypisom"].concat()).unwrap();
        // Phones and other programs have a folder of this name, too.
        fs::create_dir_all(dir.join(PICTURES)).unwrap();
        fs::write(dir.join(PICTURES).join("1000004321.jpg"), "picture").unwrap();
        assert!(!has_own_clips(&dir));
        crate::clip_tag::write(&file, &crate::clip_tag::ClipTag::default()).unwrap();
        assert!(has_own_clips(&dir));
        fs::remove_file(&file).unwrap();
        fs::write(picture_for(&dir, &file), "picture").unwrap();
        assert!(has_own_clips(&dir));
    }
}
