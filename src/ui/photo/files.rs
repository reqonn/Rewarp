//! Reading, writing and copying, away from the window's thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use image::RgbaImage;
use rewarp::photo::{self, Photo};
use rewarp::win_ffi::{copy_picture_to_clipboard, copy_text_to_clipboard, move_to_recycle_bin};

pub(super) enum Done {
    Read(Option<RgbaImage>),
    /// Where it is now.
    Saved(Option<PathBuf>),
    Copied(bool),
    /// `None`: there are none.
    Words(Option<bool>),
}

pub(super) struct Files {
    ctx: egui::Context,
    tell: Sender<Done>,
    told: Receiver<Done>,
}

impl Files {
    pub(super) fn new(ctx: &egui::Context) -> Self {
        let (tell, told) = channel();
        Self { ctx: ctx.clone(), tell, told }
    }

    pub(super) fn reading(ctx: &egui::Context, path: PathBuf) -> Self {
        let files = Self::new(ctx);
        files.run(move || Done::Read(image::open(&path).ok().map(image::DynamicImage::into_rgba8)));
        files
    }

    fn run(&self, job: impl FnOnce() -> Done + Send + 'static) {
        let (tell, ctx) = (self.tell.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            // The editor may be closed already.
            let _ = tell.send(job());
            ctx.request_repaint();
        });
    }

    pub(super) fn finished(&self) -> Vec<Done> {
        self.told.try_iter().collect()
    }

    pub(super) fn save(&self, photo: Photo, base: Arc<RgbaImage>, path: PathBuf, as_copy: bool) {
        self.run(move || {
            let saved = write(&photo::finish(&photo, &base), &path, as_copy);
            if let Err(e) = &saved {
                rewarp::log::warn("screenshot", &format!("not saved: {e}"));
            }
            Done::Saved(saved.ok())
        });
    }

    /// Puts the words in the picture on the clipboard.
    pub(super) fn copy_words(&self, photo: Photo, base: Arc<RgbaImage>) {
        self.run(move || {
            let mut picture = photo::finish(&photo, &base);
            picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
            let frame = rewarp::screenshot::RawFrame { width: picture.width(), height: picture.height(), bgra: picture.into_raw() };
            Done::Words(rewarp::screen_text::words_in(&frame).map(|words| copy_text_to_clipboard(&words)))
        });
    }

    pub(super) fn copy(&self, photo: Photo, base: Arc<RgbaImage>) {
        self.run(move || {
            let mut picture = photo::finish(&photo, &base);
            let mut png = std::io::Cursor::new(Vec::new());
            let _ = picture.write_to(&mut png, image::ImageFormat::Png);
            picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
            Done::Copied(copy_picture_to_clipboard(picture.width(), picture.height(), picture.as_raw(), png.get_ref()))
        });
    }
}

/// Writes a new file first. The old one goes to the recycle bin, so nothing is
/// lost for good.
pub(super) fn write(picture: &RgbaImage, path: &Path, as_copy: bool) -> Result<PathBuf, String> {
    let words = |e: &dyn std::fmt::Display| e.to_string();
    let to = if as_copy { free_name(path) } else { path.with_extension("png") };
    let unfinished = path.with_extension("tmp");
    let written = picture.save_with_format(&unfinished, image::ImageFormat::Png).map_err(|e| words(&e));
    let made = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let placed = written.and_then(|()| {
        // The day it was taken stays.
        if let Some(made) = made.filter(|_| !as_copy) {
            let _ = std::fs::File::options().write(true).open(&unfinished).and_then(|f| f.set_modified(made));
        }
        if !as_copy && path.exists() {
            move_to_recycle_bin(path)?;
        }
        std::fs::rename(&unfinished, &to).map_err(|e| words(&e))
    });
    if placed.is_err() {
        let _ = std::fs::remove_file(&unfinished);
    }
    placed.map(|()| to)
}

fn free_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = |n: u32| path.with_file_name(if n == 1 { format!("{stem} (edited).png") } else { format!("{stem} (edited {n}).png") });
    (1..1000).map(name).find(|p| !p.exists()).unwrap_or_else(|| name(1))
}
