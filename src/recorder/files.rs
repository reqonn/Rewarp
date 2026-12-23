//! Where spools live, and the details file beside each one.

use super::LOG;
use crate::config::{AppNames, ContainerFormat, VideoCodec};
use crate::ring_buffer::StreamFormat;
use crate::{log, win_ffi};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// What has to be known to finish a recording after a crash. The key names are
/// a file format: older and newer versions read each other's files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpoolMeta {
    /// Game name, or `Desktop`.
    pub target: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
    pub container: ContainerFormat,
    pub separate_audio: bool,
    /// What the tracks of single programs are called.
    #[serde(default, skip_serializing_if = "no_names")]
    pub app_names: AppNames,
    pub started_unix: i64,
    /// Clips already in the library when saving was interrupted.
    #[serde(default)]
    pub parts_saved: usize,
}

fn no_names(names: &AppNames) -> bool {
    names.iter().all(String::is_empty)
}

impl SpoolMeta {
    /// The format of the video up to the first format record.
    pub fn format(&self) -> StreamFormat {
        StreamFormat {
            width: self.width,
            height: self.height,
            fps: self.fps,
            codec: self.codec,
        }
    }
}

fn meta_path(spool: &Path) -> PathBuf {
    spool.with_extension("json")
}

/// New details are written here first, see `replace_file`.
fn draft_path(spool: &Path) -> PathBuf {
    spool.with_extension("json.tmp")
}

pub fn read_spool_meta(spool: &Path) -> Option<SpoolMeta> {
    let json = fs::read(meta_path(spool)).ok()?;
    serde_json::from_slice(&json).ok()
}

pub fn update_spool_meta(spool: &Path, meta: &SpoolMeta) {
    if let Err(e) = write_spool_meta(spool, meta) {
        log::warn(LOG, &format!("recording details not written: {e}"));
    }
}

pub(super) fn write_spool_meta(spool: &Path, meta: &SpoolMeta) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(meta)?;
    replace_file(&draft_path(spool), &meta_path(spool), &json)
}

/// Without its details a spool cannot be recovered, so a power cut in here has
/// to leave either the old or the new ones, never half a file.
fn replace_file(draft: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(draft)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(draft, target).or_else(|_| {
        // Something else has the old file open. Writing into it may still work.
        fs::write(target, bytes)?;
        let _ = fs::remove_file(draft);
        Ok(())
    })
}

pub fn remove_spool(spool: &Path) {
    // The details go last: a spool left without them could not be recovered.
    for path in [spool.to_path_buf(), draft_path(spool), meta_path(spool)] {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                log::warn(LOG, &format!("could not remove {}: {e}", path.display()));
                return;
            }
            _ => {}
        }
    }
}

/// Hidden: nothing in here is of use before it is finished.
pub(crate) fn recording_folder(clips_root: &Path) -> PathBuf {
    clips_root.join(".rewarp").join("recording")
}

/// The folder for new spools, created if needed.
pub fn spool_dir(clips_root: &Path) -> PathBuf {
    let folder = recording_folder(clips_root);
    if let Err(e) = fs::create_dir_all(&folder) {
        log::warn(LOG, &format!("recording folder not created: {e}"));
    }
    if let Some(parent) = folder.parent() {
        win_ffi::hide_path(parent);
    }
    folder
}

/// The clips folder a spool was started for. Not asked from the settings, which
/// may have changed while it was recording.
pub fn clips_root_of(spool: &Path) -> PathBuf {
    let folder = spool.parent().unwrap_or(Path::new("."));
    // Older versions put spools right into the clips folder.
    folder
        .ancestors()
        .nth(2)
        .filter(|root| recording_folder(root) == folder)
        .unwrap_or(folder)
        .to_path_buf()
}

/// Without their details spools cannot be turned into clips. Empty ones go;
/// one that holds a recording gets another name, so that it is not tried at
/// every start and nothing is lost either.
pub fn put_aside_spools_without_details(clips_root: &Path) {
    for spool in leftover_spools(clips_root) {
        if read_spool_meta(&spool).is_some() {
            continue;
        }
        if fs::metadata(&spool).is_ok_and(|m| m.len() == 0) {
            remove_spool(&spool);
            continue;
        }
        let aside = spool.with_extension("spool.unreadable");
        let moved = fs::rename(&spool, &aside);
        log::warn(LOG, &format!("{} has no details; kept as {} ({moved:?})", spool.display(), aside.display()));
    }
}

/// Spools of recordings that were never finished, by name and so by age.
pub fn leftover_spools(clips_root: &Path) -> Vec<PathBuf> {
    // Older versions put them right into the clips folder.
    let mut spools = spools_in(clips_root);
    spools.extend(spools_in(&recording_folder(clips_root)));
    spools.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    spools
}

fn spools_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(".recording_") && name.ends_with(".spool")
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect()
}
