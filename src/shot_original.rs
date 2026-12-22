//! What a screenshot looked like before it was edited. It is kept in a folder
//! beside the others, under the same name, and goes wherever the edited one
//! goes: when it gets a new name, into the Trash and out of it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::win_ffi::move_to_recycle_bin;

const FOLDER: &str = "Originals";

/// Where the original of this one would be.
pub fn place(file: &Path) -> PathBuf {
    file.with_file_name(FOLDER).join(file.file_name().unwrap_or_default())
}

/// Before `file` is written over by `new`: keeps it, unless there is an earlier
/// one already. True when it was kept now.
pub fn keep(file: &Path, new: &Path) -> io::Result<bool> {
    let to = place(new);
    if to.exists() {
        return Ok(false);
    }
    fs::create_dir_all(new.with_file_name(FOLDER))?;
    fs::copy(file, &to)?;
    Ok(true)
}

/// The edited one was moved.
pub fn follow(from: &Path, to: &Path) {
    let (old, new) = (place(from), place(to));
    if !old.exists() {
        return;
    }
    let moved = fs::create_dir_all(to.with_file_name(FOLDER)).and_then(|()| fs::rename(&old, &new));
    if let Err(e) = moved {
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
