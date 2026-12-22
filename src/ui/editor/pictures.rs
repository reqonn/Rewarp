//! Pictures in a video: they are edited in the photo editor, which opens over
//! this one, and are changed here as soon as they are saved there. Also the
//! menu of the files in the panel.

use std::path::{Path, PathBuf};

use egui::{Context, Id, Pos2};
use rewarp::editor::{media, Media, Part};
use rewarp::photo::Photo;

use super::{drafts, stem, Added, Editor};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::photo::{Drawing, PhotoEditor, DRAWING};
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

    /// What was drawn goes on top of everything, or takes the place of the old
    /// drawing.
    pub(crate) fn drawing_saved(&mut self, d: &Drawing, file: &Path, photo: &Photo) {
        let path = file.to_string_lossy().into_owned();
        let m = Media::picture(path.clone(), tr_ui("Drawing").to_owned(), photo.size.0, photo.size.1);
        self.drawings.insert(path, photo.marks.clone());
        let id = self.h.edit("drawing", |p| match d.part {
            Some(id) => {
                let new = p.import(m);
                let old = p.any_mut(id).map(|q| std::mem::replace(&mut q.media, new));
                old.map(|old| p.forget_media(old));
                id
            }
            None => {
                let left = p.total() - d.at;
                let lane = p.layers.iter().map(|l| l.lane).max().unwrap_or(0) + 1;
                let id = p.add_layer(m, d.at, lane);
                if let Some(q) = p.any_mut(id).filter(|_| left > 0.5) {
                    q.end = q.start + (q.end - q.start).min(3.0).min(left);
                }
                id
            }
        });
        self.h.settle();
        self.sel = Some(id);
        self.sync(false);
    }

    /// The photo editor has saved a copy for this project.
    pub(crate) fn picture_saved(&mut self, ctx: &Context, from: &Path, to: &Path) {
        let from = from.to_string_lossy().into_owned();
        let look = move |p: &Path| media::picture(p, &stem(p)).map(|m| Added::Edited(from, m));
        self.look_up(ctx, look, to.to_string_lossy().into_owned());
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
    let old = part.and_then(|id| video.layers.iter().position(|l| l.part.id == id)).map(|n| video.layers.remove(n));
    if let Some(l) = old.as_ref().filter(|l| !l.shows(at)) {
        at = l.at;
    }
    let file = old.as_ref().map(|l| video.media[l.part.media].path.clone());
    let marks = file.as_ref().and_then(|f| e.drawings.get(f)).cloned();
    let unknown = file.filter(|_| marks.is_none()).map(PathBuf::from);
    let drawing = Drawing { folder: drafts::pictures(&e.id), at, part: old.map(|l| l.part.id), marks: marks.unwrap_or_default() };
    state.photo = Some(Box::new(PhotoEditor::over(ctx, video, drawing, unknown)));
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
    use rewarp::editor::{History, Media, Project};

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
