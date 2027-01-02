//! The list of layers, the topmost first. What is drawn lands on the one that
//! is chosen; dragging lays one above or below others.

use egui::{Align2, Color32, CursorIcon, Id, Key, PointerButton, Pos2, Rect, RichText, Rounding, ScrollArea, Sense, TextEdit, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::photo::{Kind, Mark, Photo, Sheet};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{self, icons};

use super::{held, pixels, PhotoEditor, Tool};
use crate::ui::pages::widgets::{self, menu_divider, menu_item, ItemKind};
use crate::ui::tr_ui;

const ROW: f32 = 46.0;
/// Stands for the picture itself where layers are counted, they begin at 1.
const GROUND: u32 = 0;
/// The picture of a layer in small fits in here.
const SMALL: Vec2 = Vec2::new(56.0, 34.0);
/// Where that begins, and the name after it.
const LEFT: f32 = 36.0;
const NAME: f32 = LEFT + SMALL.x + 12.0;
const MENU: &str = "photo_layer_menu";

fn numbered(sheet: u32) -> String {
    format!("{} {sheet}", tr_ui("Layer"))
}

fn called(sheet: &Sheet) -> String {
    if sheet.name.is_empty() { numbered(sheet.id) } else { sheet.name.clone() }
}

pub(super) fn name(photo: &Photo, sheet: u32) -> String {
    photo.sheets.iter().find(|s| s.id == sheet).map_or_else(|| numbered(sheet), called)
}

/// What is being done with the list.
#[derive(Default)]
pub(super) struct Hand {
    /// The right-click menu: where it is, and of which layer.
    menu: Option<(Pos2, u32)>,
    /// The layer that gets a name, what is typed, and whether that just began.
    naming: Option<(u32, String, bool)>,
    /// How far below the top of its row the dragged one is held.
    grab: Option<f32>,
}

impl Hand {
    /// Esc is for the list then.
    pub(super) fn is_busy(&self) -> bool {
        self.menu.is_some() || self.naming.is_some()
    }
}

enum Wish {
    Choose(u32),
    Show(u32, bool),
    Remove(u32),
    Clear(u32),
    Copy(u32),
    /// Begins to type a name.
    Name(u32),
    /// The place it gets, counted from the lowest.
    Lay(u32, usize),
}

impl PhotoEditor {
    /// The layer that is drawn on.
    pub(super) fn sheet(&self) -> u32 {
        let all = &self.h.now().sheets;
        all.iter().find(|s| s.id == self.sheet).or(all.last()).map_or(rewarp::photo::FIRST, |s| s.id)
    }

    pub(super) fn add_sheet(&mut self) {
        self.settle();
        self.sel = None;
        let mut new = self.sheet();
        self.h.change(|p| new = p.new_sheet(new));
        self.sheet = new;
    }

    /// Puts the selected mark on another layer, or on a new one.
    pub(super) fn move_to_sheet(&mut self, sheet: Option<u32>) {
        let Some((id, from)) = self.selected().map(|m| (m.id, m.sheet)) else { return };
        self.settle();
        let mut to = from;
        self.h.change(|p| {
            to = sheet.unwrap_or_else(|| p.new_sheet(from));
            p.to_sheet(id, to);
        });
        self.sheet = to;
    }

    /// The picture without its drawings, in small.
    fn small_ground(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        // Another one after each change of its colours, or when it is turned.
        let now = std::sync::Arc::as_ptr(&self.base) as u64;
        if let Some((_, _, texture)) = self.small.iter().find(|s| s.0 == GROUND && s.1 == now) {
            return Some(texture.clone());
        }
        let (w, h) = self.base.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let scale = (SMALL.x * 2.0 / w as f32).min(SMALL.y * 2.0 / h as f32).min(1.0);
        let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
        let picture = pixels(&image::imageops::thumbnail(&*self.base, side(w), side(h)));
        self.small.retain(|s| s.0 != GROUND);
        let texture = ctx.load_texture("photo_layer", picture, TextureOptions::LINEAR);
        self.small.push((GROUND, now, texture.clone()));
        Some(texture)
    }

    /// What is on a layer, in small. Drawn anew when something changed.
    fn small(&mut self, ctx: &egui::Context, sheet: u32) -> Option<TextureHandle> {
        let photo = self.h.now();
        let on_it = || photo.marks.iter().filter(|m| m.sheet == sheet);
        // What is blurred looks different when something below it does.
        let now = if on_it().any(|m| m.kind == Kind::Blur) { self.drawings } else { 0 };
        if let Some((_, _, texture)) = self.small.iter().find(|s| s.0 == sheet && s.1 == now) {
            if self.small_of.get(&sheet).is_some_and(|(size, was)| *size == photo.size && on_it().eq(was)) || self.held().is_some() {
                return Some(texture.clone());
            }
        }
        if self.shown.dimensions() != photo.size {
            return None;
        }
        let scale = (SMALL.x * 2.0 / photo.size.0 as f32).min(SMALL.y * 2.0 / photo.size.1 as f32).min(1.0);
        // A thin line would hardly be seen that small.
        let thicker = |m: &Mark| if m.kind.has_two_points() && m.kind != Kind::Blur || matches!(m.kind, Kind::Pen) { Mark { width: m.width.max(2.0 / scale), ..m.clone() } } else { m.clone() };
        let marks: Vec<Mark> = on_it().map(thicker).collect();
        let was = (photo.size, on_it().cloned().collect());
        let picture = held::mixed(&rewarp::photo::layer(&marks, &self.shown, scale));
        self.small.retain(|s| s.0 != sheet && (s.0 == GROUND || photo.sheets.iter().any(|p| p.id == s.0)));
        let texture = ctx.load_texture("photo_layer", picture, TextureOptions::LINEAR);
        self.small.push((sheet, now, texture.clone()));
        self.small_of.insert(sheet, was);
        Some(texture)
    }

    fn follow(&mut self, wish: Wish) {
        self.settle();
        // What is in hand would still count as chosen.
        self.sel = None;
        match wish {
            Wish::Choose(id) => self.sheet = id,
            Wish::Show(id, shown) => self.h.change(|p| p.sheets.iter_mut().filter(|s| s.id == id).for_each(|s| s.hidden = !shown)),
            Wish::Remove(id) => {
                let at = self.h.now().sheets.iter().position(|s| s.id == id).unwrap_or(0);
                self.h.change(|p| p.remove_sheet(id));
                if self.sheet == id {
                    let left = &self.h.now().sheets;
                    self.sheet = left[at.saturating_sub(1).min(left.len() - 1)].id;
                }
            }
            Wish::Clear(id) => self.h.change(|p| p.clear_sheet(id)),
            Wish::Copy(id) => {
                let (mut new, mut last) = (id, self.next_id);
                self.h.change(|p| {
                    new = p.copy_sheet(id, || {
                        last += 1;
                        last
                    });
                });
                (self.sheet, self.next_id) = (new, last);
            }
            Wish::Name(id) => {
                let now = self.h.now().sheets.iter().find(|s| s.id == id).map(called).unwrap_or_default();
                self.sheet = id;
                self.layers.naming = Some((id, now, true));
            }
            Wish::Lay(id, at) => {
                self.h.change(|p| p.move_sheet(id, at));
                self.sheet = id;
            }
        }
    }
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, r: Rect) {
    ui.painter().rect_filled(r, Rounding::same(radius::LG), color::surface());
    let inner = r.shrink2(Vec2::new(space::SM, space::MD));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("photo_layers").max_rect(inner));
    let head = child.horizontal(|ui| {
        ui.add_space(space::SM);
        ui.label(RichText::new(tr_ui("Layers")).font(text::title()).color(color::TEXT));
    });
    let at = Rect::from_center_size(Pos2::new(inner.right() - 17.0, head.response.rect.center().y), Vec2::splat(28.0));
    let mut corner = child.new_child(egui::UiBuilder::new().id_salt("photo_layer_new").max_rect(at));
    if ui_kit::icon_button(&mut corner, icons::ADD, 28.0, 14.0, color::TEXT_MUTED).on_hover_text(tr_ui("New layer")).clicked() {
        e.add_sheet();
    }
    child.add_space(space::SM);
    let tall = inner.bottom() - child.cursor().top();
    ScrollArea::vertical().id_salt("photo_layer_list").max_height(tall).auto_shrink(false).drag_to_scroll(false).show(&mut child, |ui| rows(ui, e));
}

fn rows(ui: &mut Ui, e: &mut PhotoEditor) {
    let sheets = e.h.now().sheets.clone();
    let count = sheets.len();
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), (count + 1) as f32 * ROW), Sense::hover());
    let held = held_row(ui, e, &sheets, all.top());
    let mut wish = None;
    let mut on_top = None;
    for (n, sheet) in sheets.iter().rev().enumerate() {
        let id = Id::new(("photo_layer", sheet.id));
        // The others make room for the one that is dragged.
        let slot = match &held {
            Some(h) if h.from == n => h.to,
            Some(h) if h.from < n && n <= h.to => n - 1,
            Some(h) if h.to <= n && n < h.from => n + 1,
            _ => n,
        };
        let mine = held.as_ref().filter(|h| h.from == n);
        let (place, time) = mine.map_or((slot as f32 * ROW, 0.14), |h| (h.top, 0.0));
        let top = ui.ctx().animate_value_with_time(id.with("top"), place, time);
        let top = if mine.is_some() { place } else { top };
        let lift = ui.ctx().animate_bool_with_time(id.with("lift"), mine.is_some(), 0.14);
        let line = Line { r: Rect::from_min_size(all.min + Vec2::new(0.0, top), Vec2::new(all.width(), ROW)), lift, only: count == 1 };
        // What is lifted lies over the others.
        if lift > 0.0 {
            on_top = Some((line, sheet));
        } else {
            wish = wish.or(row(ui, e, line, sheet));
        }
    }
    let r = Rect::from_min_size(all.min + Vec2::new(0.0, count as f32 * ROW), Vec2::new(all.width(), ROW));
    let ground = ui.interact(r, Id::new("photo_layer_ground"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if ground.hovered() {
        ui.painter().rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), Rounding::same(radius::MD), color::hover());
    }
    let small = e.small_ground(ui.ctx());
    in_small(ui, r, small.as_ref(), 1.0);
    ui.painter().text(Pos2::new(r.left() + NAME, r.center().y), Align2::LEFT_CENTER, tr_ui(e.goal.ground()), text::body(), color::TEXT_MUTED);
    if ground.clicked() {
        e.choose(Tool::Move);
    }
    if let Some((line, sheet)) = on_top {
        if held.is_some() {
            // In a list that is longer than its place.
            ui.scroll_to_rect(line.r, None);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        wish = wish.or(row(ui, e, line, sheet));
    }
    if let Some(h) = held.filter(|h| h.let_go) {
        e.layers.grab = None;
        let id = sheets[count - 1 - h.from].id;
        wish = Some(if h.to == h.from { Wish::Choose(id) } else { Wish::Lay(id, count - 1 - h.to) });
    }
    if let Some(wish) = wish {
        e.follow(wish);
    }
}

/// The row in hand. Rows are counted from the top.
struct Held {
    from: usize,
    /// Where it would come now.
    to: usize,
    /// Below the top of the list.
    top: f32,
    let_go: bool,
}

fn held_row(ui: &Ui, e: &mut PhotoEditor, sheets: &[Sheet], list: f32) -> Option<Held> {
    let count = sheets.len();
    let (from, resp) = sheets.iter().rev().enumerate().find_map(|(n, s)| {
        // As it was in the frame before: the rows come after this.
        let resp = ui.ctx().read_response(Id::new(("photo_layer", s.id)))?;
        (resp.dragged_by(PointerButton::Primary) || resp.drag_stopped_by(PointerButton::Primary)).then_some((n, resp))
    })?;
    let at = resp.interact_pointer_pos()?;
    let grab = *e.layers.grab.get_or_insert_with(|| {
        let first = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
        first.y - list - from as f32 * ROW
    });
    let top = (at.y - grab - list).clamp(0.0, (count - 1) as f32 * ROW);
    let to = ((top / ROW).round() as usize).min(count - 1);
    Some(Held { from, to, top, let_go: resp.drag_stopped() })
}

/// The small picture in a row.
fn in_small(ui: &Ui, r: Rect, picture: Option<&TextureHandle>, level: f32) {
    let place = Rect::from_min_size(Pos2::new(r.left() + LEFT, r.center().y - SMALL.y / 2.0), SMALL);
    ui.painter().rect_filled(place, Rounding::same(4.0), color::inset());
    let Some(picture) = picture else { return };
    let size = picture.size_vec2();
    let size = size * (SMALL.x / size.x).min(SMALL.y / size.y);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    crate::art::paint_rounded_image(ui.painter(), picture.id(), Rect::from_center_size(place.center(), size), Rounding::same(3.0), whole, Color32::WHITE.gamma_multiply(level));
}

/// Where a layer is in the list.
struct Line {
    r: Rect,
    /// 0 to 1: how far it is taken out of the list.
    lift: f32,
    /// There is no other one.
    only: bool,
}

/// One layer, with an eye in front and a bin at its end.
fn row(ui: &mut Ui, e: &mut PhotoEditor, line: Line, sheet: &Sheet) -> Option<Wish> {
    let Line { r, lift, only } = line;
    let resp = ui.interact(r, Id::new(("photo_layer", sheet.id)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let on = e.sheet() == sheet.id;
    let empty = e.h.now().is_empty_sheet(sheet.id);
    let over = ui.rect_contains_pointer(r) && !ui.input(|i| i.pointer.is_decidedly_dragging());
    let back = r.shrink2(Vec2::new(0.0, 1.0));
    if lift > 0.0 {
        let shadow = egui::epaint::Shadow { offset: Vec2::new(0.0, 5.0), blur: 16.0, spread: 0.0, color: Color32::from_black_alpha((150.0 * lift) as u8) };
        ui.painter().add(shadow.as_shape(back, Rounding::same(radius::MD)));
        ui.painter().rect_filled(back, Rounding::same(radius::MD), color::raised());
    }
    if on || over || lift > 0.0 {
        let fill = if on || lift > 0.0 { color::grey_button_hover() } else { color::hover() };
        ui.painter().rect_filled(back, Rounding::same(radius::MD), if on || over { fill } else { fill.gamma_multiply(lift) });
    }
    let button = |ui: &Ui, what: &str, x: f32, icon: &str, resting, tip: &str| {
        let at = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(28.0));
        let resp = ui.interact(at, Id::new(("photo_layer", what, sheet.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        icons::paint(ui.painter(), at.center(), icon, 15.0, if resp.hovered() { color::TEXT_BRIGHT } else { resting });
        resp.on_hover_text(tr_ui(tip)).clicked()
    };
    let (eye, tip) = if sheet.hidden { (icons::HIDDEN, "Show") } else { (icons::SHOWN, "Hide") };
    let eye = button(ui, "eye", r.left() + 18.0, eye, if sheet.hidden { color::TEXT_DIM } else { color::TEXT_MUTED }, tip);
    let small = e.small(ui.ctx(), sheet.id).filter(|_| !empty);
    in_small(ui, r, small.as_ref(), if sheet.hidden { 0.35 } else { 1.0 });
    let words = Rect::from_min_max(Pos2::new(r.left() + NAME, r.top()), Pos2::new(r.right() - 36.0, r.bottom()));
    if e.layers.naming.as_ref().is_some_and(|n| n.0 == sheet.id) {
        return rename(ui, e, sheet, words);
    }
    let ink = match (on, sheet.hidden) {
        (_, true) => color::TEXT_DIM,
        (true, _) => color::TEXT_BRIGHT,
        _ => color::TEXT,
    };
    let shown = widgets::fit(ui, &called(sheet), text::body(), words.width());
    let end = ui.painter().text(words.left_center(), Align2::LEFT_CENTER, shown, text::body(), ink).right();
    let note = widgets::fit(ui, tr_ui("empty"), text::caption(), words.right() - end - space::SM);
    if empty && note == tr_ui("empty") {
        ui.painter().text(Pos2::new(end + space::SM, r.center().y), Align2::LEFT_CENTER, note, text::caption(), color::TEXT_DIM);
    }
    let bin = over && lift == 0.0 && !(only && empty) && button(ui, "bin", r.right() - 18.0, icons::TRASH, color::TEXT_DIM, "Remove");
    if bin {
        crate::ui::second_click::once(ui.ctx());
        return Some(Wish::Remove(sheet.id));
    }
    if eye {
        return Some(Wish::Show(sheet.id, sheet.hidden));
    }
    if let Some(at) = widgets::right_click(ui.ctx()).filter(|at| r.contains(*at) && ui.clip_rect().contains(*at)) {
        widgets::forget_menu(ui.ctx(), Id::new(MENU));
        e.layers.menu = Some((at, sheet.id));
        return Some(Wish::Choose(sheet.id));
    }
    if resp.double_clicked() {
        return Some(Wish::Name(sheet.id));
    }
    resp.clicked().then_some(Wish::Choose(sheet.id))
}

/// The field in place of the name. Enter or a click elsewhere keeps what was
/// typed, Esc does not.
fn rename(ui: &mut Ui, e: &mut PhotoEditor, sheet: &Sheet, words: Rect) -> Option<Wish> {
    let (_, typed, first) = e.layers.naming.as_mut()?;
    let id = Id::new("photo_layer_name");
    let field = words.expand2(Vec2::new(6.0, -9.0));
    ui.painter().rect_filled(field, Rounding::same(radius::SM), color::inset());
    let line = Rect::from_center_size(words.center(), Vec2::new(words.width(), ui.fonts(|f| f.row_height(&text::body()))));
    let hint = RichText::new(numbered(sheet.id)).color(color::TEXT_DIM);
    let edit = TextEdit::singleline(typed).id(id).frame(false).margin(egui::Margin::ZERO).font(text::body()).text_color(color::TEXT).hint_text(hint).desired_width(line.width());
    let resp = ui.new_child(egui::UiBuilder::new().max_rect(line)).add(edit);
    if std::mem::take(first) {
        resp.request_focus();
        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(typed.chars().count()));
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
        return None;
    }
    let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    if !(enter || esc || resp.lost_focus() || resp.clicked_elsewhere()) {
        return None;
    }
    let (_, typed, _) = e.layers.naming.take()?;
    if !esc && typed.trim() != sheet.name {
        e.h.change(|p| p.name_sheet(sheet.id, &typed));
    }
    None
}

/// The right-click menu of a layer.
pub(super) fn menu(ctx: &egui::Context, e: &mut PhotoEditor) {
    let Some((at, id)) = e.layers.menu else { return };
    let photo = e.h.now();
    let count = photo.sheets.len();
    let Some(n) = photo.sheets.iter().position(|s| s.id == id) else {
        e.layers.menu = None;
        return;
    };
    let (hidden, empty) = (photo.sheets[n].hidden, photo.is_empty_sheet(id));
    let mut wish = None;
    let close = widgets::popup_menu(ctx, Id::new(MENU), at, 200.0, |ui| {
        let mut item = |ui: &mut Ui, words: &str, kind: ItemKind, asked: Wish| {
            if menu_item(ui, words, kind, None) {
                wish = Some(asked);
            }
        };
        let if_can = |can: bool| if can { ItemKind::Normal } else { ItemKind::Disabled };
        item(ui, "Rename", ItemKind::Primary, Wish::Name(id));
        item(ui, "Duplicate", ItemKind::Normal, Wish::Copy(id));
        item(ui, if hidden { "Show" } else { "Hide" }, ItemKind::Normal, Wish::Show(id, hidden));
        menu_divider(ui);
        item(ui, "Move up", if_can(n + 1 < count), Wish::Lay(id, n + 1));
        item(ui, "Move down", if_can(n > 0), Wish::Lay(id, n.saturating_sub(1)));
        menu_divider(ui);
        item(ui, "Clear", if_can(!empty), Wish::Clear(id));
        item(ui, "Remove", if count > 1 { ItemKind::Danger } else { ItemKind::Disabled }, Wish::Remove(id));
    });
    if wish.is_some() || close {
        widgets::forget_menu(ctx, Id::new(MENU));
        e.layers.menu = None;
    }
    if let Some(wish) = wish {
        e.follow(wish);
    }
}
