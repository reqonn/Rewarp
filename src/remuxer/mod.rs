//! Saves recorded packets as MP4 or MKV without encoding pictures again, reads such files,
//! and trims, cuts and mutes them without loss.

use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use crate::config::{AppNames, ContainerFormat};
use crate::ring_buffer::{EncodedPacket, StreamFormat};

mod aac;
mod edit;
mod edit_sound;
#[cfg(test)]
mod fingerprint;
mod mkv;
mod mkv_read;
mod mp4_boxes;
mod mp4_mux;
mod mp4_parse;
pub(crate) mod mp4_stream;
mod pcm;
mod remade_sound;
mod sound;
#[cfg(test)]
mod tests;
mod video_nals;

pub(crate) use aac::AacEncoder;
pub use edit::{
    edit_mp4_lossless, edit_mp4_with_segments, kept_bookmarks, kept_secs, ClipEditSpec,
};
pub use mp4_mux::save_mp4;
pub use mp4_parse::{
    probe_mp4_audio_track_names, probe_mp4_frame_times, probe_mp4_keyframe_times,
    probe_mp4_metadata, Mp4Metadata,
};
pub(crate) use mp4_stream::{Mp4Writer, AAC_FRAME};
pub(crate) use video_nals::{annex_b_nals, av1_sequence_header};

/// Name of the track that holds all sounds together.
pub const MIX_TRACK_NAME: &str = "Rewarp Mix";

/// Every name the mix ever had. Old clips keep theirs for good.
const MIX_NAMES: [&str; 3] = [MIX_TRACK_NAME, "Rewind Mix", "Master Mix"];

const TOO_LONG: &str = "path too long — choose a shorter clips folder";
/// From this length on, a failure is most likely caused by the length itself.
const LONG_PATH: usize = 240;
/// Windows: "The filename or extension is too long."
const ERROR_FILENAME_TOO_LONG: i32 = 206;

/// Big writes keep the disk free for a recording that may be running.
const WRITE_BUFFER: usize = 1 << 20;

/// One picture or one packet of sound inside a file.
#[derive(Debug, Clone)]
struct MuxedSample {
    offset: u64,
    size: u32,
    duration_ticks: u32,
    cts_offset: i32,
    is_sync: bool,
}

pub fn is_mix_track_name(name: &str) -> bool {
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
    packets: &[EncodedPacket],
    format: StreamFormat,
    container: ContainerFormat,
    separate: Option<&AppNames>,
) -> Result<(), String> {
    let long = path.as_os_str().to_string_lossy().chars().count() >= LONG_PATH;
    let target = crate::win_ffi::verbatim_path(path);
    if let Some(folder) = target.parent().filter(|f| !f.as_os_str().is_empty()) {
        fs::create_dir_all(folder).map_err(|e| {
            if long || e.raw_os_error() == Some(ERROR_FILENAME_TOO_LONG) {
                TOO_LONG.to_string()
            } else {
                format!("create_dir_all failed: {e}")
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
    ending: &str,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    refuse_existing(target)?;
    let temp = TempFile::beside(target, ending);
    write(&temp.path)?;
    // Writing can take a while, and a rename on Windows replaces without asking.
    refuse_existing(target)?;
    temp.rename_to(target).map_err(|e| format!("rename clip: {e}"))
}

fn refuse_existing(target: &Path) -> Result<(), String> {
    if target.exists() {
        return Err(format!("Output file already exists: {}", target.display()));
    }
    Ok(())
}

/// Returns only when the bytes are on the disk itself, so a power cut cannot take them.
fn flush_to_disk(w: BufWriter<File>) -> io::Result<()> {
    w.into_inner().map_err(|e| e.into_error())?.sync_all()
}

/// A file that disappears again unless it is renamed, also when the code in between panics.
struct TempFile {
    path: PathBuf,
    renamed: bool,
}

impl TempFile {
    fn beside(target: &Path, ending: &str) -> Self {
        TempFile { path: target.with_extension(ending), renamed: false }
    }

    fn rename_to(mut self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)?;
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
