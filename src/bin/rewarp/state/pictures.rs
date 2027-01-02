//! Pictures: thumbnails, game icons and the program's own icon. Files are read
//! on background threads; the window thread only makes textures of them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use egui::{ColorImage, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use rewarp::local_game_icons::{is_fetchable_game, resolve_local_icon};

use super::{RewarpUiState, Waker};
use crate::game_icon::GameIcon;
use crate::newest_first::NewestFirst;

const MAX_THUMBS: usize = 64;
/// This many thumbnails may wait to be read. Whoever scrolls on does not need
/// the others.
const MAX_WAITING: usize = 200;
const MAX_ICONS: usize = 64;
const MAX_WIDTH: u32 = 2560;
const MAX_HEIGHT: u32 = 1440;
/// By then the recorder may have taken the icon from the running game.
const LOOK_FOR_ICON_AGAIN: Duration = Duration::from_secs(30);

/// `None` for a missing or broken file.
pub(super) fn read_picture(path: &Path) -> Option<ColorImage> {
    let mut picture = image::open(path).ok()?;
    if picture.width() > MAX_WIDTH || picture.height() > MAX_HEIGHT {
        picture = picture.resize(MAX_WIDTH, MAX_HEIGHT, FilterType::Triangle);
    }
    let rgba = picture.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

struct ThumbJob {
    path: String,
    ticket: u64,
}

struct ThumbResult {
    path: String,
    ticket: u64,
    picture: Option<ColorImage>,
}

fn start_thumb_readers(reply: Sender<ThumbResult>, waker: Waker) -> NewestFirst<ThumbJob> {
    NewestFirst::start(2, MAX_WAITING, move |ThumbJob { path, ticket }| {
        let picture = read_picture(Path::new(&path));
        if reply.send(ThumbResult { path, ticket, picture }).is_ok() {
            waker.wake();
        }
    })
}

/// The bookkeeping around the public `thumb_cache`.
pub(super) struct ThumbLoader {
    waker: Waker,
    /// Started with the first thumbnail.
    readers: Option<NewestFirst<ThumbJob>>,
    reply: Sender<ThumbResult>,
    results: Receiver<ThumbResult>,
    /// Paths being read, with the ticket of the read that counts. A result
    /// with another ticket shows a file that has changed since.
    pending: HashMap<String, u64>,
    last_ticket: u64,
    /// When each texture was last wanted, in calls instead of seconds.
    last_used: HashMap<String, u64>,
    uses: u64,
    /// `uses` when the frame before began. What was wanted since then is on
    /// the screen.
    on_screen_since: u64,
}

impl ThumbLoader {
    pub(super) fn new(waker: Waker) -> Self {
        let (reply, results) = channel();
        Self {
            waker,
            readers: None,
            reply,
            results,
            pending: HashMap::new(),
            last_ticket: 0,
            last_used: HashMap::new(),
            uses: 0,
            on_screen_since: 0,
        }
    }

    fn mark_used(&mut self, path: &str) {
        self.uses += 1;
        // Runs for every visible card in every frame: no new string if known.
        match self.last_used.get_mut(path) {
            Some(last) => *last = self.uses,
            None => {
                self.last_used.insert(path.to_owned(), self.uses);
            }
        }
    }

    fn request(&mut self, path: &str) {
        if self.pending.contains_key(path) {
            return;
        }
        self.last_ticket += 1;
        self.pending.insert(path.to_owned(), self.last_ticket);
        let readers = self.readers.get_or_insert_with(|| start_thumb_readers(self.reply.clone(), self.waker.clone()));
        let passed = readers.add(ThumbJob { path: path.to_owned(), ticket: self.last_ticket });
        if let Some(job) = passed.filter(|job| self.pending.get(&job.path) == Some(&job.ticket)) {
            // Asked for again when it comes back into view.
            self.pending.remove(&job.path);
        }
    }

    fn begin_frame(&mut self) {
        self.on_screen_since = self.uses;
        if let Some(readers) = self.readers.as_ref().filter(|_| !self.pending.is_empty()) {
            readers.begin_group();
        }
    }

    /// The next finished read that is still wanted.
    fn next_result(&mut self) -> Option<ThumbResult> {
        while let Ok(result) = self.results.try_recv() {
            if self.pending.get(&result.path) == Some(&result.ticket) {
                self.pending.remove(&result.path);
                return Some(result);
            }
        }
        None
    }
}

enum IconSlot {
    Reading,
    Ready(GameIcon),
    Missing(Instant),
    /// Not a game: there will never be an icon.
    Never,
}

type IconResult = (String, Option<ColorImage>);

pub(super) struct IconLoader {
    names: Sender<String>,
    results: Receiver<IconResult>,
    slots: HashMap<String, IconSlot>,
}

impl IconLoader {
    /// Starts one thread, which ends when the loader is dropped.
    pub(super) fn new(waker: Waker) -> Self {
        let (names, wanted) = channel::<String>();
        let (tx, results) = channel();
        thread::spawn(move || {
            for name in wanted {
                let picture = resolve_local_icon(&name).and_then(|path| read_picture(&path));
                if tx.send((name, picture)).is_err() {
                    return;
                }
                waker.wake();
            }
        });
        Self {
            names,
            results,
            slots: HashMap::new(),
        }
    }

    fn request(&mut self, name: &str) {
        let slot = if !is_fetchable_game(name) {
            IconSlot::Never
        } else if self.names.send(name.to_owned()).is_ok() {
            IconSlot::Reading
        } else {
            IconSlot::Missing(Instant::now())
        };
        if !self.slots.contains_key(name) {
            self.make_room();
        }
        self.slots.insert(name.to_owned(), slot);
    }

    /// Any name may leave, but rather not one that is being read: it would be
    /// asked for a second time.
    fn make_room(&mut self) {
        while self.slots.len() >= MAX_ICONS {
            let done = self
                .slots
                .iter()
                .find(|(_, slot)| !matches!(slot, IconSlot::Reading));
            let Some(name) = done
                .or(self.slots.iter().next())
                .map(|(name, _)| name.clone())
            else {
                return;
            };
            self.slots.remove(&name);
        }
    }
}

/// The icon in the title bar and the taskbar.
#[derive(Default)]
pub(super) struct WindowIcon {
    done: bool,
    /// Kept until Windows takes them, so they are drawn only once.
    pictures: Option<(Vec<u8>, Vec<u8>)>,
}

impl WindowIcon {
    /// Windows refuses an icon until the window is shown, so keep trying.
    fn apply(&mut self) {
        const SMALL_PX: u32 = 64;
        const BIG_PX: u32 = 256;
        if self.done {
            return;
        }
        let render = rewarp::app_icon::draw_app_icon;
        let (small, big) = self
            .pictures
            .get_or_insert_with(|| (render(SMALL_PX), render(BIG_PX)));
        if rewarp::win32::set_window_icon(small, SMALL_PX, big, BIG_PX) {
            self.done = true;
            self.pictures = None;
        }
    }
}

impl RewarpUiState {
    /// `None` while the picture is being read, and for good if that failed.
    pub fn thumbnail(
        &mut self,
        _ctx: &egui::Context,
        picture_path: &str,
    ) -> Option<TextureHandle> {
        if picture_path.is_empty() {
            return None;
        }
        match self.pictures.thumbs.get(picture_path) {
            Some(Some(texture)) => {
                self.thumbs.mark_used(picture_path);
                Some(texture.clone())
            }
            Some(None) => None,
            None => {
                self.thumbs.request(picture_path);
                None
            }
        }
    }

    /// The file has changed: read it again, and ignore a read under way.
    pub fn read_thumbnail_again(&mut self, picture_path: &str) {
        self.pictures.thumbs.remove(picture_path);
        self.thumbs.last_used.remove(picture_path);
        self.thumbs.pending.remove(picture_path);
    }

    pub(super) fn forget_all_thumbnails(&mut self) {
        self.pictures.thumbs.clear();
        self.thumbs.last_used.clear();
        self.thumbs.pending.clear();
    }

    pub(super) fn take_thumbnails(&mut self, ctx: &egui::Context) -> bool {
        let mut any = false;
        while let Some(ThumbResult { path, picture, .. }) = self.thumbs.next_result() {
            any = true;
            let texture =
                picture.map(|picture| ctx.load_texture(&path, picture, TextureOptions::LINEAR));
            if texture.is_some() {
                self.thumbs.mark_used(&path);
            }
            self.pictures.thumbs.insert(path, texture);
        }
        if any {
            self.drop_old_thumbnails();
        }
        self.thumbs.begin_frame();
        any
    }

    /// Failed ones take no memory and must not be tried again, so they stay.
    /// So do those on the screen, or they would be read again and again.
    fn drop_old_thumbnails(&mut self) {
        let mut kept: Vec<(u64, String)> = self
            .pictures.thumbs
            .iter()
            .filter(|(_, texture)| texture.is_some())
            .map(|(path, _)| {
                (
                    self.thumbs.last_used.get(path).copied().unwrap_or(0),
                    path.clone(),
                )
            })
            .collect();
        kept.sort_unstable();
        let too_many = kept.len().saturating_sub(MAX_THUMBS);
        let since = self.thumbs.on_screen_since;
        for (_, path) in kept[..too_many].iter().filter(|(used, _)| *used <= since) {
            self.pictures.thumbs.remove(path);
            self.thumbs.last_used.remove(path);
        }
    }

    pub fn game_icon(
        &mut self,
        ctx: &egui::Context,
        game_name: &str,
        px: usize,
    ) -> Option<TextureHandle> {
        match self.icons.slots.get_mut(game_name) {
            Some(IconSlot::Ready(icon)) => return Some(icon.at(ctx, px)),
            Some(IconSlot::Reading | IconSlot::Never) => return None,
            Some(IconSlot::Missing(since)) if since.elapsed() < LOOK_FOR_ICON_AGAIN => return None,
            Some(IconSlot::Missing(_)) | None => {}
        }
        self.icons.request(game_name);
        None
    }

    pub(super) fn take_game_icons(&mut self) -> bool {
        let mut any = false;
        while let Ok((name, picture)) = self.icons.results.try_recv() {
            any = true;
            // A name that had to leave in the meantime is not wanted now.
            if let Some(slot) = self.icons.slots.get_mut(&name) {
                *slot = match picture {
                    Some(picture) => IconSlot::Ready(GameIcon::new(&picture)),
                    None => IconSlot::Missing(Instant::now()),
                };
            }
        }
        any
    }

    pub fn ensure_app_icon(&mut self, ctx: &egui::Context) {
        const PX: usize = 128;
        if self.pictures.app_icon.is_none() {
            let rgba = rewarp::app_icon::draw_app_icon(PX as u32);
            let picture = ColorImage::from_rgba_unmultiplied([PX, PX], &rgba);
            self.pictures.app_icon =
                Some(ctx.load_texture("rewarp_app_icon", picture, TextureOptions::LINEAR));
        }
        self.window_icon.apply();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{test_state, wait_until};
    use super::*;
    use std::path::PathBuf;

    fn picture_file(name: &str, width: u32, height: u32) -> PathBuf {
        let path = std::env::temp_dir().join(format!("rewarp-{}-{name}.png", std::process::id()));
        image::RgbaImage::new(width, height).save(&path).unwrap();
        path
    }

    #[test]
    fn large_pictures_shrink_and_keep_their_shape() {
        let path = picture_file("large", 2880, 1440);
        let size = read_picture(&path).unwrap().size;
        std::fs::remove_file(&path).unwrap();
        assert_eq!(size, [2560, 1280]);
        assert!(read_picture(&path).is_none());
    }

    #[test]
    fn a_thumbnail_is_read_once_and_a_failure_is_remembered() {
        let (mut state, _recorder) = test_state();
        let ctx = egui::Context::default();
        let path = picture_file("small", 4, 4);
        let good = path.to_string_lossy().into_owned();

        assert!(state.thumbnail(&ctx, "").is_none());
        for wanted in [good.as_str(), good.as_str(), "no such file.png"] {
            assert!(state.thumbnail(&ctx, wanted).is_none());
        }
        assert_eq!(state.thumbs.last_ticket, 2);
        wait_until(|| {
            state.take_thumbnails(&ctx);
            state.pictures.thumbs.len() == 2
        });
        std::fs::remove_file(&path).unwrap();
        assert!(state.thumbnail(&ctx, &good).is_some());
        assert!(state
            .thumbnail(&ctx, "no such file.png")
            .is_none());
        assert_eq!(state.thumbs.last_ticket, 2);
    }

    #[test]
    fn a_read_from_before_the_change_is_ignored() {
        let (mut state, _recorder) = test_state();
        let old = ThumbResult {
            path: "a".into(),
            ticket: 1,
            picture: None,
        };
        state.thumbs.pending.insert("a".into(), 1);
        state.read_thumbnail_again("a");
        state.thumbs.reply.send(old).unwrap();
        assert!(!state.take_thumbnails(&egui::Context::default()));
        assert!(state.pictures.thumbs.is_empty());
    }

    #[test]
    fn what_was_scrolled_past_is_not_waited_for() {
        let (mut state, _recorder) = test_state();
        // Nobody reads.
        state.thumbs.readers = Some(NewestFirst::start(0, MAX_WAITING, |_| {}));
        for n in 0..MAX_WAITING + 3 {
            state.thumbs.request(&n.to_string());
        }
        assert_eq!(state.thumbs.pending.len(), MAX_WAITING);
        assert!(!state.thumbs.pending.contains_key("2") && state.thumbs.pending.contains_key("3"));
        // Back in view, it is asked for again.
        state.thumbs.request("2");
        assert!(state.thumbs.pending.contains_key("2") && !state.thumbs.pending.contains_key("3"));
    }

    #[test]
    fn the_longest_unused_thumbnail_leaves() {
        let (mut state, _recorder) = test_state();
        let ctx = egui::Context::default();
        for n in 0..=MAX_THUMBS {
            let name = n.to_string();
            let picture = ColorImage::new([1, 1], egui::Color32::WHITE);
            let texture = ctx.load_texture(&name, picture, TextureOptions::LINEAR);
            state.pictures.thumbs.insert(name.clone(), Some(texture));
            state.thumbs.mark_used(&name);
        }
        state.pictures.thumbs.insert("failed".into(), None);
        state.drop_old_thumbnails();
        assert_eq!(state.pictures.thumbs.len(), MAX_THUMBS + 2, "all of them are on the screen");
        state.thumbs.on_screen_since = state.thumbs.uses;
        state.thumbnail(&ctx, "0");
        state.drop_old_thumbnails();
        assert!(state.pictures.thumbs.contains_key("0"));
        assert!(!state.pictures.thumbs.contains_key("1"));
        assert!(state.pictures.thumbs.contains_key("failed"));
        assert_eq!(state.pictures.thumbs.len(), MAX_THUMBS + 1);
    }

    /// An icon loader whose thread is played by the test.
    fn hand_fed_icons(state: &mut RewarpUiState) -> (Receiver<String>, Sender<IconResult>) {
        let (names, wanted) = channel();
        let (tx, results) = channel();
        state.icons = IconLoader {
            names,
            results,
            slots: HashMap::new(),
        };
        (wanted, tx)
    }

    #[test]
    fn a_missing_game_icon_is_looked_up_again_later() {
        let (mut state, _recorder) = test_state();
        let ctx = egui::Context::default();
        let (wanted, found) = hand_fed_icons(&mut state);
        state
            .icons
            .slots
            .insert("Some Game".into(), IconSlot::Reading);
        found.send(("Some Game".into(), None)).unwrap();
        assert!(state.take_game_icons());
        assert!(state
            .game_icon(&ctx, "Some Game", 32)
            .is_none());
        assert!(matches!(
            state.icons.slots["Some Game"],
            IconSlot::Missing(_)
        ));
        assert!(wanted.try_recv().is_err());

        let Some(long_ago) = Instant::now().checked_sub(LOOK_FOR_ICON_AGAIN) else {
            return; // The computer has only just started.
        };
        state
            .icons
            .slots
            .insert("Some Game".into(), IconSlot::Missing(long_ago));
        assert!(state
            .game_icon(&ctx, "Some Game", 32)
            .is_none());
        assert!(!matches!(state.icons.slots["Some Game"], IconSlot::Missing(at) if at == long_ago));
    }

    #[test]
    fn a_found_game_icon_is_shown() {
        let (mut state, _recorder) = test_state();
        let (_wanted, found) = hand_fed_icons(&mut state);
        state
            .icons
            .slots
            .insert("Some Game".into(), IconSlot::Reading);
        let picture = ColorImage::new([4, 4], egui::Color32::WHITE);
        found.send(("Some Game".into(), Some(picture))).unwrap();
        state.take_game_icons();
        assert!(matches!(state.icons.slots["Some Game"], IconSlot::Ready(_)));
    }

    #[test]
    fn the_icon_list_stays_small() {
        let (mut state, _recorder) = test_state();
        let _ends = hand_fed_icons(&mut state);
        for n in 0..MAX_ICONS + 5 {
            state.icons.request(&format!("Game {n}"));
        }
        assert_eq!(state.icons.slots.len(), MAX_ICONS);
        assert!(state
            .icons
            .slots
            .contains_key(&format!("Game {}", MAX_ICONS + 4)));
    }
}
