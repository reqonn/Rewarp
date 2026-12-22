//! Pictures and loudness along the timeline, made once per file in the
//! background.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use rewarp::editor::{look, Look, Media};
use rewarp::player::Filmstrip;

struct Strip {
    film: Filmstrip,
    pics: Vec<Option<TextureHandle>>,
}

struct Wave {
    rx: Option<Receiver<Vec<u8>>>,
    peaks: Arc<Vec<u8>>,
    /// Ends the work when the editor closes.
    _alive: Alive,
}

struct Alive(Arc<AtomicBool>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Names of a file's separate sound tracks, once they are known.
struct Names {
    rx: Option<Receiver<Vec<String>>>,
    list: Arc<Vec<String>>,
}

/// A picture file: as it is, and as it is shown in its colours.
struct Still {
    rx: Option<Receiver<ColorImage>>,
    raw: Option<Arc<ColorImage>>,
    plain: Option<TextureHandle>,
    changed: Option<(Look, TextureHandle)>,
}

#[derive(Default)]
pub(super) struct Strips {
    stills: HashMap<String, Still>,
    films: HashMap<String, Strip>,
    waves: HashMap<(String, Option<usize>), Wave>,
    names: HashMap<String, Names>,
}

impl Strips {
    /// The file has another picture in it now.
    pub(super) fn forget_still(&mut self, path: &str) {
        self.stills.remove(path);
    }

    fn still(&mut self, ctx: &Context, path: &str) -> &mut Still {
        let s = self.stills.entry(path.to_owned()).or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let (path, ctx) = (path.to_owned(), ctx.clone());
            std::thread::spawn(move || {
                let img = image::ImageReader::open(&path).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok());
                if let Some(img) = img {
                    let img = if img.width().max(img.height()) > 1920 { img.thumbnail(1920, 1920) } else { img };
                    let img = img.to_rgba8();
                    let size = [img.width() as usize, img.height() as usize];
                    let _ = tx.send(ColorImage::from_rgba_unmultiplied(size, img.as_raw()));
                    ctx.request_repaint();
                }
            });
            Still { rx: Some(rx), raw: None, plain: None, changed: None }
        });
        if let Some(img) = s.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            let img = Arc::new(img);
            s.plain = Some(ctx.load_texture("editor_still", egui::ImageData::Color(img.clone()), TextureOptions::LINEAR));
            (s.raw, s.rx) = (Some(img), None);
        }
        s
    }

    /// A picture file in the given colours, and its dots for the background.
    pub(super) fn still_in(&mut self, ctx: &Context, path: &str, l: &Look) -> Option<(TextureHandle, Arc<ColorImage>)> {
        let s = self.still(ctx, path);
        let raw = s.raw.clone()?;
        if l.is_plain() {
            return s.plain.clone().map(|t| (t, raw));
        }
        if s.changed.as_ref().is_none_or(|c| c.0 != *l) {
            let mut img = (*raw).clone();
            look::on_rgb(&mut img.pixels, l);
            match &mut s.changed {
                Some((old, t)) => {
                    t.set(img, TextureOptions::LINEAR);
                    *old = *l;
                }
                None => s.changed = Some((*l, ctx.load_texture("editor_still", img, TextureOptions::LINEAR))),
            }
        }
        s.changed.as_ref().map(|c| (c.1.clone(), raw))
    }

    /// The picture nearest to a time of a video.
    pub(super) fn picture(&mut self, ctx: &Context, m: &Media, secs: f64) -> Option<&TextureHandle> {
        if m.still {
            return self.still(ctx, &m.path).plain.as_ref();
        }
        let s = self.films.entry(m.path.clone()).or_insert_with(|| {
            let count = (m.secs * 1.2).round().clamp(12.0, 90.0) as usize;
            Strip {
                film: Filmstrip::open(Path::new(&m.path), m.secs as f32, count, 200, ctx.clone()),
                pics: vec![None; count],
            }
        });
        while let Some((i, img)) = s.film.take() {
            if let Some(slot) = s.pics.get_mut(i) {
                *slot = Some(ctx.load_texture("editor_strip", img, TextureOptions::LINEAR));
            }
        }
        let n = s.pics.len();
        let at = ((secs / m.secs.max(0.01)) * n as f64).clamp(0.0, n as f64 - 1.0) as usize;
        // Not there yet: the closest one that is.
        (0..n).find_map(|d| at.checked_sub(d).and_then(|i| s.pics[i].as_ref()).or_else(|| s.pics.get(at + d)?.as_ref()))
    }

    /// The separate sound tracks of a file; empty when it has only one.
    pub(super) fn tracks(&mut self, ctx: &Context, path: &str) -> Arc<Vec<String>> {
        let n = self.names.entry(path.to_owned()).or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let (path, ctx) = (path.to_owned(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(super::separate_tracks(Path::new(&path)));
                ctx.request_repaint();
            });
            Names { rx: Some(rx), list: Arc::default() }
        });
        if let Some(list) = n.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            n.list = Arc::new(if list.len() > 1 { list } else { Vec::new() });
            n.rx = None;
        }
        n.list.clone()
    }

    /// The same, as far as they are known.
    pub(super) fn known_tracks(&self, path: &str) -> Arc<Vec<String>> {
        self.names.get(path).map(|n| n.list.clone()).unwrap_or_default()
    }

    /// Loudness values of a file or one of its separate sound tracks, 50 per
    /// second; empty until known.
    pub(super) fn wave(&mut self, ctx: &Context, path: &str, track: Option<usize>) -> Arc<Vec<u8>> {
        let w = self.waves.entry((path.to_owned(), track)).or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let alive = Arc::new(AtomicBool::new(true));
            let (path, go, ctx) = (path.to_owned(), alive.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(rewarp::editor::media::loudness(Path::new(&path), track, || go.load(Ordering::Acquire)));
                ctx.request_repaint();
            });
            Wave { rx: Some(rx), peaks: Arc::default(), _alive: Alive(alive) }
        });
        if let Some(p) = w.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            w.peaks = Arc::new(p);
            w.rx = None;
        }
        w.peaks.clone()
    }
}
