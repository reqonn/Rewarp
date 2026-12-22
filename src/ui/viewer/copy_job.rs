//! Writes the edited clip to a temporary file and puts that on the clipboard.
//! The clip itself is only read, never replaced.

use rewarp::remuxer::{edit_mp4_lossless, ClipEditSpec};
use std::ffi::OsStr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

const PREFIX: &str = "rewarp_copy_";
/// Not finished yet; a crash may leave one behind.
const PART: &str = ".part.mp4";

pub(super) struct CopyJob {
    pub clip_id: i64,
    pub src: PathBuf,
    pub dir: PathBuf,
    pub unix_secs: i64,
    pub range: (f32, f32),
    pub muted: Vec<usize>,
    pub volumes: Vec<(usize, f32)>,
}

impl CopyJob {
    /// Runs in the background. Whatever happens, one result arrives.
    pub(super) fn start(self, done: impl FnOnce() + Send + 'static) -> Receiver<Result<(), String>> {
        let (tx, rx) = channel();
        let failed = tx.clone();
        let work = move || {
            let write = |src: &Path, dst: &Path, spec: &ClipEditSpec| edit_mp4_lossless(src, dst, spec).map(drop);
            let _ = tx.send(self.run(write, rewarp::win_ffi::copy_file_to_clipboard));
            done();
        };
        if let Err(e) = std::thread::Builder::new().name("copy edited clip".into()).spawn(work) {
            let _ = failed.send(Err(e.to_string()));
        }
        rx
    }

    pub(super) fn run(
        &self,
        write: impl FnOnce(&Path, &Path, &ClipEditSpec) -> Result<(), String>,
        to_clipboard: impl FnOnce(&str) -> bool,
    ) -> Result<(), String> {
        self.remove_old();
        let file = self.free_name();
        let part = file.with_extension(&PART[1..]);
        let spec = ClipEditSpec {
            start_secs: self.range.0,
            end_secs: self.range.1,
            cut_ranges: &[],
            muted_audio_tracks: &self.muted,
            audio_mute_ranges: &[],
            track_volumes: &self.volumes,
            cancel: None,
        };
        // A panic becomes a message too, instead of a button that stays grey.
        let written = catch_unwind(AssertUnwindSafe(|| write(&self.src, &part, &spec)))
            .unwrap_or_else(|_| Err("the clip could not be written".to_owned()))
            .and_then(|()| std::fs::rename(&part, &file).map_err(|e| e.to_string()));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        if !to_clipboard(&file.to_string_lossy()) {
            let _ = std::fs::remove_file(&file);
            return Err("the clipboard is in use".to_owned());
        }
        Ok(())
    }

    fn free_name(&self) -> PathBuf {
        (self.unix_secs..)
            .map(|secs| self.dir.join(format!("{PREFIX}{}_{secs}.mp4", self.clip_id)))
            .find(|p| !p.exists())
            .expect("a free second")
    }

    /// Removes the files of earlier copies, but not the newest: it may still be
    /// on the clipboard.
    fn remove_old(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        let mut finished = Vec::new();
        for path in entries.flatten().map(|e| e.path()).filter(|p| *p != self.src) {
            let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
            if !name.starts_with(PREFIX) || !name.ends_with(".mp4") {
                continue;
            }
            if name.ends_with(PART) {
                let _ = std::fs::remove_file(&path);
            } else {
                let written = path.metadata().and_then(|m| m.modified()).ok();
                finished.push((written, path));
            }
        }
        finished.sort();
        finished.pop();
        for (_, path) in finished {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};

    fn job(name: &str) -> CopyJob {
        let dir = std::env::temp_dir().join(format!("rewarp_viewer_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("clip.mp4");
        fs::write(&src, "original").unwrap();
        CopyJob { clip_id: 7, src, dir, unix_secs: 100, range: (1.0, 2.0), muted: vec![1], volumes: vec![(1, 0.0)] }
    }

    fn files(job: &CopyJob) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(&job.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    fn finish(job: CopyJob) {
        assert_eq!(fs::read_to_string(&job.src).unwrap(), "original");
        fs::remove_dir_all(&job.dir).unwrap();
    }

    #[test]
    fn the_edited_file_goes_on_the_clipboard() {
        let job = job("ok");
        let mut copied = String::new();
        let result = job.run(
            |src, dst, spec| {
                assert_eq!((src, spec.start_secs, spec.end_secs), (job.src.as_path(), 1.0, 2.0));
                assert_eq!(spec.muted_audio_tracks, [1]);
                fs::write(dst, "edited").map_err(|e| e.to_string())
            },
            |path| {
                copied = path.to_owned();
                true
            },
        );
        assert_eq!(result, Ok(()));
        assert!(copied.ends_with("rewarp_copy_7_100.mp4"), "{copied}");
        assert_eq!(fs::read_to_string(&copied).unwrap(), "edited");
        finish(job);
    }

    #[test]
    fn failures_leave_nothing_behind_and_never_copy_the_original() {
        let job = job("fail");
        let half = |dst: &Path| fs::write(dst, "half").unwrap();
        let result = job.run(
            |_, dst, _| {
                half(dst);
                Err("disk full".into())
            },
            |_| panic!("nothing to copy"),
        );
        assert_eq!(result, Err("disk full".into()));
        let result = job.run(
            |_, dst, _| {
                half(dst);
                // Like a panic, without the noise in the test output.
                std::panic::resume_unwind(Box::new("crash"))
            },
            |_| panic!("nothing to copy"),
        );
        assert!(result.is_err());
        let result = job.run(
            |_, dst, _| {
                half(dst);
                Ok(())
            },
            |_| false,
        );
        assert_eq!(result, Err("the clipboard is in use".into()));
        assert_eq!(files(&job), ["clip.mp4"]);
        finish(job);
    }

    #[test]
    fn old_copies_go_except_the_newest() {
        let job = job("old");
        for (name, age) in [("1_10.mp4", 30), ("2_20.mp4", 10), ("3_30.mp4", 20), ("4_40.part.mp4", 1)] {
            let file = fs::File::create(job.dir.join(format!("rewarp_copy_{name}"))).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }
        job.remove_old();
        assert_eq!(files(&job), ["clip.mp4", "rewarp_copy_2_20.mp4"]);
        finish(job);
    }
}
