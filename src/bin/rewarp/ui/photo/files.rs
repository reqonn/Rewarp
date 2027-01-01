//! Reading, writing and copying, away from the window's thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use image::RgbaImage;
use rewarp::photo::{self, Photo, Point};
use rewarp::picture_file;

use super::goal::hidden_areas;
use rewarp::screenshot::original;
use rewarp::win_ffi::{copy_picture_to_clipboard, copy_text_to_clipboard, move_to_recycle_bin, picture_on_clipboard, PastedPicture};

/// What the files of drawings begin with.
pub(crate) const DRAWING: &str = "drawing-";

/// The picture that stands for a hidden area on the timeline.
pub(crate) const AREA: &str = "blur.png";

fn squares() -> RgbaImage {
    RgbaImage::from_fn(320, 180, |x, y| {
        let light = 70 + ((x / 20 * 7 + y / 20 * 13) % 9 * 14) as u8;
        image::Rgba([light, light, light, 255])
    })
}

pub(super) enum Done {
    Read(Option<RgbaImage>),
    /// A video at one time, and a drawing from before.
    Video(Option<RgbaImage>, Option<RgbaImage>),
    /// It was edited before, and what it was is still there.
    HasOriginal,
    Original(Option<RgbaImage>),
    /// Where it is now.
    Saved(Option<PathBuf>),
    /// To be laid on the picture, and where. Or what is wrong.
    Piece(Result<RgbaImage, &'static str>, Option<Point>),
    Copied(bool),
    /// All emojis in small.
    Faces(Vec<egui::ColorImage>),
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
        files.draw_faces();
        let original = original::place(&path);
        if original.exists() {
            let _ = files.tell.send(Done::HasOriginal);
        }
        files.run(move || {
            let read = picture_file::open(&path).inspect_err(|e| rewarp::log::warn("screenshot", &format!("cannot be read: {e}")));
            Done::Read(read.ok().map(image::DynamicImage::into_rgba8))
        });
        files
    }

    pub(super) fn looking_at(ctx: &egui::Context, video: rewarp::editor::Project, at: f64, old: Option<(PathBuf, [f32; 4])>) -> Self {
        let files = Self::new(ctx);
        files.draw_faces();
        files.run(move || {
            let below = rewarp::editor::render::frame(&video, at).map_err(|e| rewarp::log::warn("editor", &format!("nothing to draw on: {e}")));
            let old = old.and_then(|(file, [x, y, w, h])| {
                let whole = picture_file::open(&file).ok()?.into_rgba8();
                let at = |v: f32, all: u32| (v * all as f32).round() as u32;
                let (all_w, all_h) = whole.dimensions();
                Some(image::imageops::crop_imm(&whole, at(x, all_w), at(y, all_h), at(w, all_w).max(1), at(h, all_h).max(1)).to_image())
            });
            Done::Video(below.ok(), old)
        });
        files
    }

    /// Only what was drawn.
    pub(super) fn save_drawing(&self, photo: Photo, folder: PathBuf) {
        self.run(move || {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let file = folder.join(format!("{DRAWING}{now}.png"));
            let (rest, areas) = hidden_areas(&photo);
            let mut saved = std::fs::create_dir_all(&folder).is_ok() && photo::drawing(&rest).save(&file).is_ok();
            if !areas.is_empty() {
                saved &= squares().save(folder.join(AREA)).is_ok();
            }
            if !saved {
                rewarp::log::warn("editor", "what was drawn on a video could not be saved");
            }
            Done::Saved(saved.then_some(file))
        });
    }

    /// They are ready before one looks for them.
    pub(super) fn draw_faces(&self) {
        let side = (super::faces::SIDE * self.ctx.pixels_per_point()).round() as u32;
        self.run(move || Done::Faces(super::faces::draw(side)));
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

    pub(super) fn read_original(&self, path: &Path) {
        let original = original::place(path);
        self.run(move || {
            Done::Original(picture_file::open(&original).ok().map(image::DynamicImage::into_rgba8))
        });
    }

    pub(super) fn read_piece(&self, path: PathBuf, at: Option<Point>) {
        self.run(move || Done::Piece(picture_file::open(&path).map(image::DynamicImage::into_rgba8).map_err(|_| "This picture cannot be read"), at));
    }

    pub(super) fn paste(&self, at: Option<Point>) {
        self.run(move || Done::Piece(pasted().ok_or("There is no picture to paste"), at));
    }

    /// Puts the words in the picture on the clipboard.
    pub(super) fn copy_words(&self, photo: Photo, base: Arc<RgbaImage>) {
        self.run(move || {
            let mut picture = photo::finish(&photo, &base);
            picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
            let frame = rewarp::screenshot::RawFrame { width: picture.width(), height: picture.height(), bgra: picture.into_raw() };
            Done::Words(rewarp::read_text::built_in::words_in(&frame).map(|words| copy_text_to_clipboard(&words)))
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

fn pasted() -> Option<RgbaImage> {
    let mut picture = match picture_on_clipboard()? {
        PastedPicture::File(path) => picture_file::open(&path).ok()?.into_rgba8(),
        PastedPicture::Bytes(bytes, false) => picture_file::from_bytes(&bytes).ok()?.into_rgba8(),
        PastedPicture::Bytes(bytes, true) => {
            let bitmap = image::codecs::bmp::BmpDecoder::new_without_file_header(std::io::Cursor::new(bytes)).ok()?;
            image::DynamicImage::from_decoder(bitmap).ok()?.into_rgba8()
        }
    };
    // Many programs leave the opacity at nothing and mean everything.
    if picture.pixels().all(|p| p.0[3] == 0) {
        picture.pixels_mut().for_each(|p| p.0[3] = 255);
    }
    Some(picture)
}

/// Writes a new file first. The original is kept; what was between that and
/// this one goes to the recycle bin.
pub(super) fn write(picture: &RgbaImage, path: &Path, as_copy: bool) -> Result<PathBuf, String> {
    let words = |e: &dyn std::fmt::Display| e.to_string();
    let to = if as_copy { free_name(path) } else { path.with_extension("png") };
    let unfinished = path.with_extension("tmp");
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let written = picture.save_with_format(&unfinished, image::ImageFormat::Png).map_err(|e| words(&e));
    let made = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let placed = written.and_then(|()| {
        // The day it was taken stays.
        if let Some(made) = made.filter(|_| !as_copy) {
            let _ = std::fs::File::options().write(true).open(&unfinished).and_then(|f| f.set_modified(made));
        }
        if !as_copy && path.exists() {
            let kept = original::keep(path, &to).map_err(|e| words(&e))?;
            if !kept || to != path {
                move_to_recycle_bin(path)?;
            }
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
