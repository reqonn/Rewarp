//! The picture on the stage and everything the pointer does on it.

use egui::{Align2, Color32, CursorIcon, Id, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use rewarp::photo::{arrow_head, smooth, Area, Kind, Mark, Point};
use rewarp::ui_kit::theme::{color, text};

use super::{rgb, PhotoEditor, Tool};
use crate::ui::tr_ui;

/// Around the picture.
pub(super) const MARGIN: f32 = 24.0;

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

/// How closely one looks, and where.
#[derive(Clone, Copy)]
pub(super) struct View {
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

    pub(super) fn is_all(&self) -> bool {
        self.zoom == 1.0 && self.pan == Vec2::ZERO
    }

    pub(super) fn zoom_by(&mut self, by: f32) {
        let new = (self.zoom * by).clamp(0.25, (MOST / self.fit).max(1.0));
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
pub(super) struct Map {
    /// The visible part on screen.
    pub(super) rect: Rect,
    from: Pos2,
    pub(super) scale: f32,
}

impl Map {
    /// `part` of the picture as large as fits into `room`, but not blown up.
    pub(super) fn new(part: Area, room: Rect, view: View, ppp: f32) -> Self {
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

    fn area(self, a: Area) -> Rect {
        Rect::from_min_max(self.to_screen([a[0], a[1]]), self.to_screen([a[2], a[3]]))
    }
}

pub(super) fn show(ui: &mut Ui, e: &mut PhotoEditor, stage: Rect) {
    let Some(texture) = e.texture.clone() else {
        ui.painter().text(stage.center(), Align2::CENTER_CENTER, tr_ui("Loading..."), text::body(), color::TEXT_DIM);
        return;
    };
    let room = stage.shrink(MARGIN);
    let size = [e.h.now().size.0 as f32, e.h.now().size.1 as f32];
    let part = if e.tool == Tool::Crop { [0.0, 0.0, size[0], size[1]] } else { e.h.now().visible() };
    let resp = ui.interact(stage, Id::new("photo_stage"), Sense::click_and_drag());
    let over = resp.contains_pointer();
    look_closer(ui, e, room, part, over);
    let ppp = ui.ctx().pixels_per_point();
    e.view.fit = Map::new(part, room, View::default(), ppp).scale * ppp;
    let map = Map::new(part, room, e.view, ppp);

    let painter = ui.painter().with_clip_rect(stage);
    let uv = Rect::from_min_max(Pos2::new(part[0] / size[0], part[1] / size[1]), Pos2::new(part[2] / size[0], part[3] / size[1]));
    // Its edge must be seen also where it has the colour of what is around it.
    let shadow = egui::Shadow { offset: Vec2::new(0.0, 8.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(140) };
    painter.add(shadow.as_shape(map.rect, 0.0));
    painter.rect_filled(map.rect, 0.0, color::SURFACE);
    painter.image(texture.id(), map.rect, if e.tool == Tool::Crop { WHOLE } else { uv }, Color32::WHITE);

    painter.rect_stroke(map.rect.expand(0.5), 0.0, Stroke::new(1.0_f32, color::GREY_BUTTON_HOVER));
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let pressed = over && ui.input(|i| i.pointer.primary_pressed());
    let held = ui.input(|i| i.pointer.primary_down());
    let square = ui.input(|i| i.modifiers.shift);
    let at = pointer.map(|p| map.to_picture(p));
    // The space bar turns every tool into a hand.
    let hand = !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_down(egui::Key::Space));
    if hand {
        ui.ctx().set_cursor_icon(if held { CursorIcon::Grabbing } else { CursorIcon::Grab });
        if held && over {
            e.view.pan += ui.input(|i| i.pointer.delta());
        }
    } else if e.picking {
        pick(ui, e, &painter, pointer.filter(|_| over), at, pressed);
    } else if e.tool != Tool::Crop && stretching(ui, e, map, pointer.filter(|_| pressed), at.filter(|_| held), over) {
    } else {
    match e.tool {
        Tool::Crop => e.cut.drag(ui, &painter, map, size, pointer.filter(|_| pressed), pointer.filter(|_| held), over),
        Tool::Move => {
            let twice = over && resp.double_clicked();
            moving(ui, e, map, at.filter(|_| pressed), at.filter(|_| held), over, twice);
        }
        Tool::Erase => erasing(ui, e, map, at.filter(|_| held && over), over),
        Tool::Draw(Kind::Number) => counting(ui, e, map, at.filter(|_| pressed), at.filter(|_| held), over),
        Tool::Draw(Kind::Text) => writing(ui, e, map, at.filter(|_| pressed), over),
        Tool::Draw(kind) => drawing(ui, e, map, kind, at.filter(|_| pressed), at.filter(|_| held), square, over),
    }
    }
    let on_picture = painter.with_clip_rect(stage.intersect(map.rect.expand(1.0)));
    if let Some(live) = &e.live {
        paint_live(&on_picture, map, live);
    }
    if let Some(mark) = e.selected().filter(|_| e.tool != Tool::Crop) {
        let r = map.area(mark.bounds(e.h.now().size)).expand(4.0);
        painter.rect_stroke(r, 4.0, Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
        painter.extend(Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()], Stroke::new(1.0_f32, Color32::WHITE), 5.0, 4.0));
        for (at, _) in handles(mark) {
            let at = map.to_screen(at);
            painter.circle(at, 5.5, Color32::WHITE, Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
        }
    }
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
    // Some of it always stays in sight.
    let size = Map::new(part, room, e.view, ui.ctx().pixels_per_point()).rect.size();
    let most = (room.size() + size) / 2.0 - Vec2::splat(60.0);
    e.view.pan = e.view.pan.clamp(-most.max(Vec2::ZERO), most.max(Vec2::ZERO));
}

/// Pulling a corner or end: the other one, which stays, and whether the first
/// of the two points is the one that moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pull {
    stays: Point,
    first: bool,
}

/// Where the selected mark can be pulled.
fn handles(mark: &Mark) -> Vec<(Point, Pull)> {
    let [Some(&a), Some(&b)] = [mark.points.first(), mark.points.get(1)] else { return Vec::new() };
    match mark.kind {
        Kind::Line | Kind::Arrow => vec![(a, Pull { stays: b, first: true }), (b, Pull { stays: a, first: false })],
        Kind::Box | Kind::Oval | Kind::Blur => {
            let [l, t, r, b] = mark.area();
            let corner = |p: Point, stays: Point| (p, Pull { stays, first: false });
            vec![corner([l, t], [r, b]), corner([r, t], [l, b]), corner([r, b], [l, t]), corner([l, b], [r, t])]
        }
        _ => Vec::new(),
    }
}

/// True while a handle is pulled or about to be.
fn stretching(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Pos2>, held: Option<Point>, over: bool) -> bool {
    if e.live.is_some() || e.grab.is_some() {
        return false;
    }
    let all = e.selected().map(handles).unwrap_or_default();
    let near = |p: Pos2| {
        all.iter().copied().find(|(at, _)| map.to_screen(*at).distance(p) <= 10.0).map(|(_, pull)| pull)
    };
    if let Some(pull) = pressed.and_then(near) {
        e.stretch = Some((pull, e.h.now().clone()));
    }
    if let Some((pull, _)) = e.stretch {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        if let (Some(p), Some(id)) = (held, e.sel) {
            let kind = e.selected().map_or(Kind::Line, |m| m.kind);
            let p = if ui.input(|i| i.modifiers.shift) { straight(kind, pull.stays, p) } else { p };
            e.h.adjust(|photo| {
                if let Some(mark) = photo.mark(id) {
                    mark.points = if pull.first { vec![p, pull.stays] } else { vec![pull.stays, p] };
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
    let c = pointer + Vec2::new(24.0, -24.0);
    painter.circle(c, 15.0, rgb([r, g, b]), Stroke::new(3.0_f32, Color32::WHITE));
    painter.circle_stroke(c, 17.0, Stroke::new(1.0_f32, Color32::from_black_alpha(160)));
    if pressed {
        e.picking = false;
        e.take_color([r, g, b]);
    }
}

/// Everything the pointer goes over disappears; all of it is one step.
fn erasing(ui: &Ui, e: &mut PhotoEditor, map: Map, held: Option<Point>, over: bool) {
    if over {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    let Some(p) = held else { return };
    // All the way since the last picture of the screen: a quick hand would
    // otherwise jump over things.
    let (by, just) = ui.input(|i| (i.pointer.delta(), i.pointer.primary_pressed()));
    let by = if just { Vec2::ZERO } else { by };
    let steps = (by.length() / 4.0).ceil().max(1.0) as usize;
    for n in 0..=steps {
        let back = by * (n as f32 / steps as f32) / map.scale;
        while let Some(id) = e.h.now().mark_at([p[0] - back.x, p[1] - back.y], 6.0 / map.scale) {
            e.sel = None;
            e.tune(|photo| photo.marks.retain(|m| m.id != id));
        }
    }
}

/// A click puts down the next number; it can be dragged into place at once.
fn counting(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Point>, held: Option<Point>, over: bool) {
    if let Some(p) = pressed.filter(|p| e.h.now().mark_at(*p, 0.0).is_none_or(|id| e.h.now().marks.iter().any(|m| m.id == id && m.kind != Kind::Number))) {
        e.settle();
        let before = e.h.now().clone();
        let mark = e.new_mark(Kind::Number, vec![p]);
        e.sel = Some(mark.id);
        e.h.adjust(|photo| photo.marks.push(mark));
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
        }
        return;
    }
    let Some(live) = e.live.take() else { return };
    if !live.is_nothing() {
        // Selected, so it can be pulled into shape right away.
        e.sel = kind.has_two_points().then_some(live.id);
        e.h.change(|p| p.marks.push(live));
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
    let was_typing = e.typing.is_some();
    e.settle();
    let there = e.h.now().mark_at(p, 4.0 / map.scale).filter(|id| e.h.now().marks.iter().any(|m| m.id == *id && m.kind == Kind::Text));
    if there.is_none() && was_typing {
        // The first click elsewhere only ends the text.
        e.sel = None;
        return;
    }
    let before = e.h.now().clone();
    let id = there.unwrap_or_else(|| {
        let mark = e.new_mark(Kind::Text, vec![p]);
        let id = mark.id;
        e.h.adjust(|photo| photo.marks.push(mark));
        id
    });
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
            e.h.keep(before);
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if over {
        let hover = ui.input(|i| i.pointer.hover_pos()).map(|p| map.to_picture(p));
        if hover.is_some_and(|p| e.h.now().mark_at(p, near).is_some()) {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        } else if held.is_some() {
            // Nothing there: the picture itself is moved.
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            e.view.pan += ui.input(|i| i.pointer.delta());
        }
    }
}

/// What is drawn right now, quickly; when it is done it goes into the picture.
fn paint_live(p: &egui::Painter, map: Map, m: &Mark) {
    let stroke = Stroke::new((m.width * map.scale).max(1.0), rgb(m.color));
    let at = |point: &Point| map.to_screen(*point);
    match m.kind {
        Kind::Pen | Kind::Marker => {
            let tint = if m.kind == Kind::Marker { rgb(m.color).gamma_multiply(0.45) } else { rgb(m.color) };
            let line: Vec<Pos2> = smooth(&m.points).iter().map(at).collect();
            if m.kind == Kind::Pen || line.len() == 1 {
                for end in line.first().into_iter().chain(line.last()) {
                    p.circle_filled(*end, stroke.width / 2.0, tint);
                }
            }
            p.add(Shape::line(line, Stroke::new(stroke.width, tint)));
        }
        Kind::Line => {
            p.line_segment([at(&m.points[0]), at(&m.points[1])], stroke);
        }
        Kind::Arrow => {
            let (head, end) = arrow_head(m.points[0], m.points[1], m.width);
            p.line_segment([at(&m.points[0]), at(&end)], stroke);
            p.add(Shape::convex_polygon(head.iter().map(at).collect(), rgb(m.color), Stroke::NONE));
        }
        Kind::Box if m.filled => {
            p.rect_filled(map.area(m.area()).expand(stroke.width / 2.0), stroke.width / 2.0, rgb(m.color));
        }
        Kind::Oval if m.filled => {
            let r = map.area(m.area()).expand(stroke.width / 2.0);
            p.add(egui::epaint::EllipseShape::filled(r.center(), r.size() / 2.0, rgb(m.color)));
        }
        Kind::Box => {
            p.rect_stroke(map.area(m.area()), 0.0, stroke);
        }
        Kind::Oval => {
            let r = map.area(m.area());
            p.add(egui::epaint::EllipseShape::stroke(r.center(), r.size() / 2.0, stroke));
        }
        Kind::Blur => {
            let r = map.area(m.area());
            p.rect_filled(r, 0.0, Color32::from_black_alpha(110));
            p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::WHITE));
        }
        Kind::Text | Kind::Number => {}
    }
}

/// The frame for cutting.
#[derive(Default)]
pub(super) struct Cut {
    pub(super) area: Area,
    /// Width by height it is held to; 0 for none.
    pub(super) shape: f32,
    /// Which sides are dragged (-1, 0 or 1 across and down), from where, and
    /// the area before. All sides together move it.
    grab: Option<([i8; 2], Point, Area)>,
}

impl Cut {
    pub(super) fn begin(&mut self, area: Area) {
        *self = Self { area, shape: 0.0, grab: None };
    }

    /// The largest area of this shape in the one there is.
    pub(super) fn hold(&mut self, shape: f32, size: Point) {
        self.shape = shape;
        if shape > 0.0 {
            let [l, t, r, b] = self.area;
            let (w, h) = (r - l, b - t);
            let (w, h) = if w / h > shape { (h * shape, h) } else { (w, w / shape) };
            let (x, y) = ((l + r) / 2.0, (t + b) / 2.0);
            self.area = [x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0];
        } else {
            self.area = [0.0, 0.0, size[0], size[1]];
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn drag(&mut self, ui: &Ui, painter: &egui::Painter, map: Map, size: Point, pressed: Option<Pos2>, held: Option<Pos2>, over: bool) {
        let frame = map.area(self.area);
        // Around everything it cannot be moved: there a new one is drawn.
        let whole = self.area == [0.0, 0.0, size[0], size[1]] && self.grab.is_none();
        let side_at = |p: Pos2| {
            const NEAR: f32 = 12.0;
            let side = |v: f32, low: f32, high: f32| {
                if (v - low).abs() <= NEAR {
                    Some(-1)
                } else if (v - high).abs() <= NEAR {
                    Some(1)
                } else {
                    (v > low && v < high).then_some(0)
                }
            };
            let side = [side(p.x, frame.left(), frame.right())?, side(p.y, frame.top(), frame.bottom())?];
            (!whole || side != [0, 0]).then_some(side)
        };
        if let Some(p) = pressed {
            // Beside the frame a new one is drawn.
            let side = side_at(p).unwrap_or([1, 1]);
            let point = map.to_picture(p);
            if side_at(p).is_none() {
                let [x, y] = [point[0].clamp(0.0, size[0]), point[1].clamp(0.0, size[1])];
                self.area = [x, y, x, y];
            }
            self.grab = Some((side, point, self.area));
        }
        if let (Some((side, from, before)), Some(p)) = (self.grab, held) {
            let to = map.to_picture(p);
            self.area = dragged(before, side, [to[0] - from[0], to[1] - from[1]], size, self.shape);
        } else if self.grab.take().is_some() && (self.area[2] - self.area[0]).min(self.area[3] - self.area[1]) < 8.0 {
            // A click is no area.
            self.area = [0.0, 0.0, size[0], size[1]];
        }
        let hot = self.grab.map(|g| g.0).or_else(|| ui.input(|i| i.pointer.hover_pos()).filter(|_| over).and_then(side_at));
        if hot.is_none() && over {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(side) = hot {
            ui.ctx().set_cursor_icon(match side {
                [0, 0] => CursorIcon::Move,
                [0, _] => CursorIcon::ResizeVertical,
                [_, 0] => CursorIcon::ResizeHorizontal,
                [x, y] if x == y => CursorIcon::ResizeNwSe,
                _ => CursorIcon::ResizeNeSw,
            });
        }
        self.paint(painter, map);
    }

    fn paint(&self, p: &egui::Painter, map: Map) {
        let (all, r) = (map.rect, map.area(self.area));
        let dark = Color32::from_black_alpha(150);
        for beside in [
            Rect::from_min_max(all.min, Pos2::new(all.right(), r.top())),
            Rect::from_min_max(Pos2::new(all.left(), r.bottom()), all.max),
            Rect::from_min_max(Pos2::new(all.left(), r.top()), Pos2::new(r.left(), r.bottom())),
            Rect::from_min_max(Pos2::new(r.right(), r.top()), Pos2::new(all.right(), r.bottom())),
        ] {
            if beside.is_positive() {
                p.rect_filled(beside, 0.0, dark);
            }
        }
        if self.grab.is_some() {
            let thin = Stroke::new(1.0_f32, Color32::from_white_alpha(60));
            for part in [1.0 / 3.0, 2.0 / 3.0] {
                p.vline(r.left() + r.width() * part, r.y_range(), thin);
                p.hline(r.x_range(), r.top() + r.height() * part, thin);
            }
        }
        p.rect_stroke(r, 0.0, Stroke::new(1.0_f32, Color32::from_white_alpha(170)));
        // Thick corners and middles to take hold of.
        let arm = 16.0_f32.min(r.width() / 3.0).min(r.height() / 3.0).max(2.0);
        let thick = Stroke::new(3.0_f32, Color32::WHITE);
        for (corner, x, y) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.right_bottom(), -1.0, -1.0), (r.left_bottom(), 1.0, -1.0)] {
            p.add(Shape::line(vec![corner + Vec2::new(arm * x, 0.0), corner, corner + Vec2::new(0.0, arm * y)], thick));
        }
        for (middle, along) in [(r.center_top(), Vec2::X), (r.center_bottom(), Vec2::X), (r.left_center(), Vec2::Y), (r.right_center(), Vec2::Y)] {
            p.line_segment([middle - along * arm / 2.0, middle + along * arm / 2.0], thick);
        }
        let size = format!("{:.0} × {:.0}", self.area[2] - self.area[0], self.area[3] - self.area[1]);
        let galley = p.layout_no_wrap(size, text::caption(), color::TEXT);
        let tag = Rect::from_min_size(r.left_top() + Vec2::splat(8.0), galley.size() + Vec2::new(14.0, 8.0));
        p.rect_filled(tag, 6.0, Color32::from_black_alpha(180));
        p.galley(tag.min + Vec2::new(7.0, 4.0), galley, color::TEXT);
    }
}

/// The area with some sides moved, inside the picture. Sides may pass each
/// other.
fn dragged(area: Area, mut side: [i8; 2], by: Point, size: Point, shape: f32) -> Area {
    let mut out = area;
    let moved = side == [0, 0];
    for i in 0..2 {
        let (low, high) = (area[i], area[i + 2]);
        let (a, b) = match side[i] {
            _ if moved => {
                let by = by[i].clamp(-low, size[i] - high);
                (low + by, high + by)
            }
            ..0 => (low + by[i], high),
            1.. => (low, high + by[i]),
            0 => (low, high),
        };
        if a > b {
            side[i] = -side[i];
        }
        out[i] = a.min(b).clamp(0.0, size[i]);
        out[i + 2] = a.max(b).clamp(0.0, size[i]);
    }
    if shape > 0.0 && !moved { shaped(out, side, shape, size) } else { out }
}

/// The area with the wanted shape. The sides that are not dragged stay.
fn shaped(a: Area, side: [i8; 2], shape: f32, size: Point) -> Area {
    let (mut w, mut h) = (a[2] - a[0], a[3] - a[1]);
    if side[0] == 0 || (side[1] != 0 && w / shape < h) {
        w = h * shape;
    } else {
        h = w / shape;
    }
    // Smaller when that does not fit into the picture.
    let fits = (size[0] / w.max(1.0)).min(size[1] / h.max(1.0)).min(1.0);
    (w, h) = (w * fits, h * fits);
    let begin = |side: i8, low: f32, high: f32, long: f32, most: f32| {
        let at = match side {
            ..0 => high - long,
            1.. => low,
            0 => (low + high - long) / 2.0,
        };
        at.clamp(0.0, (most - long).max(0.0))
    };
    let (x, y) = (begin(side[0], a[0], a[2], w, size[0]), begin(side[1], a[1], a[3], h, size[1]));
    [x, y, x + w, y + h]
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
    fn a_frame_is_dragged_by_its_sides() {
        let (area, size) = ([10.0, 10.0, 50.0, 40.0], [100.0, 80.0]);
        assert_eq!(dragged(area, [-1, 0], [5.0, 9.0], size, 0.0), [15.0, 10.0, 50.0, 40.0]);
        assert_eq!(dragged(area, [1, 1], [500.0, 5.0], size, 0.0), [10.0, 10.0, 100.0, 45.0]);
        assert_eq!(dragged(area, [-1, -1], [60.0, 0.0], size, 0.0), [50.0, 10.0, 70.0, 40.0], "past the other side");
        assert_eq!(dragged(area, [0, 0], [500.0, -500.0], size, 0.0), [60.0, 0.0, 100.0, 30.0]);
    }

    #[test]
    fn a_shape_is_kept_inside_the_picture() {
        let size = [160.0, 90.0];
        for side in [[1, 1], [-1, -1], [1, -1], [1, 0], [0, 1], [-1, 0]] {
            for by in [[7.0, 3.0], [-9.0, 30.0], [500.0, 500.0], [-500.0, -500.0]] {
                let a = dragged([40.0, 20.0, 100.0, 60.0], side, by, size, 16.0 / 9.0);
                let (w, h) = (a[2] - a[0], a[3] - a[1]);
                assert!((w - h * 16.0 / 9.0).abs() < 0.1, "{side:?} {by:?} {a:?}");
                assert!(a[0] >= 0.0 && a[1] >= 0.0 && a[2] <= size[0] + 0.01 && a[3] <= size[1] + 0.01, "{a:?}");
            }
        }
        let mut cut = Cut::default();
        cut.begin([0.0, 0.0, 160.0, 90.0]);
        cut.hold(1.0, size);
        assert_eq!(cut.area, [35.0, 0.0, 125.0, 90.0]);
        cut.hold(0.0, size);
        assert_eq!(cut.area, [0.0, 0.0, 160.0, 90.0]);
    }

    #[test]
    fn shift_makes_things_straight() {
        assert_eq!(straight(Kind::Box, [0.0, 0.0], [30.0, -10.0]), [30.0, -30.0]);
        let line = straight(Kind::Arrow, [0.0, 0.0], [30.0, 2.0]);
        assert!(line[1].abs() < 0.001 && line[0] > 30.0);
    }
}
