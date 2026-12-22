//! The bar at the top, the tools at the bottom, and the colours and thickness
//! above them.

use egui::{Align, Align2, CursorIcon, Id, Key, Layout, Pos2, Rect, Rounding, Sense, Stroke, TextEdit, Ui, Vec2};
use rewarp::photo::Kind;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons, Button};

use super::{level_of, rgb, thickness_of, width_of, PhotoEditor, Tool};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets;
use crate::ui::{clean, editor, tr_ui};

pub(super) const COLORS: [[u8; 3]; 8] =
    [[255, 59, 48], [255, 149, 0], [255, 214, 10], [52, 199, 89], [10, 132, 255], [191, 90, 242], [255, 255, 255], [20, 20, 22]];

pub(super) struct Entry {
    pub(super) tool: Tool,
    icon: &'static str,
    name: &'static str,
    pub(super) key: Key,
}

const fn entry(tool: Tool, icon: &'static str, name: &'static str, key: Key) -> Entry {
    Entry { tool, icon, name, key }
}

pub(super) const TOOLS: [Entry; 10] = [
    entry(Tool::Move, icons::POINTER, "Move", Key::V),
    entry(Tool::Crop, icons::FRAME, "Crop", Key::C),
    entry(Tool::Draw(Kind::Pen), icons::EDIT, "Pen", Key::P),
    entry(Tool::Draw(Kind::Marker), icons::MARKER, "Marker", Key::M),
    entry(Tool::Draw(Kind::Arrow), icons::ARROW, "Arrow", Key::A),
    entry(Tool::Draw(Kind::Line), icons::LINE, "Line", Key::L),
    entry(Tool::Draw(Kind::Box), icons::SQUARE, "Box", Key::R),
    entry(Tool::Draw(Kind::Oval), icons::CIRCLE, "Circle", Key::O),
    entry(Tool::Draw(Kind::Text), icons::TEXT, "Text", Key::T),
    entry(Tool::Draw(Kind::Blur), icons::BLUR, "Blur", Key::B),
];

const TILE: Vec2 = Vec2::new(62.0, 50.0);
const EDGE: f32 = 6.0;
const GAP: f32 = 2.0;
const OPTIONS_H: f32 = 46.0;

pub(super) struct Places {
    tools: Rect,
    options: Option<Rect>,
}

impl Places {
    pub(super) fn cover(&self, p: Pos2) -> bool {
        self.tools.contains(p) || self.options.is_some_and(|r| r.contains(p))
    }

    /// What is left of the stage above them. The options come and go; the
    /// picture must not jump because of that.
    pub(super) fn top(&self) -> f32 {
        self.tools.top() - OPTIONS_H - 8.0
    }
}

/// What kind of mark the colours and the thickness are for.
fn kind_in_hand(e: &PhotoEditor) -> Option<Kind> {
    e.selected().map(|m| m.kind).or(match e.tool {
        Tool::Draw(kind) => Some(kind),
        _ => None,
    })
}

pub(super) fn places(e: &PhotoEditor, stage: Rect) -> Places {
    let count = TOOLS.len() as f32;
    let width = (TILE.x * count + GAP * (count - 1.0) + EDGE * 2.0).min(stage.width() - 24.0);
    let size = Vec2::new(width, TILE.y + EDGE * 2.0);
    let tools = Rect::from_min_size(Pos2::new(stage.center().x - width / 2.0, stage.bottom() - size.y - 14.0), size);
    let wide = match (e.tool, kind_in_hand(e)) {
        (Tool::Crop, _) => Some(212.0),
        (_, Some(Kind::Blur)) => Some(210.0),
        (_, Some(Kind::Text)) => Some(660.0),
        (_, Some(_)) => Some(440.0),
        _ => None,
    };
    let options = wide.map(|w: f32| {
        let w = w.min(stage.width() - 24.0);
        Rect::from_min_size(Pos2::new(stage.center().x - w / 2.0, tools.top() - OPTIONS_H - 8.0), Vec2::new(w, OPTIONS_H))
    });
    Places { tools, options }
}

/// Lies on the picture and keeps clicks from it.
fn panel(ui: &mut Ui, name: &str, r: Rect, layout: Layout) -> Ui {
    ui.interact(r, Id::new(("photo_panel", name)), Sense::click_and_drag());
    let shadow = egui::Shadow { offset: Vec2::new(0.0, 6.0), blur: 24.0, spread: 0.0, color: egui::Color32::from_black_alpha(130) };
    ui.painter().add(shadow.as_shape(r, radius::LG));
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::POPOVER);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(name).max_rect(r.shrink2(Vec2::new(12.0, 0.0))).layout(layout));
    ui_kit::theme::on_popover(&mut child);
    child
}

pub(super) fn tools(ui: &mut Ui, e: &mut PhotoEditor, places: &Places) {
    if let Some(r) = places.options {
        options(ui, e, r);
    }
    drop(panel(ui, "tools", places.tools, Layout::left_to_right(Align::Center)));
    let count = TOOLS.len() as f32;
    let wide = (places.tools.width() - EDGE * 2.0 - GAP * (count - 1.0)) / count;
    for (n, tool) in TOOLS.iter().enumerate() {
        let at = places.tools.min + Vec2::new(EDGE + n as f32 * (wide + GAP), EDGE);
        let r = Rect::from_min_size(at, Vec2::new(wide, TILE.y));
        let resp = ui.interact(r, Id::new(("photo_tool", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = e.tool == tool.tool;
        if on || resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), if on { color::GREY_BUTTON_HOVER } else { color::GREY_BUTTON });
        }
        let ink = if on || resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
        icons::paint(ui.painter(), Pos2::new(r.center().x, r.top() + 18.0), tool.icon, 18.0, ink);
        ui.painter().text(Pos2::new(r.center().x, r.bottom() - 11.0), Align2::CENTER_CENTER, tr_ui(tool.name), text::caption(), ink);
        let clicked = resp.clicked();
        resp.on_hover_text(format!("{:?}", tool.key));
        if clicked {
            e.choose(tool.tool);
        }
    }
}

fn options(ui: &mut Ui, e: &mut PhotoEditor, r: Rect) {
    let mut ui = panel(ui, "options", r, Layout::left_to_right(Align::Center));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.x = space::XS;
    if e.tool == Tool::Crop {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            if ui.add(Button::accent(tr_ui("Crop")).icon(icons::CHECK)).clicked() {
                e.apply_cut();
            }
            if ui.add(Button::secondary(tr_ui("Cancel"))).clicked() {
                e.choose(Tool::Move);
            }
        });
        return;
    }
    let Some(kind) = kind_in_hand(e) else { return };
    if kind == Kind::Text {
        words(ui, e);
    }
    if kind != Kind::Blur {
        let now = e.selected().map_or(e.color, |m| m.color);
        for (n, c) in COLORS.into_iter().enumerate() {
            if swatch(ui, n, c, c == now) {
                e.color = c;
                if let Some(id) = e.sel {
                    recolor(e, id, c);
                }
            }
        }
        ui.add_space(space::SM);
    }
    thickness(ui, e, kind);
}

fn recolor(e: &mut PhotoEditor, id: u64, c: [u8; 3]) {
    let paint = |p: &mut rewarp::photo::Photo| {
        if let Some(mark) = p.mark(id) {
            mark.color = c;
        }
    };
    // While a text is typed it all counts as one step.
    if e.typing.is_some() { e.h.adjust(paint) } else { e.h.change(paint) }
}

/// The field for the words of a text.
fn words(ui: &mut Ui, e: &mut PhotoEditor) {
    let field_w = (ui.available_width() - 400.0).max(120.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(field_w, 32.0), Sense::hover());
    ui.painter().rect_filled(r, Rounding::same(radius::SM), color::INSET);
    let Some(mark) = e.selected().filter(|m| m.kind == Kind::Text) else {
        let hint = tr_ui("Click on the picture");
        ui.painter().text(r.left_center() + Vec2::new(10.0, 0.0), Align2::LEFT_CENTER, hint, text::body(), color::TEXT_DIM);
        ui.add_space(space::SM);
        return;
    };
    let (id, mut typed) = (mark.id, mark.text.clone());
    let row = ui.fonts(|f| f.row_height(&text::body()));
    let place = Rect::from_center_size(r.center(), Vec2::new(r.width() - 20.0, row));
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
    ui.add_space(space::SM);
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

fn thickness(ui: &mut Ui, e: &mut PhotoEditor, kind: Kind) {
    let long = e.long_side();
    let slot = thickness_of(kind);
    let mut level = e.selected().map_or(e.thick[slot], |m| level_of(kind, m.width, long));
    let dot = |ui: &mut Ui, r: f32| {
        let (place, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        ui.painter().circle_filled(place.center(), r, color::TEXT_MUTED);
    };
    dot(ui, 2.0);
    let changed = ui_kit::media::level_slider(ui, &mut level, Vec2::new((ui.available_width() - 24.0).clamp(60.0, 150.0), 24.0));
    dot(ui, 5.5);
    if changed {
        e.thick[slot] = level;
        if let Some(id) = e.sel {
            if e.tuning.is_none() && e.typing.is_none() {
                e.tuning = Some(e.h.now().clone());
            }
            e.h.adjust(|p| {
                if let Some(mark) = p.mark(id) {
                    mark.width = width_of(kind, level, long);
                }
            });
        }
    } else if !ui.input(|i| i.pointer.any_down()) {
        if let Some(before) = e.tuning.take() {
            e.h.keep(before);
        }
    }
}

fn swatch(ui: &mut Ui, n: usize, c: [u8; 3], on: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let resp = ui.interact(r, Id::new(("photo_color", n)), Sense::click());
    let size = if resp.hovered() { 9.5 } else { 8.5 };
    // The ring keeps black visible on the dark panel.
    ui.painter().circle(r.center(), size, rgb(c), Stroke::new(1.0_f32, color::CARD_EDGE_HOVER));
    if on {
        ui.painter().circle_stroke(r.center(), 12.0, Stroke::new(1.5_f32, color::TEXT_BRIGHT));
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
    let name = e.path.file_stem().unwrap_or_default().to_string_lossy();
    let name = widgets::fit(&left, &name, text::title(), (r.width() * 0.22).min(260.0));
    left.label(egui::RichText::new(name).font(text::title()).color(color::TEXT));
    left.add_space(space::MD);
    if tool(&mut left, icons::UNDO, "Undo", e.h.can_undo()) {
        e.step(true);
    }
    if tool(&mut left, icons::REDO, "Redo", e.h.can_redo()) {
        e.step(false);
    }
    if tool(&mut left, icons::TURN, "Rotate", e.file.is_some()) {
        e.turn();
    }
    if e.view.zoom != 1.0 && left.add(Button::secondary(&format!("{:.0}%", e.view.zoom * 100.0))).on_hover_text(tr_ui("Show all of it")).clicked() {
        e.view = Default::default();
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
