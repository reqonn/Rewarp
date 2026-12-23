//! The Screenshots page: everything taken with the screenshot key, by name or
//! day. A click opens one in the viewer, from there it can be edited.

pub(super) mod deleted;
mod names;
mod picked;
pub(super) mod starred;
mod top;
mod work;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use egui::{ColorImage, CursorIcon, Id, Pos2, Rect, Rounding, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space};
use rewarp::ui_kit::icons;
use rewarp::win_ffi::reveal_in_explorer;

use work::{Done, Job, Work};

use super::tile::{self, GAP, INFO_H};
use super::widgets::{self, forget_menu, popup_menu};
use crate::state::RewarpUiState;
use crate::ui::viewer::still::{self, Still, Wish};
use crate::ui::tr_ui;

const MENU: &str = "screenshot_menu";
/// The largest side the graphics card is given.
const LARGE: u32 = 4096;
/// Small pictures kept, besides those one can see. They are there at once when
/// the page is opened again.
const KEPT: usize = 60;

/// Where screenshots are being shown.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Place {
    #[default]
    Nowhere,
    Page,
    Favorites,
    Trash,
}

/// The screenshots, on their own page and on those for favorites and the Trash.
#[derive(Default)]
pub struct Screenshots {
    work: Option<Work>,
    /// `None` until the folder was read.
    list: Option<Vec<Shot>>,
    /// Goes up whenever `list` changes.
    list_rev: u64,
    /// What `shown` gave last.
    sifted: RefCell<Option<Sifted>>,
    small: HashMap<PathBuf, Small>,
    frame: u64,
    /// The newest one when the folder was read last.
    newest: Option<String>,
    large: Option<Large>,
    menu: Option<(PathBuf, Pos2)>,
    focused: bool,
    place: Place,
    /// The folder may have changed since it was read.
    stale: bool,
    /// On the page with the favorites: of which game, and the oldest first.
    starred: (Option<String>, bool),
    only: Only,
    order: Order,
    /// Typed at the top of the window, in small letters.
    query: String,
    picked: picked::Picked,
    /// These were asked to be deleted in this frame.
    to_delete: Vec<PathBuf>,
    /// Those in the Trash, for its page, and when they were looked up.
    deleted: Option<Vec<Shot>>,
    looked: f64,
}

/// The ones that are shown, and what they were chosen by.
struct Sifted {
    list_rev: u64,
    place: Place,
    starred: (Option<String>, bool),
    only: Only,
    order: Order,
    query: String,
    list: Rc<[Shot]>,
}

impl Sifted {
    fn fits(&self, page: &Screenshots) -> bool {
        (self.list_rev, self.place, self.order) == (page.list_rev, page.place, page.order)
            && (&self.starred, &self.only, &self.query) == (&page.starred, &page.only, &page.query)
    }
}

/// Files that are in both lists but have another size now.
fn changed_files(old: &[Shot], new: &[Shot]) -> Vec<PathBuf> {
    let sizes: HashMap<&Path, u64> = new.iter().map(|s| (s.path.as_path(), s.bytes)).collect();
    let is_other = |s: &&Shot| sizes.get(s.path.as_path()).is_some_and(|bytes| *bytes != s.bytes);
    old.iter().filter(is_other).map(|s| s.path.clone()).collect()
}

/// Which ones are shown.
#[derive(Debug, Clone, Default, PartialEq)]
enum Only {
    #[default]
    All,
    Favorites,
    Game(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Order {
    #[default]
    Newest,
    Oldest,
    Largest,
}

#[derive(Clone)]
pub(super) struct Shot {
    path: PathBuf,
    made: SystemTime,
    bytes: u64,
    size: (u32, u32),
    /// `None`: nobody gave it a name.
    name: Option<String>,
    /// "Desktop" without a game; empty when it is not known.
    game: String,
    favorite: bool,
}

impl Shot {
    pub(super) fn place(&self) -> PathBuf {
        self.path.clone()
    }

    fn unix(&self) -> i64 {
        self.made.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
    }

    fn date(&self) -> String {
        rewarp::win_ffi::format_local_datetime(self.unix())
    }

    fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.date())
    }
}

struct Small {
    /// `None` while it is read, or when it cannot be.
    picture: Option<TextureHandle>,
    seen: u64,
}

struct Large {
    path: PathBuf,
    picture: Option<TextureHandle>,
    still: Still,
}

/// A screenshot, for choosing one elsewhere.
pub(crate) struct Listed {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) game: String,
    pub(crate) favorite: bool,
}

/// All of them, newest first. Reads files: not for the thread of the window.
pub(crate) fn listed(clips_folder: &str) -> Vec<Listed> {
    let shots = work::shots_in(&Path::new(clips_folder).join("Screenshots"));
    shots.into_iter().map(|s| Listed { name: s.title(), game: s.game, favorite: s.favorite, path: s.path }).collect()
}

/// What one is called, by its file alone.
pub(crate) fn title_of(path: &Path) -> String {
    let made = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let secs = made.and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    names::read(path, &names::Notes::default()).0.unwrap_or_else(|| rewarp::win_ffi::format_local_datetime(secs))
}

impl Screenshots {
    /// The picture at `n` places from this one.
    fn beside(&self, path: &Path, n: isize) -> Option<PathBuf> {
        let list = self.shown();
        let at = list.iter().position(|s| s.path == path)?;
        list.get(at.checked_add_signed(n)?).map(|s| s.path.clone())
    }

    /// Those that are chosen at the top, in the order chosen there. Asked for
    /// several times a frame, so they are only looked for when something changed.
    fn shown(&self) -> Rc<[Shot]> {
        if let Some(known) = self.sifted.borrow().as_ref().filter(|s| s.fits(self)) {
            return known.list.clone();
        }
        let list: Rc<[Shot]> = self.sift().into();
        *self.sifted.borrow_mut() = Some(Sifted {
            list_rev: self.list_rev,
            place: self.place,
            starred: self.starred.clone(),
            only: self.only.clone(),
            order: self.order,
            query: self.query.clone(),
            list: list.clone(),
        });
        list
    }

    fn sift(&self) -> Vec<Shot> {
        let starred = self.place == Place::Favorites;
        let wanted = |s: &&Shot| match &self.only {
            _ if starred => s.favorite && self.starred.0.as_ref().is_none_or(|game| *game == s.game),
            Only::All => true,
            Only::Favorites => s.favorite,
            Only::Game(game) => *game == s.game,
        };
        let found = |s: &&Shot| self.query.is_empty() || [s.title(), s.game.clone()].iter().any(|t| t.to_lowercase().contains(&self.query));
        let mut list: Vec<Shot> = self.list.iter().flatten().filter(wanted).filter(found).cloned().collect();
        match self.order {
            _ if starred => {
                if self.starred.1 {
                    list.reverse();
                }
            }
            // As it was read.
            Order::Newest => {}
            Order::Oldest => list.reverse(),
            Order::Largest => list.sort_by_key(|s| std::cmp::Reverse(s.bytes)),
        }
        list
    }

    /// What is chosen but cannot be seen would be deleted unseen.
    fn look_for(&mut self, only: Only, query: String) {
        if (&self.only, &self.query) != (&only, &query) {
            (self.only, self.query) = (only, query);
            self.picked.clear();
        }
    }

    pub(in crate::ui) fn is_showing_one(&self) -> bool {
        self.large.is_some()
    }

    /// The file has changed.
    pub(in crate::ui) fn refresh(&mut self, path: &Path) {
        self.small.remove(path);
        self.stale = true;
        if self.large.as_ref().is_some_and(|l| l.path == path) {
            self.ask(Job::Large(path.to_owned()));
        }
    }

    /// Another page is shown. The pictures stay, so nothing blinks when one
    /// comes back.
    pub(super) fn rest(&mut self) {
        if self.place != Place::Nowhere {
            self.enter(Place::Nowhere);
            self.deleted = None;
            self.frame += 1;
            self.tidy();
        }
    }

    fn enter(&mut self, place: Place) {
        if self.place != place {
            (self.place, self.stale) = (place, true);
            (self.menu, self.large) = (None, None);
            self.picked.clear();
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.work.get_or_insert_with(|| Work::start(ctx));
    }

    fn ask(&self, job: Job) {
        if let Some(work) = &self.work {
            work.ask(job);
        }
    }

    fn open(&mut self, path: PathBuf) {
        self.ask(Job::Large(path.clone()));
        let mut still = self.large.take().map(|l| l.still).unwrap_or_default();
        still.changed();
        self.large = Some(Large { path, picture: None, still });
    }

    fn star(&mut self, path: &Path) {
        let mut on = false;
        if let Some(shot) = self.list.iter_mut().flatten().find(|s| s.path == path) {
            shot.favorite = !shot.favorite;
            on = shot.favorite;
        }
        self.list_rev += 1;
        self.ask(Job::Favorite(path.to_owned(), on));
    }

    pub(super) fn favorites_in(&self, paths: &[PathBuf]) -> usize {
        self.list.iter().flatten().filter(|s| s.favorite && paths.contains(&s.path)).count()
    }

    /// `favorites`: also those with a star.
    pub(super) fn delete(&mut self, paths: &[PathBuf], favorites: bool) {
        let stays = |path: &PathBuf| !favorites && self.list.iter().flatten().any(|s| s.favorite && s.path == *path);
        let paths: &[PathBuf] = &paths.iter().filter(|p| !stays(p)).cloned().collect::<Vec<_>>();
        // Only when one is shown large, and then it is that one.
        let shown = self.large.as_ref().and_then(|l| paths.iter().find(|p| **p == l.path));
        if let Some(path) = shown {
            match self.beside(path, 1).or_else(|| self.beside(path, -1)) {
                Some(next) => self.open(next),
                None => self.large = None,
            }
        }
        if let Some(list) = &mut self.list {
            list.retain(|s| !paths.contains(&s.path));
            self.picked.only_from(list);
        }
        self.list_rev += 1;
        paths.iter().for_each(|path| drop(self.small.remove(path)));
        self.ask(Job::Delete(paths.to_vec()));
    }

    /// Takes in what the thread has finished. What it has to say is returned.
    fn take(&mut self, ctx: &egui::Context) -> Option<&'static str> {
        let done: Vec<Done> = self.work.as_ref()?.done.try_iter().collect();
        let mut says = None;
        let texture = |picture: Option<ColorImage>| picture.map(|p| ctx.load_texture("screenshot", p, TextureOptions::LINEAR));
        for one in done {
            match one {
                Done::List(list) => {
                    // Small pictures of files that changed are out of date.
                    for path in changed_files(self.list.as_deref().unwrap_or_default(), &list) {
                        self.small.remove(&path);
                    }
                    self.picked.only_from(&list);
                    self.list = Some(list);
                    self.list_rev += 1;
                }
                Done::Deleted(list) => self.deleted = Some(list),
                Done::Small(path, picture) => {
                    if let Some(small) = self.small.get_mut(&path) {
                        small.picture = texture(picture);
                    }
                }
                Done::Large(path, picture) => {
                    if let Some(large) = self.large.as_mut().filter(|l| l.path == path) {
                        large.picture = texture(picture);
                    }
                }
                Done::Moved(from, to) => {
                    if let Some(small) = self.small.remove(&from) {
                        self.small.insert(to.clone(), small);
                    }
                    if let Some(large) = self.large.as_mut().filter(|l| l.path == from) {
                        large.path.clone_from(&to);
                    }
                    self.picked.moved(&from, &to);
                    for shot in self.list.iter_mut().flatten().filter(|s| s.path == from) {
                        (shot.name, _) = names::read(&to, &names::Notes::default());
                        shot.path.clone_from(&to);
                    }
                    self.list_rev += 1;
                }
                Done::Say(words) => says = Some(words),
                Done::Nothing => {}
            }
        }
        says
    }

    fn small(&mut self, path: &Path) -> Option<TextureHandle> {
        if let Some(small) = self.small.get_mut(path) {
            small.seen = self.frame;
            return small.picture.clone();
        }
        self.small.insert(path.to_owned(), Small { picture: None, seen: self.frame });
        self.ask(Job::Small(path.to_owned()));
        None
    }

    /// Lets go of small pictures that were not seen for longest.
    fn tidy(&mut self) {
        let unseen: usize = self.small.values().filter(|s| s.seen != self.frame).count();
        if unseen > KEPT {
            let mut ages: Vec<u64> = self.small.values().filter(|s| s.seen != self.frame).map(|s| s.seen).collect();
            ages.sort_unstable();
            let limit = ages[unseen - KEPT];
            self.small.retain(|_, s| s.seen >= limit);
        }
    }
}

/// Name, game and age, below the picture.
fn caption(ui: &mut Ui, state: &mut RewarpUiState, shot: &Shot, r: Rect, deleted: bool) {
    let left = r.left() + tile::PAD;
    let ago = RewarpUiState::format_relative_unix(shot.unix());
    let ago = tr_ui(&ago);
    let (line, at) = if shot.game.is_empty() {
        (ago.to_owned(), left)
    } else {
        let icon = Rect::from_center_size(Pos2::new(left + 8.0, r.bottom() - INFO_H + tile::LINE_Y), Vec2::splat(16.0));
        crate::ui::paint_game_badge(ui, state, icon, &shot.game, color::TEXT_DIM);
        (format!("{}  ·  {ago}", tr_ui(super::game_label(&shot.game))), icon.right() + 7.0)
    };
    tile::words(ui, r, &shot.title(), at, &line, deleted);
}

fn folder_of(state: &RewarpUiState) -> PathBuf {
    Path::new(&state.snapshot.config.library.folder).join("Screenshots")
}

/// Before anything is drawn: brings the list up to date.
fn tend(ctx: &egui::Context, state: &mut RewarpUiState, place: Place, now_secs: f64) {
    let folder = folder_of(state);
    let newest = state.snapshot.news.screenshot.clone();
    let page = &mut state.clean.screenshots;
    page.enter(place);
    page.frame += 1;
    // Something may have been edited in another window meanwhile.
    let focused = ctx.input(|i| i.focused);
    let came_back = focused && !std::mem::replace(&mut page.focused, focused);
    page.start(ctx);
    if std::mem::take(&mut page.stale) || page.newest != newest || came_back {
        page.newest = newest;
        page.ask(Job::List(folder));
    }
    if let Some(words) = page.take(ctx) {
        state.banner = Some((tr_ui(words).to_owned(), now_secs));
    }
}

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let ctx = ui.ctx().clone();
    tend(&ctx, state, Place::Page, now_secs);
    let folder = folder_of(state);
    let page = &mut state.clean.screenshots;
    let query = state.browsing.search.trim().to_lowercase();
    let gone = matches!(&page.only, Only::Game(g) if page.list.as_ref().is_some_and(|l| l.iter().all(|s| s.game != *g)));
    page.look_for(if gone { Only::All } else { page.only.clone() }, query);
    top::header(ui, state, &folder);
    ui.add_space(space::XL);
    let shots = state.clean.screenshots.list.is_some().then(|| state.clean.screenshots.shown());
    let mut hit = false;
    let page = &mut state.clean.screenshots;
    if let Some(shots) = shots.as_deref().filter(|_| page.large.is_none() && page.menu.is_none() && state.photo.is_none() && !ctx.wants_keyboard_input()) {
        picked::keys(ui, page, shots);
    }
    match shots {
        Some(shots) if shots.is_empty() => top::nothing(ui, state),
        Some(shots) => widgets::page_scroll(ui, "clean_screenshots", |ui| hit = grid(ui, state, &shots)),
        None => {}
    }
    finish(ui, state, hit, now_secs);
}

/// After the pictures: the bar, the menu and the one that is open. `hit`: one
/// of them was clicked.
fn finish(ui: &Ui, state: &mut RewarpUiState, hit: bool, now_secs: f64) {
    let ctx = ui.ctx().clone();
    let bar = picked::bar(&ctx, state);
    // A click beside everything lets go of them.
    let at = ctx.input(|i| i.pointer.primary_clicked()).then(|| ctx.pointer_interact_pos()).flatten();
    let page = &mut state.clean.screenshots;
    if !hit && page.menu.is_none() && at.is_some_and(|at| ui.clip_rect().contains(at) && !bar.contains(at)) {
        page.picked.clear();
    }
    state.clean.screenshots.tidy();
    menu(&ctx, state);
    large(&ctx, state, now_secs);
    let gone = std::mem::take(&mut state.clean.screenshots.to_delete);
    if !gone.is_empty() {
        super::deleting::screenshots(state, gone, now_secs);
    }
}

/// True when one was clicked.
fn grid(ui: &mut Ui, state: &mut RewarpUiState, shots: &[Shot]) -> bool {
    let (cols, w) = tile::columns(ui.available_width(), state.clean.compact);
    let pic_h = tile::picture_height(w);
    let row_h = pic_h + INFO_H + GAP;
    let rows = shots.len().div_ceil(cols);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), rows as f32 * row_h), Sense::hover());
    // Only the rows one can see.
    let seen = ui.clip_rect();
    let first = ((seen.top() - all.top()) / row_h).floor().max(0.0) as usize;
    let last = (((seen.bottom() - all.top()) / row_h).ceil().max(0.0) as usize).min(rows);
    let mut hit = false;
    for row in first..last {
        for (col, shot) in shots.iter().skip(row * cols).take(cols).enumerate() {
            let at = all.min + Vec2::new(col as f32 * (w + GAP), row as f32 * row_h);
            hit |= card(ui, state, shots, shot, Rect::from_min_size(at, Vec2::new(w, pic_h + INFO_H)), pic_h);
        }
    }
    hit
}

/// True when it was clicked, somewhere.
fn card(ui: &mut Ui, state: &mut RewarpUiState, shots: &[Shot], shot: &Shot, r: Rect, pic_h: f32) -> bool {
    let resp = ui.interact(r, Id::new(("screenshot", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let over = ui.rect_contains_pointer(r);
    tile::back(ui.painter(), r);
    let picture = state.clean.screenshots.small(&shot.path);
    let place = Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h));
    preview(ui, place, picture.as_ref(), shot.size, false);
    let page = &mut state.clean.screenshots;
    let (on, any) = (page.picked.has(&shot.path), !page.picked.is_empty());
    let its_menu = page.menu.as_ref().is_some_and(|(path, _)| *path == shot.path);
    caption(ui, state, shot, r, false);
    if widgets::is_choosing(ui, any) && !on {
        // Those that are chosen stand out.
        let dim = widgets::unchosen_dim(ui, resp.id, over);
        ui.painter().rect_filled(r, Rounding::same(radius::MD), egui::Color32::from_black_alpha(dim));
    }
    let corner = |right: bool| Rect::from_min_size(Pos2::new(if right { r.right() - 38.0 } else { r.left() + 6.0 }, r.top() + 6.0), Vec2::splat(32.0));
    let tick = ui.interact(corner(false), Id::new(("screenshot_tick", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if over || any {
        widgets::tick_box(ui.painter(), tick.rect.center(), on, tick.hovered());
    }
    let star = ui.interact(corner(true), Id::new(("screenshot_star", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if over || shot.favorite {
        widgets::card_star(ui.painter(), star.rect.center(), shot.favorite, star.hovered());
    }
    if on || its_menu {
        widgets::chosen_edge(ui.painter(), r);
    } else if !widgets::is_choosing(ui, any) {
        tile::edge(ui, resp.id, r, over);
    }
    let page = &mut state.clean.screenshots;
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let clicked = resp.clicked();
    if tick.clicked() || clicked && (ctrl || shift || any) {
        if shift { page.picked.up_to(shots, &shot.path) } else { page.picked.flip(&shot.path) }
    } else if star.clicked() {
        page.star(&shot.path);
    } else if clicked {
        page.open(shot.path.clone());
    } else if resp.secondary_clicked() {
        // Beside the chosen ones it is only about this one.
        if !on {
            page.picked.clear();
        }
        if let Some(at) = resp.interact_pointer_pos() {
            forget_menu(ui.ctx(), Id::new(MENU));
            page.menu = Some((shot.path.clone(), at));
        }
    } else {
        return false;
    }
    true
}

/// Pictures of the usual shape fill the tile. Others are shown whole, and small
/// ones as small as they are.
fn preview(ui: &Ui, place: Rect, picture: Option<&TextureHandle>, size: (u32, u32), deleted: bool) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let fills = ((w / h) / (place.width() / place.height()) - 1.0).abs() < 0.08 && w >= place.width();
    let Some(texture) = picture.filter(|_| !fills) else {
        return tile::picture(ui.painter(), place, picture, icons::IMAGE, deleted);
    };
    ui.painter().rect_filled(place, tile::TOP, color::INSET);
    let room = place.shrink(10.0);
    let scale = (room.width() / w).min(room.height() / h).min(1.0 / ui.ctx().pixels_per_point());
    let r = Rect::from_center_size(place.center(), Vec2::new(w, h) * scale);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    crate::art::paint_rounded_image(ui.painter(), texture.id(), r, Rounding::same(4.0), whole, tile::tint(deleted));
}

fn menu(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.clean.screenshots;
    let Some((path, at)) = page.menu.clone() else { return };
    let Some(shot) = page.list.iter().flatten().find(|s| s.path == path).cloned() else {
        page.menu = None;
        return;
    };
    let mut wish = None;
    let many = page.picked.len() > 1 && page.picked.has(&path);
    let favorite = if many { page.picked_are_favorites() } else { shot.favorite };
    let close = popup_menu(ctx, Id::new(MENU), at, still::MENU_W, |ui| {
        wish = if many { still::menu_for_many(ui, page.picked.len(), favorite) } else { still::menu_items(ui, favorite) };
    });
    if wish.is_none() && !close {
        return;
    }
    forget_menu(ctx, Id::new(MENU));
    page.menu = None;
    match wish {
        Some(Wish::Favorite) if many => page.star_picked(),
        Some(Wish::Delete) if many => page.delete_picked(),
        // The name is typed where the picture is shown.
        Some(Wish::Rename) => {
            page.open(path);
            if let Some(large) = &mut page.large {
                large.still.rename(shot.name.as_deref());
            }
        }
        Some(wish) => fulfil(ctx, state, &shot, wish),
        None => {}
    }
}

/// What was chosen in a menu or with a button.
fn fulfil(ctx: &egui::Context, state: &mut RewarpUiState, shot: &Shot, wish: Wish) {
    let page = &mut state.clean.screenshots;
    let path = shot.path.clone();
    match wish {
        Wish::Close => page.large = None,
        Wish::Step(n) => {
            if let Some(next) = page.beside(&path, n) {
                page.open(next);
            }
        }
        Wish::Copy => page.ask(Job::Copy(path)),
        Wish::Delete => page.to_delete = vec![path],
        Wish::Reveal => reveal(path),
        Wish::Favorite => page.star(&path),
        Wish::Name(name) => page.ask(Job::Name(path, name, shot.game.clone())),
        Wish::Edit => state.photo = Some(Box::new(crate::ui::photo::PhotoEditor::open(ctx, path, shot.title()))),
        Wish::Rename => {}
    }
}

fn reveal(path: PathBuf) {
    std::thread::spawn(move || reveal_in_explorer(&path.to_string_lossy()));
}

/// One picture in the viewer.
fn large(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let Some(mut open) = state.clean.screenshots.large.take() else { return };
    let page = &state.clean.screenshots;
    let shot = page.list.iter().flatten().find(|s| s.path == open.path).cloned();
    let Some(shot) = shot else {
        // Still being read, or gone.
        if page.list.is_none() {
            state.clean.screenshots.large = Some(open);
        }
        return;
    };
    // The small one is shown until the large one is there.
    let small = page.small.get(&shot.path).and_then(|s| s.picture.clone());
    let picture = open.picture.clone().or(small);
    let details = [
        tr_ui(super::game_label(&shot.game)).to_owned(),
        shot.date(),
        format!("{} × {}", shot.size.0, shot.size.1),
        crate::ui::viewer::format_file_size(shot.bytes),
    ];
    let about = still::About {
        name: shot.name.clone(),
        details: details.into_iter().filter(|d| !d.is_empty()).collect::<Vec<_>>().join("  ·  "),
        size: shot.size,
        around: [-1, 1].map(|n| page.beside(&shot.path, n).is_some()),
        blocked: state.clean.deleting.is_some(),
        game: shot.game.clone(),
        favorite: shot.favorite,
    };
    let wish = still::show(ctx, state, &mut open.still, &about, picture.as_ref(), now);
    state.clean.screenshots.large = Some(open);
    if let Some(wish) = wish {
        fulfil(ctx, state, &shot, wish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_shot(path: &str, bytes: u64) -> Shot {
        Shot { path: path.into(), made: SystemTime::UNIX_EPOCH, bytes, size: (16, 9), name: None, game: "Doom".into(), favorite: false }
    }

    #[test]
    fn the_list_is_only_sifted_after_a_change() {
        let list = vec![a_shot("a.png", 1), a_shot("b.png", 2)];
        let mut page = Screenshots { list: Some(list), ..Default::default() };
        let first = page.shown();
        assert!(Rc::ptr_eq(&first, &page.shown()));
        page.order = Order::Oldest;
        assert_eq!(page.shown()[0].path, Path::new("b.png"));
        page.star(Path::new("b.png"));
        assert!(page.shown()[0].favorite);
        page.look_for(Only::All, "quake".into());
        assert!(page.shown().is_empty());
    }

    #[test]
    fn only_files_of_another_size_have_changed() {
        let old = [a_shot("a.png", 1), a_shot("b.png", 2), a_shot("gone.png", 3)];
        let new = [a_shot("new.png", 9), a_shot("b.png", 5), a_shot("a.png", 1)];
        assert_eq!(changed_files(&old, &new), [PathBuf::from("b.png")]);
        // Quick enough to be done while a frame is drawn.
        let many: Vec<Shot> = (0..5000).map(|n| a_shot(&format!("{n}.png"), n)).collect();
        assert!(changed_files(&many, &many).is_empty());
    }

    #[test]
    fn pictures_out_of_sight_are_let_go() {
        let mut page = Screenshots::default();
        for n in 0..200 {
            page.frame = n;
            assert!(page.small(Path::new(&format!("{n}.png"))).is_none());
        }
        page.tidy();
        assert!(page.small.len() <= KEPT + 1);
        assert!(page.small.contains_key(Path::new("199.png")));
        assert!(!page.small.contains_key(Path::new("0.png")));
    }

    #[test]
    fn a_deleted_one_leaves_the_page_at_once() {
        let shot = |n: u64| Shot {
            path: format!("{n}.png").into(),
            made: SystemTime::UNIX_EPOCH,
            bytes: 1,
            size: (16, 9),
            name: None,
            game: if n == 2 { "Quake" } else { "Doom" }.into(),
            favorite: false,
        };
        let mut page = Screenshots { list: Some((0..3).map(shot).collect()), ..Default::default() };
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("1.png".into()));
        assert_eq!(page.beside(Path::new("0.png"), -1), None);
        page.open("1.png".into());
        page.delete(&["1.png".into()], false);
        assert_eq!(page.large.as_ref().unwrap().path, Path::new("2.png"), "the next one takes its place");
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("2.png".into()));
        // Several at once.
        let shown = page.shown();
        page.picked.flip(Path::new("0.png"));
        page.picked.up_to(&shown, Path::new("2.png"));
        assert_eq!(page.picked.len(), 2);
        page.star_picked();
        assert!(page.picked_are_favorites());
        page.star_picked();
        assert!(page.shown().iter().all(|s| !s.favorite));
        page.picked.flip(Path::new("0.png"));
        assert!(page.picked.has(Path::new("2.png")) && !page.picked.has(Path::new("0.png")));
        // Found by the game too, and what is out of sight is not chosen any more.
        page.look_for(Only::All, "qua".into());
        assert!(page.shown().len() == 1 && page.picked.is_empty());
        page.look_for(Only::All, String::new());
        page.order = Order::Oldest;
        assert_eq!(page.shown()[0].path, Path::new("2.png"));
        page.order = Order::Newest;
        page.picked.flip(Path::new("2.png"));
        page.only = Only::Game("Doom".into());
        assert_eq!(page.shown().len(), 1);
        assert_eq!(page.beside(Path::new("0.png"), 1), None);
        page.only = Only::Favorites;
        assert!(page.shown().is_empty());
        page.star(Path::new("2.png"));
        assert_eq!(page.shown()[0].path, Path::new("2.png"));
        page.delete_picked();
        let all = std::mem::take(&mut page.to_delete);
        page.delete(&all, false);
        assert_eq!(page.shown().len(), all.len(), "favorites stay");
        page.delete(&all, true);
        assert!(page.picked.is_empty() && page.shown().is_empty());
    }
}
