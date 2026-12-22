//! The photo editor: cut, turn and draw on a screenshot. It covers the whole
//! window, like the editor for clips.

mod bars;
mod canvas;
mod colors;
mod cut;
mod files;
mod goal;
mod held;
mod layers;
mod menu;
mod sample;
mod side;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, ColorImage, Key, Modifiers, Pos2, Rect, TextureFilter, TextureHandle, TextureOptions, Vec2};
use image::RgbaImage;
use rewarp::photo::{self, emoji, Cover, History, Ink, Kind, Letters, Mark, Photo, Point};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{ConfirmDialog, DialogOutcome};

pub(crate) use files::DRAWING;
pub(crate) use goal::Drawing;

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const TOP_H: f32 = 52.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tool {
    Move,
    Crop,
    /// Brightness and colours of the picture.
    Look,
    Erase,
    Draw(Kind),
}

/// How the next marks of one kind look, besides their colour. Every kind has its
/// own: dashes for lines are not meant for boxes.
#[derive(Clone)]
struct Style {
    /// Thickness or size, 0 to 1.
    thick: f32,
    solid: f32,
    letters: Letters,
    cover: Cover,
    filled: bool,
    dashed: bool,
    round: bool,
    both: bool,
}

/// Box and circle are one tool.
fn like(kind: Kind) -> Kind {
    if kind == Kind::Oval { Kind::Box } else { kind }
}

impl Style {
    fn of(kind: Kind) -> Self {
        let thick = [0.3, 0.35, 0.38, 0.45, 0.35, 0.4, 0.5][thickness_of(kind)];
        let (letters, cover) = Default::default();
        Self { thick, solid: kind.solid(), letters, cover, filled: false, dashed: false, round: false, both: false }
    }
}

pub(crate) struct PhotoEditor {
    path: PathBuf,
    /// Shown at the top.
    name: String,
    /// The picture in the file, once it was read.
    file: Option<Arc<RgbaImage>>,
    /// The same, turned and with its colours changed.
    base: Arc<RgbaImage>,
    h: History,
    /// What is in the file already.
    kept: Photo,
    /// The picture on screen, and what is drawn into it.
    shown: RgbaImage,
    drawn: Option<Photo>,
    /// Counts how often that changed.
    drawings: u64,
    /// There is one from before it was edited the first time.
    has_original: bool,
    /// That one was taken back, but is not saved yet.
    restored: bool,
    /// A small version for as long as its colours are being changed.
    preview: Option<Preview>,
    over: Option<held::Drawn>,
    above: Option<held::Above>,
    /// Pictures that were added, on the graphics card.
    pieces: Vec<(u64, TextureHandle)>,
    texture: Option<TextureHandle>,
    /// Seen from so near that single pixels are to be seen, not smoothed.
    sharp: bool,
    files: files::Files,
    /// The file is being written.
    saving: bool,
    goal: goal::Goal,

    tool: Tool,
    color: [u8; 3],
    /// A marker is seldom wanted in the colour of everything else.
    marker: [u8; 3],
    /// The colour in the field for any colour, and whether that is open.
    hsv: colors::Hsv,
    mixing: bool,
    /// The code of a colour while it is typed.
    code: Option<String>,
    styles: HashMap<Kind, Style>,
    emoji: &'static str,
    /// Small pictures of the emojis to choose from.
    faces: Vec<TextureHandle>,
    /// How the mark in hand looks.
    sample: Option<(Mark, [u32; 2], TextureHandle)>,
    /// The next click takes a colour from the picture.
    picking: bool,
    /// Being drawn right now.
    live: Option<Mark>,
    /// For a line of pen or marker: what of it is in the picture on screen, and
    /// its end that is not.
    ink: Option<Ink>,
    tail: Vec<Point>,
    sel: Option<u64>,
    /// Dragging a mark: where the pointer was, and everything before.
    grab: Option<(Point, Photo)>,
    /// Pulling a corner or end of the selected mark: the point that stays, which
    /// of the two moves, and everything before.
    stretch: Option<(canvas::Pull, Photo)>,
    /// Typing into the selected text, or moving a slider: everything before.
    typing: Option<Photo>,
    tuning: Option<Photo>,
    cut: cut::Cut,
    view: canvas::View,
    next_id: u64,
    /// The right-click menu: where it is, and the place in the picture.
    menu: Option<(Pos2, Point)>,
    v_down: bool,
    /// Asks whether to throw the changes away.
    ask: bool,
    /// Leaving because of the Back button.
    back: bool,
}

/// The picture in small, without any change to its colours.
struct Preview {
    plain: RgbaImage,
    look: Option<rewarp::editor::model::Look>,
}

/// Its longer side: more than one can see in the window.
const PREVIEW: f32 = 1400.0;

/// Which of the thicknesses a mark has.
fn thickness_of(kind: Kind) -> usize {
    match kind {
        Kind::Marker => 1,
        Kind::Text => 2,
        Kind::Blur => 3,
        Kind::Number => 4,
        Kind::Emoji => 5,
        Kind::Image => 6,
        _ => 0,
    }
}

/// Least and most, in a picture 1920 pixels wide.
const WIDTHS: [(f32, f32); 7] = [(2.0, 60.0), (10.0, 120.0), (18.0, 240.0), (8.0, 60.0), (28.0, 200.0), (40.0, 600.0), (40.0, 1920.0)];

/// Pixels for a slider at `level`, in a picture whose longer side is `long`.
fn width_of(kind: Kind, level: f32, long: f32) -> f32 {
    let (least, most) = WIDTHS[thickness_of(kind)];
    // Finer steps for the thin ones.
    (least + (most - least) * level * level) * (long / 1920.0).max(0.25)
}

fn level_of(kind: Kind, width: f32, long: f32) -> f32 {
    let (least, most) = WIDTHS[thickness_of(kind)];
    ((width / (long / 1920.0).max(0.25) - least) / (most - least)).clamp(0.0, 1.0).sqrt()
}

impl PhotoEditor {
    /// `name` is for the bar at the top.
    pub(crate) fn open(ctx: &egui::Context, path: PathBuf, name: String) -> Self {
        let files = files::Files::reading(ctx, path.clone());
        Self { name, ..Self::with(path, files) }
    }

    /// Without the list of screenshots: the name is that of the file.
    pub(crate) fn open_file(ctx: &egui::Context, path: PathBuf) -> Self {
        let name = crate::ui::clean::screenshots::title_of(&path);
        Self::open(ctx, path, name)
    }

    fn with(path: PathBuf, files: files::Files) -> Self {
        let nothing = Photo::new((1, 1));
        Self {
            path,
            name: String::new(),
            file: None,
            base: Arc::default(),
            h: History::new(nothing.clone()),
            kept: nothing,
            shown: RgbaImage::default(),
            drawn: None,
            drawings: 0,
            has_original: false,
            restored: false,
            preview: None,
            over: None,
            above: None,
            pieces: Vec::new(),
            texture: None,
            files,
            saving: false,
            goal: goal::Goal::File,
            tool: Tool::Draw(Kind::Pen),
            color: colors::READY[0],
            marker: colors::YELLOW,
            hsv: [0.0, 1.0, 1.0],
            mixing: false,
            code: None,
            styles: HashMap::new(),
            emoji: emoji::ALL[0],
            faces: Vec::new(),
            sample: None,
            picking: false,
            stretch: None,
            sharp: false,
            live: None,
            ink: None,
            tail: Vec::new(),
            sel: None,
            grab: None,
            typing: None,
            tuning: None,
            cut: cut::Cut::default(),
            view: canvas::View::default(),
            next_id: 1,
            menu: None,
            v_down: false,
            ask: false,
            back: false,
        }
    }

    fn take_file(&mut self, file: RgbaImage) {
        let photo = Photo::new(file.dimensions());
        self.kept = photo.clone();
        self.h = History::new(photo);
        self.base = Arc::new(file);
        self.file = Some(self.base.clone());
        (self.sel, self.drawn) = (None, None);
    }

    /// The picture is used in a video, whose folder this is.
    pub(crate) fn for_video(self, folder: PathBuf) -> Self {
        Self { goal: goal::Goal::Video(folder), ..self }
    }

    /// To draw over a video as it looks at that time. `old`: the picture of the
    /// drawing that is changed, if its marks are not known any more.
    pub(crate) fn over(ctx: &egui::Context, video: rewarp::editor::Project, drawing: Drawing, old: Option<PathBuf>) -> Self {
        let files = files::Files::looking_at(ctx, video, drawing.at, old);
        let name = tr_ui("Drawing").to_owned();
        Self { name, goal: goal::Goal::Drawing(drawing), ..Self::with(PathBuf::new(), files) }
    }

    fn take_video(&mut self, below: RgbaImage, old: Option<RgbaImage>) {
        let size = below.dimensions();
        self.take_file(below);
        let mut marks = match &mut self.goal {
            goal::Goal::Drawing(d) => std::mem::take(&mut d.marks),
            _ => Vec::new(),
        };
        if let Some(old) = old {
            let mark = self.new_mark(Kind::Image, vec![[size.0 as f32 / 2.0, size.1 as f32 / 2.0]]);
            marks = vec![Mark { width: size.0 as f32, solid: 1.0, piece: Some(photo::Piece::new(old)), ..mark }];
        }
        self.next_id = marks.iter().map(|m| m.id).max().unwrap_or(0).max(self.next_id);
        let photo = goal::with_marks(size, marks);
        self.kept = photo.clone();
        self.h = History::new(photo);
    }

    pub(crate) fn is_changed(&self) -> bool {
        self.file.is_some() && (self.restored || *self.h.now() != self.kept)
    }

    /// The window is to close: asks first.
    pub(crate) fn ask_to_close(&mut self) {
        self.ask = true;
    }

    fn long_side(&self) -> f32 {
        let (w, h) = self.h.now().size;
        w.max(h) as f32
    }

    fn new_mark(&mut self, kind: Kind, points: Vec<Point>) -> Mark {
        self.next_id += 1;
        self.next_mark(kind, points)
    }

    fn next_mark(&self, kind: Kind, points: Vec<Point>) -> Mark {
        let Style { thick, solid, letters, cover, filled, dashed, round, both } = self.style(kind);
        let width = width_of(kind, thick, self.long_side());
        let number = if kind == Kind::Number { self.h.now().next_number() } else { 0 };
        let text = if kind == Kind::Emoji { self.emoji.to_owned() } else { String::new() };
        let mark = Mark::new(self.next_id, kind, points, self.color_for(kind), width);
        Mark { letters, cover, filled, dashed, round, both, solid, number, text, ..mark }
    }

    fn style(&self, kind: Kind) -> Style {
        let kind = like(kind);
        self.styles.get(&kind).cloned().unwrap_or_else(|| Style::of(kind))
    }

    fn style_mut(&mut self, kind: Kind) -> &mut Style {
        let kind = like(kind);
        self.styles.entry(kind).or_insert_with(|| Style::of(kind))
    }

    fn color_for(&self, kind: Kind) -> [u8; 3] {
        if kind == Kind::Marker { self.marker } else { self.color }
    }

    /// Of the selected mark, or of the tool.
    fn kind_in_hand(&self) -> Option<Kind> {
        let drawing = if let Tool::Draw(kind) = self.tool { Some(kind) } else { None };
        self.selected().map(|m| m.kind).or(drawing)
    }

    fn set_color(&mut self, c: [u8; 3]) {
        let marker = self.kind_in_hand() == Some(Kind::Marker);
        *(if marker { &mut self.marker } else { &mut self.color }) = c;
    }

    /// Puts what is new of the line into the picture on screen.
    fn follow_ink(&mut self) {
        let (Some(ink), Some(live), Some(texture)) = (&mut self.ink, &self.live, &mut self.texture) else { return };
        // A picture that is too large for the graphics card is shown smaller.
        if texture.size() != [self.shown.width() as usize, self.shown.height() as usize] {
            self.tail = photo::smooth(&live.points);
            return;
        }
        let (part, tail) = ink.follow(live);
        self.tail = tail;
        if let Some(part) = part {
            texture.set_partial([part[0] as usize, part[1] as usize], pixels(&ink.over(&self.shown, part, live)), look_of(self.sharp));
        }
    }

    fn selected(&self) -> Option<&Mark> {
        self.h.now().marks.iter().find(|m| Some(m.id) == self.sel)
    }

    /// Ends what is under way: typing, cutting.
    fn settle(&mut self) {
        if let Some(before) = self.typing.take() {
            self.h.adjust(|p| p.marks.retain(|m| !m.is_nothing()));
            self.h.keep(before);
        }
        if let Some(before) = self.tuning.take() {
            self.h.keep(before);
        }
        if let Some((_, before)) = self.stretch.take() {
            self.h.keep(before);
        }
        self.picking = false;
        self.grab = None;
        self.live = None;
        if self.selected().is_none() {
            self.sel = None;
        }
    }

    fn choose(&mut self, tool: Tool) {
        if !self.goal.allows(tool) {
            return;
        }
        self.settle();
        self.sel = None;
        self.tool = tool;
        if tool == Tool::Crop {
            self.cut.begin(self.h.now().visible());
        }
    }

    fn turn(&mut self) {
        if self.goal.is_drawing() {
            return;
        }
        self.settle();
        self.h.change(Photo::turn);
        self.view = canvas::View::default();
    }

    fn flip(&mut self) {
        if self.goal.is_drawing() {
            return;
        }
        self.settle();
        self.h.change(Photo::flip);
    }

    /// A slider is moved: one step from beginning to end.
    fn tune(&mut self, how: impl FnOnce(&mut Photo)) {
        if self.tuning.is_none() && self.typing.is_none() {
            self.tuning = Some(self.h.now().clone());
        }
        self.h.adjust(how);
    }

    fn step(&mut self, back: bool) {
        self.settle();
        if back { self.h.undo() } else { self.h.redo() }
        if self.selected().is_none() {
            self.sel = None;
        }
        self.cut.begin(self.h.now().visible());
    }

    fn remove_selected(&mut self) {
        if let Some(id) = self.sel.take() {
            self.settle();
            self.h.change(|p| p.marks.retain(|m| m.id != id));
        }
    }

    /// The same once more, a little beside it.
    fn duplicate(&mut self) {
        let Some(mut mark) = self.selected().cloned() else { return };
        self.settle();
        self.next_id += 1;
        mark.id = self.next_id;
        let by = self.long_side() / 80.0;
        mark.shift([by, by]);
        self.sel = Some(mark.id);
        self.h.change(|p| p.marks.push(mark));
    }

    fn nudge(&mut self, by: Point) {
        if let Some(id) = self.sel {
            self.h.change(|p| {
                if let Some(mark) = p.mark(id) {
                    mark.shift(by);
                }
            });
        }
    }

    /// Takes the drawn area over and goes back to moving things.
    fn apply_cut(&mut self) {
        let area = self.cut.area;
        self.h.change(|p| p.crop_to(area));
        self.view = canvas::View::default();
        self.tool = Tool::Move;
    }

    /// Brings the picture on screen up to date, only where it changed.
    fn redraw(&mut self, ctx: &egui::Context) {
        if self.file.is_none() || self.show_preview() {
            return;
        }
        self.look_above(ctx);
        let Some(file) = &self.file else { return };
        // What is in hand and all above it is drawn over the picture.
        let below = self.held().and_then(|held| self.h.now().marks.iter().position(|m| m.id == held.id));
        let now = match below {
            Some(at) => {
                let mut below = self.h.now().clone();
                below.marks.truncate(at);
                Cow::Owned(below)
            }
            None => Cow::Borrowed(self.h.now()),
        };
        let now = now.as_ref();
        if self.live.is_none() && self.ink.take().is_some() && self.drawn.as_ref().is_some_and(|d| d.marks == now.marks) {
            // It was given up: away with what is there of it.
            self.drawn = None;
        }
        let most = ctx.input(|i| i.max_texture_side) as u32;
        let (w, h) = now.size;
        let sharp = self.view.percent() >= 2.99;
        let options = look_of(sharp);
        let same_look = std::mem::replace(&mut self.sharp, sharp) == sharp;
        if let (Some(drawn), Some(texture), true) = (&self.drawn, &mut self.texture, same_look) {
            if drawn.same_base(now) {
                if drawn.marks == now.marks {
                    return;
                }
                // One more on top is all there is to draw, however many there are.
                let added = now.marks.split_last().filter(|(_, rest)| *rest == drawn.marks);
                let new = match added {
                    Some((mark, _)) => photo::add_mark(&mut self.shown, mark),
                    None => photo::difference(drawn, now).map(|part| {
                        let new = photo::draw_part(now, &self.base, part);
                        image::imageops::replace(&mut self.shown, &new, part[0].into(), part[1].into());
                        (part, new)
                    }),
                };
                self.drawings += 1;
                if let Some((part, new)) = new {
                    if w.max(h) <= most {
                        texture.set_partial([part[0] as usize, part[1] as usize], pixels(&new), options);
                    } else {
                        texture.set(fitted(&self.shown, most), options);
                    }
                }
                self.drawn = Some(now.clone());
                return;
            }
        }
        if self.drawn.as_ref().is_none_or(|d| !d.same_base(now)) {
            self.base = Arc::new(photo::base(file, now));
        }
        self.shown = photo::draw_part(now, &self.base, [0, 0, w, h]);
        let picture = fitted(&self.shown, most);
        match &mut self.texture {
            Some(texture) => texture.set(picture, options),
            None => self.texture = Some(ctx.load_texture("photo", picture, options)),
        }
        self.drawings += 1;
        self.drawn = Some(now.clone());
    }

    /// While a slider for the colours moves, only a small picture follows it.
    fn show_preview(&mut self) -> bool {
        let now = self.h.now();
        let changing = self.sel.is_none() && self.tuning.as_ref().is_some_and(|b| b.look != now.look || self.preview.is_some());
        let (true, Some(file)) = (changing, &self.file) else {
            self.preview = None;
            return false;
        };
        let small = (PREVIEW / self.long_side()).min(1.0);
        let (w, h) = photo::in_scale(now.size, small);
        let preview = self.preview.get_or_insert_with(|| {
            let plain = photo::base(file, &Photo { look: Default::default(), ..now.clone() });
            let plain = if small < 1.0 { image::imageops::thumbnail(&plain, w, h) } else { plain };
            Preview { plain, look: None }
        });
        if preview.look != Some(now.look) {
            preview.look = Some(now.look);
            let mut shown = photo::base(&preview.plain, &Photo { look: now.look, ..Photo::new((w, h)) });
            if !now.marks.is_empty() {
                shown = photo::draw_part(&now.scaled(small, (w, h)), &shown, [0, 0, w, h]);
            }
            if let Some(texture) = &mut self.texture {
                texture.set(pixels(&shown), look_of(false));
            }
            self.drawn = None;
        }
        true
    }

    fn keys(&mut self, ctx: &egui::Context) -> bool {
        let command = Modifiers::COMMAND;
        let hit = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if hit(command | Modifiers::SHIFT, Key::Z) || hit(command, Key::Y) {
            self.step(false);
        } else if hit(command, Key::Z) {
            self.step(true);
        } else if hit(command, Key::D) {
            self.duplicate();
        } else if hit(command, Key::Num0) {
            self.view = canvas::View::default();
        } else if hit(command, Key::Num1) {
            self.view.show_pixels();
        } else if hit(command, Key::S) {
            self.save(false);
        } else if hit(Modifiers::NONE, Key::Delete) || hit(Modifiers::NONE, Key::Backspace) {
            self.remove_selected();
        } else if self.tool == Tool::Crop && hit(Modifiers::NONE, Key::Enter) {
            self.apply_cut();
        } else if hit(Modifiers::NONE, Key::Escape) {
            if self.live.take().is_some() || std::mem::take(&mut self.picking) {
            } else if self.tool == Tool::Crop {
                self.choose(Tool::Move);
            } else if self.sel.take().is_none() {
                return true;
            }
        } else if let Some(by) = self.sel.and_then(|_| arrow_keys(ctx)) {
            self.nudge(by);
        } else if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy();
        } else if hit(Modifiers::NONE, Key::O) {
            self.choose(Tool::Draw(Kind::Oval));
        } else if let Some(tool) = bars::TOOLS.iter().find(|t| hit(Modifiers::NONE, t.key)) {
            self.choose(tool.tool);
        }
        false
    }

    fn save(&mut self, as_copy: bool) {
        self.settle();
        if self.file.is_some() && !self.saving && (as_copy || self.is_changed()) {
            self.saving = true;
            let (photo, base) = (self.h.now().clone(), self.base.clone());
            match &self.goal {
                goal::Goal::File => self.files.save(photo, base, self.path.clone(), as_copy),
                goal::Goal::Video(folder) => self.files.save(photo, base, goal::copy_in(folder, &self.path), true),
                goal::Goal::Drawing(d) => self.files.save_drawing(photo, d.folder.clone()),
            }
        }
    }

    fn copy_words(&mut self) {
        self.settle();
        if self.file.is_some() {
            self.files.copy_words(self.h.now().clone(), self.base.clone());
        }
    }

    fn copy(&mut self) {
        self.settle();
        if self.file.is_some() {
            self.files.copy(self.h.now().clone(), self.base.clone());
        }
    }
}

/// `sharp`: single pixels are to be seen.
fn look_of(sharp: bool) -> TextureOptions {
    TextureOptions {
        magnification: if sharp { TextureFilter::Nearest } else { TextureFilter::Linear },
        // Smaller than it is, it stays clear as well.
        mipmap_mode: Some(TextureFilter::Linear),
        ..TextureOptions::LINEAR
    }
}

/// One pixel at a time, with Shift ten.
fn arrow_keys(ctx: &egui::Context) -> Option<Point> {
    ctx.input_mut(|i| {
        let far = if i.modifiers.shift { 10.0 } else { 1.0 };
        let mut hit = |key| i.consume_key(Modifiers::NONE, key) || i.consume_key(Modifiers::SHIFT, key);
        let across = f32::from(i8::from(hit(Key::ArrowRight)) - i8::from(hit(Key::ArrowLeft)));
        let down = f32::from(i8::from(hit(Key::ArrowDown)) - i8::from(hit(Key::ArrowUp)));
        (across != 0.0 || down != 0.0).then_some([across * far, down * far])
    })
}

fn pixels(picture: &RgbaImage) -> ColorImage {
    let size = [picture.width() as usize, picture.height() as usize];
    // Without opacity there is nothing to work out.
    if picture.as_raw().as_chunks::<4>().0.iter().all(|p| p[3] == 255) {
        return ColorImage::from_rgba_premultiplied(size, picture.as_raw());
    }
    ColorImage::from_rgba_unmultiplied(size, picture.as_raw())
}

/// No larger than the graphics card takes.
fn fitted(picture: &RgbaImage, most: u32) -> ColorImage {
    let long = picture.width().max(picture.height());
    if long <= most {
        return pixels(picture);
    }
    let side = |n: u32| (u64::from(n) * u64::from(most / 2) / u64::from(long)).max(1) as u32;
    pixels(&image::imageops::thumbnail(picture, side(picture.width()), side(picture.height())))
}

/// Draws the editor when it is open. True while it covers the app.
pub(super) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) -> bool {
    let Some(mut e) = state.photo.take() else { return false };
    let mut close = false;
    for done in e.files.finished() {
        let words = match done {
            files::Done::Read(Some(file)) => {
                e.take_file(file);
                continue;
            }
            files::Done::Video(Some(below), old) => {
                e.take_video(below, old);
                continue;
            }
            files::Done::Video(None, _) => {
                close = true;
                "This part of the video cannot be shown"
            }
            files::Done::HasOriginal => {
                e.has_original = true;
                continue;
            }
            files::Done::Original(Some(file)) => {
                e.take_file(file);
                (e.restored, e.has_original) = (true, false);
                continue;
            }
            files::Done::Original(None) => "This picture cannot be read",
            files::Done::Read(None) => {
                close = true;
                "This picture cannot be read"
            }
            files::Done::Saved(Some(path)) => {
                close = true;
                match (&e.goal, &mut state.editor) {
                    (goal::Goal::Video(_), Some(video)) => video.picture_saved(ctx, &e.path, &path),
                    (goal::Goal::Drawing(d), Some(video)) => video.drawing_saved(d, &path, e.h.now()),
                    _ => state.clean.screenshots.refresh(&path),
                }
                e.goal.saved()
            }
            files::Done::Saved(None) => {
                e.saving = false;
                "The screenshot could not be saved"
            }
            files::Done::Piece(Ok(picture), at) => {
                e.add_image(picture, at);
                continue;
            }
            files::Done::Piece(Err(why), _) => why,
            files::Done::Words(None) => "No text found",
            files::Done::Words(Some(true)) => "Text copied",
            files::Done::Words(Some(false)) => "The clipboard is in use",
            files::Done::Copied(true) => "Copied",
            files::Done::Copied(false) => "Couldn't copy the screenshot",
        };
        state.banner = Some((tr_ui(words).to_owned(), now));
    }
    if e.file.is_some() && !e.ask {
        e.take_images(ctx);
    }
    let mut leave = !e.ask && e.menu.is_none() && !ctx.wants_keyboard_input() && e.keys(ctx);
    e.redraw(ctx);

    egui::CentralPanel::default().frame(egui::Frame::none().fill(color::SIDE)).show(ctx, |ui| {
        let all = ui.max_rect();
        let top = Rect::from_min_size(all.min, Vec2::new(all.width(), TOP_H));
        if bars::top(ui, &mut e, state, top) {
            (leave, e.back) = (true, true);
        }
        let below = Rect::from_min_max(Pos2::new(all.left(), top.bottom()), all.max);
        let places = bars::places(below, !e.h.now().marks.is_empty());
        ui.painter().rect_filled(places.stage, rewarp::ui_kit::theme::radius::LG, color::BG);
        canvas::show(ui, &mut e, places.stage);
        bars::tools(ui, &mut e, &places);
        side::panel(ui, &mut e, &places);
        if let Some(r) = places.layers {
            layers::show(ui, &mut e, r);
        }
    });
    menu::show(ctx, &mut e);
    if !ctx.input(|i| i.pointer.any_down()) {
        if let Some(before) = e.tuning.take() {
            e.h.keep(before);
        }
    }
    // What was just drawn has to be in this very frame, or it would blink.
    e.redraw(ctx);
    if leave {
        e.settle();
        if e.is_changed() && !e.saving {
            e.ask = true;
        } else {
            close = !e.saving;
        }
    }
    if e.ask {
        let ask = ConfirmDialog::new("photo_discard", tr_ui("Discard your changes?"), tr_ui(e.goal.discarded()))
            .confirm(tr_ui("Discard"))
            .cancel(tr_ui("Keep editing"))
            .destructive()
            .show(ctx);
        e.ask = ask == DialogOutcome::Open;
        close |= ask == DialogOutcome::Confirmed;
    }
    if !e.ask && !close {
        e.back = false;
    }
    if close {
        state.photo_back = e.back;
    } else {
        state.photo = Some(e);
    }
    true
}

fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests;
