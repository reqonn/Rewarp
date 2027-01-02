//! The video editor's screen. It takes the whole window: bar on top, panels on
//! the left, picture in the middle, settings of what is selected on the right,
//! tools and timeline below. The work itself is in `rewarp::editor`.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use egui::{Id, Key, Modifiers, Pos2, Rect, Rounding, Sense, Ui};
use rewarp::editor::{History, Media, Part, Preview, Project, TitleStyle};
use rewarp::library::SavedClip;
use rewarp::player::BlurTurnedOn;
use rewarp::ui_kit::place;
use rewarp::ui_kit::theme::{color, radius};

use crate::state::RewarpUiState;

mod clips;
mod crop;
mod drafts;
mod group;
mod hidden;
mod inspect;
mod lanes;
mod library;
mod menu;
mod panels;
mod parts;
mod pictures;
mod save;
mod stage;
mod strips;
mod timeline;
#[cfg(test)]
mod speed;
mod split;
mod tools;
mod top;

pub(crate) use drafts::{deleted as deleted_projects, discard as discard_project, list as projects, remove as remove_project, Listed};
pub(crate) use library::{Chosen, Picked, Picker};
pub(in crate::ui) use library::picture;
pub(crate) use save::{format_like, SaveJob};
pub(super) use save::{asks_to_close, hold_close, render_close_question};

const TOP_H: f32 = super::pages::page_bar::H;
const RAIL_W: f32 = 76.0;
/// The tabs of the right side.
const TABS_W: f32 = 76.0;
/// Widths of the panel and the right side, in a small and a large window.
const PANEL_W: (f32, f32) = (204.0, 320.0);
const SIDE_W: (f32, f32) = (232.0, 360.0);
pub(super) const GAP: f32 = 8.0;
/// Between the picture and the timeline, with the handle in its middle.
const DIVIDE: f32 = 18.0;
/// The least the timeline and the picture take.
const TIMELINE_MIN: f32 = 190.0;
const STAGE_MIN: f32 = 230.0;

/// Something that was looked up in the background and goes into the edit.
enum Added {
    /// Those that could be read, and how many could not.
    Files(Vec<Media>, usize),
    Music { path: String, name: String, secs: f64 },
    /// The picture that was at this place was edited.
    Edited(String, Media),
}

pub(crate) struct Editor {
    /// Name of the project's file.
    id: String,
    clip: SavedClip,
    name: String,
    h: History,
    /// Last change seen, when it was, and the last one kept on disk.
    rev: u64,
    changed_at: f64,
    saved_rev: u64,
    /// The edit the preview plays.
    played: Arc<Project>,
    preview: Preview,
    blur_turned_on: BlurTurnedOn,
    volume: f32,
    muted: bool,
    /// Pictures of the tracks, and the soft background.
    shown: HashMap<u64, stage::Shown>,
    soft: Option<stage::Soft>,
    /// The newest picture of the main track.
    pictures: HashMap<u64, Arc<egui::ColorImage>>,
    title_pics: HashMap<u64, stage::TitlePic>,
    sel: Option<u64>,
    /// What is selected besides that.
    group: group::Group,
    /// A sound track of the selected part, when that was clicked.
    sel_sound: Option<(u64, usize)>,
    panel: Option<panels::Panel>,
    /// The open tab of the right side.
    side: inspect::Side,
    side_open: bool,
    line: timeline::View,
    strips: strips::Strips,
    adding: Vec<Receiver<Result<Added, String>>>,
    /// The library is open to import from.
    picker: Option<Picker>,
    /// What was right-clicked, and where.
    menu: Option<(u64, Pos2)>,
    /// The same in the panel: the place in the list of files.
    media_menu: Option<(usize, Pos2)>,
    /// This picture is to be opened in the photo editor.
    edit_picture: Option<usize>,
    /// To draw on the video, or to change this drawing.
    draw: Option<Option<u64>>,
    /// The marks of drawings made since the editor was opened, by their file.
    drawings: HashMap<String, rewarp::photo::Photo>,
    /// Areas that hide something, as they look now.
    hidden: HashMap<u64, hidden::Drawn>,
    /// A clip that is being cut to a piece of its picture.
    cropping: Option<crop::Cropping>,
    /// The box on the picture being moved, as it was.
    grab: Option<stage::Grab>,
    prefs: drafts::Prefs,
    kept: drafts::Prefs,
    /// A title just added: its text gets the keyboard.
    typing: Option<u64>,
    /// Something to say about the edit just opened.
    note: Option<&'static str>,
}

/// A clip for an edit, which begins with the motion blur it has in the player.
fn media_of(state: &RewarpUiState, clip: &SavedClip) -> Media {
    Media {
        path: clip.file.clone(),
        name: clip_name(clip),
        secs: f64::from(clip.secs.max(0.2)),
        width: clip.width.max(16),
        height: clip.height.max(16),
        fps: clip.fps.max(10),
        still: false,
        upright: false,
        clip: (clip.id > 0).then_some(clip.id),
        blur: state.motion_blur_of(clip).amount(),
    }
}

/// Names of a clip's sound tracks without the ready-made mix.
fn separate_tracks(p: &std::path::Path) -> Vec<String> {
    let mut names = rewarp::clip_file::sound_track_names(p);
    if names.len() >= 2 && rewarp::clip_file::is_mix_name(&names[0]) {
        names.remove(0);
    }
    names
}

/// What a clip is called: its title, or its game when nobody named it.
pub(crate) fn clip_name(clip: &SavedClip) -> String {
    if rewarp::library::is_auto_title(&clip.title, &clip.game) {
        crate::ui::pages::game_label(&clip.game).to_owned()
    } else {
        crate::ui::shown_title(&clip.title, &clip.game)
    }
}

/// Files that are sound only; anything else is tried as a video.
fn is_sound(path: &std::path::Path) -> bool {
    const KINDS: [&str; 8] = ["mp3", "wav", "m4a", "aac", "flac", "wma", "ogg", "opus"];
    path.extension().is_some_and(|x| KINDS.iter().any(|k| x.eq_ignore_ascii_case(k)))
}

fn stem(p: &std::path::Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Editor {
    /// A new edit of a clip.
    fn new(ctx: &egui::Context, state: &RewarpUiState, clip: &SavedClip) -> Self {
        Self::of(ctx, clip, Project::new(media_of(state, clip)))
    }

    /// A new edit that begins with this.
    fn of(ctx: &egui::Context, clip: &SavedClip, project: Project) -> Self {
        let auto = rewarp::library::is_auto_title(&clip.title, &clip.game);
        let name = if auto { String::new() } else { clip_name(clip) };
        Self::open(ctx, drafts::new_id(), clip, name, project, None)
    }

    fn open(ctx: &egui::Context, id: String, clip: &SavedClip, name: String, project: Project, note: Option<&'static str>) -> Self {
        let played = Arc::new(project.clone());
        let prefs = drafts::Prefs::load();
        Self {
            id,
            clip: clip.clone(),
            name,
            h: History::new(project),
            rev: 1,
            changed_at: 0.0,
            saved_rev: 1,
            preview: Preview::open(played.clone(), (960, 540), ctx.clone()),
            blur_turned_on: BlurTurnedOn::default(),
            played,
            volume: prefs.volume,
            muted: false,
            shown: HashMap::new(),
            soft: None,
            pictures: HashMap::new(),
            title_pics: HashMap::new(),
            sel: None,
            group: Default::default(),
            sel_sound: None,
            panel: None,
            side: inspect::Side::default(),
            side_open: true,
            line: timeline::View::default(),
            strips: strips::Strips::default(),
            adding: Vec::new(),
            picker: None,
            menu: None,
            media_menu: None,
            edit_picture: None,
            draw: None,
            drawings: HashMap::new(),
            hidden: HashMap::new(),
            cropping: None,
            grab: None,
            kept: prefs.clone(),
            prefs,
            typing: None,
            note,
        }
    }

    /// What an action works on: the selection, or the part at the playhead.
    fn target(&self) -> Option<u64> {
        let p = self.h.now();
        self.sel.or_else(|| p.bottom_at(self.preview.pos()).map(|(q, _)| q.id))
    }

    /// The sound track that is selected instead of the whole clip.
    fn sound(&self) -> Option<usize> {
        self.sel_sound.filter(|s| Some(s.0) == self.sel).map(|s| s.1)
    }

    fn pick(&mut self, id: u64, sound: Option<usize>) {
        self.group = Default::default();
        if sound.is_some() {
            self.side = inspect::Side::Sound;
        } else if self.sound().is_some() {
            self.side = inspect::Side::Video;
        }
        (self.sel, self.sel_sound) = (Some(id), sound.map(|s| (id, s)));
    }

    fn delete(&mut self) {
        if self.has_several() {
            self.delete_several();
        } else if let Some(id) = self.target() {
            self.delete_one(id);
            self.h.settle();
        }
        if self.h.now().is_empty() {
            // Something to start again with.
            self.panel = Some(panels::Panel::Clips);
        }
    }

    fn delete_one(&mut self, id: u64) {
        let (head, p) = (self.preview.pos(), self.h.now());
        // The main track closes up; the playhead stays with what it was on.
        let head = p.part(id).map(|i| (p.start_of(i), p.parts[i].len())).filter(|(at, _)| head > *at).map(|(at, len)| (head - len).max(at));
        if self.h.edit("delete", |p| p.delete(id)) {
            self.sel = None;
            if let Some(head) = head {
                self.sync(false);
                self.preview.seek(head);
            }
        }
    }

    fn duplicate(&mut self) {
        if self.has_several() {
            return self.duplicate_several();
        }
        let Some(id) = self.target() else { return };
        if let Some(new) = self.h.edit("duplicate", |p| p.duplicate(id)) {
            self.sel = Some(new);
        }
        self.h.settle();
    }

    fn can_delete(&self) -> bool {
        self.target().is_some()
    }

    fn open_picker(&mut self) {
        self.preview.pause();
        self.picker = Some(Picker::default());
    }

    /// Silences a part or a sound, or lets it be heard again.
    fn mute(&mut self) {
        if self.has_several() {
            let ids = self.all_picked();
            self.h.edit("mute", |p| p.mute_all(&ids));
            self.h.settle();
            return;
        }
        let Some(id) = self.target() else { return };
        let sound = self.sound();
        self.h.edit("mute", |p| {
            if let Some(p) = p.any_mut(id) {
                match sound {
                    Some(i) => p.mute_sound(i, p.sound(i).unwrap_or(0.0) > 0.0),
                    None => p.mute(p.volume > 0.0),
                }
            }
            p.music.iter_mut().filter(|m| m.id == id).for_each(|m| m.mute(m.volume > 0.0));
        });
        self.h.settle();
    }

    /// The names of the separate sound tracks of a part's clip.
    fn tracks_of(&self, part: &Part) -> Arc<Vec<String>> {
        self.h.now().media.get(part.media).map(|m| self.strips.known_tracks(&m.path)).unwrap_or_default()
    }

    /// Not all of its sound was detached or removed.
    fn has_sound(&self, part: &Part) -> bool {
        part.has_sound(self.tracks_of(part).len())
    }

    /// Takes the sound off a part, or just one of its tracks.
    fn detach(&mut self, id: u64, only: Option<usize>) {
        let Some(names) = self.h.now().any(id).map(|q| self.tracks_of(q)) else { return };
        if let Some(new) = self.h.edit("detach", |p| p.detach_sound(id, &names, only)) {
            (self.sel, self.sel_sound) = (Some(new), None);
        }
        self.h.settle();
    }

    /// Removes one sound track of a part.
    fn remove_sound(&mut self, id: u64, i: usize) {
        self.h.edit("delete", |p| {
            if let Some(p) = p.any_mut(id) {
                p.set_sound(i, None);
            }
        });
        self.h.settle();
        self.sel_sound = None;
    }

    /// A quarter turn clockwise.
    fn turn_picture(&mut self, id: u64) {
        self.h.edit("turn", |p| {
            if let Some(p) = p.any_mut(id) {
                p.turn = if p.turn + 90.0 > 180.0 { p.turn - 270.0 } else { p.turn + 90.0 };
            }
        });
        self.h.settle();
    }

    fn play_pause(&mut self) {
        if self.h.now().total() <= 0.0 {
            return;
        }
        if self.preview.playing() {
            self.preview.pause();
        } else {
            self.preview.play();
        }
    }

    fn step(&mut self, secs: f64) {
        self.preview.pause();
        self.preview.seek(self.preview.pos() + secs);
    }

    /// Gives the preview the edit as it is now, if what it plays changed.
    /// While something is being dragged (`busy`) during playback this waits:
    /// every change starts the sound again.
    fn sync(&mut self, busy: bool) {
        if busy && self.preview.playing() {
            return;
        }
        if !self.played.same_playback(self.h.now()) {
            self.played = Arc::new(self.h.now().clone());
            self.preview.set_project(self.played.clone());
        }
    }

    fn add_video(&mut self, m: Media) {
        let index = self.h.now().place_for_new(self.preview.pos());
        self.put_video(m, index);
    }

    fn put_video(&mut self, m: Media, index: usize) {
        let id = self.h.edit("add", |p| p.add_media(m, index));
        self.h.settle();
        self.sel = Some(id);
        self.sync(false);
        let at = self.h.now().start_of(index);
        self.preview.seek(at);
        self.line.fit = true;
    }

    /// Puts a video on a track above the main one.
    fn put_above(&mut self, m: Media, at: f64, lane: usize) {
        let id = self.h.edit("add", |p| p.add_layer(m, at, lane));
        self.h.settle();
        self.sel = Some(id);
        self.sync(false);
        self.preview.seek(at);
        self.line.fit = true;
    }

    /// Looks something up about a file in the background.
    fn look_up(&mut self, ctx: &egui::Context, f: impl FnOnce(&std::path::Path) -> Result<Added, String> + Send + 'static, path: String) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(std::path::Path::new(&path)));
            ctx.request_repaint();
        });
        self.adding.push(rx);
    }

    /// Videos and pictures, in this order.
    fn add_files(&mut self, ctx: &egui::Context, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let one = |path: &String| {
            let p = std::path::Path::new(path);
            let look = if rewarp::editor::media::is_picture(p) { rewarp::editor::media::picture } else { rewarp::editor::media::video };
            look(p, &stem(p)).ok()
        };
        let look = move |_: &std::path::Path| {
            let found: Vec<Media> = paths.iter().filter_map(one).collect();
            let failed = paths.len() - found.len();
            Ok(Added::Files(found, failed))
        };
        self.look_up(ctx, look, String::new());
    }

    fn add_sound_file(&mut self, ctx: &egui::Context, path: String) {
        let look = |p: &std::path::Path| {
            let secs = rewarp::editor::media::music_secs(p)?;
            Ok(Added::Music { path: p.to_string_lossy().into_owned(), name: stem(p), secs })
        };
        self.look_up(ctx, look, path);
    }

    /// Files dropped on the window join the edit.
    fn take_dropped(&mut self, ctx: &egui::Context) {
        let mut files = Vec::new();
        for path in ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()) {
            let text = path.to_string_lossy().into_owned();
            if is_sound(&path) {
                self.add_sound_file(ctx, text);
            } else {
                files.push(text);
            }
        }
        self.add_files(ctx, files);
    }

    fn add_title(&mut self, style: TitleStyle) {
        self.preview.pause();
        let at = self.preview.pos();
        let id = self.h.edit("text", |p| {
            let id = p.add_title(crate::ui::tr("Text"), at);
            p.titles.iter_mut().filter(|t| t.id == id).for_each(|t| (t.style, t.color) = (style, panels::color_of(style)));
            id
        });
        self.h.settle();
        self.sel = Some(id);
        self.typing = Some(id);
        // At the very end the title begins a little earlier.
        if let Some(t) = self.h.now().titles.iter().find(|t| t.id == id).filter(|t| t.at < at - 0.001) {
            self.preview.seek(t.at);
        }
    }

    fn take_added(&mut self, state: &mut RewarpUiState, now: f64) {
        let mut done = Vec::new();
        self.adding.retain(|rx| match rx.try_recv() {
            Ok(r) => {
                done.push(r);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        for r in done {
            match r {
                Ok(Added::Files(found, failed)) => {
                    self.h.edit("import", |p| {
                        for m in found {
                            p.import(m);
                        }
                    });
                    self.h.settle();
                    self.panel = Some(panels::Panel::Clips);
                    if failed > 0 {
                        state.banner = Some((crate::ui::tr("Some files could not be added").to_owned(), now));
                    }
                }
                Ok(Added::Edited(from, m)) => {
                    self.strips.forget_still(&from);
                    self.strips.forget_still(&m.path);
                    self.soft = None;
                    self.h.picture_edited(&from, &m);
                }
                Ok(Added::Music { path, name, secs }) => {
                    let at = self.preview.pos();
                    let id = self.h.edit("music", |p| p.add_music(path, name, secs, at));
                    self.h.settle();
                    self.sel = Some(id);
                }
                Err(e) => {
                    rewarp::log::warn("editor", &format!("file not added: {e}"));
                    state.banner = Some((format!("Could not add the file: {e}"), now));
                }
            }
        }
    }

    /// Returns true when the editor should close.
    fn keys(&mut self, ctx: &egui::Context, state: &mut RewarpUiState) -> bool {
        let asked = state.frame.close_notice || save::asks_to_close(ctx);
        if asked || ctx.wants_keyboard_input() || self.picker.is_some() || self.menu.is_some() || self.media_menu.is_some() {
            return false;
        }
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if self.cropping.is_some() {
            if hit(Modifiers::NONE, Key::Enter) {
                self.end_crop(true);
            } else if hit(Modifiers::NONE, Key::Escape) {
                self.end_crop(false);
            }
            return false;
        }
        let (none, ctrl, shift) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::SHIFT);
        let frame = 1.0 / f64::from(self.h.now().top_fps());
        if hit(ctrl | shift, Key::Z) || hit(ctrl, Key::Y) {
            self.h.redo();
        } else if hit(ctrl, Key::Z) {
            self.h.undo();
        } else if hit(ctrl, Key::A) {
            self.pick_everything();
        } else if hit(ctrl, Key::D) {
            self.duplicate();
        } else if hit(ctrl, Key::S) {
            save::save(ctx, self, state);
        } else if hit(ctrl, Key::B) || hit(none, Key::S) {
            self.split();
        } else if hit(none, Key::Q) {
            self.trim(true);
        } else if hit(none, Key::W) {
            self.trim(false);
        } else if hit(none, Key::M) {
            self.mute();
        } else if hit(none, Key::Delete) || hit(none, Key::Backspace) {
            self.delete();
        } else if hit(none, Key::Space) {
            self.play_pause();
        } else if hit(shift, Key::ArrowLeft) {
            self.step(-1.0);
        } else if hit(shift, Key::ArrowRight) {
            self.step(1.0);
        } else if hit(none, Key::ArrowLeft) || hit(none, Key::Comma) {
            self.step(-frame);
        } else if hit(none, Key::ArrowRight) || hit(none, Key::Period) {
            self.step(frame);
        } else if hit(none, Key::Home) {
            self.preview.seek(0.0);
        } else if hit(none, Key::End) {
            self.preview.seek(self.h.now().total());
        } else if hit(none, Key::Escape) && self.sel.take().is_none() && self.panel.take().is_none() {
            return true;
        }
        false
    }
}

impl Editor {
    fn write_down(&self) -> Option<std::thread::JoinHandle<()>> {
        let now = self.h.now();
        // What it was before anything was done to it.
        let begun = now.media.iter().find(|m| m.path == self.clip.file).map(|m| Project::new(m.clone()));
        drafts::save(&self.id, &self.clip, &self.name, now, begun)
    }
}

/// The app closes: the edit is written down before it does.
pub(crate) fn keep_draft(state: &RewarpUiState) {
    if let Some(e) = &state.editor {
        if e.saved_rev != e.h.rev {
            if let Some(done) = e.write_down() {
                let _ = done.join();
            }
        }
    }
}

/// Opens the editor with a new edit of a clip.
pub(crate) fn open(ctx: &egui::Context, state: &mut RewarpUiState, clip: &SavedClip) {
    show(state, Editor::new(ctx, state, clip));
}

/// A clip as the viewer shows it: as it was trimmed there, and without the
/// sounds that were switched off. One that is not open there is taken whole.
pub(crate) fn as_shown(state: &RewarpUiState, clip: &SavedClip) -> Project {
    let media = media_of(state, clip);
    if state.viewer.clip != Some(clip.id) {
        return Project::new(media);
    }
    let kept = vec![kept_in_viewer(state)];
    let mut project = Project::of_stretches(vec![(media.clone(), kept)]).unwrap_or_else(|| Project::new(media));
    mute_as_in_viewer(state, &mut project);
    project
}

/// Goes on with the clip in the viewer as it is there.
pub(crate) fn go_on_with(ctx: &egui::Context, state: &mut RewarpUiState, clip: &SavedClip) {
    let mut e = Editor::of(ctx, clip, as_shown(state, clip));
    // That is work already.
    e.saved_rev = 0;
    show(state, e);
}

fn kept_in_viewer(state: &RewarpUiState) -> (f64, f64) {
    let (from, to) = state.viewer.trim.range();
    (f64::from(from), f64::from(to))
}

fn mute_as_in_viewer(state: &RewarpUiState, project: &mut Project) {
    for part in &mut project.parts {
        state.viewer.muted_tracks.iter().for_each(|track| part.set_sound(*track, Some(0.0)));
    }
}

/// What is on the timeline.
#[cfg(test)]
pub(super) fn parts_of(state: &RewarpUiState) -> Vec<Part> {
    state.editor.as_ref().map(|e| e.h.now().parts.clone()).unwrap_or_default()
}

fn show(state: &mut RewarpUiState, e: Editor) {
    state.close_viewer();
    state.pages.hover = None;
    state.editor = Some(Box::new(e));
}

/// Goes on with a project.
pub(crate) fn open_project(ctx: &egui::Context, state: &mut RewarpUiState, id: &str) {
    let now = ctx.input(|i| i.time);
    let path_of = |clip: i64| state.snapshot.library.clip(clip).map(|c| c.file.clone());
    let Some(f) = drafts::load(id, path_of) else {
        state.banner = Some(("This project's files could not be found".to_owned(), now));
        return;
    };
    let first = f.edit.media.first().map(|m| m.path.clone()).unwrap_or_default();
    let clip = state.snapshot.library.clips.iter().find(|c| c.file == first).cloned().or(f.clip);
    let clip = clip.unwrap_or_else(|| stand_in(&f.edit.media[0]));
    // With parts missing it goes on as another project. The one on disk stays
    // whole, for when the files are back.
    let id = if f.lost { drafts::new_id() } else { id.to_owned() };
    show(state, Editor::open(ctx, id, &clip, f.name, f.edit, f.note));
}

/// A new project with the clips picked: the first one is on the timeline, the
/// others wait in the panel.
pub(crate) fn start_project(ctx: &egui::Context, state: &mut RewarpUiState, chosen: Vec<Chosen>) {
    let first = chosen.iter().find_map(|c| if let Chosen::Clip(c) = c { Some((**c).clone()) } else { None });
    let Some(first) = first else { return };
    let mut e = Editor::new(ctx, state, &first);
    e.bring_in(ctx, state, chosen);
    e.panel = Some(panels::Panel::Clips);
    show(state, e);
}

/// Whether a montage can be made of these clips: of the kills in one, or of
/// several clips.
pub(crate) fn can_be_montage<'a>(clips: impl IntoIterator<Item = &'a SavedClip>) -> bool {
    let mut clips = clips.into_iter();
    match (clips.next(), clips.next()) {
        (Some(only), None) => rewarp::auto_clip::montage::is_worth_it(&only.marks),
        (first, _) => first.is_some(),
    }
}

/// A new project with the best moments of these clips one after another, the
/// oldest first. A clip without marked kills goes in whole, the one in the
/// viewer as it was trimmed there.
pub(crate) fn start_montage(ctx: &egui::Context, state: &mut RewarpUiState, mut clips: Vec<SavedClip>) {
    clips.retain(|c| std::path::Path::new(&c.file).exists());
    clips.sort_by_key(|c| (c.made_at, c.id));
    let viewed = state.viewer.clip.is_some();
    let (from, to) = if viewed { kept_in_viewer(state) } else { (0.0, f64::INFINITY) };
    let stretches = |c: &SavedClip| {
        let best = rewarp::auto_clip::montage::best_stretches(&c.marks, f64::from(c.secs));
        let kept = best.into_iter().map(|(a, b)| (a.max(from), b.min(to)));
        // Less of a moment shows nothing of it.
        let kept: Vec<_> = kept.filter(|(a, b)| b - a >= 1.0).collect();
        if kept.is_empty() { vec![(from, to)] } else { kept }
    };
    let videos = clips.iter().map(|c| (media_of(state, c), stretches(c))).collect();
    let (Some(first), Some(mut project)) = (clips.first(), Project::of_stretches(videos)) else {
        let now = ctx.input(|i| i.time);
        state.banner = Some((crate::ui::tr("The files of these clips could not be found").to_owned(), now));
        return;
    };
    if viewed {
        mute_as_in_viewer(state, &mut project);
    }
    let mut e = Editor::open(ctx, drafts::new_id(), first, crate::ui::tr("Montage").to_owned(), project, None);
    // So that it is among the projects even if nothing is changed.
    e.saved_rev = 0;
    show(state, e);
}

/// For a project whose clip is no longer in the library.
fn stand_in(m: &Media) -> SavedClip {
    SavedClip {
        file: m.path.clone(),
        picture: String::new(),
        secs: m.secs as f32,
        bytes: 0,
        made_at: 0,
        marks: Vec::new(),
        blurred: false,
        id: 0,
        title: m.name.clone(),
        game: "Desktop".to_owned(),
        width: m.width,
        height: m.height,
        fps: m.fps,
        codec: "HEVC".to_owned(),
        favorite: false,
        collection: None,
    }
}

/// Draws the editor when it is open, and looks after a save still running.
/// True while it covers the app.
pub(super) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> bool {
    save::poll(state, now);
    let Some(mut e) = state.editor.take() else { return false };
    state.pages.projects.forget();
    if let Some(note) = e.note.take() {
        state.banner = Some((note.to_owned(), now));
    }
    e.strips.next_frame(ctx);
    e.take_dropped(ctx);
    e.take_added(state, now);
    let mut close = e.keys(ctx, state);
    // What was selected may be gone after an undo.
    let p = e.h.now();
    if e.sel.is_some_and(|id| p.any(id).is_none() && p.titles.iter().all(|t| t.id != id) && p.music.iter().all(|m| m.id != id)) {
        e.sel = None;
    }
    e.sync(ctx.input(|i| i.pointer.any_down()));
    if e.blur_turned_on.must_pause(e.preview.playing(), e.preview.blur_rests(), ctx.input(|i| i.time)) {
        e.preview.pause();
    }
    place::rest_of_window(ctx, |ui| {
        close |= layout(ui, &mut e, state, ui.max_rect());
    });
    menu::render(ctx, &mut e);
    pictures::menu(ctx, &mut e);
    pictures::open_asked(ctx, &mut e, state);
    clips::picker(ctx, &mut e, state, now);
    e.prefs.volume = e.volume;
    if e.prefs != e.kept && !ctx.input(|i| i.pointer.any_down()) {
        e.kept = e.prefs.clone();
        e.prefs.keep();
    }

    if e.h.rev != e.rev {
        e.rev = e.h.rev;
        e.changed_at = now;
        ctx.request_repaint();
    }
    if ctx.input(|i| i.pointer.any_released()) {
        e.h.settle();
    }
    // Keep the unfinished edit a moment after the last change.
    if e.saved_rev != e.rev {
        if now - e.changed_at > 1.0 || close {
            e.saved_rev = e.rev;
            e.write_down();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(1100));
        }
    }
    if close {
        // Its threads and files are let go of in the background.
        std::thread::spawn(move || drop(e));
    } else {
        state.editor = Some(e);
    }
    true
}

/// Places everything. Returns true when the editor should close.
fn layout(ui: &mut Ui, e: &mut Editor, state: &mut RewarpUiState, all: Rect) -> bool {
    let cut = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
    let round = Rounding::same(radius::LG);
    let tabs_w = if inspect::any(e) { TABS_W } else { 0.0 };
    let panel_w = (all.width() * 0.2).clamp(PANEL_W.0, PANEL_W.1).round();
    let side_w = (all.width() * 0.215).clamp(SIDE_W.0, SIDE_W.1).round();
    let close = top::render(ui, e, state, cut(all.left(), all.top(), all.right(), all.top() + TOP_H));
    // The edge between picture and timeline is dragged up and down.
    let most = (all.height() - TOP_H - STAGE_MIN).max(TIMELINE_MIN);
    let line_h = e.prefs.tracks.clamp(TIMELINE_MIN, most);
    let below = cut(all.left() + GAP, all.bottom() - GAP - line_h, all.right() - GAP, all.bottom() - GAP);
    let grip = cut(below.left(), below.top() - DIVIDE, below.right(), below.top());
    let (y0, y1) = (all.top() + TOP_H, below.top() - DIVIDE);

    panels::rail(ui, e, cut(all.left(), y0, all.left() + RAIL_W, y1));
    let mut left = all.left() + RAIL_W;
    if e.panel.is_some() {
        let r = cut(left, y0, left + panel_w, y1);
        ui.painter().rect_filled(r, round, color::bg());
        panels::render(ui, e, state, r);
        left += panel_w + GAP;
    }
    // Nothing to set up, or closed: no card either.
    let open = tabs_w > 0.0 && e.side_open;
    let side_w = if open { side_w } else { 0.0 };
    let side = cut(all.right() - tabs_w - side_w, y0, all.right() - tabs_w, y1);
    inspect::tabs(ui, e, cut(side.right(), y0, all.right(), y1));
    if open {
        ui.painter().rect_filled(side, round, color::bg());
        inspect::render(ui, e, side);
    }
    let middle = cut(left, y0, side.left() - GAP, y1);
    if e.cropped().is_some() {
        crop::show(ui, e, middle);
    } else {
        stage::render(ui, e, middle);
    }

    // The buttons and the tracks are two things.
    let bar = below.with_max_y(below.top() + tools::H);
    ui.painter().rect_filled(bar, round, color::surface());
    tools::render(ui, e, bar);
    let tracks = below.with_min_y(bar.bottom() + GAP - 2.0);
    ui.painter().rect_filled(tracks, round, color::bg());
    timeline::render(ui, e, tracks);
    let g = ui.interact(grip, Id::new("editor_divider"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
    if g.dragged() {
        if let Some(p) = g.interact_pointer_pos() {
            e.prefs.tracks = (all.bottom() - GAP - p.y).clamp(TIMELINE_MIN, most);
        }
    }
    // The handle grows under the pointer.
    let near = ui.ctx().animate_bool_with_time(g.id, g.hovered() || g.dragged(), 0.12);
    let mark = Rect::from_center_size(grip.center(), egui::Vec2::new(44.0 + 52.0 * near, 4.0));
    ui.painter().rect_filled(mark, Rounding::same(2.0), crate::ui::pages::widgets::lerp(color::grey_button_hover(), color::TEXT, near));
    // Messages sit over the video, above the play buttons.
    super::toast::keep_to(ui.ctx(), super::toast::Place { middle: middle.center().x, bottom: y1 - GAP, gap: Rect::NOTHING });
    close
}

/// A child area with its own clip.
fn child(ui: &mut Ui, r: Rect) -> Ui {
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
    c.set_clip_rect(r.intersect(ui.clip_rect()));
    c
}

/// "0:07.4"
fn clock(t: f64) -> String {
    let tenths = (t.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}
