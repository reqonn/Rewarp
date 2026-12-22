//! Clips folders that were in use and may still hold a recording that is not
//! saved. Kept in a small file of their own, one folder per line.

use std::fs;
use std::path::{Path, PathBuf};

use rewarp::recorder::{leftover_spools, put_aside_spools_without_details};

const FILE: &str = "recording-folders.txt";

/// Call it when the clips folder changes. A recording may still run in the old
/// one, or wait there to be saved.
pub(crate) fn left_folder(data_dir: &Path, folder: &Path) {
    if leftover_spools(folder).is_empty() {
        return;
    }
    let mut folders = remembered(data_dir);
    if !folders.iter().any(|f| f == folder) {
        folders.push(folder.to_path_buf());
        write(data_dir, &folders);
    }
}

/// Unfinished recordings in the clips folder and in those used before it. A
/// folder without any is forgotten, but not one on a drive that is missing.
pub(crate) fn unfinished(data_dir: &Path, clips_folder: &Path) -> Vec<PathBuf> {
    let look = |folder: &Path| {
        put_aside_spools_without_details(folder);
        leftover_spools(folder)
    };
    let mut spools = look(clips_folder);
    let before = remembered(data_dir);
    let still: Vec<PathBuf> = before
        .iter()
        .filter(|folder| folder.as_path() != clips_folder)
        .filter(|folder| {
            let found = look(folder);
            let keep = !found.is_empty() || !folder.is_dir();
            spools.extend(found);
            keep
        })
        .cloned()
        .collect();
    if still != before {
        write(data_dir, &still);
    }
    spools
}

fn remembered(data_dir: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(data_dir.join(FILE)).unwrap_or_default();
    text.lines().map(str::trim).filter(|line| !line.is_empty()).map(PathBuf::from).collect()
}

fn write(data_dir: &Path, folders: &[PathBuf]) {
    let file = data_dir.join(FILE);
    let written = if folders.is_empty() {
        fs::remove_file(file)
    } else {
        let lines: Vec<_> = folders.iter().map(|f| f.to_string_lossy()).collect();
        fs::create_dir_all(data_dir).and_then(|()| fs::write(file, lines.join("\n")))
    };
    if let Err(e) = written {
        rewarp::log::warn("save", &format!("folders with recordings not noted: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    const DETAILS: &str = r#"{"target":"Game","width":1920,"height":1080,"fps":60,"codec":"H264",
        "container":"Mp4","separate_audio":false,"started_unix":1}"#;

    #[test]
    fn recordings_in_an_earlier_folder_are_found() {
        let dir = TestDir::new();
        let [old, new, gone] = ["old", "new", "gone"].map(|name| dir.path().join(name));
        for folder in [&old, &new, &gone] {
            fs::create_dir_all(folder).unwrap();
        }
        left_folder(dir.path(), &new);
        assert!(!dir.path().join(FILE).exists(), "nothing to remember");
        for folder in [&old, &gone] {
            fs::write(folder.join(".recording_1_1.spool"), "x").unwrap();
            fs::write(folder.join(".recording_1_1.json"), DETAILS).unwrap();
            left_folder(dir.path(), folder);
            left_folder(dir.path(), folder);
        }
        fs::remove_dir_all(&gone).unwrap();

        let spool = old.join(".recording_1_1.spool");
        assert_eq!(unfinished(dir.path(), &new), [spool.clone()]);
        // Back in the old folder nothing is listed twice.
        left_folder(dir.path(), &old);
        assert_eq!(unfinished(dir.path(), &old), [spool.clone()]);
        assert_eq!(remembered(dir.path()), [gone]);
    }
}
