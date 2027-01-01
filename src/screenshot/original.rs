//! What a screenshot looked like before it was edited. It is kept in a hidden
//! folder beside the others, under the same name, and goes wherever the edited
//! one goes: when it gets a new name, into the Trash and out of it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::win_ffi::{hide_path, move_new, move_to_recycle_bin};

pub(super) const FOLDER: &str = ".originals";

/// Up to version 2.6 the folder was in sight, and nobody knew what it was for.
const BEFORE: &str = "Originals";

/// Where the original of this one is, or would be.
pub fn place(file: &Path) -> PathBuf {
    let [now, before] = [FOLDER, BEFORE].map(|folder| file.with_file_name(folder).join(file.file_name().unwrap_or_default()));
    if before.exists() && !now.exists() { before } else { now }
}

/// Before `file` is written over by `new`: keeps it, unless there is an earlier
/// one already. True when it was kept now.
pub fn keep(file: &Path, new: &Path) -> io::Result<bool> {
    let to = place(new);
    if to.exists() {
        return Ok(false);
    }
    make_folder(new)?;
    fs::copy(file, &to)?;
    Ok(true)
}

/// The edited one was moved.
pub fn follow(from: &Path, to: &Path) {
    let (old, new) = (place(from), to.with_file_name(FOLDER).join(to.file_name().unwrap_or_default()));
    if old == new || !old.exists() {
        return;
    }
    // One that is there already was of a picture that is gone.
    let _ = move_to_recycle_bin(&new);
    if let Err(e) = make_folder(to).and_then(|()| move_new(&old, &new)) {
        crate::log::warn("screenshot", &format!("an original stayed behind: {e}"));
    }
}

/// The edited one is gone for good.
pub fn forget(file: &Path) {
    let old = place(file);
    if old.exists() {
        let _ = move_to_recycle_bin(&old);
    }
}

/// Moves what older versions kept in sight beside these pictures. A file that
/// belongs to none of them is not ours to hide: it stays, and so does its folder.
pub(super) fn out_of_sight(pictures: &Path) {
    let before = pictures.join(BEFORE);
    let Ok(files) = fs::read_dir(&before) else { return };
    for edited in files.flatten().map(|f| pictures.join(f.file_name())).filter(|p| p.is_file()) {
        follow(&edited, &edited);
    }
    // Only goes when it is empty.
    let _ = fs::remove_dir(before);
}

fn make_folder(beside: &Path) -> io::Result<()> {
    let folder = beside.with_file_name(FOLDER);
    fs::create_dir_all(&folder)?;
    hide_path(&folder);
    Ok(())
}
