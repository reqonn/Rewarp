//! Saves recorded packets as MP4 or MKV without encoding pictures again, reads such files,
//! and trims, cuts and mutes them without loss.

use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use crate::config::{AppNames, ContainerFormat};
use crate::replay_buffer::{MediaPacket, StreamFormat};

mod aac;
mod decoder_setup;
mod edit;
mod edit_sound;
#[cfg(test)]
mod exact_tests;
#[cfg(test)]
mod fingerprint;
pub(crate) mod live;
#[cfg(test)]
mod live_tests;
mod mkv;
mod mkv_read;
mod mp4_boxes;
mod mp4_mux;
mod mp4_parse;
mod once;
mod parts;
pub(crate) mod mp4_stream;
mod pcm;
mod pieces;
mod remade_sound;
mod sound;
mod sound_group;
#[cfg(test)]
pub(crate) mod test_files;
#[cfg(test)]
mod tests;
mod video_nals;

pub(crate) use aac::AacEncoder;
pub(crate) use edit::put_back;
pub use edit::{
    edit_clip_file, edit_mp4_with_segments, kept_bookmarks, kept_secs, ClipEdit, NewPictures, CHANGED,
};
pub use mp4_mux::save_mp4;
pub use mp4_parse::{
    key_frame_times, probe_mp4_frame_times, read_video_facts,
    sound_track_names, what_it_lacks, Lacks, VideoFacts,
};
pub use sound::can_be_heard;
pub use sound_group::group_sounds;
pub(crate) use sound_group::mix_group_at;
pub(crate) use mp4_stream::{Mp4Writer, AAC_FRAME};
pub(crate) use video_nals::{annex_b_nals, av1_sequence_header, to_lengths, to_start_codes};

/// Name of the track that holds all sounds together.
pub const MIX_NAME: &str = "Rewarp Mix";

/// The game by itself. In older clips also everything that had no track of its own.
pub const GAME_TRACK_NAME: &str = "Game Audio";
/// Everything that is not the game and has no track of its own, or all of the desktop.
pub const OTHER_TRACK_NAME: &str = "Other Audio";

/// Every name the mix ever had. Old clips keep theirs for good.
const MIX_NAMES: [&str; 3] = [MIX_NAME, "Rewind Mix", "Master Mix"];

const TOO_LONG: &str = "The path is too long. Choose a clips folder with a shorter one";
const NO_PICTURES: &str = "The clip has no pictures";
pub(crate) const NO_PICTURE_HERE: &str = "There is no picture in this part of the clip";
/// From this length on, a failure is most likely caused by the length itself.
const LONG_PATH: usize = 240;
/// Windows: "The filename or extension is too long."
const ERROR_FILENAME_TOO_LONG: i32 = 206;

/// Big writes keep the disk free for a recording that may be running.
const WRITE_BUFFER: usize = 1 << 20;

/// One picture or one packet of sound inside a file.
#[derive(Debug, Clone)]
struct FileSample {
    offset: u64,
    size: u32,
    lasts: u32,
    shown_later: i32,
    is_key: bool,
}

pub fn is_mix_name(name: &str) -> bool {
    MIX_NAMES.iter().any(|mix| name.eq_ignore_ascii_case(mix))
}

/// Goes by the first bytes, because files get renamed.
pub(crate) fn is_mkv(path: &Path) -> bool {
    File::open(path).is_ok_and(|mut file| mkv_read::is_mkv(&mut file))
}

/// Makes a new file of what was recorded. Never overwrites one. `separate`:
/// every sound also gets a track of its own, those of programs with these names.
pub fn save_packets(
    path: &Path,
    packets: &[MediaPacket],
    format: StreamFormat,
    container: ContainerFormat,
    separate: Option<&AppNames>,
) -> Result<(), String> {
    let long = path.as_os_str().to_string_lossy().chars().count() >= LONG_PATH;
    let target = crate::win32::long_path(path);
    if let Some(folder) = target.parent().filter(|f| !f.as_os_str().is_empty()) {
        fs::create_dir_all(folder).map_err(|e| {
            if long || e.raw_os_error() == Some(ERROR_FILENAME_TOO_LONG) {
                TOO_LONG.to_string()
            } else {
                format!("create folder: {e}")
            }
        })?;
    }
    let save = match container {
        ContainerFormat::Mp4 => save_mp4,
        ContainerFormat::Mkv => mkv::save_mkv,
    };
    save(&target, packets, format, separate).map_err(|e| {
        if long && e.contains("206") {
            TOO_LONG.to_string()
        } else {
            e
        }
    })
}

/// Lets `write` fill a temporary file, then gives it the name `target`. Never overwrites.
fn save_new_file(
    target: &Path,
    kind: &str,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    refuse_existing(target)?;
    let temp = TempFile::beside(target, kind);
    write(&temp.path)?;
    temp.rename_to(target).map_err(|e| format!("rename clip: {e}"))
}

fn refuse_existing(target: &Path) -> Result<(), String> {
    if target.exists() {
        return Err(format!("There is a file with this name already: {}", target.display()));
    }
    Ok(())
}

/// Returns only when the bytes are on the disk itself, so a power cut cannot take them.
fn flush_to_disk(w: BufWriter<File>) -> io::Result<()> {
    w.into_inner().map_err(|e| e.into_error())?.sync_all()
}

/// The same for a file that somebody else wrote.
pub fn flush_file(path: &Path) -> io::Result<()> {
    match File::options().write(true).open(path) {
        // A copy of a file that nobody may change. It gets there a little later by itself.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(()),
        file => file?.sync_all(),
    }
}

/// Gives a finished video its name, in the place of a file that has it. All of it is on the
/// disk before, so a power cut cannot leave an empty video.
pub fn finish_file(temp: &Path, target: &Path) -> io::Result<()> {
    flush_file(temp)?;
    crate::library::rights::when_free(|| fs::rename(temp, target))
}

/// The ending of a file that is not finished yet. Nobody else uses it, so what is left of
/// one after a crash can be removed.
pub(crate) const UNFINISHED: &str = "rewarptmp";

/// A file that disappears again unless it is renamed, also when the code in between panics.
struct TempFile {
    path: PathBuf,
    renamed: bool,
}

impl TempFile {
    /// `kind` is in its name, as one clip can need several of them.
    fn beside(target: &Path, kind: &str) -> Self {
        TempFile { path: Self::name_beside(target, kind), renamed: false }
    }

    fn name_beside(target: &Path, kind: &str) -> PathBuf {
        target.with_extension(format!("{kind}.{UNFINISHED}"))
    }

    /// The same, made already. An error when there is one, as that belongs to somebody else.
    fn create_beside(target: &Path, kind: &str) -> io::Result<(Self, File)> {
        let path = Self::name_beside(target, kind);
        let file = File::create_new(&path)?;
        Ok((TempFile { path, renamed: false }, file))
    }

    /// Never replaces a file: one of that name can have come while this one was held.
    fn rename_to(mut self, target: &Path) -> io::Result<()> {
        // A virus scanner can hold a new file for a moment.
        crate::library::rights::when_free(|| crate::win32::rename_new(&self.path, target))?;
        self.renamed = true;
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.renamed {
            let _ = fs::remove_file(&self.path);
        }
    }
}
