//! Around the picture: the bar at the top and the tools on the left.

use egui::{Align, Align2, CursorIcon, Id, Key, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::photo::Kind;
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons, Button};

use super::{PhotoEditor, Tool};
use crate::state::RewarpUiState;
use crate::ui::clean::widgets;
use crate::ui::{clean, editor, tr_ui};

pub(super) struct Entry {
    pub(super) tool: Tool,
    pub(super) icon: &'static str,
    pub(super) name: &'static str,
    pub(super) key: Key,
}

const fn entry(tool: Tool, icon: &'static str, name: &'static str, key: Key) -> Entry {
    Entry { tool, icon, name, key }
}

/// Two beside each other, in groups.
pub(super) const TOOLS: [Entry; 14] = [
    entry(Tool::Move, icons::POINTER_LINE, "Move", Key::V),
    entry(Tool::Crop, icons::FRAME, "Crop", Key::C),
    entry(Tool::Look, icons::ADJUST, "Adjust", Key::U),
    entry(Tool::Draw(Kind::Blur), icons::BLUR, "Blur", Key::B),
    entry(Tool::Draw(Kind::Pen), icons::PEN, "Pen", Key::P),
    entry(Tool::Draw(Kind::Marker), icons::MARKER, "Marker", Key::M),
    entry(Tool::Erase, icons::ERASER, "Eraser", Key::E),
    entry(Tool::Draw(Kind::Text), icons::TEXT, "Text", Key::T),
    entry(Tool::Draw(Kind::Arrow), icons::ARROW, "Arrow", Key::A),
    entry(Tool::Draw(Kind::Line), icons::LINE, "Line", Key::L),
    entry(Tool::Draw(Kind::Box), icons::SQUARE, "Shape", Key::R),
    entry(Tool::Draw(Kind::Number), icons::NUMBER, "Number", Key::N),
    entry(Tool::Draw(Kind::Image), icons::IMAGE, "Image", Key::I),
    entry(Tool::Draw(Kind::Emoji), icons::EMOJI, "Emoji", Key::S),
];
/// A line comes after these.
const GROUPS: [usize; 3] = [4, 8, 12];

const GAP: f32 = 8.0;
const RAIL_W: f32 = 142.0;
const PANEL_W: f32 = 248.0;
const LAYERS_H: f32 = 206.0;

pub(super) struct Places {
    rail: Rect,
    pub(super) panel: Rect,
    /// Below the panel, once something is drawn and where there is room.
    pub(super) layers: Option<Rect>,
    pub(super) stage: Rect,
}

/// `all`: what is left below the top bar. `layers`: there are some to list.
pub(super) fn places(all: Rect, layers: bool) -> Places {
    let inner = Rect::from_min_max(Pos2::new(all.left() + GAP, all.top()), all.max - Vec2::splat(GAP));
    let rail = Rect::from_min_size(inner.min, Vec2::new(RAIL_W, inner.height()));
    let panel = Rect::from_min_max(Pos2::new(inner.right() - PANEL_W, inner.top()), inner.max);
    let split = panel.bottom() - LAYERS_H;
    let (panel, layers) = if !layers || panel.height() < 560.0 {
        (panel, None)
    } else {
        (panel.with_max_y(split - GAP), Some(panel.with_min_y(split)))
    };
    let stage = Rect::from_min_max(Pos2::new(rail.right() + GAP, inner.top()), Pos2::new(panel.left() - GAP, inner.bottom()));
    Places { rail, panel, layers, stage }
}

pub(super) fn tools(ui: &mut Ui, e: &mut PhotoEditor, places: &Places) {
    let rail = places.rail;
    ui.painter().rect_filled(rail, Rounding::same(radius::LG), color::SURFACE);
    let edge = 6.0;
    const APART: f32 = 13.0;
    let rows = TOOLS.len().div_ceil(2);
    let tall = ((rail.height() - edge * 2.0 - APART * GROUPS.len() as f32) / rows as f32).min(58.0);
    let wide = (rail.width() - edge * 2.0) / 2.0;
    for (n, tool) in TOOLS.iter().enumerate() {
        let above = GROUPS.iter().filter(|g| n >= **g).count() as f32;
        let at = rail.min + Vec2::new(edge + (n % 2) as f32 * wide, edge + (n / 2) as f32 * tall + above * APART);
        if GROUPS.contains(&n) {
            ui.painter().hline(rail.shrink(space::MD).x_range(), at.y - APART / 2.0 - 1.0, Stroke::new(1.0_f32, color::LINE));
        }
        let r = Rect::from_min_size(at + Vec2::splat(1.0), Vec2::new(wide - 2.0, tall - 4.0));
        if !e.goal.allows(tool.tool) {
            icons::paint(ui.painter(), Pos2::new(r.center().x, r.center().y - 8.0), tool.icon, 19.0, color::LINE);
            ui.painter().text(Pos2::new(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, tr_ui(tool.name), text::caption(), color::LINE);
            ui.interact(r, Id::new(("photo_tool", n)), Sense::hover()).on_hover_text(tr_ui("Not when you draw on a video"));
            continue;
        }
        let resp = ui.interact(r, Id::new(("photo_tool", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = e.tool == tool.tool || e.tool == Tool::Draw(Kind::Oval) && tool.tool == Tool::Draw(Kind::Box);
        let lit = ui.ctx().animate_bool_with_time(resp.id, on || resp.hovered(), 0.10);
        let fill = if on { color::GREY_BUTTON } else { color::HOVER };
        ui.painter().rect_filled(r, Rounding::same(radius::MD), fill.gamma_multiply(lit));
        let ink = if on || resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
        icons::paint(ui.painter(), Pos2::new(r.center().x, r.center().y - 8.0), tool.icon, 19.0, ink);
        ui.painter().text(Pos2::new(r.center().x, r.center().y + 14.0), Align2::CENTER_CENTER, widgets::fit(ui, tr_ui(tool.name), text::caption(), r.width() - 2.0), text::caption(), ink);
        let clicked = resp.clicked();
        resp.on_hover_text(format!("{} ({:?})", tr_ui(tool.name), tool.key));
        if clicked {
            e.choose(tool.tool);
            if tool.tool == Tool::Draw(Kind::Image) {
                e.choose_image(None);
            }
        }
    }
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
    if let Some(note) = e.goal.note() {
        left.add_space(space::SM);
        left.label(RichText::new(tr_ui(note)).font(text::body()).color(color::TEXT_MUTED));
    }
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
    if s.add(Button::accent(tr_ui(e.goal.save())).enabled(free && e.is_changed())).clicked() {
        e.save(false);
    }
    if e.goal.is_file() && s.add(Button::secondary(tr_ui("Save as copy")).enabled(free)).clicked() {
        e.save(true);
    }
    if s.add(Button::secondary(tr_ui("Copy")).icon(icons::COPY).enabled(free)).clicked() {
        e.copy();
    }
    let rest = Rect::from_min_max(Pos2::new(left_end + space::SM, r.top() + 6.0), Pos2::new(s.cursor().right() - space::SM, r.bottom()));
    editor::drag_window(ui, state, rest);
    back
}
