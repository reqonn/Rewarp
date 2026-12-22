//! Pictures in a video: they are edited in the photo editor, which opens over
//! this one, and are changed here as soon as they are saved there. Also the
//! menu of the files in the panel.

use std::path::{Path, PathBuf};

use egui::{Context, Id, Pos2};
use rewarp::editor::{media, Media, Project};

use super::{drafts, show, stand_in, stem, Added, Editor};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets::{forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::photo::PhotoEditor;
use crate::ui::tr_ui;

const MENU: &str = "editor_media_menu";

/// Where screenshots are.
fn shots_folder(state: &RewarpUiState) -> PathBuf {
    Path::new(&state.snapshot.config.library.folder).join("Screenshots")
}

impl Editor {
    pub(super) fn open_media_menu(&mut self, ctx: &Context, media: usize, at: Pos2) {
        forget_menu(ctx, Id::new(MENU));
        self.preview.pause();
        self.media_menu = Some((media, at));
    }

    /// The photo editor has saved. `to` is another file for a copy.
    pub(crate) fn picture_saved(&mut self, ctx: &Context, from: &Path, to: &Path) {
        let from = from.to_string_lossy().into_owned();
        let look = move |p: &Path| media::picture(p, &stem(p)).map(|m| Added::Edited(from, m));
        self.look_up(ctx, look, to.to_string_lossy().into_owned());
    }
}

/// Opens the photo editor when that was asked for.
pub(super) fn open_asked(ctx: &Context, e: &mut Editor, state: &mut RewarpUiState) {
    let Some(m) = e.edit_picture.take().and_then(|i| e.h.now().media.get(i)).filter(|m| m.still) else { return };
    let path = PathBuf::from(&m.path);
    if !path.exists() {
        let now = ctx.input(|i| i.time);
        state.banner = Some((tr_ui("This picture cannot be read").to_owned(), now));
        return;
    }
    e.preview.pause();
    let folder = shots_folder(state);
    let mut photo = PhotoEditor::open(ctx, path.clone(), m.name.clone());
    if !path.starts_with(&folder) {
        // A file from somewhere on the PC is left alone.
        photo.save_into(folder);
    }
    state.photo = Some(Box::new(photo));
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
            edit = menu_item(ui, "Edit picture", ItemKind::Normal, None);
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

/// A new project with these pictures, one after another.
pub(crate) fn start(ctx: &Context, state: &mut RewarpUiState, pictures: &[(PathBuf, String)]) {
    let found: Vec<Media> = pictures.iter().filter_map(|(path, name)| media::picture(path, name).ok()).collect();
    let Some(project) = in_a_row(&found) else {
        let now = ctx.input(|i| i.time);
        state.banner = Some((tr_ui("This picture cannot be read").to_owned(), now));
        return;
    };
    let mut e = Editor::open(ctx, drafts::new_id(), &stand_in(&found[0]), String::new(), project, None);
    // So that it is among the projects even if nothing is changed.
    e.saved_rev = 0;
    e.panel = Some(super::panels::Panel::Clips);
    show(state, e);
}

fn in_a_row(pictures: &[Media]) -> Option<Project> {
    let (first, rest) = pictures.split_first()?;
    let mut project = Project::new(first.clone());
    for m in rest {
        project.add_media(m.clone(), usize::MAX);
    }
    Some(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::editor::History;

    fn shot(name: &str, w: u32, h: u32) -> Media {
        Media::picture(format!("{name}.png"), name.to_owned(), w, h)
    }

    #[test]
    fn an_edited_picture_takes_the_place_of_the_old_one() {
        assert!(in_a_row(&[]).is_none());
        let project = in_a_row(&[shot("a", 800, 600), shot("b", 400, 300)]).unwrap();
        assert_eq!((project.parts.len(), project.total()), (2, 10.0));
        let mut h = History::new(project);
        h.edit("name", |p| p.media[1].name = "c".into());
        // Cut to another size: also for the steps before.
        h.picture_edited("a.png", &shot("a", 200, 200));
        assert_eq!(h.now().media[0].width, 200);
        h.undo();
        assert_eq!((h.now().media[0].width, h.now().media[1].name.as_str()), (200, "b"));
        // As a copy: the first one can be had again.
        h.picture_edited("a.png", &shot("a (edited)", 100, 100));
        assert_eq!(h.now().media[0].path, "a (edited).png");
        h.undo();
        assert_eq!((h.now().media[0].path.as_str(), h.now().media[0].width), ("a.png", 200));
    }
}
