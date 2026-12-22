//! The Screenshots page: everything taken with the screenshot key, by name or
//! day. A click opens one in the viewer, from there it can be edited.

mod names;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

use egui::{Align, Align2, ColorImage, CursorIcon, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};
use rewarp::win_ffi::{copy_picture_to_clipboard, move_to_recycle_bin, reveal_in_explorer};

use super::library::{dropdown, filter_button, open_dropdown};
use super::widgets::{self, forget_menu, menu_item, popup_menu, ItemKind};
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
    /// Only those of this game.
    game: Option<String>,
}

#[derive(Clone)]
struct Shot {
    path: PathBuf,
    made: SystemTime,
    bytes: u64,
    size: (u32, u32),
    /// `None`: nobody gave it a name.
    name: Option<String>,
    /// "Desktop" without a game; empty when it is not known.
    game: String,
}

impl Shot {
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
    Delete(PathBuf),
    Name(PathBuf, String, String),
}

enum Done {
    List(Vec<Shot>),
    Small(PathBuf, Option<ColorImage>),
    Large(PathBuf, Option<ColorImage>),
    /// From here to there.
    Moved(PathBuf, PathBuf),
    Say(&'static str),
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
        Job::Name(path, name, game) => match names::rename(&path, &name, &game) {
            Ok(new) => Done::Moved(path, new),
            Err(_) => Done::Say("Couldn't rename the screenshot"),
        },
        Job::Delete(path) => Done::Say(match move_to_recycle_bin(&path) {
            Ok(()) => "Moved to the recycle bin",
            Err(_) => "Couldn't delete the screenshot",
        }),
    }
}

/// What one is called, by its file alone.
pub(crate) fn title_of(path: &Path) -> String {
    let made = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let secs = made.and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    names::read(path, &names::Games::default()).0.unwrap_or_else(|| rewarp::win_ffi::format_local_datetime(secs))
}

/// Newest first.
fn shots_in(folder: &Path) -> Vec<Shot> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let known = names::Games::load();
    let shot = |path: PathBuf, meta: std::fs::Metadata| {
        let (name, game) = names::read(&path, &known);
        let size = image::image_dimensions(&path).unwrap_or_default();
        Some(Shot { made: meta.modified().ok()?, bytes: meta.len(), size, name, game, path })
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

    /// Those of the chosen game.
    fn shown(&self) -> Vec<Shot> {
        let wanted = |s: &&Shot| self.game.as_ref().is_none_or(|g| *g == s.game);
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

    fn delete(&mut self, path: PathBuf) {
        if self.large.as_ref().is_some_and(|l| l.path == path) {
            match self.beside(&path, 1).or_else(|| self.beside(&path, -1)) {
                Some(next) => self.open(next),
                None => self.large = None,
            }
        }
        if let Some(list) = &mut self.list {
            list.retain(|s| s.path != path);
        }
        self.small.remove(&path);
        self.ask(Job::Delete(path));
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
                    self.list = Some(list);
                }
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
                    for shot in self.list.iter_mut().flatten().filter(|s| s.path == from) {
                        (shot.name, _) = names::read(&to, &names::Games::default());
                        shot.path.clone_from(&to);
                    }
                }
                Done::Say(words) => says = Some(words),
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

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, now_secs: f64) {
    let ctx = ui.ctx().clone();
    let folder = Path::new(&state.snapshot.config.library.folder).join("Screenshots");
    let newest = state.snapshot.news.screenshot.clone();
    let page = &mut state.clean.screenshots;
    page.frame += 1;
    // Something may have been edited in another window meanwhile.
    let focused = ctx.input(|i| i.focused);
    let came_back = focused && !std::mem::replace(&mut page.focused, focused);
    if page.work.is_none() || page.newest != newest || came_back {
        page.work.get_or_insert_with(|| Work::start(&ctx));
        page.newest = newest;
        page.ask(Job::List(folder.clone()));
    }
    if let Some(words) = page.take(&ctx) {
        state.banner = Some((tr_ui(words).to_owned(), now_secs));
    }
    header(ui, state, &folder);
    ui.add_space(space::XL);
    let shots = state.clean.screenshots.list.is_some().then(|| state.clean.screenshots.shown());
    match shots {
        Some(shots) if shots.is_empty() => none_yet(ui, state),
        Some(shots) => widgets::page_scroll(ui, "clean_screenshots", |ui| grid(ui, state, &shots)),
        None => {}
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
        game_filter(&mut right, &mut state.clean.screenshots);
    });
}

/// Shown once there are pictures of more than one game.
fn game_filter(ui: &mut Ui, page: &mut Screenshots) {
    let mut games: Vec<&String> = page.list.iter().flatten().map(|s| &s.game).filter(|g| !g.is_empty()).collect();
    games.sort_unstable();
    games.dedup();
    if games.len() < 2 && page.game.is_none() {
        return;
    }
    let label = |game: &str| tr_ui(super::game_label(game)).to_owned();
    let shown = page.game.as_ref().map_or_else(|| tr_ui("All games").to_owned(), |g| label(g));
    let mut items = vec![(None, tr_ui("All games").to_owned(), page.game.is_none())];
    items.extend(games.into_iter().map(|g| (Some(g.clone()), label(g), page.game.as_ref() == Some(g))));
    let button = filter_button(ui, &shown, page.game.is_some());
    if button.clicked() {
        open_dropdown(ui, "screenshot_games");
    }
    if let Some(pick) = dropdown(ui, "screenshot_games", button.rect, 220.0, &items) {
        page.game = pick;
    }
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

fn grid(ui: &mut Ui, state: &mut RewarpUiState, shots: &[Shot]) {
    let cols = ((ui.available_width() + GAP) / (240.0 + GAP)).floor().clamp(2.0, 6.0) as usize;
    let w = (ui.available_width() - GAP * (cols - 1) as f32) / cols as f32;
    let pic_h = (w * 9.0 / 16.0).round();
    let row_h = pic_h + INFO_H + GAP;
    let rows = shots.len().div_ceil(cols);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), rows as f32 * row_h), Sense::hover());
    // Only the rows one can see.
    let seen = ui.clip_rect();
    let first = ((seen.top() - all.top()) / row_h).floor().max(0.0) as usize;
    let last = (((seen.bottom() - all.top()) / row_h).ceil().max(0.0) as usize).min(rows);
    for row in first..last {
        for (col, shot) in shots.iter().skip(row * cols).take(cols).enumerate() {
            let at = all.min + Vec2::new(col as f32 * (w + GAP), row as f32 * row_h);
            card(ui, state, shot, Rect::from_min_size(at, Vec2::new(w, pic_h + INFO_H)), pic_h);
        }
    }
}

fn card(ui: &mut Ui, state: &mut RewarpUiState, shot: &Shot, r: Rect, pic_h: f32) {
    let resp = ui.interact(r, Id::new(("screenshot", &shot.path)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect_filled(r, Rounding::same(radius::MD), if resp.hovered() { color::HOVER } else { color::SURFACE });
    let picture = state.clean.screenshots.small(&shot.path);
    editor::picture(ui, Rect::from_min_size(r.min, Vec2::new(r.width(), pic_h)), picture.as_ref(), None);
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
    if resp.clicked() {
        state.clean.screenshots.open(shot.path.clone());
    } else if resp.secondary_clicked() {
        if let Some(at) = resp.interact_pointer_pos() {
            forget_menu(ui.ctx(), Id::new(MENU));
            state.clean.screenshots.menu = Some((shot.path.clone(), at));
        }
    }
}

fn menu(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.clean.screenshots;
    let Some((path, at)) = page.menu.clone() else { return };
    let mut chosen = None;
    let close = popup_menu(ctx, Id::new(MENU), at, 200.0, |ui| {
        for (n, (label, kind)) in [
            ("Open", ItemKind::Primary),
            ("Edit", ItemKind::Normal),
            ("Copy", ItemKind::Normal),
            ("Show in folder", ItemKind::Normal),
            ("Delete", ItemKind::Danger),
        ]
        .into_iter()
        .enumerate()
        {
            if menu_item(ui, label, kind, None) {
                chosen = Some(n);
            }
        }
    });
    let title = page.list.iter().flatten().find(|s| s.path == path).map(Shot::title).unwrap_or_default();
    match chosen {
        Some(0) => page.open(path),
        Some(1) => {
            state.photo = Some(Box::new(crate::ui::photo::PhotoEditor::open(ctx, path, title)));
        }
        Some(2) => page.ask(Job::Copy(path)),
        Some(3) => reveal(path),
        Some(_) => page.delete(path),
        None if close => {}
        None => return,
    }
    forget_menu(ctx, Id::new(MENU));
    state.clean.screenshots.menu = None;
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
    };
    let wish = still::show(ctx, state, &mut open.still, &about, picture.as_ref(), now);
    let page = &mut state.clean.screenshots;
    page.large = Some(open);
    let title = shot.title();
    let path = shot.path;
    match wish {
        Some(Wish::Close) => page.large = None,
        Some(Wish::Step(n)) => {
            if let Some(next) = page.beside(&path, n) {
                page.open(next);
            }
        }
        Some(Wish::Copy) => page.ask(Job::Copy(path)),
        Some(Wish::Delete) => page.delete(path),
        Some(Wish::Reveal) => reveal(path),
        Some(Wish::Name(name)) => page.ask(Job::Name(path, name, shot.game)),
        Some(Wish::Edit) => state.photo = Some(Box::new(crate::ui::photo::PhotoEditor::open(ctx, path, title))),
        None => {}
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
        };
        let mut page = Screenshots { list: Some((0..3).map(shot).collect()), ..Default::default() };
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("1.png".into()));
        assert_eq!(page.beside(Path::new("0.png"), -1), None);
        page.open("1.png".into());
        page.delete("1.png".into());
        assert_eq!(page.large.as_ref().unwrap().path, Path::new("2.png"), "the next one takes its place");
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("2.png".into()));
        page.game = Some("Doom".into());
        assert_eq!(page.shown().len(), 1);
        assert_eq!(page.beside(Path::new("0.png"), 1), None);
    }
}
