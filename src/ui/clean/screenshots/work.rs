//! What takes time: reading, copying and moving screenshots, on a thread of its
//! own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::ColorImage;
use rewarp::shot_trash;
use rewarp::win_ffi::copy_picture_to_clipboard;

use super::{names, Shot, LARGE};

/// What the thread of the page is told to do. It ends with the page.
pub(super) enum Job {
    List(PathBuf),
    Small(PathBuf),
    Large(PathBuf),
    Copy(PathBuf),
    Delete(Vec<PathBuf>),
    /// Those in the Trash of this folder.
    Deleted(PathBuf),
    Restore(PathBuf),
    Forever(Vec<PathBuf>),
    Name(PathBuf, String, String),
    Favorite(PathBuf, bool),
}

pub(super) enum Done {
    List(Vec<Shot>),
    Deleted(Vec<Shot>),
    Small(PathBuf, Option<ColorImage>),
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

    pub(super) fn ask(&self, job: Job) {
        // Only fails when the thread is gone, and then the page is too.
        let _ = self.jobs.send(job);
    }
}

fn run(job: Job) -> Done {
    match job {
        Job::List(folder) => {
            rewarp::shot_small::tidy();
            Done::List(shots_in(&folder))
        }
        Job::Small(path) => {
            let small = rewarp::shot_small::of(&path).map(|p| pixels(&p));
            Done::Small(path, small)
        }
        Job::Large(path) => {
            let large = read(&path, LARGE);
            Done::Large(path, large)
        }
        Job::Copy(path) => Done::Say(if copy(&path) { "Copied" } else { "Couldn't copy the screenshot" }),
        Job::Favorite(path, on) => {
            match names::set_favorite(&path, on) {
                Ok(()) => Done::Nothing,
                Err(_) => Done::Say("Couldn't save the favorite"),
            }
        }
        Job::Name(path, name, game) => match names::rename(&path, &name, &game) {
            Ok(new) => Done::Moved(path, new),
            Err(_) => Done::Say("Couldn't rename the screenshot"),
        },
        Job::Delete(paths) => {
            let gone = paths.iter().filter(|p| shot_trash::discard(p).is_ok()).count();
            Done::Say(if gone == paths.len() { "Moved to the Trash" } else { "Couldn't delete the screenshot" })
        }
        Job::Deleted(folder) => {
            let mut when: HashMap<_, _> = shot_trash::waiting(&folder).into_iter().collect();
            let mut list = shots_in(&shot_trash::folder(&folder));
            list.sort_by_cached_key(|s| std::cmp::Reverse(when.remove(&s.path)));
            Done::Deleted(list)
        }
        Job::Restore(path) => Done::Say(match shot_trash::restore(&path) {
            Ok(_) => "Screenshot restored",
            Err(_) => "Couldn't restore the screenshot",
        }),
        Job::Forever(paths) => {
            let gone = paths.iter().filter(|p| shot_trash::delete(p)).count();
            if gone == paths.len() { Done::Nothing } else { Done::Say("Couldn't delete the screenshot") }
        }
    }
}

/// Newest first.
pub(super) fn shots_in(folder: &Path) -> Vec<Shot> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let known = names::Notes::load().unwrap_or_default();
    let shot = |path: PathBuf, meta: std::fs::Metadata| {
        let (name, game) = names::read(&path, &known);
        let size = image::image_dimensions(&path).unwrap_or_default();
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
    let mut picture = image::open(path).ok()?;
    if picture.width() > most || picture.height() > most {
        picture = picture.thumbnail(most, most);
    }
    Some(pixels(&picture.into_rgba8()))
}

fn pixels(rgba: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

fn copy(path: &Path) -> bool {
    let Ok(picture) = image::open(path) else { return false };
    let mut picture = picture.into_rgba8();
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let png = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { std::fs::read(path).unwrap_or_default() } else { Vec::new() };
    copy_picture_to_clipboard(picture.width(), picture.height(), picture.as_raw(), &png)
}
