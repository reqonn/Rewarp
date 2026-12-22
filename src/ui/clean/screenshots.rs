//! The Screenshots page: everything taken with the screenshot key, by name or
//! day. A click opens one in the viewer, from there it can be edited.

pub(super) mod deleted;
mod names;
mod picked;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

use egui::{Align, Align2, ColorImage, CursorIcon, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};
use rewarp::win_ffi::{copy_picture_to_clipboard, move_to_recycle_bin, reveal_in_explorer};
use rewarp::shot_trash;

use super::library::{dropdown, filter_button, open_dropdown};
use super::widgets::{self, forget_menu, popup_menu};
use crate::state::RewarpUiState;
use crate::ui::editor;
use crate::ui::viewer::still::{self, Still, Wish};
use crate::ui::tr_ui;

const GAP: f32 = 16.0;
const INFO_H: f32 = 62.0;
const MENU: &str = "screenshot_menu";
/// Size of the small pictures in memory.
const SMALL: u32 = 480;
/// The largest side the graphics card is given.
const LARGE: u32 = 4096;
/// Small pictures kept, besides those one can see.
const KEPT: usize = 60;

/// The page, as long as it is open.
#[derive(Default)]
pub struct Screenshots {
    work: Option<Work>,
    /// `None` until the folder was read.
    list: Option<Vec<Shot>>,
    small: HashMap<PathBuf, Small>,
    frame: u64,
    /// The newest one when the folder was read last.
    newest: Option<String>,
    large: Option<Large>,
    menu: Option<(PathBuf, Pos2)>,
    focused: bool,
    only: Only,
    picked: picked::Picked,
    /// Those in the Trash, for its page, and when they were looked up.
    deleted: Option<Vec<Shot>>,
    looked: f64,
}

/// Which ones are shown.
#[derive(Debug, Clone, Default, PartialEq)]
enum Only {
    #[default]
    All,
    Favorites,
    Game(String),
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

/// What the thread of the page is told to do. It ends with the page.
enum Job {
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

enum Done {
    List(Vec<Shot>),
    Deleted(Vec<Shot>),
    Small(PathBuf, Option<ColorImage>),
    Large(PathBuf, Option<ColorImage>),
    /// From here to there.
    Moved(PathBuf, PathBuf),
    Say(&'static str),
    Nothing,
}

struct Work {
    jobs: Sender<Job>,
    done: Receiver<Done>,
}

impl Work {
    fn start(ctx: &egui::Context) -> Self {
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

    fn ask(&self, job: Job) {
        // Only fails when the thread is gone, and then the page is too.
        let _ = self.jobs.send(job);
    }
}

fn run(job: Job) -> Done {
    match job {
        Job::List(folder) => Done::List(shots_in(&folder)),
        Job::Small(path) => {
            let small = read(&path, SMALL);
            Done::Small(path, small)
        }
        Job::Large(path) => {
            let large = read(&path, LARGE);
            Done::Large(path, large)
        }
        Job::Copy(path) => Done::Say(if copy(&path) { "Copied" } else { "Couldn't copy the screenshot" }),
        Job::Favorite(path, on) => {
            names::set_favorite(&path, on);
            Done::Nothing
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
            let gone = paths.iter().filter(|p| move_to_recycle_bin(p).is_ok()).count();
            if gone == paths.len() { Done::Nothing } else { Done::Say("Couldn't delete the screenshot") }
        }
    }
}

/// What one is called, by its file alone.
pub(crate) fn title_of(path: &Path) -> String {
    let made = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let secs = made.and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    names::read(path, &names::Notes::default()).0.unwrap_or_else(|| rewarp::win_ffi::format_local_datetime(secs))
}

/// Newest first.
fn shots_in(folder: &Path) -> Vec<Shot> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let known = names::Notes::load();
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
    let rgba = picture.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

fn copy(path: &Path) -> bool {
    let Ok(picture) = image::open(path) else { return false };
    let mut picture = picture.into_rgba8();
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let png = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { std::fs::read(path).unwrap_or_default() } else { Vec::new() };
    copy_picture_to_clipboard(picture.width(), picture.height(), picture.as_raw(), &png)
}

impl Screenshots {
    /// The picture at `n` places from this one.
    fn beside(&self, path: &Path, n: isize) -> Option<PathBuf> {
        let list = self.shown();
        let at = list.iter().position(|s| s.path == path)?;
        list.get(at.checked_add_signed(n)?).map(|s| s.path.clone())
    }

    /// Those that are chosen at the top.
    fn shown(&self) -> Vec<Shot> {
        let wanted = |s: &&Shot| match &self.only {
            Only::All => true,
            Only::Favorites => s.favorite,
            Only::Game(game) => *game == s.game,
        };
        self.list.iter().flatten().filter(wanted).cloned().collect()
    }

    pub(in crate::ui) fn is_showing_one(&self) -> bool {
        self.large.is_some()
    }

    /// The file has changed.
    pub(in crate::ui) fn refresh(&mut self, path: &Path) {
        self.small.remove(path);
        self.newest = Some(String::new());
        if self.large.as_ref().is_some_and(|l| l.path == path) {
            self.ask(Job::Large(path.to_owned()));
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
        self.ask(Job::Favorite(path.to_owned(), on));
    }

    fn delete(&mut self, paths: &[PathBuf]) {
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
                    for old in self.list.iter().flatten() {
                        if list.iter().any(|new| new.path == old.path && new.bytes != old.bytes) {
                            self.small.remove(&old.path);
                        }
                    }
                    self.picked.only_from(&list);
                    self.list = Some(list);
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
fn caption(ui: &mut Ui, state: &mut RewarpUiState, shot: &Shot, r: Rect, pic_h: f32) {
    let left = r.left() + space::MD;
    let top = r.top() + pic_h;
    let title = widgets::fit(ui, &shot.title(), text::title(), r.width() - space::MD * 2.0);
    ui.painter().text(Pos2::new(left, top + 20.0), Align2::LEFT_CENTER, title, text::title(), color::TEXT);
    let ago = RewarpUiState::format_relative_unix(shot.unix());
    let ago = tr_ui(&ago);
    let (line, at) = if shot.game.is_empty() {
        (ago.to_owned(), left)
    } else {
        let icon = Rect::from_min_size(Pos2::new(left, top + 34.0), Vec2::splat(16.0));
        crate::ui::paint_game_badge(ui, state, icon, &shot.game, color::TEXT_DIM);
        (format!("{}  ·  {ago}", tr_ui(super::game_label(&shot.game))), icon.right() + 7.0)
    };
    let line = widgets::fit(ui, &line, text::body(), r.right() - space::MD - at);
    ui.painter().text(Pos2::new(at, top + 42.0), Align2::LEFT_CENTER, line, text::body(), color::TEXT_DIM);
}

fn folder_of(state: &RewarpUiState) -> PathBuf {
    Path::new(&state.snapshot.config.library.folder).join("Screenshots")
}

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let ctx = ui.ctx().clone();
    let folder = folder_of(state);
    let newest = state.snapshot.news.screenshot.clone();
    let page = &mut state.clean.screenshots;
    page.frame += 1;
    // Something may have been edited in another window meanwhile.
    let focused = ctx.input(|i| i.focused);
    let came_back = focused && !std::mem::replace(&mut page.focused, focused);
    if page.work.is_none() || page.newest != newest || came_back {
        page.start(&ctx);
        page.newest = newest;
        page.ask(Job::List(folder.clone()));
    }
    if let Some(words) = page.take(&ctx) {
        state.banner = Some((tr_ui(words).to_owned(), now_secs));
    }
    header(ui, state, &folder);
    ui.add_space(space::XL);
    let shots = state.clean.screenshots.list.is_some().then(|| state.clean.screenshots.shown());
    let mut hit = false;
    let page = &mut state.clean.screenshots;
    if let Some(shots) = shots.as_deref().filter(|_| page.large.is_none() && page.menu.is_none() && state.photo.is_none() && !ctx.wants_keyboard_input()) {
        picked::keys(ui, page, shots);
    }
    match shots {
        Some(shots) if shots.is_empty() && state.clean.screenshots.only == Only::Favorites => no_favorites(ui),
        Some(shots) if shots.is_empty() => none_yet(ui, state),
        Some(shots) => widgets::page_scroll(ui, "clean_screenshots", |ui| hit = grid(ui, state, &shots)),
        None => {}
    }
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
}

fn header(ui: &mut Ui, state: &mut RewarpUiState, folder: &Path) {
    widgets::above_scroll(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(r.left_top(), Align2::LEFT_TOP, tr_ui("Screenshots"), text::heading(), color::TEXT);
        if state.clean.screenshots.list.is_some() {
            let count = state.clean.screenshots.shown().len();
            let line = format!("{count} {}", tr_ui(if count == 1 { "picture" } else { "pictures" }));
            ui.painter().text(Pos2::new(r.left(), r.bottom() + 1.5), Align2::LEFT_BOTTOM, line, text::body(), color::TEXT_MUTED);
        }
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        if right.add(Button::secondary(tr_ui("Open folder")).icon(icons::FOLDER_OPEN)).clicked() {
            let folder = folder.to_string_lossy().into_owned();
            std::thread::spawn(move || reveal_in_explorer(&folder));
        }
        right.add_space(space::SM);
        filter(&mut right, &mut state.clean.screenshots);
    });
}

/// Shown once there is something to choose from.
fn filter(ui: &mut Ui, page: &mut Screenshots) {
    let mut games: Vec<&String> = page.list.iter().flatten().map(|s| &s.game).filter(|g| !g.is_empty()).collect();
    games.sort_unstable();
    games.dedup();
    let any_favorite = page.list.iter().flatten().any(|s| s.favorite);
    if games.len() < 2 && !any_favorite && page.only == Only::All {
        return;
    }
    let label = |only: &Only| match only {
        Only::All => tr_ui("All screenshots").to_owned(),
        Only::Favorites => tr_ui("Favorites").to_owned(),
        Only::Game(game) => tr_ui(super::game_label(game)).to_owned(),
    };
    let choices = [Only::All, Only::Favorites].into_iter().chain(games.into_iter().cloned().map(Only::Game));
    let items: Vec<(Only, String, bool)> = choices.map(|o| (o.clone(), label(&o), page.only == o)).collect();
    let button = filter_button(ui, &label(&page.only), page.only != Only::All);
    if button.clicked() {
        open_dropdown(ui, "screenshot_filter");
    }
    if let Some(pick) = dropdown(ui, "screenshot_filter", button.rect, 220.0, &items) {
        page.only = pick;
    }
}

fn no_favorites(ui: &mut Ui) {
    ui.add_space(space::XXL * 4.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(tr_ui("No favorites yet")).font(text::title()).color(color::TEXT));
    });
}

fn none_yet(ui: &mut Ui, state: &RewarpUiState) {
    let key = &state.snapshot.config.keys.screenshot;
    ui.add_space(space::XXL * 4.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(tr_ui("No screenshots yet")).font(text::title()).color(color::TEXT));
        ui.add_space(space::XS);
        ui.label(RichText::new(tr_ui("Press this key anywhere to take one")).font(text::body()).color(color::TEXT_MUTED));
        ui.add_space(space::MD);
        let (r, _) = ui.allocate_exact_size(Vec2::new(widgets::keycap_width(ui, key), 28.0), Sense::hover());
        widgets::keycap(ui, r.left_center(), key);
    });
}

/// How many beside each other, and how wide.
fn columns(ui: &Ui) -> (usize, f32) {
    let cols = ((ui.available_width() + GAP) / (240.0 + GAP)).floor().clamp(2.0, 6.0) as usize;
    (cols, (ui.available_width() - GAP * (cols - 1) as f32) / cols as f32)
}

/// True when one was clicked.
fn grid(ui: &mut Ui, state: &mut RewarpUiState, shots: &[Shot]) -> bool {
    let (cols, w) = columns(ui);
    let pic_h = (w * 9.0 / 16.0).round();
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
    ui.painter().rect_filled(r, Rounding::same(radius::MD), if resp.hovered() { color::HOVER } else { color::SURFACE });
    let picture = state.clean.screenshots.small(&shot.path);
    let place = Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h));
    preview(ui, place, picture.as_ref(), shot.size);
    let page = &mut state.clean.screenshots;
    let (on, choosing) = (page.picked.has(&shot.path), !page.picked.is_empty());
    if choosing && !on {
        // Those that are chosen stand out.
        ui.painter().rect_filled(place, Rounding { nw: radius::MD, ne: radius::MD, sw: 0.0, se: 0.0 }, egui::Color32::from_black_alpha(90));
    }
    let over = ui.rect_contains_pointer(r);
    let corner = |right: bool| Rect::from_min_size(Pos2::new(if right { r.right() - 38.0 } else { r.left() + 6.0 }, r.top() + 6.0), Vec2::splat(32.0));
    let tick = ui.interact(corner(false), Id::new(("screenshot_tick", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if over || choosing {
        widgets::tick_box(ui.painter(), tick.rect.center(), on, tick.hovered());
    }
    let star = ui.interact(corner(true), Id::new(("screenshot_star", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if over || shot.favorite {
        widgets::card_star(ui.painter(), star.rect.center(), shot.favorite, star.hovered());
    }
    if on {
        ui.painter().rect_stroke(r.shrink(1.0), Rounding::same(radius::MD), egui::Stroke::new(2.0_f32, color::ACCENT_DEFAULT));
    }
    caption(ui, state, shot, r, pic_h);
    let page = &mut state.clean.screenshots;
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let clicked = resp.clicked();
    if tick.clicked() || clicked && (ctrl || shift || choosing) {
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
fn preview(ui: &Ui, place: Rect, picture: Option<&TextureHandle>, size: (u32, u32)) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let fills = ((w / h) / (place.width() / place.height()) - 1.0).abs() < 0.08 && w >= place.width();
    let Some(texture) = picture.filter(|_| !fills) else {
        return editor::picture(ui, place, picture, None);
    };
    let round = Rounding { nw: radius::MD, ne: radius::MD, sw: 0.0, se: 0.0 };
    ui.painter().rect_filled(place, round, color::INSET);
    let room = place.shrink(10.0);
    let scale = (room.width() / w).min(room.height() / h).min(1.0 / ui.ctx().pixels_per_point());
    let r = Rect::from_center_size(place.center(), Vec2::new(w, h) * scale);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    crate::art::paint_rounded_image(ui.painter(), texture.id(), r, Rounding::same(4.0), whole, egui::Color32::WHITE);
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
        Wish::Delete => page.delete(&[path]),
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
        blocked: false,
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
        page.delete(&["1.png".into()]);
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
        page.only = Only::Game("Doom".into());
        assert_eq!(page.shown().len(), 1);
        assert_eq!(page.beside(Path::new("0.png"), 1), None);
        page.only = Only::Favorites;
        assert!(page.shown().is_empty());
        page.star(Path::new("2.png"));
        assert_eq!(page.shown()[0].path, Path::new("2.png"));
        page.delete_picked();
        assert!(page.picked.is_empty() && page.shown().is_empty());
    }
}
