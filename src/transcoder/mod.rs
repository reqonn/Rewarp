//! Makes small copies of clips that fit under an upload limit.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::Arc;
use std::time::SystemTime;

mod demand;
mod plan;
mod run;
pub(crate) mod sound;
pub(crate) mod source;

pub use plan::preview_compress;
pub(crate) use run::Force;

const EXPORTS_KEPT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressCodec {
    /// What plays everywhere: H.264. Discord on a PC and browsers play HEVC
    /// only where the graphics card and Windows can, and many phones no AV1.
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressOptions {
    /// Limit in MB of 1 048 576 bytes. The result is always below it.
    pub max_mb: u32,
    /// Short side of the picture; 0 is automatic. Never larger than the clip.
    pub height: u32,
    /// 0 is automatic. Never above the clip's.
    pub fps: u32,
    pub codec: CompressCodec,
}

#[derive(Debug, Clone, Copy)]
pub struct CompressSource {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Length after trimming.
    pub secs: f32,
    /// Size of the whole file.
    pub bytes: u64,
    /// Length of the whole file.
    pub full_secs: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct CompressPreview {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub mb: f64,
    /// 0 is poor, 1 is like the original.
    pub quality: f32,
    /// False for a clip that is too long for the limit.
    pub fits: bool,
}

/// Where the small copy goes. Also makes the folder and clears old copies.
/// The folder is outside the clips folder, so the storage limit does not count it.
pub fn compress_path(title: &str, clip_id: i64, o: CompressOptions) -> PathBuf {
    let folder = crate::config::AppConfig::app_data_dir().join("exports");
    let _ = std::fs::create_dir_all(&folder);
    keep_newest(&folder, EXPORTS_KEPT);
    folder.join(file_name(&crate::library::sanitize_filename(title), clip_id, o))
}

/// The clip's number keeps clips with the same title apart.
fn file_name(title: &str, clip_id: i64, o: CompressOptions) -> String {
    let title = if title.is_empty() { "clip" } else { title };
    let mut name = format!("{title}_{clip_id}_{}mb", o.max_mb);
    if o.height > 0 {
        name.push_str(&format!("_{}p", o.height));
    }
    if o.fps > 0 {
        name.push_str(&format!("_{}fps", o.fps));
    }
    name.push_str(match o.codec {
        CompressCodec::Auto => "",
        CompressCodec::H264 => "_h264",
        CompressCodec::Hevc => "_hevc",
        CompressCodec::Av1 => "_av1",
    });
    name.push_str(".mp4");
    name
}

/// Deletes all but the `keep` newest `.mp4` files. Files in use simply stay.
fn keep_newest(folder: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let meta = entry.metadata().ok()?;
            let mp4 = path.extension()?.eq_ignore_ascii_case("mp4");
            (mp4 && meta.is_file()).then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), path))
        })
        .collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in files.iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

/// Writes a copy of `src` below the size limit and returns its path and size.
/// Blocks until done. `progress` goes from 0 to 100, `trim` is in seconds of the
/// source, `stem_gains` are track numbers with their volumes.
#[allow(clippy::too_many_arguments)]
pub fn compress(
    src: &Path,
    out: &Path,
    o: CompressOptions,
    trim: Option<(f32, f32)>,
    dur_hint: f32,
    progress: &Arc<AtomicU32>,
    cancel: &AtomicBool,
    stem_gains: Option<&[(usize, f32)]>,
) -> Result<(PathBuf, u64), String> {
    compress_with(src, out, o, trim, dur_hint, progress, cancel, stem_gains, Force::default())
}

/// `compress` with some choices fixed, for the developer checks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compress_with(
    src: &Path,
    out: &Path,
    o: CompressOptions,
    trim: Option<(f32, f32)>,
    dur_hint: f32,
    progress: &Arc<AtomicU32>,
    cancel: &AtomicBool,
    stem_gains: Option<&[(usize, f32)]>,
    force: Force,
) -> Result<(PathBuf, u64), String> {
    run::Job { src, out, options: o, trim, secs_hint: dur_hint, progress, cancel, stem_gains, force }
        .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn names_leave_out_automatic_parts() {
        let auto = CompressOptions { max_mb: 10, height: 0, fps: 0, codec: CompressCodec::Auto };
        assert_eq!(file_name("Ace", 1, auto), "Ace_1_10mb.mp4");
        assert_eq!(file_name("", 42, auto), "clip_42_10mb.mp4");
        let full = CompressOptions { height: 720, fps: 60, codec: CompressCodec::H264, ..auto };
        assert_eq!(file_name("Ace", 1, full), "Ace_1_10mb_720p_60fps_h264.mp4");
    }

    #[test]
    fn only_the_newest_videos_stay() {
        let folder = std::env::temp_dir().join(format!("rewarp-exports-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let start = SystemTime::now() - Duration::from_secs(1_000);
        for i in 0..11u64 {
            let file = std::fs::File::create(folder.join(format!("{i}.mp4"))).unwrap();
            file.set_modified(start + Duration::from_secs(i)).unwrap();
        }
        std::fs::write(folder.join("notes.txt"), "x").unwrap();
        keep_newest(&folder, EXPORTS_KEPT);
        let left: Vec<bool> =
            (0..11).map(|i| folder.join(format!("{i}.mp4")).exists()).collect();
        let other_kept = folder.join("notes.txt").exists();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(left.iter().filter(|&&there| there).count(), 8);
        assert!(!left[0] && !left[2] && left[3] && left[10] && other_kept);
        keep_newest(&folder, EXPORTS_KEPT);
    }
}
