//! Pictures in a video: they are edited in the photo editor, which opens over
//! this one, and are changed here as soon as they are saved there. Also the
//! menu of the files in the panel.

use std::path::{Path, PathBuf};

use egui::{Context, Id, Pos2};
use rewarp::editor::{media, Hides, Media, Part, Project};
use rewarp::photo::{Area, Cover, Photo};

use super::{drafts, stem, Added, Editor};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::photo::{hidden_areas, Before, Drawing, PhotoEditor, AREA, DRAWING};
use crate::ui::tr_ui;

const MENU: &str = "editor_media_menu";

/// Something that was drawn over the video.
pub(super) fn is_drawing(m: &Media) -> bool {
    m.still && Path::new(&m.path).file_name().is_some_and(|n| n.to_string_lossy().starts_with(DRAWING))
}

impl Editor {
    pub(super) fn open_media_menu(&mut self, ctx: &Context, media: usize, at: Pos2) {
        forget_menu(ctx, Id::new(MENU));
        self.preview.pause();
        self.media_menu = Some((media, at));
    }

    /// Opens a picture or a drawing with its tools.
    pub(super) fn edit_still(&mut self, p: &Part) {
        if self.h.now().media.get(p.media).is_some_and(is_drawing) {
            self.draw = Some(Some(p.id));
        } else {
            self.edit_picture = Some(p.media);
        }
    }

    /// The Draw button: goes on with the drawing that is selected, or begins a
    /// new one.
    pub(super) fn draw_here(&mut self) {
        let p = self.h.now();
        let t = self.preview.pos();
        let old = self.sel.and_then(|id| p.layer(id)).filter(|l| p.layer_shows(l, t) && l.part.hides.is_none() && is_drawing(&p.media[l.part.media]));
        self.draw = Some(old.map(|l| l.part.id));
    }

    /// Whether a part has its own place in the frame: something drawn.
    pub(super) fn is_drawn(&self, p: &Part) -> bool {
        p.hides.is_some() || self.h.now().media.get(p.media).is_some_and(is_drawing)
    }

    pub(super) fn picture_moved(&self, p: &Part) -> bool {
        let back = self.h.now().settled(p, self.is_drawn(p));
        (back.zoom, back.pos, back.turn) != (p.zoom, p.pos, p.turn)
    }

    pub(super) fn reset_picture(&mut self, id: u64) {
        let Some(drawn) = self.h.now().any(id).map(|p| self.is_drawn(p)) else { return };
        self.h.edit("reset", |p| {
            let Some(back) = p.any(id).map(|q| p.settled(q, drawn)) else { return };
            if let Some(q) = p.any_mut(id) {
                *q = back;
            }
        });
        self.h.settle();
    }

    /// What was drawn goes on top of what is there at that time, or takes the
    /// place of the old drawing. Only as large as it is, so it can be taken hold
    /// of. Areas that hide the video become parts of their own below it.
    pub(crate) fn drawing_saved(&mut self, d: &Drawing, file: &Path, photo: &Photo) {
        let path = file.to_string_lossy().into_owned();
        let (rest, areas) = hidden_areas(photo);
        let ink = rest.ink().map(|a| share_of(a, rest.size));
        self.drawings.insert(path.clone(), rest);
        let picture = |path: String, name: &str| Media::picture(path, tr_ui(name).to_owned(), photo.size.0, photo.size.1);
        let (drawing, blur) = (picture(path, "Drawing"), picture(file.with_file_name(AREA).to_string_lossy().into_owned(), "Blur"));
        let tall = photo.size.1.max(1) as f32;
        let areas: Vec<([f32; 4], Hides)> = areas.iter().map(|m| (share_of(m.area(), photo.size), Hides { soft: m.cover == Cover::Soft, much: m.width / tall })).collect();
        let sel = self.h.edit("drawing", |p| put_drawing(p, d.part, d.at, ink.map(|ink| (drawing, ink)), blur, &areas));
        self.h.settle();
        self.sel = sel;
        self.sync(false);
    }

    /// The photo editor has saved a copy for this project.
    pub(crate) fn picture_saved(&mut self, ctx: &Context, from: &Path, to: &Path) {
        let from = from.to_string_lossy().into_owned();
        let look = move |p: &Path| media::picture(p, &stem(p)).map(|m| Added::Edited(from, m));
        self.look_up(ctx, look, to.to_string_lossy().into_owned());
    }
}

/// An area of the frame as left, top, width and height, each a share of it.
fn share_of([l, t, r, b]: Area, size: (u32, u32)) -> [f32; 4] {
    // A thin line still has something to hold on to.
    const LEAST: f32 = 40.0;
    let side = |low: f32, high: f32, all: u32| {
        let all = all.max(1) as f32;
        let more = ((LEAST - (high - low)) / 2.0).max(2.0);
        let (low, high) = ((low - more).max(0.0), (high + more).min(all));
        (low / all, (high - low).max(1.0) / all)
    };
    let ((x, w), (y, h)) = (side(l, r, size.0), side(t, b, size.1));
    [x, y, w, h]
}

/// The track right above all that shows between two times.
fn free_lane(p: &Project, from: f64, to: f64) -> usize {
    p.layers.iter().filter(|l| l.at < to - 0.001 && from < l.end() - 0.001).map(|l| l.lane).max().unwrap_or(0) + 1
}

/// Puts what was drawn into the video. Returns what is selected then.
fn put_drawing(p: &mut Project, old: Option<u64>, at: f64, drawing: Option<(Media, [f32; 4])>, blur: Media, areas: &[([f32; 4], Hides)]) -> Option<u64> {
    let place = |p: &mut Project, id: u64, piece: [f32; 4], hides: Option<Hides>| {
        if let Some(q) = p.any_mut(id) {
            (q.crop, q.hides) = (Some(piece), hides);
            (q.zoom, q.pos) = (1.0, q.home());
        }
    };
    let left = p.total() - at;
    let secs = if left > 0.5 { left.min(3.0) } else { 3.0 };
    let old_at = old.and_then(|id| p.layer(id)).map(|l| (l.at, l.end(), l.lane));
    let (from, to) = old_at.map_or((at, at + secs), |(from, to, _)| (from, to));
    let mut chosen = None;
    for (piece, how) in areas {
        let lane = match old.and_then(|id| p.layer(id)).map(|l| l.lane) {
            // Below the drawing, which makes room.
            Some(lane) => {
                p.layers.iter_mut().filter(|l| l.lane >= lane).for_each(|l| l.lane += 1);
                lane
            }
            None => free_lane(p, from, to),
        };
        let id = p.add_layer(blur.clone(), from, lane);
        if let Some(q) = p.any_mut(id) {
            q.end = q.start + (to - from);
        }
        place(p, id, *piece, Some(*how));
        chosen = Some(id);
    }
    match (old, drawing) {
        (Some(id), Some((m, piece))) => {
            let new = p.import(m);
            let was = p.any_mut(id).map(|q| std::mem::replace(&mut q.media, new));
            was.map(|was| p.forget_media(was));
            place(p, id, piece, None);
            Some(id)
        }
        (None, Some((m, piece))) => {
            let lane = free_lane(p, from, to);
            let id = p.add_layer(m, from, lane);
            if let Some(q) = p.any_mut(id) {
                q.end = q.start + (to - from);
            }
            place(p, id, piece, None);
            Some(id)
        }
        (Some(id), None) => {
            // All of it was taken away.
            p.delete(id);
            chosen
        }
        (None, None) => chosen,
    }
}

/// Opens the photo editor when that was asked for.
pub(super) fn open_asked(ctx: &Context, e: &mut Editor, state: &mut RewarpUiState) {
    open_drawing(ctx, e, state);
    let Some(m) = e.edit_picture.take().and_then(|i| e.h.now().media.get(i)).filter(|m| m.still) else { return };
    let path = PathBuf::from(&m.path);
    if !path.exists() {
        let now = ctx.input(|i| i.time);
        state.banner = Some((tr_ui("This picture cannot be read").to_owned(), now));
        return;
    }
    e.preview.pause();
    let photo = PhotoEditor::open(ctx, path, m.name.clone());
    state.photo = Some(Box::new(photo.for_video(drafts::pictures(&e.id))));
}

/// Opens the tools over the video when that was asked for.
fn open_drawing(ctx: &Context, e: &mut Editor, state: &mut RewarpUiState) {
    let Some(part) = e.draw.take() else { return };
    e.preview.pause();
    let mut video = e.h.now().clone();
    let mut at = e.preview.pos().min((video.total() - 0.01).max(0.0));
    let shape = video.aspect();
    let old = part.and_then(|id| video.layers.iter().position(|l| l.part.id == id)).map(|n| video.layers.remove(n));
    if let Some(l) = old.as_ref().filter(|l| !l.shows(at)) {
        at = l.at;
    }
    let before = old.as_ref().map_or(Before::Nothing, |l| {
        let q = &l.part;
        let file = &video.media[q.media].path;
        let to = video.whole(q, shape);
        let Some(mut photo) = e.drawings.get(file).cloned() else {
            return Before::Picture { file: PathBuf::from(file), piece: q.piece(), to };
        };
        // It may have been moved and made larger since.
        let px = |(x, y): (f32, f32)| [x * photo.size.0 as f32, y * photo.size.1 as f32];
        let (from, now) = (px(q.home()), px((to[0] + to[2] / 2.0, to[1] + to[3] / 2.0)));
        photo.carry(q.zoom, from, now);
        Before::Known(photo)
    });
    let drawing = Drawing { folder: drafts::pictures(&e.id), at, part: old.map(|l| l.part.id), before };
    state.photo = Some(Box::new(PhotoEditor::over(ctx, video, drawing)));
}

pub(super) fn menu(ctx: &Context, e: &mut Editor) {
    let Some((media, at)) = e.media_menu else { return };
    let Some(m) = e.h.now().media.get(media).cloned() else {
        e.media_menu = None;
        return;
    };
    let used = e.h.now().uses(media);
    let (mut add, mut edit, mut reveal, mut remove) = (false, false, false, false);
    let close = popup_menu(ctx, Id::new(MENU), at, 220.0, |ui| {
        add = menu_item(ui, "Add to the video", ItemKind::Primary, None);
        if m.still {
            edit = !is_drawing(&m) && menu_item(ui, "Edit picture", ItemKind::Normal, None);
        }
        reveal = menu_item(ui, "Show in File Explorer", ItemKind::Normal, None);
        if !used {
            menu_divider(ui);
            remove = menu_item(ui, "Remove", ItemKind::Danger, None);
        }
    });
    if !(close || add || edit || reveal || remove) {
        return;
    }
    forget_menu(ctx, Id::new(MENU));
    e.media_menu = None;
    if add {
        e.add_video(m);
    } else if edit {
        e.edit_picture = Some(media);
    } else if reveal {
        std::thread::spawn(move || rewarp::win_ffi::reveal_in_explorer(&m.path));
    } else if remove {
        e.h.edit("forget", |p| p.forget_media(media));
        e.h.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::{put_drawing, share_of};
    use rewarp::editor::{Hides, History, Media, Project};

    #[test]
    fn a_drawing_is_as_large_as_what_was_drawn() {
        let film = Media { secs: 60.0, still: false, ..shot("film", 1920, 1080) };
        let mut p = Project::new(film);
        let shape = p.aspect();
        let one = share_of([192.0, 108.0, 384.0, 216.0], (1920, 1080));
        let first = put_drawing(&mut p, None, 5.0, Some((shot("drawing-1", 1920, 1080), one)), shot("blur", 1920, 1080), &[]).unwrap();
        let q = p.any(first).unwrap().clone();
        let to = p.whole(&q, shape);
        assert!((to[0] - 0.0989).abs() < 0.001 && (to[2] - 0.1021).abs() < 0.001, "{to:?}");
        // Another one at another time goes on the same track, one at the same
        // time above it.
        let place = |p: &Project, id| p.layer(id).map(|l| (l.at, l.end(), l.lane)).unwrap();
        let later = put_drawing(&mut p, None, 20.0, Some((shot("drawing-2", 1920, 1080), one)), shot("blur", 1920, 1080), &[]).unwrap();
        let same = put_drawing(&mut p, None, 6.0, Some((shot("drawing-3", 1920, 1080), one)), shot("blur", 1920, 1080), &[]).unwrap();
        assert_eq!((place(&p, first), place(&p, later).2, place(&p, same).2), ((5.0, 8.0, 1), 1, 2));
        // Hidden areas lie below the drawing they came with, just as long.
        let area = ([0.5, 0.5, 0.2, 0.2], Hides { soft: false, much: 0.03 });
        let again = put_drawing(&mut p, Some(same), 6.0, Some((shot("drawing-4", 1920, 1080), one)), shot("blur", 1920, 1080), &[area]);
        assert_eq!(again, Some(same));
        let blur = p.layers.iter().find(|l| l.part.hides.is_some()).unwrap();
        assert_eq!((blur.at, blur.end(), blur.lane, place(&p, same).2), (6.0, 9.0, 2, 3));
        assert!(p.media.iter().all(|m| m.name != "drawing-3"));
        // With nothing left on it, the drawing goes away.
        assert_eq!(put_drawing(&mut p, Some(later), 20.0, None, shot("blur", 1920, 1080), &[]), None);
        assert!(p.any(later).is_none());
        // A thin line can still be taken hold of.
        assert!(share_of([0.0, 500.0, 1920.0, 502.0], (1920, 1080))[3] * 1080.0 >= 40.0);
    }

    fn shot(name: &str, w: u32, h: u32) -> Media {
        Media::picture(format!("{name}.png"), name.to_owned(), w, h)
    }

    #[test]
    fn an_edited_picture_takes_the_place_of_the_old_one() {
        let mut project = Project::new(shot("a", 800, 600));
        project.add_media(shot("b", 400, 300), usize::MAX);
        assert_eq!((project.parts.len(), project.total()), (2, 10.0));
        let mut h = History::new(project);
        h.edit("name", |p| p.media[1].name = "c".into());
        // The first one can be had again.
        h.picture_edited("a.png", &shot("a (edited)", 100, 100));
        assert_eq!((h.now().media[0].path.as_str(), h.now().media[0].width), ("a (edited).png", 100));
        assert!(!super::is_drawing(&h.now().media[0]) && super::is_drawing(&shot("x/drawing-12", 9, 9)));
        h.undo();
        assert_eq!((h.now().media[0].path.as_str(), h.now().media[0].width), ("a.png", 800));
    }
}
