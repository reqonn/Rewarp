//! Where spools live, and the details file beside each one.

use super::{LIVE, LOG};
use crate::config::{AppNames, ContainerFormat, VideoCodec};
use crate::library::rights;
use crate::replay_buffer::StreamFormat;
use crate::{log, win32};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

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
    /// Set once the recording is a whole MP4 as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<ReadyClip>,
    /// The bookmarks so far.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<SpoolMark>,
}

/// A bookmark in a recording, on the clock of its packets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpoolMark {
    pub clock_100ns: i64,
    /// How far before that the mark goes.
    pub lead_100ns: i64,
    /// What the game reported, as `Highlight::id` writes it. A newer version may
    /// know more of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
}

/// What the finished file holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadyClip {
    pub format: StreamFormat,
    pub start_100ns: i64,
    pub end_100ns: i64,
    pub tracks: usize,
    pub bytes: u64,
    /// The tables at the end of the file, and their sum.
    pub tables: u64,
    pub tables_sum: u64,
}

impl ReadyClip {
    /// Whether the file is as it was finished, as far as one can tell without
    /// reading all of it.
    pub fn is_whole(&self, file: &Path) -> io::Result<bool> {
        let mut file = File::open(file)?;
        if file.metadata()?.len() != self.bytes || self.tables > self.bytes {
            return Ok(false);
        }
        let mut kind = [0; 8];
        file.read_exact(&mut kind)?;
        file.seek(SeekFrom::Start(self.bytes - self.tables))?;
        let mut tables = Vec::new();
        file.read_to_end(&mut tables)?;
        Ok(kind.ends_with(b"ftyp") && sum_of(&tables) == self.tables_sum)
    }
}

/// FNV-1a: the same in every version, as it is written into a file.
pub(super) fn sum_of(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, b| (sum ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

pub(super) fn is_live(spool: &Path) -> bool {
    spool.extension().is_some_and(|ending| ending == LIVE)
}

/// The sound as it came, beside a recording that is an MP4.
pub(super) fn sound_path(spool: &Path) -> PathBuf {
    spool.with_extension("sound")
}

const RETRIES: u32 = 20;
const RETRY_PAUSE: Duration = Duration::from_millis(25);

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

/// A new file of a recording. Others may read it, but not move or remove it
/// while it is written. An error when there is one of that name.
pub(super) fn create_new(path: &Path) -> io::Result<File> {
    File::options().write(true).create_new(true).share_mode(FILE_SHARE_READ.0).open(path)
}

/// Keeps a finished recording where it is, for as long as clips are made of it.
/// Only one can: another PC with the same clips folder may find it as well.
pub fn keep_spool(spool: &Path) -> io::Result<File> {
    File::options().read(true).write(true).share_mode(FILE_SHARE_READ.0).open(spool)
}

/// Whether this recording still runs or is being saved: by this Rewarp, or by
/// that of another user or PC with the same clips folder.
pub fn is_in_use(spool: &Path) -> bool {
    File::options().write(true).open(spool).is_err_and(|e| rights::is_in_use(&e))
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
    // Something else may have the old file open for a moment. Never written into:
    // half of it would be worth less than the old one.
    for _ in 0..RETRIES {
        if fs::rename(draft, target).is_ok() {
            return Ok(());
        }
        std::thread::sleep(RETRY_PAUSE);
    }
    fs::rename(draft, target).inspect_err(|_| {
        let _ = fs::remove_file(draft);
    })
}

pub fn remove_spool(spool: &Path) {
    // The details go last: a spool left without them could not be recovered.
    let sound = is_live(spool).then(|| sound_path(spool));
    for path in [Some(spool.to_path_buf()), sound, Some(draft_path(spool)), Some(meta_path(spool))].into_iter().flatten() {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                log::warn(LOG, &format!("could not remove {}: {e}", name_of(&path)));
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
        win32::hide_path(parent);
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
    remove_lone_sound(&recording_folder(clips_root));
    for spool in leftover_spools(clips_root) {
        if read_spool_meta(&spool).is_some() {
            continue;
        }
        if fs::metadata(&spool).is_ok_and(|m| m.len() == 0) {
            remove_spool(&spool);
            continue;
        }
        put_spool_aside(&spool, "has no details");
    }
}

/// So that it is not tried at every start, and nothing is lost either.
pub fn put_spool_aside(spool: &Path, why: &str) {
    let ending = spool.extension().unwrap_or_default().to_string_lossy();
    let names = (1..100).map(|n| if n == 1 { format!("{ending}.unreadable") } else { format!("{ending}.{n}.unreadable") });
    let aside = names.map(|name| spool.with_extension(name)).find(|aside| !aside.exists());
    let aside = aside.unwrap_or_else(|| spool.with_extension("unreadable"));
    let moved = win32::rename_new(spool, &aside);
    log::warn(LOG, &format!("{} {why}; kept as {} ({moved:?})", name_of(spool), name_of(&aside)));
}

/// For the log. The folder can be called anything, and that is nobody's business.
fn name_of(file: &Path) -> std::borrow::Cow<'_, str> {
    file.file_name().unwrap_or_default().to_string_lossy()
}

/// What is left when Rewarp ended right after a recording became a clip.
fn remove_lone_sound(folder: &Path) {
    let files: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    for file in &files {
        // One that was put aside, too, and an older one that may share the details.
        let is_recording = |other: &PathBuf| {
            let name = other.to_string_lossy();
            [LIVE, "spool"].iter().any(|e| name.starts_with(&*file.with_extension(e).to_string_lossy()))
        };
        let has_recording = files.iter().any(is_recording);
        if is_named_by_us(file, "sound") && !has_recording {
            remove_spool(&file.with_extension(LIVE));
        }
    }
}

/// `.recording_<time>_<number>` with this ending.
fn is_named_by_us(file: &Path, ending: &str) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let numbers = name.strip_prefix(".recording_").and_then(|rest| rest.strip_suffix(ending)?.strip_suffix('.')?.split_once('_'));
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    numbers.is_some_and(|(time, number)| is_number(time) && is_number(number))
}

/// Spools of recordings that were never finished, by name and so by age.
pub fn leftover_spools(clips_root: &Path) -> Vec<PathBuf> {
    // Older versions put them right into the clips folder.
    let mut spools = spools_in(clips_root);
    spools.retain(|spool| !is_live(spool));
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
            (name.starts_with(".recording_") && name.ends_with(".spool")) || is_named_by_us(&entry.path(), LIVE)
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect()
}
