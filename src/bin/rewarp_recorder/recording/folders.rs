//! Clips folders that were in use and may still hold a recording that is not
//! saved. Kept in a small file of their own, one folder per line.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rewarp::log;
use rewarp::recorder::{is_in_use, leftover_spools, put_aside_spools_without_details};

use super::is_of_this_run;
use crate::core::hold;

const FILE: &str = "recording-folders.txt";
/// Held from reading the file to writing it.
static CHANGES: Mutex<()> = Mutex::new(());

/// Call it when the clips folder changes. A recording may still run in the old
/// one, or wait there to be saved.
pub(crate) fn left_folder(data_dir: &Path, folder: &Path) {
    if leftover_spools(folder).is_empty() {
        return;
    }
    let _alone = hold(&CHANGES);
    let mut folders = remembered(data_dir);
    if !folders.iter().any(|f| f == folder) {
        folders.push(folder.to_path_buf());
        write(data_dir, &folders);
    }
}

/// Recordings that were cut off, in the clips folder and in those used before
/// it. A folder without any is forgotten, but not one on a drive that is missing.
pub(crate) fn unfinished(data_dir: &Path, clips_folder: &Path) -> Vec<PathBuf> {
    let look = |folder: &Path| {
        put_aside_spools_without_details(folder);
        leftover_spools(folder)
    };
    let mut spools = look(clips_folder);
    let mut done = Vec::new();
    for folder in remembered(data_dir) {
        // Another one may be chosen at this moment: then it has to be known that
        // recordings are left in this one.
        let is_this = folder == clips_folder;
        let found = if is_this { leftover_spools(&folder) } else { look(&folder) };
        if found.is_empty() && folder.is_dir() {
            done.push(folder);
        }
        if !is_this {
            spools.extend(found);
        }
    }
    forget(data_dir, &done);
    spools.retain(|spool| !is_of_this_run(spool));
    let all = spools.len();
    // Another user of this PC can have the same clips folder, or another PC.
    spools.retain(|spool| !is_in_use(spool));
    if spools.len() < all {
        log::info("save", &format!("{} recording(s) of another Rewarp are left alone", all - spools.len()));
    }
    spools
}

/// Read anew for it: looking can take long, and another folder may have been
/// left meanwhile.
fn forget(data_dir: &Path, done: &[PathBuf]) {
    if done.is_empty() {
        return;
    }
    let _alone = hold(&CHANGES);
    let mut folders = remembered(data_dir);
    folders.retain(|folder| !done.contains(folder));
    write(data_dir, &folders);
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
        log::warn("save", &format!("folders with recordings not noted: {e}"));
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
        // Another folder may have been chosen while this looked.
        assert_eq!(remembered(dir.path()), [old.clone(), gone.clone()]);
        forget(dir.path(), &[gone]);
        assert_eq!(remembered(dir.path()), [old.clone()]);

        fs::remove_file(spool).unwrap();
        assert!(unfinished(dir.path(), &old).is_empty());
        assert!(!dir.path().join(FILE).exists(), "it was saved");
    }

    #[test]
    fn a_recording_that_runs_was_not_cut_off() {
        use rewarp::recorder::{keep_spool, read_spool_meta, spool_dir, RunningRecording};
        let dir = TestDir::new();
        let [old, new] = ["old", "new"].map(|name| dir.path().join(name));
        fs::create_dir_all(&new).unwrap();
        let spool = spool_dir(&old).join(".recording_1_1.rec");
        fs::write(spool.with_extension("json"), DETAILS).unwrap();
        let running = RunningRecording::start(spool.clone(), &read_spool_meta(&spool).unwrap()).unwrap();
        left_folder(dir.path(), &old);
        assert!(unfinished(dir.path(), &new).is_empty());
        running.finish();
        let saving = keep_spool(&spool).unwrap();
        assert!(unfinished(dir.path(), &new).is_empty());
        drop(saving);
        assert_eq!(unfinished(dir.path(), &new), [spool], "the folder is still known");
    }
}
