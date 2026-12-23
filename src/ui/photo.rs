//! The photo editor: cut, turn and draw on a screenshot. It covers the whole
//! window, like the editor for clips.

mod bars;
mod canvas;
mod colors;
mod cut;
mod erase;
mod faces;
mod files;
mod goal;
mod held;
mod layers;
mod menu;
mod sample;
mod shown;
mod side;
mod zoom;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, ColorImage, Key, Modifiers, Pos2, Rect, TextureFilter, TextureHandle, TextureOptions, Vec2};
use image::RgbaImage;
use rewarp::photo::{self, Cover, History, Ink, Kind, Letters, Mark, Photo, Point};
use rewarp::ui_kit::theme::color;
use rewarp::ui_kit::{ConfirmDialog, DialogOutcome};

pub(super) use canvas::Map;
pub(super) use cut::Cut;
pub(crate) use files::{AREA, DRAWING};
pub(crate) use goal::{hidden_areas, Before, Drawing};
pub(super) use side::SHAPES;

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

const TOP_H: f32 = super::clean::page_bar::H;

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
    /// Small pictures of the emojis to choose from, and whether all are shown.
    faces: Vec<TextureHandle>,
    all_faces: bool,
    /// How the mark in hand looks.
    sample: Option<(Mark, [u32; 2], TextureHandle)>,
    /// The next click takes a colour from the picture.
    picking: bool,
    /// Being drawn right now.
    live: Option<Mark>,
    /// For a line of pen or marker: what of it is in the picture on screen, and
    /// its end that is not.
    ink: Option<Ink>,
    /// The eraser while it is held.
    rubber: Option<photo::Rubber>,
    eraser: erase::Eraser,
    /// The layers in small, and at which count of `drawings` that was.
    small: Vec<(u32, u64, TextureHandle)>,
    /// What was on them then, and how large the picture was.
    small_of: HashMap<u32, ((u32, u32), Vec<Mark>)>,
    /// The layer that is drawn on, see [`PhotoEditor::sheet`].
    sheet: u32,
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
    layers: layers::Hand,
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
            faces: Vec::new(),
            all_faces: false,
            sample: None,
            picking: false,
            stretch: None,
            sharp: false,
            live: None,
            ink: None,
            rubber: None,
            eraser: Default::default(),
            small: Vec::new(),
            small_of: HashMap::new(),
            sheet: photo::FIRST,
            tail: Vec::new(),
            sel: None,
            grab: None,
            typing: None,
            tuning: None,
            cut: cut::Cut::default(),
            view: canvas::View::default(),
            next_id: 1,
            menu: None,
            layers: layers::Hand::default(),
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

    /// To draw over a video as it looks at that time. 
    pub(crate) fn over(ctx: &egui::Context, video: rewarp::editor::Project, drawing: Drawing) -> Self {
        let old = if let Before::Picture { file, piece, .. } = &drawing.before { Some((file.clone(), *piece)) } else { None };
        let files = files::Files::looking_at(ctx, video, drawing.at, old);
        let name = tr_ui("Drawing").to_owned();
        Self { name, goal: goal::Goal::Drawing(drawing), ..Self::with(PathBuf::new(), files) }
    }

    fn take_video(&mut self, below: RgbaImage, old: Option<RgbaImage>) {
        let size = below.dimensions();
        self.take_file(below);
        let goal::Goal::Drawing(d) = &mut self.goal else { return };
        let photo = match (std::mem::replace(&mut d.before, Before::Nothing), old) {
            // The frame of the video may have another size by now.
            (Before::Known(photo), _) => photo.scaled(size.0 as f32 / photo.size.0 as f32, size),
            (Before::Picture { to: [x, y, w, h], .. }, Some(old)) => {
                let middle = [(x + w / 2.0) * size.0 as f32, (y + h / 2.0) * size.1 as f32];
                let mark = self.new_mark(Kind::Image, vec![middle]);
                let mut photo = Photo::new(size);
                photo.add(Mark { width: w * size.0 as f32, solid: 1.0, piece: Some(photo::Piece::new(old)), ..mark });
                photo
            }
            _ => Photo::new(size),
        };
        self.next_id = photo.marks.iter().map(|m| m.id).max().unwrap_or(0).max(self.next_id);
        self.sheet = photo.sheets.last().map_or(photo::FIRST, |s| s.id);
        self.kept = photo.clone();
        self.h = History::new(photo);
    }

    pub(crate) fn is_changed(&self) -> bool {
        self.file.is_some() && (self.restored || !self.h.now().looks_like(&self.kept))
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
        let mark = Mark::new(self.next_id, kind, points, self.color_for(kind), width);
        Mark { sheet: self.sheet(), letters, cover, filled, dashed, round, both, solid, number, ..mark }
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
        self.end_rubbing(false);
        self.picking = false;
        if let Some((_, before)) = self.grab.take() {
            self.h.keep(before);
        }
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

    /// The next line, or the eraser, a little larger or smaller.
    fn thicker(&mut self, by: f32) {
        let thick = match self.tool {
            Tool::Erase => &mut self.eraser.thick,
            Tool::Draw(kind) => &mut self.style_mut(kind).thick,
            _ => return,
        };
        *thick = (*thick + by).clamp(0.0, 1.0);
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
        self.h.change(|p| p.add(mark));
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
            if self.rubber.is_some() {
                self.end_rubbing(false);
            } else if self.live.take().is_some() || std::mem::take(&mut self.picking) {
            } else if self.tool == Tool::Crop {
                self.choose(Tool::Move);
            } else if self.sel.take().is_none() {
                return true;
            }
        } else if let Some(by) = self.sel.and_then(|_| arrow_keys(ctx)) {
            self.nudge(by);
        } else if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy();
        } else if hit(Modifiers::NONE, Key::OpenBracket) {
            self.thicker(-0.05);
        } else if hit(Modifiers::NONE, Key::CloseBracket) {
            self.thicker(0.05);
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
                crate::dev::pictures().for_each(|path| e.files.read_piece(path, None));
                continue;
            }
            files::Done::Faces(faces) => {
                e.take_faces(ctx, faces);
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
                if !e.saving {
                    e.add_image(picture, at);
                }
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
    // While it is saved nothing can be changed: it closes right after that.
    if e.file.is_some() && !e.ask && !e.saving {
        e.take_images(ctx);
    }
    let mut leave = !e.ask && !e.saving && e.menu.is_none() && !e.layers.is_busy() && !ctx.wants_keyboard_input() && e.keys(ctx);
    e.redraw(ctx);
    // One goes on where the mark in hand is.
    if let Some(sheet) = e.selected().map(|m| m.sheet) {
        e.sheet = sheet;
    }

    state.ensure_app_icon(ctx);
    egui::CentralPanel::default().frame(egui::Frame::none().fill(color::SIDE)).show(ctx, |ui| {
        let all = ui.max_rect();
        let top = Rect::from_min_size(all.min, Vec2::new(all.width(), TOP_H));
        if bars::top(ui, &mut e, state, top) {
            (leave, e.back) = (true, true);
        }
        let below = Rect::from_min_max(Pos2::new(all.left(), top.bottom()), all.max);
        let places = bars::places(below);
        ui.painter().rect_filled(places.stage, rewarp::ui_kit::theme::radius::LG, color::BG);
        canvas::show(ui, &mut e, places.stage);
        zoom::show(ui, &mut e, places.stage);
        bars::tools(ui, &mut e, &places);
        side::panel(ui, &mut e, &places);
        if let Some(r) = places.layers {
            layers::show(ui, &mut e, r);
        }
    });
    menu::show(ctx, &mut e);
    layers::menu(ctx, &mut e);
    if e.saving {
        // Lies over everything below the bar and takes all clicks.
        let r = ctx.screen_rect().with_min_y(ctx.screen_rect().top() + TOP_H);
        egui::Area::new(egui::Id::new("photo_saving")).order(egui::Order::Foreground).fixed_pos(r.min).show(ctx, |ui| {
            let _ = ui.allocate_exact_size(r.size(), egui::Sense::click_and_drag());
        });
    }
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
            close |= !e.saving;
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
        photo::forget();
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
