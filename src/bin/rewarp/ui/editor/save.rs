//! Saving an edit, in the background and without any questions. The finished
//! file becomes a new clip; the original stays.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::Id;
use rewarp::editor::render::{render as render_video, Options, Rendered, CANCELLED};
use rewarp::editor::Project;
use rewarp::ipc::Request;
use rewarp::config::{LibrarySettings, VideoCodec};
use rewarp::library::{is_inside, ClipRecord, Layout};
use rewarp::ui_kit::{ConfirmDialog, DialogOutcome};

use super::Editor;
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// Looks like the original next to it, without getting several times as big.
const QUALITY: u8 = 22;

/// An edit being made into a file.
pub(crate) struct SaveJob {
    pub(crate) progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<Rendered, String>>,
    out: PathBuf,
}

impl SaveJob {
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        // The other end stays open, or the job would count as ended.
        let (tx, rx) = mpsc::channel();
        std::mem::forget(tx);
        Self { progress: Arc::default(), cancel: Arc::default(), rx, out: PathBuf::new() }
    }

    pub(crate) fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for SaveJob {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Looks whether the running job is done and adds its clip to the library.
pub(super) fn poll(state: &mut RewarpUiState, now: f64) {
    let Some(job) = &state.editor_save else { return };
    let done = match job.rx.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(_) => {
            rewarp::log::warn("editor", "saving stopped unexpectedly");
            Err("it stopped unexpectedly".to_owned())
        }
    };
    let Some(job) = state.editor_save.take() else { return };
    match done {
        Ok(made) if made.blur_is_missing => state.banner = Some((NO_BLUR.to_owned(), now + 4.0)),
        Ok(_) => state.banner = Some(("Your edit is in the library".to_owned(), now)),
        Err(e) if e == NOT_ADDED => {
            let name = job.out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            state.banner = Some((format!("{} {name}", tr_ui(NOT_ADDED)), now + 4.0));
        }
        Err(e) if e == CANCELLED => state.banner = Some(("Stopped".to_owned(), now)),
        // Logged where it went wrong, without the name of the clip that can be in it.
        Err(e) => state.banner = Some((format!("Could not save the edit: {e}"), now)),
    }
}

const NO_BLUR: &str = "Saved without smoothness. Your graphics card can't make it.";

/// Closing the window would end a running save. Keeps it open and asks.
pub(in crate::ui) fn hold_close(ctx: &egui::Context, state: &RewarpUiState) -> bool {
    if state.editor_save.is_none() {
        return false;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
    ctx.data_mut(|d| d.insert_temp(Id::new(ASK), true));
    true
}

const ASK: &str = "editor_close_while_saving";

/// The question about closing while an edit is saved is on the screen.
pub(in crate::ui) fn asks_to_close(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(Id::new(ASK))).unwrap_or(false)
}

pub(in crate::ui) fn render_close_question(ctx: &egui::Context, state: &mut RewarpUiState) {
    let ask = Id::new(ASK);
    if !asks_to_close(ctx) {
        return;
    }
    let outcome = ConfirmDialog::new(ask, tr_ui("Close without saving your edit?"), tr_ui("It is still being saved. Wait a moment, or stop it and close. The edit itself is kept."))
        .confirm(tr_ui("Stop and close"))
        .cancel(tr_ui("Keep saving"))
        .destructive()
        .show(ctx);
    // Finished while the question was up: nothing left to ask.
    let done = state.editor_save.is_none();
    if outcome == DialogOutcome::Confirmed {
        state.editor_save = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    if done || outcome != DialogOutcome::Open {
        ctx.data_mut(|d| d.remove::<bool>(ask));
        state.frame.may_close &= !done && outcome == DialogOutcome::Confirmed;
    }
}

/// Removes what a save left behind when the app was ended in the middle.
fn clean_up(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.contains("_edit_") && name.ends_with(".mp4.part") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The video is done but could not be registered; the next look through the
/// clips folder finds it.
const NOT_ADDED: &str = "Saved, but not in the library yet:";

/// Tells the recorder about the finished file. It may be restarting: tries for
/// a while.
fn add_to_library(req: &Request) -> Result<(), String> {
    for _ in 0..15 {
        match rewarp::ipc::send_request(req) {
            Ok(r) if r.ok => return Ok(()),
            Ok(r) => {
                rewarp::log::warn("editor", &format!("not added to the library: {}", r.message.unwrap_or_default()));
                break;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_secs(2)),
        }
    }
    Err(NOT_ADDED.to_owned())
}

/// A free name next to the original. What was made of pictures goes to the clips
/// without a game.
fn out_path(source: &Path, clips_folder: &Path, layout: Layout) -> PathBuf {
    let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".to_owned());
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = format!("{stem}_edit_{secs}.mp4");
    if rewarp::editor::media::is_picture(source) {
        return layout.dir(clips_folder, None, "Desktop").join(name);
    }
    source.with_file_name(name)
}

/// The clips an edit is made of. Of a sound that was taken off its video, and of
/// a video that came from the PC, only the file is known.
fn used(project: &Project, clips: &[ClipRecord]) -> Vec<i64> {
    let videos = project.media.iter().filter(|media| media.clip.is_none()).map(|media| &media.path);
    let files: Vec<_> = project.music.iter().map(|sound| &sound.path).chain(videos).collect();
    // The same file can be written in several ways.
    let by_file = |clip: &&ClipRecord| files.iter().any(|file| is_inside(Path::new(&clip.file), Path::new(file)));
    let known = project.media.iter().filter_map(|media| media.clip);
    known.chain(clips.iter().filter(by_file).map(|clip| clip.id)).collect()
}

/// Whether the video is smooth already, so that the player adds nothing to it.
fn is_smooth(project: &Project, clips: &[ClipRecord]) -> bool {
    let was_smooth = |id: i64| clips.iter().any(|clip| clip.id == id && clip.smooth);
    let mut shown = project.media.iter().enumerate().filter(|(i, _)| project.uses(*i));
    project.has_blur() || shown.any(|(_, media)| media.clip.is_some_and(was_smooth))
}

/// The same format as the clip, so it plays wherever that does. Very wide
/// pictures do not fit into H.264.
pub(crate) fn format_like(clip: &ClipRecord, project: &Project) -> Options {
    let (w, h) = project.canvas();
    let codec = match clip.codec.as_str() {
        "H.264" if w.max(h) <= 4096 => VideoCodec::H264,
        "AV1" => VideoCodec::Av1,
        _ => VideoCodec::Hevc,
    };
    Options { codec, quality: QUALITY, ..Options::default() }
}

fn start(ctx: &egui::Context, e: &Editor, library: &LibrarySettings, clips: &[ClipRecord]) -> SaveJob {
    let (progress, cancel) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
    let (tx, rx) = mpsc::channel();
    let out = out_path(Path::new(&e.clip.file), Path::new(&library.folder), library.layout());
    // Empty means: named by its game, shown as "Untitled".
    let title = e.name.trim().to_owned();
    let job = SaveJob { progress: progress.clone(), cancel: cancel.clone(), rx, out: out.clone() };
    let (project, ctx) = (e.h.now().clone(), ctx.clone());
    let (used, smooth, source_id) = (used(&project, clips), is_smooth(&project, clips), e.clip.id);
    let o = format_like(&e.clip, &project);
    std::thread::spawn(move || {
        // Games come first.
        rewarp::win_ffi::lower_thread_priority();
        if let Some(dir) = out.parent() {
            let _ = std::fs::create_dir_all(dir);
            clean_up(dir);
        }
        let made = render_video(&project, &out, o, &progress, &cancel).and_then(|made| {
            let path = out.to_string_lossy().into_owned();
            let smooth = smooth && !made.blur_is_missing;
            add_to_library(&Request::AddEdited { path, source_id, title, used, smooth })?;
            Ok(made)
        });
        let _ = tx.send(made);
        ctx.request_repaint();
    });
    job
}

/// Saves the edit as it is: the format, size and frame rate of the clip, and a
/// quality that looks the same. There is nothing to choose.
pub(super) fn save(ctx: &egui::Context, e: &mut Editor, state: &mut RewarpUiState) {
    if state.editor_save.is_some() || e.h.now().is_empty() {
        return;
    }
    e.preview.pause();
    state.editor_save = Some(start(ctx, e, &state.snapshot.config.library, &state.snapshot.library.clips));
    state.banner = None;
}

#[cfg(test)]
mod tests {
    use rewarp::editor::Media;

    use super::*;
    use crate::ui::viewer::tests::clip;

    #[test]
    fn a_file_counts_as_the_clip_it_belongs_to() {
        let clips = [1, 2, 3, 4].map(|id| ClipRecord { file: format!(r"C:\Clips\{id}.mp4"), ..clip(id) });
        let video = |file: &str| Media::picture(file.into(), "a".into(), 320, 180);
        let mut project = Project::new(Media { clip: Some(1), ..video(r"C:\Clips\1.mp4") });
        project.add_music(r"C:\Clips\3.mp4".into(), "b".into(), 5.0, 0.0);
        project.media.push(video("c:/clips/4.mp4"));
        assert_eq!(used(&project, &clips), [1, 3, 4]);
    }

    #[test]
    fn what_was_made_smooth_once_is_known() {
        let clips = [clip(1), ClipRecord { smooth: true, ..clip(2) }];
        let video = |id: i64| Media { clip: Some(id), still: false, ..Media::picture(format!("{id}.mp4"), "a".into(), 320, 180) };
        let mut project = Project::new(video(1));
        assert!(!is_smooth(&project, &clips));
        let later = project.import(video(2));
        assert!(!is_smooth(&project, &clips), "only imported");
        project.add_media(project.media[later].clone(), 1);
        assert!(is_smooth(&project, &clips), "a smooth clip is in it");
        project = Project::new(Media { blur: 0.5, ..video(1) });
        assert!(is_smooth(&project, &clips), "made smooth in the editor");
    }

    #[test]
    fn videos_of_pictures_do_not_go_among_the_screenshots() {
        let clips = Path::new("D:/Clips");
        let of = |file: &str| out_path(Path::new(file), clips, Layout::ByGame).parent().unwrap().to_owned();
        assert_eq!(of("D:/Clips/Doom/a.mp4"), Path::new("D:/Clips/Doom"));
        assert_eq!(of("D:/Clips/Screenshots/a.png"), Path::new("D:/Clips/Desktop"));
    }
}
