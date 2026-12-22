//! File names and made-up titles for clips and recordings.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rewarp::library::sanitize_filename;
use rewarp::win_ffi::local_datetime_parts;

use super::write::Kind;
use crate::core::hold;

const REMEMBERED_NAMES: usize = 32;

/// Names given out lately: their files may not exist yet.
static GIVEN_OUT: Mutex<VecDeque<PathBuf>> = Mutex::new(VecDeque::new());

/// Counts clips, recordings and spools over the whole run.
pub(crate) fn next_number() -> u64 {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    NUMBER.fetch_add(1, Ordering::Relaxed)
}

/// `{game} Clip {unix}_{ms}_{number}`. The library shows titles of exactly
/// this form as "Untitled".
pub(super) fn made_up_title(game: &str, kind: Kind, unix: i64) -> String {
    let word = match kind {
        Kind::Clip => "Clip",
        Kind::Recording => "Recording",
    };
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.subsec_millis());
    format!("{game} {word} {unix}_{ms:03}_{}", next_number())
}

/// A free path for a new file, `<root>\<game>\<game> <time>.<ext>`.
pub(super) fn claim_path(root: &Path, game: &str, kind: Kind, unix: i64, ext: &str) -> PathBuf {
    let game = sanitize_filename(game);
    let word = match kind {
        Kind::Clip => "",
        Kind::Recording => "Recording ",
    };
    claim_free(&root.join(&game), &format!("{game} {word}{}", time_for_file(unix)), ext)
}

fn time_for_file(unix: i64) -> String {
    match local_datetime_parts(unix) {
        Some((year, month, day, hour, minute, second)) => {
            format!("{year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}")
        }
        None => unix.to_string(),
    }
}

fn claim_free(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut given_out = hold(&GIVEN_OUT);
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() || given_out.iter().any(|other| other.as_os_str().eq_ignore_ascii_case(&path))
    {
        path = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    if given_out.len() == REMEMBERED_NAMES {
        given_out.pop_front();
    }
    given_out.push_back(path.clone());
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    #[test]
    fn a_name_is_given_out_once() {
        let dir = TestDir::new();
        std::fs::write(dir.path().join("a.mp4"), "").unwrap();
        let name = |stem| claim_free(dir.path(), stem, "mp4").file_name().unwrap().to_owned();
        assert_eq!(name("a"), "a (2).mp4");
        // Not on disk yet, but taken; Windows ignores case.
        assert_eq!(name("A"), "A (3).mp4");
        assert_eq!(name("b"), "b.mp4");
    }

    #[test]
    fn files_lie_in_the_folder_of_their_game() {
        let root = Path::new("C:/no such folder");
        let clip = claim_path(root, "A:B", Kind::Clip, 1_700_000_000, "mp4");
        assert_eq!(clip.parent().unwrap(), root.join("A_B"));
        let name = clip.file_name().unwrap().to_string_lossy().into_owned();
        // "A_B 2023-11-14 22-13-20.mp4", in local time
        assert!(name.starts_with("A_B 2023-11-1") && name.len() == 27, "{name}");
        let recording = claim_path(root, "A:B", Kind::Recording, 1_700_000_000, "mkv");
        let name = recording.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("A_B Recording 2023-11-1") && name.ends_with(".mkv"));
    }

    #[test]
    fn titles_have_the_form_the_library_knows() {
        let title = made_up_title("Quake", Kind::Clip, 123);
        let numbers: Vec<_> = title.strip_prefix("Quake Clip ").unwrap().split('_').collect();
        assert_eq!((numbers.len(), numbers[0], numbers[1].len()), (3, "123", 3));
        assert!(numbers[2].parse::<u64>().is_ok());
        assert!(made_up_title("Quake", Kind::Recording, 5).starts_with("Quake Recording 5_"));
    }
}
