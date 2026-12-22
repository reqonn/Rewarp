//! Everything around the picture: the bar at the top, the tools on the left,
//! and on the right what belongs to the tool or mark in hand.

use egui::{Align, Align2, CursorIcon, Id, Key, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, TextEdit, Ui, Vec2};
use rewarp::photo::{Cover, Kind, Letters, Mark};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons, Button};

use super::{level_of, rgb, thickness_of, width_of, PhotoEditor, Tool};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets;
use crate::ui::{clean, editor, tr_ui};

pub(super) const COLORS: [[u8; 3]; 10] = [
    [255, 59, 48],
    [255, 149, 0],
    [255, 214, 10],
    [52, 199, 89],
    [48, 209, 209],
    [10, 132, 255],
    [191, 90, 242],
    [255, 100, 160],
    [255, 255, 255],
    [20, 20, 22],
];

pub(super) struct Entry {
    pub(super) tool: Tool,
    icon: &'static str,
    name: &'static str,
    pub(super) key: Key,
}

const fn entry(tool: Tool, icon: &'static str, name: &'static str, key: Key) -> Entry {
    Entry { tool, icon, name, key }
}

pub(super) const TOOLS: [Entry; 12] = [
    entry(Tool::Move, icons::POINTER, "Move", Key::V),
    entry(Tool::Crop, icons::FRAME, "Crop", Key::C),
    entry(Tool::Draw(Kind::Pen), icons::EDIT, "Pen", Key::P),
    entry(Tool::Draw(Kind::Marker), icons::MARKER, "Marker", Key::M),
    entry(Tool::Erase, icons::ERASER, "Eraser", Key::E),
    entry(Tool::Draw(Kind::Arrow), icons::ARROW, "Arrow", Key::A),
    entry(Tool::Draw(Kind::Line), icons::LINE, "Line", Key::L),
    entry(Tool::Draw(Kind::Box), icons::SQUARE, "Box", Key::R),
    entry(Tool::Draw(Kind::Oval), icons::CIRCLE, "Circle", Key::O),
    entry(Tool::Draw(Kind::Text), icons::TEXT, "Text", Key::T),
    entry(Tool::Draw(Kind::Number), icons::NUMBER, "Number", Key::N),
    entry(Tool::Draw(Kind::Blur), icons::BLUR, "Blur", Key::B),
];

/// What the cut can be held to; 0 is free.
const SHAPES: [(&str, f32); 5] = [("Free", 0.0), ("16:9", 16.0 / 9.0), ("4:3", 4.0 / 3.0), ("1:1", 1.0), ("9:16", 9.0 / 16.0)];

const GAP: f32 = 8.0;
const RAIL_W: f32 = 74.0;
const PANEL_W: f32 = 236.0;

pub(super) struct Places {
    rail: Rect,
    panel: Rect,
    pub(super) stage: Rect,
}

/// `all`: what is left below the top bar.
pub(super) fn places(all: Rect) -> Places {
    let inner = Rect::from_min_max(Pos2::new(all.left() + GAP, all.top()), all.max - Vec2::splat(GAP));
    let rail = Rect::from_min_size(inner.min, Vec2::new(RAIL_W, inner.height()));
    let panel = Rect::from_min_max(Pos2::new(inner.right() - PANEL_W, inner.top()), inner.max);
    let stage = Rect::from_min_max(Pos2::new(rail.right() + GAP, inner.top()), Pos2::new(panel.left() - GAP, inner.bottom()));
    Places { rail, panel, stage }
}

pub(super) fn tools(ui: &mut Ui, e: &mut PhotoEditor, places: &Places) {
    let rail = places.rail;
    ui.painter().rect_filled(rail, Rounding::same(radius::LG), color::SURFACE);
    let edge = 6.0;
    let tall = ((rail.height() - edge * 2.0) / TOOLS.len() as f32).min(58.0);
    for (n, tool) in TOOLS.iter().enumerate() {
        let at = rail.min + Vec2::new(edge, edge + n as f32 * tall);
        let r = Rect::from_min_size(at, Vec2::new(rail.width() - edge * 2.0, tall - 4.0));
        let resp = ui.interact(r, Id::new(("photo_tool", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = e.tool == tool.tool;
        let lit = ui.ctx().animate_bool_with_time(resp.id, on || resp.hovered(), 0.10);
        let fill = if on { color::GREY_BUTTON } else { color::HOVER };
        ui.painter().rect_filled(r, Rounding::same(radius::MD), fill.gamma_multiply(lit));
        let ink = if on || resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
        icons::paint(ui.painter(), Pos2::new(r.center().x, r.center().y - 8.0), tool.icon, 19.0, ink);
        ui.painter().text(Pos2::new(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, tr_ui(tool.name), text::caption(), ink);
        let clicked = resp.clicked();
        resp.on_hover_text(format!("{} ({:?})", tr_ui(tool.name), tool.key));
        if clicked {
            e.choose(tool.tool);
        }
    }
}

/// The panel on the right.
pub(super) fn panel(ui: &mut Ui, e: &mut PhotoEditor, places: &Places) {
    let r = places.panel;
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::SURFACE);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("photo_side").max_rect(r.shrink(space::LG)).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(r);
    let ui = &mut child;
    ui.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
    let in_hand = e.selected().map(|m| m.kind).or(match e.tool {
        Tool::Draw(kind) => Some(kind),
        _ => None,
    });
    match (e.tool, in_hand) {
        (Tool::Crop, _) => cutting(ui, e),
        (Tool::Erase, _) => {
            heading(ui, "Eraser");
            ui.label(RichText::new(tr_ui("Click or drag over what you drew.")).font(text::body()).color(color::TEXT_MUTED));
        }
        (_, Some(kind)) => mark(ui, e, kind),
        _ => picture(ui, e),
    }
    zoom(ui, e, r);
}

fn heading(ui: &mut Ui, words: &str) {
    ui.label(RichText::new(tr_ui(words)).font(text::title()).color(color::TEXT));
    ui.add_space(space::LG);
}

fn label(ui: &mut Ui, words: &str, value: &str) {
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

/// Colour and thickness of the mark in hand, or of the next one.
fn mark(ui: &mut Ui, e: &mut PhotoEditor, kind: Kind) {
    let name = TOOLS.iter().find(|t| t.tool == Tool::Draw(kind)).map_or("", |t| t.name);
    heading(ui, name);
    if kind == Kind::Text {
        words(ui, e);
    }
    if kind == Kind::Text {
        let now = e.selected().map_or(e.letters, |m| m.letters);
        if let Some(new) = choice(ui, "letters", "Style", &Letters::ALL, now, 2) {
            e.letters = new;
            e.alter(|m| m.letters = new);
        }
    }
    let cover = e.selected().map_or(e.cover, |m| m.cover);
    if kind == Kind::Blur {
        if let Some(new) = choice(ui, "cover", "Style", &Cover::ALL, cover, 3) {
            e.cover = new;
            e.alter(|m| m.cover = new);
        }
    }
    if matches!(kind, Kind::Box | Kind::Oval) {
        let now = e.selected().map_or(e.filled, |m| m.filled);
        if let Some(new) = choice(ui, "filled", "Style", &[(false, "Outline"), (true, "Filled")], now, 2) {
            e.filled = new;
            e.alter(|m| m.filled = new);
        }
    }
    if kind != Kind::Blur || cover == Cover::Solid {
        label(ui, "Color", "");
        let now = e.selected().map_or(e.color, |m| m.color);
        let cell = ui.available_width() / 5.0;
        for (row, colors) in COLORS.chunks(5).enumerate() {
            let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
            for (n, c) in colors.iter().enumerate() {
                let r = Rect::from_min_size(line.min + Vec2::new(n as f32 * cell, 0.0), Vec2::new(cell, 36.0));
                if swatch(ui, row * 5 + n, r, *c, *c == now) {
                    e.take_color(*c);
                }
            }
        }
        ui.add_space(space::SM);
        let full = ui.available_width();
        if wide(ui, "pick", Some(icons::PICK), tr_ui("Pick from picture"), full, e.picking) {
            e.picking = !e.picking;
        }
        ui.add_space(space::LG);
    }
    if kind != Kind::Blur || cover != Cover::Solid {
        thickness(ui, e, kind);
    }
    if e.selected().is_some() {
        ui.add_space(space::LG);
        let full = ui.available_width();
        let half = (full - space::SM) / 2.0;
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

/// Some buttons of which one is chosen, `columns` in a row.
fn choice<T: Copy + PartialEq>(ui: &mut Ui, id: &str, name: &str, all: &[(T, &str)], now: T, columns: usize) -> Option<T> {
    label(ui, name, "");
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
    ui.add_space(space::SM);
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
    if e.typing.is_some() && !field.has_focus() && !field.lost_focus() {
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

fn thickness(ui: &mut Ui, e: &mut PhotoEditor, kind: Kind) {
    let long = e.long_side();
    let slot = thickness_of(kind);
    let mut level = e.selected().map_or(e.thick[slot], |m| level_of(kind, m.width, long));
    let name = match kind {
        Kind::Text | Kind::Number => "Size",
        Kind::Blur => "Strength",
        _ => "Thickness",
    };
    label(ui, name, &format!("{:.0}", width_of(kind, level, long).max(1.0)));
    if slider(ui, &mut level) {
        e.thick[slot] = level;
        if let Some(id) = e.sel {
            e.tune(|p| {
                if let Some(mark) = p.mark(id) {
                    mark.width = width_of(kind, level, long);
                }
            });
        }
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
    let r = Rect::from_min_max(Pos2::new(panel.left() + space::LG, panel.bottom() - space::LG - 34.0), panel.max - Vec2::splat(space::LG));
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

fn swatch(ui: &mut Ui, n: usize, r: Rect, c: [u8; 3], on: bool) -> bool {
    let resp = ui.interact(r, Id::new(("photo_color", n)), Sense::click());
    let size = if resp.hovered() { 11.5 } else { 10.5 };
    // The ring keeps black visible on the dark panel.
    ui.painter().circle(r.center(), size, rgb(c), Stroke::new(1.0_f32, color::CARD_EDGE_HOVER));
    if on {
        ui.painter().circle_stroke(r.center(), 14.5, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// True when the user wants to go back.
pub(super) fn top(ui: &mut Ui, e: &mut PhotoEditor, state: &mut RewarpUiState, r: Rect) -> bool {
    let inner = r.shrink2(Vec2::new(space::MD, 0.0));
    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    left.spacing_mut().item_spacing.x = space::XS;
    let tool = |ui: &mut Ui, icon: &str, tip: &str, on: bool| {
        let ink = if on { color::TEXT } else { color::TEXT_DIM };
        ui_kit::icon_button(ui, icon, 34.0, 17.0, ink).on_hover_text(tr_ui(tip)).clicked() && on
    };
    let back = tool(&mut left, icons::BACK, "Back", true);
    let name = widgets::fit(&left, &e.name, text::title(), (r.width() * 0.22).min(260.0));
    left.label(RichText::new(name).font(text::title()).color(color::TEXT));
    left.add_space(space::MD);
    if tool(&mut left, icons::UNDO, "Undo", e.h.can_undo()) {
        e.step(true);
    }
    if tool(&mut left, icons::REDO, "Redo", e.h.can_redo()) {
        e.step(false);
    }
    let left_end = left.cursor().left();

    let controls = Rect::from_min_max(Pos2::new(r.right() - clean::WINDOW_CONTROLS_W, r.top()), r.max);
    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(controls).layout(Layout::right_to_left(Align::Center)));
    let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
    clean::window_controls(&mut right, &ui.ctx().clone(), state, max);

    let slot = Rect::from_min_max(Pos2::new(left_end, r.top()), Pos2::new(controls.left() - space::LG, r.bottom()));
    let mut s = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(Layout::right_to_left(Align::Center)));
    s.spacing_mut().item_spacing.x = space::SM;
    let free = e.file.is_some() && !e.saving;
    if s.add(Button::accent(tr_ui("Save")).enabled(free && e.is_changed())).clicked() {
        e.save(false);
    }
    if s.add(Button::secondary(tr_ui("Save as copy")).enabled(free)).clicked() {
        e.save(true);
    }
    if s.add(Button::secondary(tr_ui("Copy")).icon(icons::COPY).enabled(free)).clicked() {
        e.copy();
    }
    let rest = Rect::from_min_max(Pos2::new(left_end + space::SM, r.top() + 6.0), Pos2::new(s.cursor().right() - space::SM, r.bottom()));
    editor::drag_window(ui, state, rest);
    back
}
