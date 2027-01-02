//! The picture on the stage and everything the pointer does on it.

use egui::{Align2, Color32, CursorIcon, Id, PointerButton, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use rewarp::photo::{Area, Ink, Kind, Mark, Point};
use rewarp::ui_kit::colors::solid;
use rewarp::ui_kit::theme::{color, text};

use super::{erase, held, width_of, zoom, PhotoEditor, Tool};
use crate::ui::tr_ui;

/// Around the picture.
pub(super) const MARGIN: f32 = 24.0;


/// How closely one looks, and where.
#[derive(Clone, Copy)]
pub(in crate::ui) struct View {
    /// 1 shows all of it.
    zoom: f32,
    pan: Vec2,
    /// Pixels on screen for one of the picture when all of it is shown.
    fit: f32,
}

const MOST: f32 = 32.0;

impl View {
    /// Pixels on screen for one of the picture: 1 is its real size.
    pub(super) fn percent(&self) -> f32 {
        self.fit * self.zoom
    }

    /// What is in the middle of the stage when one looks at `part`.
    pub(super) fn middle(&self, part: Area, ppp: f32) -> Point {
        let by = ppp / self.percent();
        let at = |low: f32, high: f32, pan: f32| ((low + high) / 2.0 - pan * by).clamp(low, high);
        [at(part[0], part[2], self.pan.x), at(part[1], part[3], self.pan.y)]
    }

    pub(super) fn is_all(&self) -> bool {
        self.zoom == 1.0 && self.pan == Vec2::ZERO
    }

    pub(super) fn zoom_by(&mut self, by: f32) {
        let new = (self.zoom * by).clamp(1.0, (MOST / self.fit).max(1.0));
        self.pan *= new / self.zoom;
        self.zoom = new;
    }

    /// In its real size.
    pub(super) fn show_pixels(&mut self) {
        (self.zoom, self.pan) = (1.0 / self.fit, Vec2::ZERO);
    }
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, pan: Vec2::ZERO, fit: 1.0 }
    }
}

/// Between places in the picture and on screen.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Map {
    /// The visible part on screen, with the room around it.
    pub(in crate::ui) rect: Rect,
    from: Pos2,
    pub(super) scale: f32,
}

impl Map {
    /// `part` of the picture as large as fits into `room`, but not blown up.
    pub(in crate::ui) fn new(part: Area, room: Rect, view: View, ppp: f32) -> Self {
        let size = Vec2::new((part[2] - part[0]).max(1.0), (part[3] - part[1]).max(1.0));
        let fits = (room.width() / size.x).min(room.height() / size.y);
        // Never blown up by itself: that only makes it blurry.
        let scale = fits.min(1.0 / ppp).max(0.001) * view.zoom;
        let mut rect = Rect::from_center_size(room.center() + view.pan, size * scale);
        // On whole pixels, or it would be a little blurred in its real size.
        let min = (rect.min.to_vec2() * ppp).round() / ppp;
        rect = Rect::from_min_size(min.to_pos2(), rect.size());
        Self { rect, from: Pos2::new(part[0], part[1]), scale }
    }

    pub(super) fn to_screen(self, p: Point) -> Pos2 {
        self.rect.min + (Pos2::new(p[0], p[1]) - self.from) * self.scale
    }

    pub(super) fn to_picture(self, p: Pos2) -> Point {
        let at = self.from + (p - self.rect.min) / self.scale;
        [at.x, at.y]
    }

    pub(super) fn area(self, a: Area) -> Rect {
        Rect::from_min_max(self.to_screen([a[0], a[1]]), self.to_screen([a[2], a[3]]))
    }
}

/// Where all of the picture fits in.
pub(super) fn room(stage: Rect) -> Rect {
    let r = stage.shrink(MARGIN);
    r.with_max_y(r.bottom() - zoom::ROOM)
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, stage: Rect) {
    let Some(texture) = e.texture.clone() else {
        ui.painter().text(stage.center(), Align2::CENTER_CENTER, tr_ui("Loading..."), text::body(), color::TEXT_DIM);
        return;
    };
    let room = room(stage);
    let size = [e.h.now().size.0 as f32, e.h.now().size.1 as f32];
    let part = if e.tool == Tool::Crop { [0.0, 0.0, size[0], size[1]] } else { e.h.now().visible() };
    let resp = ui.interact(stage, Id::new("photo_stage"), Sense::click_and_drag());
    let over = resp.contains_pointer() && !e.saving && !ui.rect_contains_pointer(zoom::place(stage));
    look_closer(ui, e, room, part, over);
    let ppp = ui.ctx().pixels_per_point();
    e.view.fit = Map::new(part, room, View::default(), ppp).scale * ppp;
    let map = Map::new(part, room, e.view, ppp);

    let painter = ui.painter().with_clip_rect(stage);
    let picture = paint_picture(&painter, e, texture.id(), map, size);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let pressed = over && e.menu.is_none() && ui.input(|i| i.pointer.primary_pressed());
    // Only what began here: a slider that is pulled over the picture does nothing
    // to it.
    let held = resp.is_pointer_button_down_on() && !e.saving && ui.input(|i| i.pointer.primary_down());
    let square = ui.input(|i| i.modifiers.shift);
    let at = pointer.map(|p| map.to_picture(p));
    if let (true, Some(screen), Some(place)) = (resp.secondary_clicked() && e.tool != Tool::Crop && !e.picking, pointer, at) {
        e.open_menu(ui.ctx(), screen, place, 6.0 / map.scale);
    }
    // The selected one can be moved whatever the tool.
    if let (Some(p), Tool::Draw(kind)) = (at.filter(|_| pressed && !e.picking), e.tool) {
        let on_it = e.selected().is_some_and(|m| m.is_at(p, 6.0 / map.scale, e.h.now().size));
        let handle = e.selected().is_some_and(|m| handles(m, e.h.now().size).iter().any(|(h, _)| map.to_screen(*h).distance(map.to_screen(p)) <= 10.0));
        if on_it && !handle && kind.has_two_points() {
            let id = e.sel;
            e.settle();
            e.sel = id;
            e.grab = Some((p, e.h.now().clone()));
        }
    }
    // The space bar turns every tool into a hand.
    let hand = !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_down(egui::Key::Space));
    if hand {
        ui.ctx().set_cursor_icon(if held { CursorIcon::Grabbing } else { CursorIcon::Grab });
        if held {
            e.view.pan += ui.input(|i| i.pointer.delta());
        }
    } else if e.picking {
        pick(ui, e, &painter, pointer.filter(|_| over), at, pressed);
    } else if e.tool != Tool::Crop && stretching(ui, e, map, pointer.filter(|_| pressed), at.filter(|_| held), over) {
    } else if e.grab.is_some() && matches!(e.tool, Tool::Draw(_)) {
        moving(ui, e, map, None, at.filter(|_| held), over, false);
    } else {
    match e.tool {
        Tool::Crop => e.cut.drag(ui, &painter, map, size, pointer.filter(|_| pressed), pointer.filter(|_| held), over),
        Tool::Move | Tool::Look | Tool::Draw(Kind::Image) => {
            let twice = over && resp.double_clicked();
            moving(ui, e, map, at.filter(|_| pressed), at.filter(|_| held), over, twice);
        }
        Tool::Erase => erase::erasing(ui, e, map, at.filter(|_| pressed), at.filter(|_| held), over),
        Tool::Draw(Kind::Number) => stamping(ui, e, map, Kind::Number, at.filter(|_| pressed), at.filter(|_| held), over),
        Tool::Draw(Kind::Text) => writing(ui, e, map, at.filter(|_| pressed), over),
        Tool::Draw(kind) => drawing(ui, e, map, kind, at.filter(|_| pressed), at.filter(|_| held), square, over),
    }
    }
    let on_picture = painter.with_clip_rect(stage.intersect(picture.expand(1.0)));
    held::paint(ui, &on_picture, e, map);
    if let Some(live) = &e.live {
        paint_tail(&on_picture, map, live, &e.tail, at.filter(|_| held));
    }
    held::paint_above(&on_picture, e, map);
    if let Some(mark) = e.selected().filter(|_| e.tool != Tool::Crop && e.live.is_none()) {
        paint_selected(&painter, map, mark, e.h.now().size);
    }
    if over && !hand && !e.picking {
        tip_of_the_tool(ui, e, &painter, map, pointer);
    }
}

/// Returns where it is.
fn paint_picture(p: &egui::Painter, e: &PhotoEditor, texture: egui::TextureId, map: Map, size: Point) -> Rect {
    let photo = e.h.now();
    // Its edge must be seen also where it has the colour of what is around it.
    let shadow = egui::Shadow { offset: Vec2::new(0.0, 8.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(140) };
    p.add(shadow.as_shape(map.rect, 0.0));
    let [l, t, r, b] = if e.tool == Tool::Crop { [0.0, 0.0, size[0], size[1]] } else { photo.visible() };
    let uv = Rect::from_min_max(Pos2::new(l / size[0], t / size[1]), Pos2::new(r / size[0], b / size[1]));
    p.rect_filled(map.rect, 0.0, color::surface());
    p.image(texture, map.rect, uv, Color32::WHITE);
    p.rect_stroke(map.rect.expand(0.5), 0.0, Stroke::new(1.0_f32, color::grey_button_hover()));
    map.rect
}

/// The end of the line that is drawn, up to the pointer. The rest of it is in
/// the picture already.
fn paint_tail(p: &egui::Painter, map: Map, live: &Mark, tail: &[Point], pointer: Option<Point>) {
    if live.kind.has_two_points() {
        return;
    }
    let mut line: Vec<Pos2> = tail.iter().chain(&pointer).map(|t| map.to_screen(*t)).collect();
    line.dedup_by(|a, b| a.distance(*b) < 0.3);
    let (wide, tint) = ((live.width * map.scale).max(1.0), solid(live.color).gamma_multiply(live.solid));
    if live.solid >= 1.0 {
        // Round joints, where one line meets the next.
        for at in &line {
            p.circle_filled(*at, wide / 2.0, tint);
        }
    }
    for l in line.windows(2) {
        p.line_segment([l[0], l[1]], Stroke::new(wide, tint));
    }
}

fn paint_selected(p: &egui::Painter, map: Map, mark: &Mark, size: (u32, u32)) {
    let (white, dark) = (Color32::from_white_alpha(230), Color32::from_black_alpha(130));
    if !matches!(mark.kind, Kind::Line | Kind::Arrow) {
        let r = map.area(mark.bounds(size)).expand(4.0);
        p.rect_stroke(r, 2.0, Stroke::new(3.0_f32, dark));
        p.rect_stroke(r, 2.0, Stroke::new(1.0_f32, white));
    }
    for (at, _) in handles(mark, size) {
        let at = map.to_screen(at);
        p.circle_filled(at, 6.5, dark);
        p.circle_filled(at, 5.0, Color32::WHITE);
    }
}

/// Pen, marker and eraser show how thick they are.
fn tip_of_the_tool(ui: &Ui, e: &PhotoEditor, p: &egui::Painter, map: Map, pointer: Option<Pos2>) {
    let wide = match e.tool {
        Tool::Draw(kind @ (Kind::Pen | Kind::Marker)) => width_of(kind, e.style(kind).thick, e.long_side()),
        Tool::Erase if !e.eraser.whole => e.eraser_width(),
        _ => return,
    };
    let Some(at) = pointer else { return };
    let r = wide * map.scale / 2.0;
    if r < 3.0 {
        return;
    }
    ui.ctx().set_cursor_icon(CursorIcon::None);
    p.circle_stroke(at, r + 1.0, Stroke::new(1.0_f32, Color32::from_black_alpha(150)));
    p.circle_stroke(at, r, Stroke::new(1.0_f32, Color32::from_white_alpha(230)));
}

/// The wheel zooms at the pointer; dragging with the middle button moves the
/// picture.
fn look_closer(ui: &Ui, e: &mut PhotoEditor, room: Rect, part: Area, over: bool) {
    if !over {
        return;
    }
    let (zoom, middle, at) = ui.input(|i| {
        let middle = if i.pointer.button_down(PointerButton::Middle) { i.pointer.delta() } else { Vec2::ZERO };
        (i.zoom_delta() * (i.smooth_scroll_delta.y / 260.0).exp(), middle, i.pointer.latest_pos())
    });
    if let Some(at) = at.filter(|_| zoom != 1.0) {
        let ppp = ui.ctx().pixels_per_point();
        let point = Map::new(part, room, e.view, ppp).to_picture(at);
        e.view.zoom_by(zoom);
        // The point under the pointer stays there.
        e.view.pan += at - Map::new(part, room, e.view, ppp).to_screen(point);
    }
    e.view.pan += middle;
    // All of it stays in the middle. Of a larger one the edges can be reached,
    // and a little beyond.
    let size = Map::new(part, room, e.view, ui.ctx().pixels_per_point()).rect.size();
    let slack = |size: f32, room: f32| if size <= room + 0.5 { 0.0 } else { (size - room) / 2.0 + 40.0 };
    let most = Vec2::new(slack(size.x, room.width()), slack(size.y, room.height()));
    e.view.pan = e.view.pan.clamp(-most, most);
}

/// What a handle does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Pull {
    /// Moves a corner or end while the other one stays, and whether it is the
    /// first of the two points.
    End { stays: Point, first: bool },
    /// Makes it larger while the corner on the other side stays, or with Shift
    /// the middle. `from`: where the handle was.
    Size { middle: Point, from: Point },
}

/// Where the selected mark can be pulled.
fn handles(mark: &Mark, size: (u32, u32)) -> Vec<(Point, Pull)> {
    let corners = |[l, t, r, b]: Area| [[l, t], [r, t], [r, b], [l, b]];
    let end = |at: Point, stays: Point, first: bool| (at, Pull::End { stays, first });
    match (mark.kind, &mark.points[..]) {
        (Kind::Line | Kind::Arrow, &[a, b]) => vec![end(a, b, true), end(b, a, false)],
        (Kind::Box | Kind::Oval | Kind::Blur, _) => {
            let c = corners(mark.area());
            (0..4).map(|n| end(c[n], c[(n + 2) % 4], false)).collect()
        }
        (Kind::Text | Kind::Number | Kind::Emoji | Kind::Image, &[middle, ..]) if !mark.is_nothing() => {
            corners(mark.bounds(size)).into_iter().map(|from| (from, Pull::Size { middle, from })).collect()
        }
        _ => Vec::new(),
    }
}

/// True while a handle is pulled or about to be.
fn stretching(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Pos2>, held: Option<Point>, over: bool) -> bool {
    if e.live.is_some() || e.grab.is_some() {
        return false;
    }
    let all = e.selected().map(|m| handles(m, e.h.now().size)).unwrap_or_default();
    let near = |p: Pos2| {
        all.iter().copied().find(|(at, _)| map.to_screen(*at).distance(p) <= 10.0).map(|(_, pull)| pull)
    };
    if let Some(pull) = pressed.and_then(near) {
        e.stretch = Some((pull, e.h.now().clone()));
    }
    if let Some((pull, was)) = e.stretch.as_ref().map(|(pull, before)| (*pull, before.marks.iter().find(|m| Some(m.id) == e.sel).cloned())) {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        if let (Some(p), Some(id)) = (held, e.sel) {
            let kind = e.selected().map_or(Kind::Line, |m| m.kind);
            let (shift, long) = (ui.input(|i| i.modifiers.shift), e.long_side());
            // Letters do not get larger than this.
            let most = if kind == Kind::Text { e.h.now().size.1 as f32 / 2.0 } else { long * 2.0 };
            e.h.adjust(|photo| {
                let Some(mark) = photo.mark(id) else { return };
                match pull {
                    Pull::End { stays, first } => {
                        let p = if shift { straight(kind, stays, p) } else { p };
                        mark.points = if first { vec![p, stays] } else { vec![stays, p] }.into();
                    }
                    Pull::Size { middle, from } => {
                        let stays = if shift { middle } else { [middle[0] * 2.0 - from[0], middle[1] * 2.0 - from[1]] };
                        let far = |p: Point| (p[0] - stays[0]).hypot(p[1] - stays[1]);
                        let was = was.as_ref().map_or(mark.width, |m| m.width).max(1.0);
                        let least = 8.0_f32.min(long);
                        mark.width = (was * far(p) / far(from).max(1.0)).clamp(least, most.max(least));
                        let by = mark.width / was;
                        mark.points = vec![[0, 1].map(|i| stays[i] + (middle[i] - stays[i]) * by)].into();
                    }
                }
                if let Some(was) = &was {
                    mark.take_rubs(was);
                }
            });
        } else if let Some((_, before)) = e.stretch.take() {
            e.h.keep(before);
        }
        return true;
    }
    let hot = over && ui.input(|i| i.pointer.hover_pos()).and_then(near).is_some();
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    hot
}

/// Takes a colour from the picture, which is shown beside the pointer.
fn pick(ui: &Ui, e: &mut PhotoEditor, painter: &egui::Painter, pointer: Option<Pos2>, at: Option<Point>, pressed: bool) {
    let (Some(pointer), Some([x, y])) = (pointer, at) else { return };
    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    if x < 0.0 || y < 0.0 || x >= e.shown.width() as f32 || y >= e.shown.height() as f32 {
        return;
    }
    let [r, g, b, _] = e.shown.get_pixel(x as u32, y as u32).0;
    // The pixels around it, large, with the one that is meant in the middle.
    const EACH: f32 = 9.0;
    const AROUND: i64 = 5;
    let c = pointer + Vec2::new(70.0, -70.0);
    let glass = Rect::from_center_size(c, Vec2::splat(EACH * (AROUND * 2 + 1) as f32));
    painter.rect_filled(glass.expand(4.0), 8.0, color::popover());
    for dy in -AROUND..=AROUND {
        for dx in -AROUND..=AROUND {
            let (px, py) = (x as i64 + dx, y as i64 + dy);
            let inside = px >= 0 && py >= 0 && px < i64::from(e.shown.width()) && py < i64::from(e.shown.height());
            if inside {
                let [r, g, b, _] = e.shown.get_pixel(px as u32, py as u32).0;
                painter.rect_filled(Rect::from_center_size(c + Vec2::new(dx as f32, dy as f32) * EACH, Vec2::splat(EACH)), 0.0, solid([r, g, b]));
            }
        }
    }
    let one = Rect::from_center_size(c, Vec2::splat(EACH));
    painter.rect_stroke(one.expand(1.0), 1.0, Stroke::new(1.0_f32, Color32::from_black_alpha(200)));
    painter.rect_stroke(one, 1.0, Stroke::new(1.0_f32, Color32::WHITE));
    if pressed {
        e.picking = false;
        e.take_color([r, g, b]);
    }
}

/// A click puts down the next number; it can be dragged into place at once.
fn stamping(ui: &Ui, e: &mut PhotoEditor, map: Map, kind: Kind, pressed: Option<Point>, held: Option<Point>, over: bool) {
    let edge = 4.0 / map.scale;
    if let Some(p) = pressed.filter(|p| e.h.now().mark_at(*p, edge).is_none_or(|id| e.h.now().marks.iter().any(|m| m.id == id && m.kind != kind))) {
        e.settle();
        let before = e.h.now().clone();
        let mark = e.new_mark(kind, vec![p]);
        e.sel = Some(mark.id);
        e.h.adjust(|photo| photo.add(mark));
        e.grab = Some((p, before));
        return;
    }
    moving(ui, e, map, pressed, held, over, false);
    if over && e.grab.is_none() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
}

#[allow(clippy::too_many_arguments)]
fn drawing(ui: &Ui, e: &mut PhotoEditor, map: Map, kind: Kind, pressed: Option<Point>, held: Option<Point>, square: bool, over: bool) {
    if over {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    if let Some(p) = pressed {
        e.settle();
        e.sel = None;
        let points = if kind.has_two_points() { vec![p, p] } else { vec![p] };
        e.live = Some(e.new_mark(kind, points));
        e.ink = (!kind.has_two_points()).then(|| Ink::new(e.h.now().size));
        e.follow_ink();
        return;
    }
    let Some(live) = &mut e.live else { return };
    if let Some(p) = held {
        // A quick hand moves several times between two pictures of the screen.
        let moves: Vec<Point> = ui.input(|i| {
            let at = |e: &egui::Event| if let egui::Event::PointerMoved(p) = e { Some(map.to_picture(*p)) } else { None };
            i.events.iter().filter_map(at).collect()
        });
        if kind.has_two_points() {
            live.points[1] = if square { straight(kind, live.points[0], p) } else { p };
        } else {
            for p in moves {
                let last = live.points[live.points.len() - 1];
                // Closer together they only cost time and make it shaky.
                if (last[0] - p[0]).hypot(last[1] - p[1]) * map.scale >= 2.5 {
                    live.points.push(p);
                }
            }
            e.follow_ink();
        }
        return;
    }
    let Some(live) = e.live.take() else { return };
    if !live.is_nothing() {
        // Selected, so it can be pulled into shape right away.
        e.sel = kind.has_two_points().then_some(live.id);
        e.h.change(|p| p.add(live));
    } else if let Some(id) = e.h.now().mark_at(live.points[0], 6.0 / map.scale) {
        // A click on something that is there already is for that.
        e.sel = Some(id);
    }
}

/// With Shift: shapes get equal sides, lines go in one of eight directions.
fn straight(kind: Kind, from: Point, to: Point) -> Point {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    if matches!(kind, Kind::Line | Kind::Arrow) {
        let step = std::f32::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let long = dx.hypot(dy);
        return [from[0] + angle.cos() * long, from[1] + angle.sin() * long];
    }
    let side = dx.abs().max(dy.abs());
    [from[0] + side.copysign(dx), from[1] + side.copysign(dy)]
}

fn writing(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Point>, over: bool) {
    if over {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    let Some(p) = pressed else { return };
    // Text and emojis are both of this tool.
    let was_busy = e.typing.is_some() || e.selected().is_some_and(|m| m.kind == Kind::Emoji);
    e.settle();
    let there = e.h.now().mark_at(p, 4.0 / map.scale).filter(|id| e.h.now().marks.iter().any(|m| m.id == *id && matches!(m.kind, Kind::Text | Kind::Emoji)));
    if there.is_none() && was_busy {
        // The first click elsewhere only lets go of it.
        e.sel = None;
        return;
    }
    let before = e.h.now().clone();
    if let Some(id) = there {
        // Moved, or without a move typed into.
        e.sel = Some(id);
        e.grab = Some((p, before));
        return;
    }
    let id = {
        let mark = e.new_mark(Kind::Text, vec![p]);
        let id = mark.id;
        e.h.adjust(|photo| photo.add(mark));
        id
    };
    e.sel = Some(id);
    e.typing = Some(before);
}

#[allow(clippy::too_many_arguments)]
fn moving(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Point>, held: Option<Point>, over: bool, twice: bool) {
    let near = 6.0 / map.scale;
    if let Some(p) = pressed {
        e.settle();
        e.sel = e.h.now().mark_at(p, near);
        e.grab = e.sel.map(|_| (p, e.h.now().clone()));
    }
    if twice && e.selected().is_some_and(|m| m.kind == Kind::Text) {
        e.grab = None;
        e.typing = Some(e.h.now().clone());
        return;
    }
    if let Some((from, _)) = &mut e.grab {
        if let (Some(p), Some(id)) = (held, e.sel) {
            let by = [p[0] - from[0], p[1] - from[1]];
            *from = p;
            if by != [0.0, 0.0] {
                e.h.adjust(|photo| {
                    if let Some(mark) = photo.mark(id) {
                        mark.shift(by);
                    }
                });
            }
        } else if let Some((_, before)) = e.grab.take() {
            let text = e.selected().is_some_and(|m| m.kind == Kind::Text);
            if e.tool == Tool::Draw(Kind::Text) && text && before == *e.h.now() {
                e.typing = Some(before);
            } else {
                e.h.keep(before);
            }
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if over {
        let hover = ui.input(|i| i.pointer.hover_pos()).map(|p| map.to_picture(p));
        if hover.is_some_and(|p| e.h.now().mark_at(p, near).is_some()) {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        } else if held.is_some() && !e.view.is_all() {
            // Nothing there: one looks somewhere else.
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            e.view.pan += ui.input(|i| i.pointer.delta());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_go_there_and_back() {
        let room = Rect::from_min_size(Pos2::new(50.0, 80.0), Vec2::new(800.0, 400.0));
        let view = View { zoom: 2.5, pan: Vec2::new(13.0, -7.0), fit: 1.0 };
        let map = Map::new([100.0, 50.0, 1100.0, 550.0], room, view, 1.25);
        let p = [321.0, 222.0];
        let back = map.to_picture(map.to_screen(p));
        assert!((back[0] - p[0]).abs() < 0.01 && (back[1] - p[1]).abs() < 0.01);
        // All of it is seen at first.
        let all = Map::new([0.0, 0.0, 1920.0, 1080.0], room, View::default(), 1.0);
        assert!(room.expand(0.1).contains_rect(all.rect));
    }

    #[test]
    fn small_pictures_are_not_blown_up() {
        let room = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        for ppp in [1.0, 1.25, 1.5] {
            let map = Map::new([0.0, 0.0, 200.0, 120.0], room, View::default(), ppp);
            assert!((map.scale * ppp - 1.0).abs() < 0.001, "one pixel is one pixel");
            let edge = map.rect.min.to_vec2() * ppp;
            assert!((edge - edge.round()).length() < 0.01);
            // In the middle, to within a pixel.
            assert!(map.rect.center().distance(room.center()) < 1.0);
        }
    }

    #[test]
    fn shift_makes_things_straight() {
        assert_eq!(straight(Kind::Box, [0.0, 0.0], [30.0, -10.0]), [30.0, -30.0]);
        let line = straight(Kind::Arrow, [0.0, 0.0], [30.0, 2.0]);
        assert!(line[1].abs() < 0.001 && line[0] > 30.0);
    }
}
