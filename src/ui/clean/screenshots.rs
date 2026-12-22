//! The Screenshots page: everything taken with the screenshot key, large on a
//! click, to copy, find in its folder or delete.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::SystemTime;

use egui::{Align, Align2, Color32, ColorImage, CursorIcon, Id, Key, Layout, Pos2, Rect, RichText, Rounding, Sense, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::ui_kit::button::right_aligned_row;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, modal, Button};
use rewarp::win_ffi::{copy_picture_to_clipboard, move_to_recycle_bin, reveal_in_explorer};

use super::widgets::{self, forget_menu, menu_item, popup_menu, ItemKind};
use crate::state::RewarpUiState;
use crate::ui::editor;
use crate::ui::tr_ui;

const GAP: f32 = 16.0;
const INFO_H: f32 = 40.0;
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
}

#[derive(Clone)]
struct Shot {
    path: PathBuf,
    made: SystemTime,
}

struct Small {
    /// `None` while it is read, or when it cannot be.
    picture: Option<TextureHandle>,
    seen: u64,
}

struct Large {
    path: PathBuf,
    picture: Option<TextureHandle>,
}

/// What the thread of the page is told to do. It ends with the page.
enum Job {
    List(PathBuf),
    Small(PathBuf),
    Large(PathBuf),
    Copy(PathBuf),
    Delete(PathBuf),
}

enum Done {
    List(Vec<Shot>),
    Small(PathBuf, Option<ColorImage>),
    Large(PathBuf, Option<ColorImage>),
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
        Job::Delete(path) => Done::Say(match move_to_recycle_bin(&path) {
            Ok(()) => "Moved to the recycle bin",
            Err(_) => "Couldn't delete the screenshot",
        }),
    }
}

/// Newest first.
fn shots_in(folder: &Path) -> Vec<Shot> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut list: Vec<Shot> = files
        .filter(|f| rewarp::editor::media::is_picture(&f.path()))
        .filter_map(|f| Some(Shot { path: f.path(), made: f.metadata().and_then(|m| m.modified()).ok()? }))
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
        let list = self.list.as_ref()?;
        let at = list.iter().position(|s| s.path == path)?;
        list.get(at.checked_add_signed(n)?).map(|s| s.path.clone())
    }

    fn ask(&self, job: Job) {
        if let Some(work) = &self.work {
            work.ask(job);
        }
    }

    fn open(&mut self, path: PathBuf) {
        self.ask(Job::Large(path.clone()));
        self.large = Some(Large { path, picture: None });
    }

    fn delete(&mut self, path: PathBuf) {
        if self.large.as_ref().is_some_and(|l| l.path == path) {
            self.large = None;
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
                Done::List(list) => self.list = Some(list),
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
    if page.work.is_none() || page.newest != newest {
        page.work.get_or_insert_with(|| Work::start(&ctx));
        page.newest = newest;
        page.ask(Job::List(folder.clone()));
    }
    if let Some(words) = page.take(&ctx) {
        state.banner = Some((tr_ui(words).to_owned(), now_secs));
    }
    header(ui, state, &folder);
    ui.add_space(space::XL);
    let shots = state.clean.screenshots.list.clone();
    match shots {
        Some(shots) if shots.is_empty() => none_yet(ui, state),
        Some(shots) => widgets::page_scroll(ui, "clean_screenshots", |ui| grid(ui, state, &shots)),
        None => {}
    }
    state.clean.screenshots.tidy();
    menu(&ctx, state);
    large(&ctx, state);
}

fn header(ui: &mut Ui, state: &RewarpUiState, folder: &Path) {
    widgets::above_scroll(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(r.left_top(), Align2::LEFT_TOP, tr_ui("Screenshots"), text::heading(), color::TEXT);
        if let Some(list) = &state.clean.screenshots.list {
            let line = format!("{} {}", list.len(), tr_ui(if list.len() == 1 { "picture" } else { "pictures" }));
            ui.painter().text(Pos2::new(r.left(), r.bottom() + 1.5), Align2::LEFT_BOTTOM, line, text::body(), color::TEXT_MUTED);
        }
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        if right.add(Button::secondary(tr_ui("Open folder")).icon(icons::FOLDER_OPEN)).clicked() {
            let folder = folder.to_string_lossy().into_owned();
            std::thread::spawn(move || reveal_in_explorer(&folder));
        }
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
    let middle = r.bottom() - INFO_H / 2.0;
    let made = shot.made.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let ago = ui.painter().layout_no_wrap(RewarpUiState::format_relative_unix(made), text::caption(), color::TEXT_DIM);
    let left = r.left() + space::MD;
    let name = widgets::fit(ui, &source(&shot.path), text::label(), r.width() - space::MD * 3.0 - ago.size().x);
    ui.painter().text(Pos2::new(left, middle), Align2::LEFT_CENTER, name, text::label(), color::TEXT);
    let right = Pos2::new(r.right() - space::MD - ago.size().x, middle - ago.size().y / 2.0);
    ui.painter().galley(right, ago, color::TEXT_DIM);
    if resp.clicked() {
        state.clean.screenshots.open(shot.path.clone());
    } else if resp.secondary_clicked() {
        if let Some(at) = resp.interact_pointer_pos() {
            forget_menu(ui.ctx(), Id::new(MENU));
            state.clean.screenshots.menu = Some((shot.path.clone(), at));
        }
    }
}

/// "Fortnite" of "Fortnite 2026-12-22 05-48-01.png"; other names stay whole.
fn source(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let date_from = name.char_indices().find(|(i, _)| {
        let digits = name[*i..].as_bytes();
        name[..*i].ends_with(' ') && digits.len() >= 10 && digits[4] == b'-' && digits[7] == b'-' && digits[..4].iter().all(u8::is_ascii_digit)
    });
    let source = date_from.map_or(&*name, |(i, _)| name[..i].trim());
    if source == "Desktop" { tr_ui("Desktop").to_owned() } else { source.to_owned() }
}

fn menu(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.clean.screenshots;
    let Some((path, at)) = page.menu.clone() else { return };
    let mut chosen = None;
    let close = popup_menu(ctx, Id::new(MENU), at, 200.0, |ui| {
        for (n, (label, kind)) in [
            ("Open", ItemKind::Primary),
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
    match chosen {
        Some(0) => page.open(path),
        Some(1) => page.ask(Job::Copy(path)),
        Some(2) => reveal(path),
        Some(_) => page.delete(path),
        None if close => {}
        None => return,
    }
    forget_menu(ctx, Id::new(MENU));
    page.menu = None;
}

fn reveal(path: PathBuf) {
    std::thread::spawn(move || reveal_in_explorer(&path.to_string_lossy()));
}

/// One picture, as large as the window allows. The arrow keys go to the next.
fn large(ctx: &egui::Context, state: &mut RewarpUiState) {
    let page = &mut state.clean.screenshots;
    let Some(large) = &page.large else { return };
    let path = large.path.clone();
    let picture = large.picture.clone();
    // Shown until the large one is there.
    let small = page.small.get(&path).and_then(|s| s.picture.clone());
    let shown = picture.or(small);
    let room = ctx.screen_rect().size() - Vec2::new(120.0, 180.0);
    let (clicked, dismissed) = modal(ctx, Id::new("screenshot_large"), room.x.max(300.0), |ui| {
        let (place, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), room.y.max(120.0) - 40.0), Sense::hover());
        if let Some(t) = &shown {
            let fit = (place.width() / t.size_vec2().x).min(place.height() / t.size_vec2().y);
            let r = Rect::from_center_size(place.center(), t.size_vec2() * fit);
            crate::art::paint_rounded_image(ui.painter(), t.id(), r, Rounding::same(radius::SM), WHOLE, Color32::WHITE);
        }
        ui.add_space(space::LG);
        let buttons = vec![
            Button::secondary(tr_ui("Delete")).icon(icons::TRASH),
            Button::secondary(tr_ui("Show in folder")).icon(icons::FOLDER_OPEN),
            Button::accent(tr_ui("Copy")).icon(icons::COPY),
        ];
        right_aligned_row(ui, buttons)
    });
    let step = ctx.input(|i| i.key_pressed(Key::ArrowRight) as isize - i.key_pressed(Key::ArrowLeft) as isize);
    match clicked {
        Some(0) => page.delete(path),
        Some(1) => reveal(path),
        Some(_) => page.ask(Job::Copy(path)),
        None if dismissed => page.large = None,
        None if step != 0 => {
            if let Some(next) = page.beside(&path, step) {
                page.open(next);
            }
        }
        None => {}
    }
}

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_says_where_it_was_taken() {
        for (file, want) in [
            ("Fortnite 2026-12-22 05-48-01.png", "Fortnite"),
            ("Counter-Strike 2 2026-12-22 05-48-01 (2).png", "Counter-Strike 2"),
            ("holiday.png", "holiday"),
            ("Ωμέγα 12 2026-12-22 05-48-01.png", "Ωμέγα 12"),
            ("2026-12-22.png", "2026-12-22"),
        ] {
            assert_eq!(source(Path::new(file)), want, "{file}");
        }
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
        let shot = |n: u64| Shot { path: format!("{n}.png").into(), made: SystemTime::UNIX_EPOCH };
        let mut page = Screenshots { list: Some((0..3).map(shot).collect()), ..Default::default() };
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("1.png".into()));
        assert_eq!(page.beside(Path::new("0.png"), -1), None);
        page.open("1.png".into());
        page.delete("1.png".into());
        assert!(page.large.is_none());
        assert_eq!(page.beside(Path::new("0.png"), 1), Some("2.png".into()));
    }
}
