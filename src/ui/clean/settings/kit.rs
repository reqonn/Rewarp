//! Building blocks of the Clean settings page: cards, rows and the controls
//! that sit on the right of a row (dropdowns, sliders, segmented choices,
//! hotkey fields, text fields, chips and the quality chooser).

use std::ops::RangeInclusive;

use egui::{
    Align, Align2, CursorIcon, FontFamily, FontId, Id, Label, Layout, Margin, Pos2, Rect, Response,
    RichText, Rounding, Sense, Stroke, TextEdit, Ui, UiBuilder, Vec2,
};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, semibold, space, text};

use super::super::widgets::{self as cw, ItemKind};
use crate::ui::tr_ui;

/// Height of every control on the right of a row.
pub(super) const CONTROL_H: f32 = 34.0;
/// Memory key holding the id of the dropdown that is open (only one at a time).
const OPEN_DROPDOWN: &str = "clean_settings_open_dropdown";

pub(super) fn label_font() -> FontId {
    FontId::new(14.0, semibold())
}

pub(super) fn desc_font() -> FontId {
    FontId::new(13.0, FontFamily::Proportional)
}

/// Closes whichever settings dropdown is open.
pub(super) fn close_dropdowns(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Id>(Id::new(OPEN_DROPDOWN)));
}

// ---------------------------------------------------------------------------
// Page structure
// ---------------------------------------------------------------------------

/// Page header: icon tile, title and one line about it.
pub(super) fn page_header(ui: &mut Ui, icon: &str, title: &str, desc: &str) {
    const TILE: f32 = 48.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), TILE), Sense::hover());
    let tile = Rect::from_min_size(r.min, Vec2::splat(TILE));
    let p = ui.painter();
    p.rect_filled(tile, Rounding::same(radius::LG), color::RAISED);
    icons::paint(p, tile.center(), icon, 21.0, color::TEXT);
    let x = tile.right() + space::LG;
    p.text(Pos2::new(x, r.top() + 1.0), Align2::LEFT_TOP, tr_ui(title), text::heading(), color::TEXT);
    p.text(Pos2::new(x, r.bottom() - 1.0), Align2::LEFT_BOTTOM, tr_ui(desc), desc_font(), color::TEXT_MUTED);
    ui.add_space(space::XL);
}

/// The tabs of a page: words on a line, the open one white and underlined.
/// Returns the tab that was clicked.
pub(super) fn tabs(ui: &mut Ui, names: &[&str], current: usize) -> Option<usize> {
    const H: f32 = 38.0;
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), H), Sense::hover());
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0_f32, color::LINE_SOFT));
    let mut picked = None;
    let mut x = r.left();
    for (i, name) in names.iter().enumerate() {
        let on = i == current;
        let g = ui.painter().layout_no_wrap(tr_ui(name).to_owned(), label_font(), egui::Color32::PLACEHOLDER);
        let word = Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(g.size().x, H));
        let hit = word.expand2(Vec2::new(space::MD, 0.0)).intersect(r);
        let resp = ui.interact(hit, Id::new(("settings_tab", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let fg = if on || resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
        ui.painter().galley(Pos2::new(x, r.center().y - g.size().y / 2.0), g, fg);
        if on {
            let line = Rect::from_min_max(Pos2::new(word.left(), r.bottom() - 2.0), word.max);
            ui.painter().rect_filled(line, Rounding::same(1.0), color::TEXT);
        }
        if resp.clicked() && !on {
            picked = Some(i);
        }
        x = word.right() + space::XXL;
    }
    ui.add_space(space::XL);
    picked
}

/// Left-aligned heading used when several pages are stacked (search results).
pub(super) fn section_header(ui: &mut Ui, icon: &str, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::SM;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
        icons::paint(ui.painter(), r.center(), icon, 16.0, color::TEXT_MUTED);
        ui.label(RichText::new(tr_ui(title)).font(text::title()).color(color::TEXT));
    });
    ui.add_space(space::MD);
}

/// A rounded `SURFACE` card with a title row and a hairline under it. No
/// title ("") when the tab already says it.
pub(super) fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(color::SURFACE)
        .rounding(Rounding::same(radius::LG))
        .inner_margin(Margin {
            left: space::XL,
            right: space::XL,
            top: if title.is_empty() { space::XS } else { space::LG },
            bottom: space::XS,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
            if !title.is_empty() {
                ui.label(RichText::new(tr_ui(title)).font(text::title()).color(color::TEXT));
                ui.add_space(space::MD);
                hairline(ui, space::XL);
            }
            add(ui);
        });
    ui.add_space(space::LG);
}

/// Divider between rows inside a card.
pub(super) fn divider(ui: &mut Ui) {
    hairline(ui, 0.0);
}

fn hairline(ui: &mut Ui, bleed: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        (r.left() - bleed)..=(r.right() + bleed),
        r.center().y,
        Stroke::new(1.0_f32, color::LINE_SOFT),
    );
}

/// The least width for the text of a row, and the least beside a control that
/// cannot be smaller.
const TEXT_LEAST: f32 = 160.0;
const TEXT_SQUEEZED: f32 = 100.0;

/// One setting: label and description on the left, `control` on the right
/// (laid out right to left, so add the rightmost control first).
pub(super) fn row(ui: &mut Ui, label: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    let pad = space::MD + 2.0;
    let w = ui.available_width();
    let top = ui.cursor().min + Vec2::new(0.0, pad);
    let h_id = Id::new(("clean_settings_row_h", label));
    let prev_h = ui.data(|d| d.get_temp::<f32>(h_id)).unwrap_or(CONTROL_H).max(CONTROL_H);

    // In a narrow window the text keeps its place, and sliders are shorter.
    let left = (w * 0.3).max(TEXT_LEAST + space::XXL).min(w);
    let ctrl_rect = Rect::from_min_size(Pos2::new(top.x + left, top.y), Vec2::new(w - left, prev_h));
    let mut cu = ui.new_child(
        UiBuilder::new()
            .id_salt(("ctrl", label))
            .max_rect(ctrl_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    cu.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
    control(&mut cu);
    let ctrl_w = if cu.min_rect().width() > 1.0 { cu.min_rect().width() } else { 0.0 };

    let text_w = (w - ctrl_w - space::XXL).max(TEXT_SQUEEZED);
    // A lone label sits level with its control.
    let label_drop = if desc.is_empty() { (CONTROL_H - ui.fonts(|f| f.row_height(&label_font()))) * 0.5 } else { 0.0 };
    let mut tu = ui.new_child(
        UiBuilder::new()
            .id_salt(("text", label))
            .max_rect(Rect::from_min_size(top, Vec2::new(text_w, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
    );
    tu.spacing_mut().item_spacing.y = 3.0;
    tu.add_space(label_drop);
    tu.label(RichText::new(tr_ui(label)).font(label_font()).color(color::TEXT));
    if !desc.is_empty() {
        tu.add(Label::new(RichText::new(desc).font(desc_font()).color(color::TEXT_MUTED)).wrap());
    }
    let h = tu.min_rect().height().max(CONTROL_H);
    if (h - prev_h).abs() > 0.5 {
        // Lay the row out again before it is shown, so it never jumps.
        ui.data_mut(|d| d.insert_temp(h_id, h));
        ui.ctx().request_discard("settings row height");
    }
    ui.allocate_rect(
        Rect::from_min_size(ui.cursor().min, Vec2::new(w, h + pad * 2.0)),
        Sense::hover(),
    );
}

/// A row whose content spans the full card width (lists, chooser cards).
pub(super) fn block(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(space::LG);
    add(ui);
    ui.add_space(space::LG);
}

/// A folder on one line: written the Windows way, a long one without its middle.
pub(super) fn path(folder: &str) -> String {
    const MOST: usize = 58;
    let folder = folder.replace('/', "\\");
    if folder.chars().count() <= MOST {
        return folder;
    }
    let (start, rest) = folder.split_once('\\').unwrap_or(("", &folder));
    let room = MOST - start.chars().count() - 3;
    // As many of the last folders as there is room for, always the last one.
    let mut end = String::new();
    for part in rest.rsplit('\\') {
        if !end.is_empty() && end.chars().count() + part.chars().count() + 1 > room {
            break;
        }
        end = if end.is_empty() { part.to_owned() } else { format!("{part}\\{end}") };
    }
    format!("{start}\\…\\{end}")
}

/// Muted caption text, e.g. under a list.
pub(super) fn caption(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).font(desc_font()).color(color::TEXT_DIM));
}

// ---------------------------------------------------------------------------
// Dropdowns
// ---------------------------------------------------------------------------

pub(super) fn is_dropdown_open(ui: &Ui, id: Id) -> bool {
    ui.data(|d| d.get_temp::<Id>(Id::new(OPEN_DROPDOWN))) == Some(id)
}

/// Only one is open at a time.
pub(super) fn set_dropdown_open(ui: &Ui, id: Id, open: bool) {
    cw::forget_menu(ui.ctx(), id.with("menu"));
    let key = Id::new(OPEN_DROPDOWN);
    ui.data_mut(|d| {
        if open {
            d.insert_temp(key, id);
        } else {
            d.remove::<Id>(key);
        }
    });
}

/// Flat dark button showing the current value and a caret. Returns the
/// response and whether its menu is open.
pub(super) fn dropdown_button(ui: &mut Ui, id: Id, label: &str, width: f32) -> (Response, bool) {
    let mut open = is_dropdown_open(ui, id);
    // Room for the whole name, within reason.
    let beside = space::MD * 2.0 + 18.0;
    let name = ui.painter().layout_no_wrap(label.to_owned(), text::body(), color::TEXT).size().x.ceil() + 1.0;
    let width = width.max((name + beside).min(300.0));
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.clicked() {
        open = !open;
        set_dropdown_open(ui, id, open);
    }
    let fill = if open || resp.hovered() { color::HOVER } else { color::RAISED };
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(radius::MD), fill);
    let shown = cw::fit(ui, label, text::body(), width - beside);
    p.text(
        Pos2::new(rect.left() + space::MD, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        text::body(),
        color::TEXT,
    );
    icons::paint(
        p,
        Pos2::new(rect.right() - space::MD - 5.0, rect.center().y),
        icons::CHEVRON_DOWN,
        12.0,
        color::TEXT_DIM,
    );
    (resp, open)
}

/// The list under a [`dropdown_button`]. `build` returns `true` when an
/// option was picked, which closes the menu.
pub(super) fn dropdown_menu(ui: &Ui, id: Id, anchor: Rect, width: f32, build: impl FnOnce(&mut Ui) -> bool) {
    let mut picked = false;
    let close = cw::popup_menu(
        ui.ctx(),
        id.with("menu"),
        Pos2::new(anchor.left(), anchor.bottom() + space::XS),
        width.max(anchor.width()),
        |ui| picked = build(ui),
    );
    if close || picked {
        cw::forget_menu(ui.ctx(), id.with("menu"));
        close_dropdowns(ui.ctx());
    }
}

/// Dropdown button plus its menu.
pub(super) fn dropdown(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    width: f32,
    menu_w: f32,
    build: impl FnOnce(&mut Ui) -> bool,
) {
    let id = Id::new(("clean_settings_dd", id_salt));
    let (resp, open) = dropdown_button(ui, id, label, width);
    if open {
        dropdown_menu(ui, id, resp.rect, menu_w, build);
    }
}

/// Dropdown over a fixed list of values. Returns the one picked, if it
/// differs from `current`.
pub(super) fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id_salt: &str,
    current: T,
    options: &[(T, &str)],
    width: f32,
) -> Option<T> {
    let label = options.iter().find(|(v, _)| *v == current).map_or("", |(_, l)| l);
    let mut picked = None;
    dropdown(ui, id_salt, tr_ui(label), width, width, |ui| {
        for &(v, l) in options {
            if option(ui, l, v == current) {
                picked = Some(v);
            }
        }
        picked.is_some()
    });
    picked.filter(|v| *v != current)
}

/// A menu option with a ✓ when it is the current value.
pub(super) fn option(ui: &mut Ui, label: &str, selected: bool) -> bool {
    cw::menu_item(ui, label, ItemKind::Normal, selected.then_some(icons::CHECK))
}

/// An app or game in a menu: its picture, its name and quietly its file.
/// `lit`: the arrow keys are on it.
pub(super) fn app_option(ui: &mut Ui, icon: f32, name: &str, detail: &str, selected: bool, lit: bool, picture: impl FnOnce(&mut Ui, Rect)) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
    if lit || resp.hovered() {
        ui.painter().rect_filled(rect, Rounding::same(radius::SM), color::MENU_HOVER);
    }
    let y = rect.center().y;
    let at = Rect::from_center_size(Pos2::new(rect.left() + space::SM + icon / 2.0, y), Vec2::splat(icon));
    picture(ui, at);
    let mut right = rect.right() - space::MD;
    if selected {
        icons::paint(ui.painter(), Pos2::new(right - 7.0, y), icons::CHECK, 14.0, color::TEXT_BRIGHT);
        right -= 14.0 + space::SM;
    }
    let left = at.right() + space::MD;
    if !detail.is_empty() {
        let detail = cw::fit(ui, detail, text::caption(), (right - left) * 0.45);
        right = ui.painter().text(Pos2::new(right, y), Align2::RIGHT_CENTER, detail, text::caption(), color::TEXT_DIM).left() - space::MD;
    }
    let name = cw::fit(ui, name, text::menu(), right - left);
    ui.painter().text(Pos2::new(left, y), Align2::LEFT_CENTER, name, text::menu(), color::TEXT_BRIGHT);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A greyed-out option with a short reason on the right.
pub(super) fn option_disabled(ui: &mut Ui, label: &str, reason: &str) {
    cw::menu_item(ui, label, ItemKind::Disabled, Some(tr_ui(reason)));
}

// ---------------------------------------------------------------------------
// Other controls
// ---------------------------------------------------------------------------

/// Thin slider: grey track, white fill and knob. Shorter where there is less
/// room. Returns `true` while the value changes.
pub(in crate::ui) fn slider(ui: &mut Ui, id_salt: &str, value: &mut f32, range: RangeInclusive<f32>, width: f32) -> bool {
    let (min, max) = (*range.start(), *range.end());
    let width = width.min(ui.available_width()).max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
    let resp = ui.interact(rect, Id::new(("clean_settings_slider", id_salt)), Sense::click_and_drag());
    let knob_r = 7.0;
    let track = Rect::from_center_size(rect.center(), Vec2::new(width - knob_r * 2.0, 4.0));
    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let v = min + (max - min) * t;
            if (v - *value).abs() > f32::EPSILON {
                *value = v;
                changed = true;
            }
        }
    }
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let x = track.left() + track.width() * t;
    let p = ui.painter();
    p.rect_filled(track, Rounding::same(2.0), color::HOVER);
    p.rect_filled(
        Rect::from_min_max(track.min, Pos2::new(x, track.bottom())),
        Rounding::same(2.0),
        color::TEXT,
    );
    let active = resp.hovered() || resp.dragged();
    p.circle_filled(Pos2::new(x, rect.center().y), if active { knob_r + 1.0 } else { knob_r }, color::PRIMARY_HOVER);
    resp.on_hover_cursor(CursorIcon::PointingHand);
    changed
}

/// Value shown next to a slider, right-aligned in a fixed width so the
/// slider does not jump while dragging.
pub(super) fn value_label(ui: &mut Ui, s: &str, width: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, CONTROL_H), Sense::hover());
    ui.painter().text(
        Pos2::new(r.right(), r.center().y),
        Align2::RIGHT_CENTER,
        s,
        label_font(),
        color::TEXT,
    );
}

/// Segmented choice on a dark track; the current option sits on `RAISED`.
/// Closer together where there is less room. Returns the option clicked, if it
/// differs from `current`.
pub(super) fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    id_salt: &str,
    options: &[(T, &str)],
    current: T,
) -> Option<T> {
    let widest = options
        .iter()
        .map(|(_, l)| ui.painter().layout_no_wrap(tr_ui(l).to_owned(), text::label(), color::TEXT).size().x)
        .fold(0.0, f32::max);
    let n = options.len() as f32;
    let room = (ui.available_width() - 4.0) / n;
    let seg_w = (widest + space::XL * 2.0).max(72.0).min(room.max(widest + space::SM * 2.0));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(seg_w * n + 4.0, CONTROL_H), Sense::hover());
    cw::segmented_in(ui, rect, id_salt, options, current)
}

/// Dark box showing a hotkey as key caps. A pencil appears on hover; while
/// `rebinding` it reads "Press a key…". Click toggles rebinding.
pub(super) fn hotkey_field(ui: &mut Ui, combo: &str, rebinding: bool) -> Response {
    let unset = combo.trim().is_empty() || combo.eq_ignore_ascii_case("None");
    let display = if unset { String::new() } else { rewarp::win_ffi::hotkey_display_label(combo) };
    let caps_w = if unset { 0.0 } else { cw::keycap_width(ui, &display) };
    let w = (caps_w + space::MD * 2.0 + 28.0).max(200.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = resp.hovered();
    let fill = if rebinding || hovered { color::BG } else { color::INSET };
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), fill);
    let left = Pos2::new(rect.left() + space::SM, rect.center().y);
    if rebinding {
        ui.painter().text(
            Pos2::new(rect.left() + space::MD, rect.center().y),
            Align2::LEFT_CENTER,
            tr_ui("Press a key…"),
            text::label(),
            color::TEXT,
        );
        ui.painter().text(
            Pos2::new(rect.right() - space::MD, rect.center().y),
            Align2::RIGHT_CENTER,
            tr_ui("Esc clears"),
            text::caption(),
            color::TEXT_DIM,
        );
        ui.ctx().request_repaint();
    } else {
        if unset {
            ui.painter().text(
                Pos2::new(rect.left() + space::MD, rect.center().y),
                Align2::LEFT_CENTER,
                tr_ui("Not set"),
                text::body(),
                color::TEXT_DIM,
            );
        } else {
            cw::keycap(ui, left, &display);
        }
        if hovered {
            icons::paint(
                ui.painter(),
                Pos2::new(rect.right() - space::MD - 4.0, rect.center().y),
                icons::EDIT,
                14.0,
                color::TEXT_MUTED,
            );
        }
    }
    resp
}

/// Single-line text input on a dark field.
pub(super) fn text_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32, password: bool) -> Response {
    egui::Frame::none()
        .fill(color::BG)
        .rounding(Rounding::same(radius::MD))
        .inner_margin(Margin::symmetric(space::MD, 9.0))
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(value)
                    .frame(false)
                    .desired_width(width - space::MD * 2.0)
                    .hint_text(RichText::new(tr_ui(hint)).color(color::TEXT_DIM))
                    .font(text::body())
                    .text_color(color::TEXT)
                    .password(password),
            )
        })
        .inner
}

/// Removable pill (game list entries). Returns `true` when clicked.
pub(super) fn chip(ui: &mut Ui, label: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), text::body(), color::TEXT);
    let w = (galley.size().x + space::MD * 2.0 + 16.0).min(280.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr_ui("Remove"));
    let fill = if resp.hovered() { color::HOVER } else { color::RAISED };
    ui.painter().rect_filled(rect, Rounding::same(15.0), fill);
    let shown = cw::fit(ui, label, text::body(), w - space::MD * 2.0 - 16.0);
    ui.painter().text(
        Pos2::new(rect.left() + space::MD, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        text::body(),
        color::TEXT,
    );
    icons::paint(
        ui.painter(),
        Pos2::new(rect.right() - space::MD - 3.0, rect.center().y),
        icons::CLOSE,
        10.0,
        if resp.hovered() { color::TEXT } else { color::TEXT_DIM },
    );
    resp.clicked()
}

/// One preset of the quality chooser.
pub(super) struct ChoiceTile<'a> {
    pub title: &'a str,
    /// Second half of the title, in a quieter colour ("60 fps").
    pub detail: &'a str,
    /// At the bottom, below "Recommended" or the warning.
    pub size: &'a str,
    /// Why the choice may not suit this PC.
    pub warning: Option<&'a str>,
    pub recommended: bool,
    pub selected: bool,
}

impl ChoiceTile<'_> {
    pub(super) const HEIGHT: f32 = 112.0;

    /// Text wraps, never cut off. The selected tile is lighter, with a tick.
    pub(super) fn show(&self, ui: &mut Ui, width: f32) -> Response {
        let sense = Sense::click();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, Self::HEIGHT), sense);
        let hovered = resp.hovered();
        let round = Rounding::same(radius::LG);
        let p = ui.painter();
        p.rect_filled(rect, round, if self.selected { color::GREY_BUTTON } else if hovered { color::HOVER } else { color::RAISED });
        if self.selected {
            let c = Pos2::new(rect.right() - space::MD - 6.0, rect.top() + space::MD + 8.0);
            p.circle_filled(c, 9.0, color::ACCENT_DEFAULT);
            icons::paint(p, c, icons::CHECK, 11.0, color::ON_PRIMARY);
        }
        let (fg, quiet) = (color::TEXT, color::TEXT_MUTED);
        let x = rect.left() + space::LG;
        let wrap = rect.width() - space::LG - space::SM;
        let y = rect.top() + space::MD;
        let t = p.text(Pos2::new(x, y), Align2::LEFT_TOP, self.title, text::heading(), fg);
        p.text(Pos2::new(x, t.bottom() + 1.0), Align2::LEFT_TOP, self.detail, text::label(), quiet);
        let size = p.layout(self.size.to_owned(), text::caption(), color::TEXT_MUTED, wrap);
        let bottom = rect.bottom() - space::MD - size.size().y;
        p.galley(Pos2::new(x, bottom), size, color::TEXT_MUTED);
        let note = match self.warning {
            Some(w) => Some((w, color::WARNING)),
            None => self.recommended.then_some(("Recommended", color::ACCENT_DEFAULT)),
        };
        if let Some((note, colour)) = note {
            let note = p.layout(tr_ui(note).to_owned(), text::caption(), colour, wrap);
            p.galley(Pos2::new(x, bottom - 1.0 - note.size().y), note, colour);
        }
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }
}

/// Tile with one centred label, for picking one of a few short values.
pub(super) fn small_tile(ui: &mut Ui, size: Vec2, label: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let fill = if selected {
        color::ACCENT_SOFT
    } else if resp.hovered() {
        color::HOVER
    } else {
        color::SURFACE
    };
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::SURFACE);
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), fill);
    let fg = if selected { color::ACCENT_DEFAULT } else { color::TEXT_MUTED };
    let shown = cw::fit(ui, label, label_font(), size.x - space::SM);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, shown, label_font(), fg);
    resp
}

/// Live level bar (0..=1).
pub(super) fn level_bar(ui: &mut Ui, size: Vec2, level: f32) {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let round = Rounding::same(size.y * 0.5);
    ui.painter().rect_filled(r, round, color::RAISED);
    if level > 0.02 {
        let w = (size.x * level.clamp(0.0, 1.0)).max(size.y);
        ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(w, size.y)), round, color::ACCENT_DEFAULT);
    }
}

#[cfg(test)]
mod tests {
    use super::path;

    #[test]
    fn long_folders_lose_their_middle() {
        assert_eq!(path("D:/Clips/Rewarp"), r"D:\Clips\Rewarp");
        let long = path(r"C:\Users\Somebody\Documents\A folder with a long name\Another one of those\Videos\Rewarp");
        assert_eq!(long, r"C:\…\Another one of those\Videos\Rewarp");
        assert!(path(&"x".repeat(200)).ends_with("xxx"));
    }
}
