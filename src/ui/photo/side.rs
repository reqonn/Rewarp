//! The panel on the right: what belongs to the tool or mark in hand.

use egui::{Align, Align2, ColorImage, CursorIcon, Id, Key, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, TextEdit, TextureOptions, Ui, Vec2};
use rewarp::photo::{emoji, Colors, Cover, Kind, Letters, Mark, BACKDROPS};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons};

use super::bars::{Places, TOOLS};
use super::{colors, level_of, sample, thickness_of, width_of, PhotoEditor, Tool};
use crate::ui::tr_ui;

/// What the cut can be held to; 0 is free.
const SHAPES: [(&str, f32); 9] = [
    ("Free", 0.0),
    ("16:9", 16.0 / 9.0),
    ("4:3", 4.0 / 3.0),
    ("1:1", 1.0),
    ("9:16", 9.0 / 16.0),
    ("3:4", 3.0 / 4.0),
    ("3:2", 3.0 / 2.0),
    ("4:5", 4.0 / 5.0),
    ("21:9", 21.0 / 9.0),
];

const ZOOM_H: f32 = 34.0;

/// The panel on the right.
pub(super) fn panel(ui: &mut Ui, e: &mut PhotoEditor, places: &Places) {
    let r = places.panel;
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::SURFACE);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("photo_side").max_rect(r.shrink(space::LG)).layout(Layout::top_down(Align::Min)));
    let below = r.bottom() - ZOOM_H - space::LG;
    child.set_clip_rect(Rect::from_min_max(r.min, Pos2::new(r.right(), below)));
    // On a small screen not everything fits.
    let tall = below - child.cursor().top();
    egui::ScrollArea::vertical().id_salt(("photo_panel", e.tool)).max_height(tall).auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(r.width() - space::LG * 2.0);
        inside(ui, e);
    });
    zoom(ui, e, r);
}

fn inside(ui: &mut Ui, e: &mut PhotoEditor) {
    ui.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
    let in_hand = e.selected().map(|m| m.kind).or(match e.tool {
        Tool::Draw(kind) => Some(kind),
        _ => None,
    });
    match (e.tool, in_hand) {
        (Tool::Crop, _) => cutting(ui, e),
        (Tool::Look, None) => adjust(ui, e),
        (Tool::Back, None) => backdrop(ui, e),
        (Tool::Erase, _) => {
            heading(ui, "Eraser");
            ui.label(RichText::new(tr_ui("Click or drag over what you drew.")).font(text::body()).color(color::TEXT_MUTED));
        }
        (_, Some(kind)) => mark(ui, e, kind),
        _ => picture(ui, e),
    }
}

fn heading(ui: &mut Ui, words: &str) {
    ui.label(RichText::new(tr_ui(words)).font(text::title()).color(color::TEXT));
    ui.add_space(space::LG);
}

pub(super) fn label(ui: &mut Ui, words: &str, value: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, tr_ui(words), text::body(), color::TEXT_MUTED);
    ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, value, text::body(), color::TEXT_DIM);
    ui.add_space(space::XS);
}

/// A button as wide as asked for, with its words in the middle.
fn wide(ui: &mut Ui, id: &str, icon: Option<&str>, words: &str, width: f32, on: bool) -> bool {
    let resting = if on { color::GREY_BUTTON_HOVER } else { color::HOVER };
    let lit = if on { color::GREY_BUTTON_HOVER } else { color::GREY_BUTTON };
    painted(ui, id, icon, words, width, [resting, lit], if on { color::TEXT_BRIGHT } else { color::TEXT })
}

/// `fills`: at rest and under the pointer.
fn painted(ui: &mut Ui, id: &str, icon: Option<&str>, words: &str, width: f32, fills: [egui::Color32; 2], ink: egui::Color32) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let resp = ui.interact(r, Id::new(("photo_wide", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect_filled(r, Rounding::same(radius::MD), fills[usize::from(resp.hovered())]);
    let words = ui.painter().layout_no_wrap(words.to_owned(), text::label(), ink);
    let sign = if icon.is_some() { 22.0 } else { 0.0 };
    let left = r.center().x - (words.size().x + sign) / 2.0;
    if let Some(icon) = icon {
        icons::paint(ui.painter(), Pos2::new(left + 8.0, r.center().y), icon, 15.0, ink);
    }
    ui.painter().galley(Pos2::new(left + sign, r.center().y - words.size().y / 2.0), words, ink);
    resp.clicked()
}

/// Look of the mark in hand, or of the next one.
fn mark(ui: &mut Ui, e: &mut PhotoEditor, kind: Kind) {
    let name = TOOLS.iter().find(|t| t.tool == Tool::Draw(kind)).map_or("", |t| t.name);
    heading(ui, name);
    let now = e.selected().filter(|m| m.kind == kind).cloned().unwrap_or_else(|| e.next_mark(kind, vec![[0.0; 2]]));
    match kind {
        Kind::Text => words(ui, e),
        Kind::Emoji => emojis(ui, e, &now),
        Kind::Focus => {
            ui.label(RichText::new(tr_ui("Draw around what matters. The rest gets darker.")).font(text::body()).color(color::TEXT_MUTED));
            ui.add_space(space::LG);
        }
        _ => {}
    }
    if !matches!(kind, Kind::Emoji | Kind::Focus) {
        sample::show(ui, e, &now);
        ui.add_space(space::LG);
    }
    styles(ui, e, &now);
    if !matches!(kind, Kind::Emoji | Kind::Focus) && (kind != Kind::Blur || now.cover == Cover::Solid) {
        colors::section(ui, e);
    }
    if kind != Kind::Focus && (kind != Kind::Blur || now.cover != Cover::Solid) {
        thickness(ui, e, &now);
    }
    if kind != Kind::Blur {
        solid(ui, e, &now);
    }
    if e.selected().is_some() {
        ui.add_space(space::SM);
        let half = (ui.available_width() - space::SM) / 2.0;
        ui.horizontal(|ui| {
            if wide(ui, "again", Some(icons::COPY), tr_ui("Duplicate"), half, false) {
                e.duplicate();
            }
            if wide(ui, "remove", Some(icons::TRASH), tr_ui("Remove"), half, false) {
                e.remove_selected();
            }
        });
    }
}

/// What there is to choose between for this kind.
fn styles(ui: &mut Ui, e: &mut PhotoEditor, now: &Mark) {
    let kind = now.kind;
    if kind == Kind::Text {
        if let Some(new) = choice(ui, "letters", &Letters::ALL, now.letters, 2) {
            e.style.letters = new;
            e.alter(|m| m.letters = new);
        }
    }
    if kind == Kind::Blur {
        if let Some(new) = choice(ui, "cover", &Cover::ALL, now.cover, 3) {
            e.style.cover = new;
            e.alter(|m| m.cover = new);
        }
    }
    if matches!(kind, Kind::Box | Kind::Oval) {
        if let Some(new) = choice(ui, "filled", &[(false, "Outline"), (true, "Filled")], now.filled, 2) {
            e.style.filled = new;
            e.alter(|m| m.filled = new);
        }
    }
    if kind == Kind::Box {
        if let Some(new) = choice(ui, "round", &[(false, "Sharp"), (true, "Round")], now.round, 2) {
            e.style.round = new;
            e.alter(|m| m.round = new);
        }
    }
    if kind == Kind::Arrow {
        if let Some(new) = choice(ui, "both", &[(false, "One end"), (true, "Both ends")], now.both, 2) {
            e.style.both = new;
            e.alter(|m| m.both = new);
        }
    }
    if matches!(kind, Kind::Line | Kind::Arrow | Kind::Box | Kind::Oval) && !now.filled {
        if let Some(new) = choice(ui, "dashed", &[(false, "Solid line"), (true, "Dashed")], now.dashed, 2) {
            e.style.dashed = new;
            e.alter(|m| m.dashed = new);
        }
    }
    if !matches!(kind, Kind::Pen | Kind::Marker | Kind::Number | Kind::Emoji | Kind::Focus) {
        ui.add_space(space::SM);
    }
}

/// The emojis to choose from. The one in hand is lit.
fn emojis(ui: &mut Ui, e: &mut PhotoEditor, now: &Mark) {
    const COLUMNS: usize = 5;
    let ppp = ui.ctx().pixels_per_point();
    // A few in each picture of the screen, so nothing stops for them.
    for name in emoji::ALL.iter().skip(e.faces.len()).take(8) {
        let picture = emoji::picture(name, (28.0 * ppp).round() as u32);
        let picture = picture.map(|p| ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.rgba));
        e.faces.push(ui.ctx().load_texture("emoji", picture.unwrap_or_default(), TextureOptions::LINEAR));
    }
    if e.faces.len() < emoji::ALL.len() {
        ui.ctx().request_repaint();
    }
    let cell = Vec2::new(ui.available_width() / COLUMNS as f32, 40.0);
    let rows = emoji::ALL.len().div_ceil(COLUMNS);
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell.y * rows as f32), Sense::hover());
    for (n, (name, face)) in emoji::ALL.iter().zip(e.faces.clone()).enumerate() {
        let r = Rect::from_min_size(all.min + Vec2::new((n % COLUMNS) as f32 * cell.x, (n / COLUMNS) as f32 * cell.y), cell).shrink(1.0);
        let resp = ui.interact(r, Id::new(("photo_emoji", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = now.text == *name;
        if on || resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), if on { color::GREY_BUTTON_HOVER } else { color::HOVER });
        }
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().image(face.id(), Rect::from_center_size(r.center(), Vec2::splat(28.0)), whole, egui::Color32::WHITE);
        if resp.clicked() {
            e.emoji = name;
            e.alter(|m| m.text = (*name).to_owned());
        }
    }
    ui.add_space(space::LG);
}

fn solid(ui: &mut Ui, e: &mut PhotoEditor, now: &Mark) {
    let kind = now.kind;
    label(ui, if kind == Kind::Focus { "Strength" } else { "Opacity" }, &format!("{:.0}%", now.solid * 100.0));
    let mut level = (now.solid - 0.1) / 0.9;
    if slider(ui, &mut level) {
        let new = 0.1 + 0.9 * level;
        e.solid[usize::from(kind == Kind::Marker)] = new;
        e.tune_mark(|m| m.solid = new);
    }
}

/// Some buttons of which one is chosen, `columns` in a row.
fn choice<T: Copy + PartialEq>(ui: &mut Ui, id: &str, all: &[(T, &str)], now: T, columns: usize) -> Option<T> {
    let mut chosen = None;
    let each = (ui.available_width() - space::SM * (columns - 1) as f32) / columns as f32;
    for row in all.chunks(columns) {
        ui.horizontal(|ui| {
            for (value, words) in row {
                if wide(ui, &format!("{id}{words}"), None, tr_ui(words), each, *value == now) && *value != now {
                    chosen = Some(*value);
                }
            }
        });
        ui.add_space(space::SM);
    }
    chosen
}

impl PhotoEditor {
    /// Changes the selected mark, as one step.
    fn alter(&mut self, how: impl FnOnce(&mut Mark)) {
        let Some(id) = self.sel else { return };
        let change = |p: &mut rewarp::photo::Photo| {
            if let Some(mark) = p.mark(id) {
                how(mark);
            }
        };
        // While a text is typed it all counts as one step.
        if self.typing.is_some() { self.h.adjust(change) } else { self.h.change(change) }
    }

    /// The same while a slider is moved: all of it is one step.
    fn tune_mark(&mut self, how: impl FnOnce(&mut Mark)) {
        if let Some(id) = self.sel {
            self.tune(|p| {
                if let Some(mark) = p.mark(id) {
                    how(mark);
                }
            });
        }
    }

    /// For what is selected, and for all that comes.
    pub(super) fn take_color(&mut self, c: [u8; 3]) {
        self.color = c;
        self.alter(|m| m.color = c);
    }
}

/// The field for the words of a text.
fn words(ui: &mut Ui, e: &mut PhotoEditor) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::INSET);
    ui.add_space(space::LG);
    let Some(mark) = e.selected().filter(|m| m.kind == Kind::Text) else {
        let hint = tr_ui("Click on the picture");
        ui.painter().text(r.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER, hint, text::body(), color::TEXT_DIM);
        return;
    };
    let (id, mut typed) = (mark.id, mark.text.clone());
    let row = ui.fonts(|f| f.row_height(&text::body()));
    let place = Rect::from_center_size(r.center(), Vec2::new(r.width() - 24.0, row));
    let field = ui.new_child(egui::UiBuilder::new().max_rect(place)).add(
        TextEdit::singleline(&mut typed)
            .id(Id::new("photo_words"))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .font(text::body())
            .text_color(color::TEXT)
            .hint_text(tr_ui("Type here"))
            .desired_width(place.width()),
    );
    let elsewhere = ui.memory(|m| m.has_focus(Id::new(colors::CODE)));
    if e.typing.is_some() && !field.has_focus() && !field.lost_focus() && !elsewhere {
        field.request_focus();
    }
    if field.gained_focus() && e.typing.is_none() {
        e.typing = Some(e.h.now().clone());
    }
    if field.changed() {
        e.h.adjust(|p| {
            if let Some(mark) = p.mark(id) {
                mark.text = typed;
            }
        });
    }
    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape)) {
        e.settle();
    }
}

fn slider(ui: &mut Ui, level: &mut f32) -> bool {
    let changed = ui_kit::media::level_slider(ui, level, Vec2::new(ui.available_width(), 22.0));
    ui.add_space(space::MD);
    changed
}

fn thickness(ui: &mut Ui, e: &mut PhotoEditor, now: &Mark) {
    let (kind, long) = (now.kind, e.long_side());
    let mut level = level_of(kind, now.width, long);
    let name = match kind {
        Kind::Text | Kind::Number | Kind::Emoji => "Size",
        Kind::Blur => "Strength",
        _ => "Thickness",
    };
    label(ui, name, &format!("{:.0}", now.width.max(1.0)));
    if slider(ui, &mut level) {
        e.thick[thickness_of(kind)] = level;
        e.tune_mark(|m| m.width = width_of(kind, level, long));
    }
}

/// Nothing in hand: what is done to the whole picture.
fn picture(ui: &mut Ui, e: &mut PhotoEditor) {
    heading(ui, "Picture");
    let half = (ui.available_width() - space::SM) / 2.0;
    ui.horizontal(|ui| {
        if wide(ui, "turn", Some(icons::TURN), tr_ui("Rotate"), half, false) {
            e.turn();
        }
        if wide(ui, "flip", Some(icons::FLIP), tr_ui("Flip"), half, false) {
            e.flip();
        }
    });
    ui.add_space(space::SM);
    let full = ui.available_width();
    if wide(ui, "words", Some(icons::TEXT), tr_ui("Copy text from picture"), full, false) {
        e.copy_words();
    }
    ui.add_space(space::XL);
    let [l, t, r, b] = e.h.now().visible();
    label(ui, "Size", &format!("{:.0} × {:.0}", r - l, b - t));
}

/// Brightness and colours of the whole picture.
fn adjust(ui: &mut Ui, e: &mut PhotoEditor) {
    heading(ui, "Adjust");
    let mut look = e.h.now().look;
    let mut changed = false;
    for (name, value) in [
        ("Brightness", &mut look.light),
        ("Contrast", &mut look.contrast),
        ("Saturation", &mut look.color),
        ("Warmth", &mut look.warmth),
    ] {
        label(ui, name, &signed(*value * 100.0));
        let mut level = (*value + 1.0) / 2.0;
        if slider(ui, &mut level) {
            *value = level * 2.0 - 1.0;
            // The middle holds on a little.
            if value.abs() < 0.04 {
                *value = 0.0;
            }
            changed = true;
        }
    }
    if changed {
        e.tune(|p| p.look = look);
    }
    let full = ui.available_width();
    if !e.h.now().look.is_plain() && wide(ui, "plain", Some(icons::RESTORE), tr_ui("Reset"), full, false) {
        e.settle();
        e.h.change(|p| p.look = Default::default());
    }
}

/// "+12", "-7", and plain "0".
fn signed(value: f32) -> String {
    if value.abs() < 0.5 { "0".to_owned() } else { format!("{value:+.0}") }
}

/// What is behind the picture.
fn backdrop(ui: &mut Ui, e: &mut PhotoEditor) {
    const COLUMNS: usize = 4;
    heading(ui, "Backdrop");
    let mut back = e.h.now().back;
    let cell = Vec2::new(ui.available_width() / COLUMNS as f32, 44.0);
    let all: Vec<Option<Colors>> = std::iter::once(None).chain(BACKDROPS.into_iter().map(Some)).collect();
    let (area, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), cell.y * all.len().div_ceil(COLUMNS) as f32), Sense::hover());
    for (n, choice) in all.into_iter().enumerate() {
        let r = Rect::from_min_size(area.min + Vec2::new((n % COLUMNS) as f32 * cell.x, (n / COLUMNS) as f32 * cell.y), cell).shrink(4.0);
        let resp = ui.interact(r, Id::new(("photo_backdrop", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if let Some(shades) = choice {
            colors::gradient(ui.painter(), r, shades, radius::MD);
            ui.painter().rect_stroke(r, Rounding::same(radius::MD), Stroke::new(1.0_f32, color::CARD_EDGE_HOVER));
        } else {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), if resp.hovered() { color::GREY_BUTTON } else { color::HOVER });
            icons::paint(ui.painter(), r.center(), icons::NONE, 17.0, color::TEXT_MUTED);
        }
        if choice == back.colors {
            ui.painter().rect_stroke(r.expand(3.0), Rounding::same(radius::MD + 3.0), Stroke::new(1.5_f32, color::TEXT_BRIGHT));
        }
        let clicked = resp.clicked();
        if choice.is_none() {
            resp.on_hover_text(tr_ui("None"));
        }
        if clicked && choice != back.colors {
            e.settle();
            e.h.change(|p| p.back.colors = choice);
            e.view = Default::default();
        }
    }
    if back.colors.is_none() {
        return;
    }
    ui.add_space(space::LG);
    for (name, value) in [("Space", &mut back.room), ("Corners", &mut back.round)] {
        label(ui, name, &format!("{:.0}", *value * 100.0));
        if slider(ui, value) {
            let (room, round) = (name == "Space", *value);
            e.tune(|p| *(if room { &mut p.back.room } else { &mut p.back.round }) = round);
        }
    }
}

fn cutting(ui: &mut Ui, e: &mut PhotoEditor) {
    heading(ui, "Crop");
    let third = (ui.available_width() - space::SM * 2.0) / 3.0;
    for row in SHAPES.chunks(3) {
        ui.horizontal(|ui| {
            for (name, shape) in row {
                if wide(ui, name, None, tr_ui(name), third, e.cut.shape == *shape) {
                    let size = e.h.now().size;
                    e.cut.hold(*shape, [size.0 as f32, size.1 as f32]);
                }
            }
        });
        ui.add_space(space::SM);
    }
    ui.add_space(space::MD);
    let area = e.cut.area;
    label(ui, "Size", &format!("{:.0} × {:.0}", area[2] - area[0], area[3] - area[1]));
    ui.add_space(space::MD);
    let half = (ui.available_width() - space::SM) / 2.0;
    ui.horizontal(|ui| {
        if wide(ui, "cancel", None, tr_ui("Cancel"), half, false) {
            e.choose(Tool::Move);
        }
        let fills = [color::ACCENT_DEFAULT, color::ACCENT_DEFAULT.gamma_multiply(0.88)];
        if painted(ui, "crop", None, tr_ui("Crop"), half, fills, color::ON_PRIMARY) {
            e.apply_cut();
        }
    });
}

/// At the bottom of the panel: how closely one looks.
fn zoom(ui: &mut Ui, e: &mut PhotoEditor, panel: Rect) {
    let r = Rect::from_min_max(Pos2::new(panel.left() + space::LG, panel.bottom() - space::LG - ZOOM_H), panel.max - Vec2::splat(space::LG));
    ui.painter().rect_filled(r, Rounding::same(radius::MD), color::INSET);
    let mut button = |icon: &str, x: f32, by: f32| {
        let at = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(30.0));
        let mut place = ui.new_child(egui::UiBuilder::new().id_salt(icon).max_rect(at));
        if ui_kit::icon_button(&mut place, icon, 30.0, 13.0, color::TEXT_MUTED).clicked() {
            e.view.zoom_by(by);
        }
    };
    button(icons::MINUS, r.left() + 19.0, 1.0 / 1.25);
    button(icons::ADD, r.right() - 19.0, 1.25);
    let middle = Rect::from_center_size(r.center(), Vec2::new(r.width() - 80.0, 30.0));
    let resp = ui.interact(middle, Id::new("photo_fit"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let ink = if resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT };
    ui.painter().text(middle.center(), Align2::CENTER_CENTER, format!("{:.0}%", e.view.percent() * 100.0), text::body(), ink);
    let tip = if e.view.is_all() { "Real size" } else { "Show all of it" };
    if resp.on_hover_text(tr_ui(tip)).clicked() {
        if e.view.is_all() { e.view.show_pixels() } else { e.view = Default::default() }
    }
}
