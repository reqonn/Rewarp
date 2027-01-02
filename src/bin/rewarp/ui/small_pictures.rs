//! Small pictures of screenshots, read when they come into view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};

use crate::newest_first::NewestFirst;

/// Kept besides those one can see, so they are there at once when a page is
/// opened again.
const KEPT: usize = 60;
/// This many may wait to be read. Whoever scrolls on does not need the others.
const WAITING: usize = 200;

/// What to read, and which request it was.
type Job = (PathBuf, u64);
type Read = (Job, Option<ColorImage>);
type Readers = (NewestFirst<Job>, Receiver<Read>);

struct Small {
    /// `None` while it is read, or when it cannot be.
    picture: Option<TextureHandle>,
    seen: u64,
    /// The request that counts. Older ones may still wait, or bring a picture
    /// of the file as it was before.
    request: u64,
}

#[derive(Default)]
pub(crate) struct SmallPictures {
    /// Started with the first one.
    readers: Option<Readers>,
    all: HashMap<PathBuf, Small>,
    frame: u64,
    requests: u64,
}

fn start(ctx: &Context) -> Readers {
    let (tx, done) = channel();
    let ctx = ctx.clone();
    let read = move |job: Job| {
        rewarp::win32::lower_thread_priority();
        let picture = rewarp::screenshot::small::of(&job.0);
        let picture = picture.map(|p| ColorImage::from_rgba_unmultiplied([p.width() as usize, p.height() as usize], p.as_raw()));
        if tx.send((job, picture)).is_ok() {
            ctx.request_repaint();
        }
    };
    (NewestFirst::start(2, WAITING, read), done)
}

impl SmallPictures {
    /// Before the first one of a frame is asked for: takes in what was read,
    /// and lets go of those that were not seen for longest.
    pub(crate) fn begin_frame(&mut self, ctx: &Context) {
        self.tidy();
        self.frame += 1;
        let Some((readers, done)) = &self.readers else { return };
        readers.begin_group();
        for ((path, request), picture) in done.try_iter() {
            if let Some(small) = self.all.get_mut(&path).filter(|s| s.request == request) {
                small.picture = picture.map(|p| ctx.load_texture("screenshot", p, TextureOptions::LINEAR));
            }
        }
    }

    pub(crate) fn get(&mut self, ctx: &Context, path: &Path) -> Option<TextureHandle> {
        if let Some(small) = self.all.get_mut(path) {
            small.seen = self.frame;
            return small.picture.clone();
        }
        self.requests += 1;
        self.all.insert(path.to_owned(), Small { picture: None, seen: self.frame, request: self.requests });
        let (readers, _) = self.readers.get_or_insert_with(|| start(ctx));
        if let Some((passed, request)) = readers.add((path.to_owned(), self.requests)) {
            // Asked for again when it comes back into view.
            if self.all.get(&passed).is_some_and(|s| s.request == request) {
                self.all.remove(&passed);
            }
        }
        None
    }

    /// Only if it is there already.
    pub(crate) fn known(&self, path: &Path) -> Option<TextureHandle> {
        self.all.get(path)?.picture.clone()
    }

    /// The file is another one now, or gone.
    pub(crate) fn forget(&mut self, path: &Path) {
        self.all.remove(path);
    }

    /// The file has another name. One that is still being read is asked for
    /// again under the new one.
    pub(crate) fn moved(&mut self, from: &Path, to: &Path) {
        if let Some(small) = self.all.remove(from).filter(|s| s.picture.is_some()) {
            self.all.insert(to.to_owned(), small);
        }
    }

    pub(crate) fn tidy(&mut self) {
        let mut ages: Vec<u64> = self.all.values().map(|s| s.seen).filter(|seen| *seen != self.frame).collect();
        if ages.len() > KEPT {
            ages.sort_unstable();
            let limit = ages[ages.len() - KEPT];
            self.all.retain(|_, s| s.seen >= limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Sender;

    fn name(n: usize) -> PathBuf {
        PathBuf::from(format!("no such picture {n}.png"))
    }

    /// Nobody reads, so all of them wait. What comes back is sent by the test.
    fn unread() -> (SmallPictures, Sender<Read>) {
        let (tx, done) = channel();
        let readers = Some((NewestFirst::start(0, WAITING, |_| {}), done));
        (SmallPictures { readers, ..Default::default() }, tx)
    }

    #[test]
    fn a_picture_that_comes_back_into_view_is_not_lost() {
        let (ctx, (mut pictures, _tx)) = (Context::default(), unread());
        for n in 0..WAITING {
            pictures.begin_frame(&ctx);
            pictures.get(&ctx, &name(n));
        }
        assert!(!pictures.all.contains_key(&name(0)), "long out of sight");
        // Its old request is the one left out for the new one.
        pictures.get(&ctx, &name(0));
        assert!(pictures.all.contains_key(&name(0)));
        // The last request of one is left out: it has to be asked for again.
        (WAITING..WAITING * 2).for_each(|n| drop(pictures.get(&ctx, &name(n))));
        assert!(!pictures.all.contains_key(&name(0)));
    }

    #[test]
    fn a_picture_of_the_file_as_it_was_is_not_shown() {
        let (ctx, (mut pictures, tx)) = (Context::default(), unread());
        let path = name(1);
        let picture = |width| Some(ColorImage::new([width, 1], egui::Color32::WHITE));
        pictures.get(&ctx, &path);
        pictures.forget(&path);
        pictures.get(&ctx, &path);
        let width = |pictures: &SmallPictures| pictures.known(&path).map(|p| p.size()[0]);
        tx.send(((path.clone(), 1), picture(1))).unwrap();
        pictures.begin_frame(&ctx);
        assert_eq!(width(&pictures), None);
        tx.send(((path.clone(), 2), picture(2))).unwrap();
        pictures.begin_frame(&ctx);
        assert_eq!(width(&pictures), Some(2));
        // It goes along with a new name; one not read yet is asked for again.
        pictures.moved(&path, &name(2));
        assert!(pictures.known(&name(2)).is_some() && pictures.known(&path).is_none());
        pictures.get(&ctx, &path);
        pictures.moved(&path, &name(3));
        assert!(!pictures.all.contains_key(&path) && !pictures.all.contains_key(&name(3)));
    }

    #[test]
    fn pictures_out_of_sight_are_let_go() {
        let (ctx, mut pictures) = (Context::default(), SmallPictures::default());
        for n in 0..WAITING * 2 {
            pictures.begin_frame(&ctx);
            assert!(pictures.get(&ctx, &name(n)).is_none());
        }
        assert!(pictures.all.len() <= KEPT + 2);
        assert!(pictures.all.contains_key(&name(WAITING * 2 - 1)) && !pictures.all.contains_key(&name(0)));
        // All that one can see stay, however many.
        pictures.begin_frame(&ctx);
        (0..KEPT * 2).for_each(|n| drop(pictures.get(&ctx, &name(n))));
        pictures.tidy();
        assert!((0..KEPT * 2).all(|n| pictures.all.contains_key(&name(n))));
        pictures.forget(&name(0));
        assert!(!pictures.all.contains_key(&name(0)));
    }
}
