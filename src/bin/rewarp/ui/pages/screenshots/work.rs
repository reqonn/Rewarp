//! What takes time: reading, copying and moving screenshots, on a thread of its
//! own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::ColorImage;
use rewarp::picture_file;
use rewarp::screenshot::trash;
use rewarp::win_ffi::{copy_files_to_clipboard, copy_picture_to_clipboard};

use super::{names, Shot, LARGE};

/// What the thread of the page is told to do. It ends with the page.
pub(super) enum Job {
    List(PathBuf),
    Large(PathBuf),
    /// One as a picture, more of them as files.
    Copy(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Those in the Trash of this folder, and the number of this look.
    Deleted(PathBuf, u64),
    /// And what to say when it worked.
    Restore(Vec<PathBuf>, &'static str),
    Forever(Vec<PathBuf>),
    Name(PathBuf, String, String),
    Favorite(PathBuf, bool),
}

pub(super) enum Done {
    List(Vec<Shot>),
    Deleted(Vec<Shot>, u64),
    Large(PathBuf, Option<ColorImage>),
    /// From here to there.
    Moved(PathBuf, PathBuf),
    Say(&'static str),
    Nothing,
}

pub(super) struct Work {
    jobs: Sender<Job>,
    pub(super) done: Receiver<Done>,
}

impl Work {
    pub(super) fn start(ctx: &egui::Context) -> Self {
        let (jobs, todo) = channel();
        let (tell, done) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(job) = todo.recv() {
                if tell.send(run(job)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { jobs, done }
    }

    #[cfg(test)]
    pub(super) fn for_tests(jobs: Sender<Job>, done: Receiver<Done>) -> Self {
        Self { jobs, done }
    }

    pub(super) fn ask(&self, job: Job) {
        // Only fails when the thread is gone, and then the page is too.
        let _ = self.jobs.send(job);
    }
}

fn run(job: Job) -> Done {
    match job {
        Job::List(folder) => {
            rewarp::screenshot::small::tidy();
            Done::List(shots_in(&folder))
        }
        Job::Large(path) => {
            let large = read(&path, LARGE);
            Done::Large(path, large)
        }
        Job::Copy(paths) => {
            let copied = if let [path] = &paths[..] { copy(path) } else { copy_files_to_clipboard(&paths) };
            Done::Say(match (copied, paths.len()) {
                (true, 1) => "Copied",
                (true, _) => "Screenshots copied. Paste them anywhere with Ctrl+V",
                (false, 1) => "Couldn't copy the screenshot",
                (false, _) => "Couldn't copy the screenshots",
            })
        }
        Job::Favorite(path, on) => {
            match names::set_favorite(&path, on) {
                Ok(()) => Done::Nothing,
                Err(e) => problem("Couldn't save the favorite", e),
            }
        }
        Job::Name(path, name, game) => match names::rename(&path, &name, &game) {
            Ok(new) => Done::Moved(path, new),
            Err(e) => problem("Couldn't rename the screenshot", e),
        },
        Job::Delete(paths) => {
            match paths.iter().filter_map(|p| trash::discard(p).err()).last() {
                None => Done::Say("Moved to the Trash"),
                Some(e) => problem("Couldn't delete the screenshot", e),
            }
        }
        Job::Deleted(folder, look) => {
            let mut when: HashMap<_, _> = trash::waiting(&folder).into_iter().collect();
            let mut list = shots_in(&trash::folder(&folder));
            list.sort_by_cached_key(|s| std::cmp::Reverse(when.remove(&s.path)));
            Done::Deleted(list, look)
        }
        Job::Restore(paths, says) => match (paths.iter().filter_map(|p| trash::restore(p).err()).last(), paths.len()) {
            (None, _) => Done::Say(says),
            (Some(e), 1) => problem("Couldn't restore the screenshot", e),
            (Some(e), _) => problem("Couldn't restore some screenshots", e),
        },
        Job::Forever(paths) => {
            let gone = paths.iter().filter(|p| trash::delete(p)).count();
            if gone == paths.len() { Done::Nothing } else { Done::Say("Couldn't delete the screenshot") }
        }
    }
}

/// Says it in the window; the reason is in the log.
fn problem(what: &'static str, why: impl std::fmt::Display) -> Done {
    rewarp::log::warn("screenshots", &format!("{what}: {why}"));
    Done::Say(what)
}

/// Newest first.
pub(super) fn shots_in(folder: &Path) -> Vec<Shot> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let known = names::Notes::load().unwrap_or_default();
    let shot = |path: PathBuf, meta: std::fs::Metadata| {
        let (name, game) = names::read(&path, &known);
        let size = picture_file::size(&path).unwrap_or_default();
        let favorite = known.is_favorite(&path);
        Some(Shot { favorite, made: meta.modified().ok()?, bytes: meta.len(), size, name, game, path })
    };
    let mut list: Vec<Shot> = files
        .filter(|f| rewarp::editor::media::is_picture(&f.path()))
        .filter_map(|f| shot(f.path(), f.metadata().ok()?))
        .collect();
    list.sort_by(|a, b| (b.made, &b.path).cmp(&(a.made, &a.path)));
    list
}

fn read(path: &Path, most: u32) -> Option<ColorImage> {
    let mut picture = picture_file::open(path).ok()?;
    if picture.width() > most || picture.height() > most {
        picture = picture.thumbnail(most, most);
    }
    let rgba = picture.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

fn copy(path: &Path) -> bool {
    let Ok(picture) = picture_file::open(path) else { return false };
    let mut picture = picture.into_rgba8();
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let png = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { std::fs::read(path).unwrap_or_default() } else { Vec::new() };
    copy_picture_to_clipboard(picture.width(), picture.height(), picture.as_raw(), &png)
}
