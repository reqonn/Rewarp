//! The picture in the middle, put together like the finished video: frame
//! shape, background, the main picture, the tracks above it, fades and titles. The selected clip or
//! text has a box around it to move, size and turn it with the mouse.

use egui::{Color32, ColorImage, CursorIcon, Id, Mesh, Pos2, Rect, Response, Rounding, Sense, Shape, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::editor::memory::{self, Held};
use rewarp::editor::model::ZOOM;
use rewarp::editor::{soften, titles, Edges, Look, Part, Project, Title, BLUR_CALM, BLUR_LIGHT, BLUR_MOST, BLUR_W, MAIN};
use rewarp::ui_kit::replace_picture;
use rewarp::ui_kit::theme::color;

use super::hidden::Below;
use super::Editor;

/// Room around the picture, so its handles can be reached.
const ROOM: Vec2 = Vec2::new(16.0, 26.0);
/// How far the turning handle sits from the box.
const TURN_OUT: f32 = 20.0;
/// How close, in points, things jump to the middle and the edges.
const SNAP: f32 = 7.0;
pub(super) const TITLE_SIZE: (f32, f32) = (0.03, 0.5);

/// Pictures of layers stay this long before and after they show, in seconds, if
/// there is memory for them.
const BESIDE: f64 = 2.0;

/// The newest picture of a track.
pub(super) struct Shown {
    tex: TextureHandle,
    media: usize,
    /// That on the graphics card, and its dots in [`Editor::pictures`].
    held: Held,
}

/// The background: a small blurred copy of the main picture.
pub(super) struct Soft {
    /// The part it is of, the shape of the frame, and its colours.
    of: (u64, f32, Look),
    dots: Vec<[f32; 3]>,
    tex: TextureHandle,
}

/// A drawn title and what it was drawn from.
pub(super) struct TitlePic {
    of: Title,
    px: u32,
    aspect: f32,
    tex: Option<TextureHandle>,
    /// What is drawn on, as shares of the picture.
    ink: Rect,
}

/// What is being moved, sized or turned, as it was when the drag began.
#[derive(Clone, Copy)]
pub(super) struct Grab {
    id: u64,
    pos: (f32, f32),
    size: f32,
    turn: f32,
}

/// A turned box: the point it turns around, its sides from there, degrees.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Frame {
    at: Pos2,
    pub(super) sides: Rect,
    turn: f32,
}

impl Frame {
    pub(super) fn point(&self, v: Vec2) -> Pos2 {
        self.at + egui::emath::Rot2::from_angle(self.turn.to_radians()) * v
    }
    fn corners(&self) -> [Pos2; 4] {
        let s = self.sides;
        [s.left_top(), s.right_top(), s.right_bottom(), s.left_bottom()].map(|p| self.point(p.to_vec2()))
    }
    fn holds(&self, p: Pos2) -> bool {
        self.share(p).is_some()
    }
    /// Where in it a point is, from 0 to 1 along its sides.
    pub(super) fn share(&self, p: Pos2) -> Option<Vec2> {
        self.finder().share(p)
    }
    /// For looking up many points.
    pub(super) fn finder(&self) -> Finder {
        Finder { at: self.at, back: egui::emath::Rot2::from_angle(-self.turn.to_radians()), sides: self.sides }
    }
    pub(super) fn mesh(&self, tex: &TextureHandle, uv: Rect, tint: Color32) -> Mesh {
        let mut m = Mesh::with_texture(tex.id());
        let uv = [uv.left_top(), uv.right_top(), uv.right_bottom(), uv.left_bottom()];
        m.vertices.extend(self.corners().into_iter().zip(uv).map(|(pos, uv)| egui::epaint::Vertex {
            pos,
            uv,
            color: tint,
        }));
        m.indices = vec![0, 1, 2, 0, 2, 3];
        m
    }
}

/// Finds where in a frame a point is.
pub(super) struct Finder {
    at: Pos2,
    back: egui::emath::Rot2,
    sides: Rect,
}

impl Finder {
    pub(super) fn share(&self, p: Pos2) -> Option<Vec2> {
        let v = (self.back * (p - self.at)).to_pos2();
        self.sides.contains(v).then(|| (v - self.sides.min) / self.sides.size())
    }
}

pub(super) const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

pub(super) fn render(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let area = r.shrink2(ROOM);
    let (cw, ch) = e.h.now().canvas();
    let shape = cw as f32 / ch as f32;
    let size = if area.width() / area.height() > shape { Vec2::new(area.height() * shape, area.height()) } else { Vec2::new(area.width(), area.width() / shape) };
    // On whole pixels, or the picture is smeared over two.
    let ppp = ui.ctx().pixels_per_point();
    let whole = |v: f32| (v * ppp).round() / ppp;
    let size = Vec2::new(whole(size.x), whole(size.y));
    let corner = area.center() - size / 2.0;
    let canvas = Rect::from_min_size(Pos2::new(whole(corner.x), whole(corner.y)), size);
    let back = ui.interact(r, Id::new("editor_stage"), Sense::click_and_drag());
    if !ui.input(|i| i.pointer.any_down()) {
        e.grab = None;
    }
    take_picture(ui, e, shape);
    paint(ui, e, canvas, area.size(), shape);
    // Just outside, so that it covers nothing of the picture.
    ui.painter().rect_stroke(canvas.expand(0.5), Rounding::ZERO, Stroke::new(1.0_f32, color::PICTURE_EDGE));
    picture_box(ui, e, &back, canvas, shape, r);
    title_boxes(ui, e, canvas, r);
}

fn take_picture(ui: &Ui, e: &mut Editor, shape: f32) {
    if ui.input(|i| i.viewport().minimized == Some(true)) {
        e.preview.pause();
    }
    e.preview.set_gain(if e.muted { 0.0 } else { e.volume });
    let bottom = e.h.now().bottom_at(e.preview.pos()).map(|(q, _)| slot_of(e.h.now(), q));
    for shot in e.preview.update() {
        if Some(shot.slot) == bottom {
            follow(ui.ctx(), e, &shot.img, shape);
        }
        // Kept, so that another shape has its background at once.
        if let Some(old) = e.pictures.insert(shot.slot, shot.img.clone()) {
            rewarp::player::recycle(old);
        }
        let bytes = shot.img.pixels.len() * 4 * 2;
        let img = egui::ImageData::Color(shot.img);
        match e.shown.get_mut(&shot.slot) {
            Some(s) => {
                replace_picture(&mut s.tex, img, TextureOptions::LINEAR);
                s.media = shot.media;
                s.held.set(bytes);
            }
            None => {
                let tex = ui.ctx().load_texture("editor_picture", img, TextureOptions::LINEAR);
                e.shown.insert(shot.slot, Shown { tex, media: shot.media, held: Held::new(bytes) });
            }
        }
    }
    let kept = kept(e.h.now(), e.preview.pos(), e.shown.keys().copied().collect(), !memory::is_full());
    e.shown.retain(|id, _| kept.contains(id));
    e.pictures.retain(|id, _| kept.contains(id));
}

/// Whose pictures stay at `t`: those that show, and with `room` those that did a
/// moment ago or will in a moment.
fn kept(p: &Project, t: f64, all: Vec<u64>, room: bool) -> Vec<u64> {
    let beside = if room { BESIDE } else { 0.0 };
    // At the very end the last picture stays.
    let end = p.total() - 0.001;
    let near = |id: &u64| p.layer(*id).is_some_and(|l| t >= l.at - beside && (t <= l.end() + beside || l.end() >= end));
    all.into_iter().filter(|id| *id == MAIN || near(id)).collect()
}

/// Where the preview puts the pictures of a part.
pub(super) fn slot_of(p: &Project, part: &Part) -> u64 {
    if p.layer(part.id).is_some() { part.id } else { MAIN }
}

/// Lets the background follow a new main picture: at once when it jumped,
/// slowly while playing, so that it never flickers.
fn follow(ctx: &egui::Context, e: &mut Editor, img: &ColorImage, shape: f32) {
    if e.h.now().edges != Edges::Blur {
        return;
    }
    let Some((part, _)) = e.h.now().bottom_at(e.preview.pos()) else { return };
    let of = (part.id, shape, part.look);
    let (new, w, h) = tiny(img, piece(part), shape);
    let calm = e.preview.playing() && e.soft.as_ref().is_some_and(|s| s.of == of && s.dots.len() == new.len());
    let dots = match e.soft.take() {
        Some(mut s) => {
            if calm {
                for (o, n) in s.dots.iter_mut().zip(&new) {
                    (0..3).for_each(|c| o[c] += (n[c] - o[c]) * BLUR_CALM);
                }
            } else {
                s.dots = new;
            }
            s.of = of;
            replace_picture(&mut s.tex, picture_of(&s.dots, w, h), TextureOptions::LINEAR);
            s
        }
        None => Soft {
            of,
            tex: ctx.load_texture("editor_soft", picture_of(&new, w, h), TextureOptions::LINEAR),
            dots: new,
        },
    };
    e.soft = Some(dots);
}

fn picture_of(dots: &[[f32; 3]], w: usize, h: usize) -> ColorImage {
    let mut out = ColorImage::new([w, h], Color32::BLACK);
    for (o, d) in out.pixels.iter_mut().zip(dots) {
        *o = Color32::from_rgb(d[0] as u8, d[1] as u8, d[2] as u8);
    }
    out
}

/// The middle of a picture in the frame's shape, small, dark and blurred, like
/// the background of the finished video.
fn tiny(img: &ColorImage, piece: Rect, shape: f32) -> (Vec<[f32; 3]>, usize, usize) {
    const N: usize = 4;
    let [all_w, all_h] = img.size;
    let part = |share: f32, all: usize| (share * all as f32) as usize;
    let (left, top) = (part(piece.left(), all_w), part(piece.top(), all_h));
    let (w, h) = (part(piece.width(), all_w).max(1), part(piece.height(), all_h).max(1));
    let th = ((BLUR_W as f32 / shape) as usize).clamp(4, BLUR_MOST);
    let (cw, ch) = if w as f32 > h as f32 * shape { ((h as f32 * shape) as usize, h) } else { (w, (w as f32 / shape) as usize) };
    let (cx, cy) = (w.saturating_sub(cw) / 2, h.saturating_sub(ch) / 2);
    let mut out = vec![[0.0_f32; 3]; BLUR_W * th];
    for (i, o) in out.iter_mut().enumerate() {
        let mut sum = [0_u32; 3];
        for k in 0..N * N {
            let x = cx + ((i % BLUR_W) * N + k % N) * cw / (BLUR_W * N);
            let y = cy + ((i / BLUR_W) * N + k / N) * ch / (th * N);
            let p = img.pixels[(top + y.min(h - 1)).min(all_h - 1) * all_w + (left + x.min(w - 1)).min(all_w - 1)];
            sum = [sum[0] + u32::from(p.r()), sum[1] + u32::from(p.g()), sum[2] + u32::from(p.b())];
        }
        *o = sum.map(|v| v as f32 / (N * N) as f32 * BLUR_LIGHT);
    }
    soften(&mut out, BLUR_W, th);
    (out, BLUR_W, th)
}

fn inside(canvas: Rect, part: [f32; 4]) -> Rect {
    Rect::from_min_size(canvas.min + Vec2::new(part[0], part[1]) * canvas.size(), Vec2::new(part[2], part[3]) * canvas.size())
}

/// The piece of its picture a part shows.
fn piece(part: &Part) -> Rect {
    let [x, y, w, h] = part.piece();
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
}

/// What shows of a part as a box on screen.
fn picture_frame(p: &Project, part: &Part, canvas: Rect, shape: f32) -> Frame {
    let r = inside(canvas, p.whole(part, shape));
    Frame { at: r.center(), sides: Rect::from_center_size(Pos2::ZERO, r.size()), turn: part.turn }
}

fn paint(ui: &mut Ui, e: &mut Editor, canvas: Rect, room: Vec2, shape: f32) {
    let p = ui.painter().with_clip_rect(canvas.intersect(ui.clip_rect()));
    let ppp = ui.ctx().pixels_per_point();
    p.rect_filled(canvas, Rounding::ZERO, Color32::BLACK);
    let t = e.preview.pos();
    let project = e.h.shared();
    // Decode at what fills the room, whatever the frame's shape is: changing
    // it then needs no new pictures. Exactly that size, or small text looks
    // soft; while something moves or plays the old pictures will do.
    let zoom = project.all_parts().map(|q| q.zoom).fold(1.0, f32::max);
    let whole = room * zoom * ppp;
    let size = [whole.x, whole.y].map(|v| v.round().clamp(320.0, 1920.0) as u32);
    let now = ui.input(|i| i.time);
    let since = ui.data_mut(|d| {
        let last = d.get_temp_mut_or(Id::new("editor_stage_size"), (size, now));
        if last.0 != size {
            *last = (size, now);
        }
        now - last.1
    });
    let (rests, held) = (since >= 0.15, ui.input(|i| i.pointer.any_down()));
    if !rests {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    } else if !held && !e.preview.playing() {
        e.preview.set_size((size[0], size[1]));
    }
    if project.is_empty() {
        let words = crate::ui::tr_ui("Drag a clip onto the timeline");
        p.text(canvas.center(), egui::Align2::CENTER_CENTER, words, rewarp::ui_kit::theme::text::title(), color::TEXT_DIM);
    }
    e.strips.look_ahead(ui.ctx(), &project, t);
    let bottom = project.bottom_at(t);
    if let Some((part, at)) = bottom {
        main_picture(ui, e, &p, &project, part, canvas, shape);
        let level = part.level((t - at).max(0.0));
        if level < 1.0 {
            p.rect_filled(canvas, Rounding::ZERO, Color32::from_black_alpha(((1.0 - level) * 255.0) as u8));
        }
    }
    // Only what is hidden needs to know what lies below it.
    let layers = project.layers_over(t);
    let mut below: Vec<Below> = Vec::new();
    let hides = layers.iter().any(|l| l.part.hides.is_some());
    e.hidden.retain(|id, _| layers.iter().any(|l| l.part.id == *id));
    if let Some((part, at)) = bottom.filter(|_| hides) {
        below.extend(lies_below(ui.ctx(), e, &project, part, part.level((t - at).max(0.0)), canvas, shape));
    }
    for l in layers {
        let level = l.part.level(t - l.at);
        if let Some(how) = &l.part.hides {
            let frame = picture_frame(&project, &l.part, canvas, shape);
            super::hidden::paint(ui, e, &p, &l.part, how, &frame, canvas.height(), level, &below);
            continue;
        }
        if hides {
            below.extend(lies_below(ui.ctx(), e, &project, &l.part, level, canvas, shape));
        }
        if let Some(tex) = texture(ui.ctx(), e, &project, &l.part, l.part.id) {
            let tint = Color32::WHITE.gamma_multiply(level);
            p.add(picture_frame(&project, &l.part, canvas, shape).mesh(&tex, piece(&l.part), tint));
        }
    }
    let px = (canvas.height() * ppp).round() as u32;
    let aspect = project.aspect();
    let busy = ui.input(|i| i.pointer.any_down());
    e.title_pics.retain(|id, _| project.titles.iter().any(|t| t.id == *id));
    for title in &project.titles {
        // A selected title shows whole while paused, also at its very edge.
        let whole = !e.preview.playing() && e.sel == Some(title.id) && shows(title, t);
        let level = if whole { 1.0 } else { title.level(t) };
        if level <= 0.0 {
            continue;
        }
        let look = |a: &Title, b: &Title| a.text == b.text && a.style == b.style && a.color == b.color && a.lettering == b.lettering;
        // While its size changes the old drawing is stretched; it is drawn
        // anew on release.
        let known = e.title_pics.get(&title.id).is_some_and(|c| c.px == px && c.aspect == aspect && look(&c.of, title) && (busy || c.of.size == title.size));
        if !known {
            let drawn = titles::draw(title, aspect, px);
            let ink = drawn.as_ref().map_or(WHOLE, |d| {
                let (w, h) = (d.width as f32, d.height as f32);
                let [x0, y0, x1, y1] = d.ink.map(|v| v as f32);
                Rect::from_min_max(Pos2::new(x0 / w, y0 / h), Pos2::new(x1 / w, y1 / h))
            });
            let tex = drawn.map(|d| {
                let img = ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], &d.rgba);
                ui.ctx().load_texture("editor_title", img, TextureOptions::LINEAR)
            });
            e.title_pics.insert(title.id, TitlePic { of: title.clone(), px, aspect, tex, ink });
        }
        if let Some(c) = e.title_pics.get(&title.id) {
            if let (Some(tex), Some(f)) = (&c.tex, title_frame(canvas, title, c, ppp)) {
                p.add(f.mesh(tex, WHOLE, Color32::WHITE.gamma_multiply(level)));
            }
        }
    }
}

/// The dots of a part as it is now, for what hides it.
fn lies_below(ctx: &egui::Context, e: &mut Editor, p: &Project, part: &Part, level: f32, canvas: Rect, shape: f32) -> Option<Below> {
    let m = &p.media[part.media];
    let img = if m.still { e.strips.still_in(ctx, m, &part.look)?.1 } else { e.pictures.get(&slot_of(p, part))?.clone() };
    Some(Below { img, frame: picture_frame(p, part, canvas, shape), piece: piece(part), level })
}

/// The picture of a part as it is now, if it has arrived.
pub(super) fn texture(ctx: &egui::Context, e: &mut Editor, p: &Project, part: &Part, slot: u64) -> Option<TextureHandle> {
    let m = &p.media[part.media];
    if m.still {
        let full = e.strips.still_in(ctx, m, &part.look).map(|s| s.0);
        // Until it was read, the small one is better than nothing.
        return full.or_else(|| e.strips.small(ctx, m).cloned());
    }
    // The picture of another clip may still be on for a moment.
    e.shown.get(&slot).filter(|s| s.media == part.media || e.preview.playing()).map(|s| s.tex.clone())
}

fn main_picture(ui: &Ui, e: &mut Editor, painter: &egui::Painter, p: &Project, part: &Part, canvas: Rect, shape: f32) {
    let m = &p.media[part.media];
    let slot = slot_of(p, part);
    // Another shape or part: its background is there in the same frame.
    if p.edges == Edges::Blur && e.soft.as_ref().is_none_or(|s| s.of != (part.id, shape, part.look)) {
        let img = if m.still { e.strips.still_in(ui.ctx(), m, &part.look).map(|s| s.1) } else { e.pictures.get(&slot).cloned() };
        if let Some(img) = img {
            follow(ui.ctx(), e, &img, shape);
        }
    }
    let Some(tex) = texture(ui.ctx(), e, p, part, slot) else { return };
    let placed = p.place(part, shape);
    let gaps = part.turn != 0.0 || placed.to[2] < 1.0 || placed.to[3] < 1.0;
    if let Some(s) = e.soft.as_ref().filter(|_| p.edges == Edges::Blur && gaps) {
        painter.image(s.tex.id(), canvas, WHOLE, Color32::WHITE);
    }
    painter.add(picture_frame(p, part, canvas, shape).mesh(&tex, piece(part), Color32::WHITE));
}

fn shows(t: &Title, at: f64) -> bool {
    at >= t.at - 0.001 && at <= t.at + t.secs + 0.001
}

/// The drawing of a title as a box on screen.
fn title_frame(canvas: Rect, t: &Title, c: &TitlePic, ppp: f32) -> Option<Frame> {
    let size = c.tex.as_ref()?.size_vec2() / ppp * (t.size / c.of.size);
    let at = canvas.min + Vec2::new(t.pos.0, t.pos.1) * canvas.size();
    Some(Frame { at, sides: Rect::from_center_size(Pos2::ZERO, size), turn: t.turn })
}

/// What the mouse did to a box this frame: new place, size and turn.
#[derive(Default)]
struct Moved {
    pos: Option<(f32, f32)>,
    size: Option<f32>,
    turn: Option<f32>,
}

/// The box around what is selected with its handles. `grab` holds how it was
/// when a drag began, `now` how it is.
fn handles(ui: &mut Ui, grab: &mut Option<Grab>, now: Grab, f: &Frame, stage: Rect, limits: (f32, f32)) -> Moved {
    let mut out = Moved::default();
    let corners = f.corners();
    let line = Stroke::new(1.5_f32, color::TEXT_BRIGHT.gamma_multiply(0.85));
    ui.painter().with_clip_rect(stage).add(Shape::closed_line(corners.to_vec(), line));
    // Handles of a box larger than the stage wait at its border.
    let reach = stage.shrink(8.0);
    let mids = f.point(Vec2::new(f.sides.center().x, f.sides.top()));
    let up = egui::emath::Rot2::from_angle(f.turn.to_radians()) * Vec2::new(0.0, -TURN_OUT);
    let turn_at = reach.clamp(mids + up);
    let drag = |ui: &Ui| ui.input(|i| i.pointer.interact_pos().zip(i.pointer.press_origin()));
    let dot = |ui: &Ui, at: Pos2, r: &Response| {
        let big = if r.hovered() || r.dragged() { 1.5 } else { 0.0 };
        ui.painter().circle(at, 5.0 + big, color::TEXT_BRIGHT, Stroke::new(1.0_f32, Color32::from_black_alpha(120)));
    };
    for (n, c) in corners.into_iter().enumerate() {
        let c = reach.clamp(c);
        let knob = ui.interact(Rect::from_center_size(c, Vec2::splat(20.0)), Id::new(("editor_size", now.id, n)), Sense::drag());
        if knob.drag_started() {
            *grab = Some(now);
        }
        if let (true, Some(g), Some((to, from))) = (knob.dragged(), &grab, drag(ui)) {
            let k = to.distance(f.at) / from.distance(f.at).max(8.0);
            out.size = Some((g.size * k).clamp(limits.0, limits.1));
        }
        dot(ui, c, &knob);
        // The cursor follows the turned corner.
        let v = c - f.at;
        knob.on_hover_cursor(if v.x * v.y > 0.0 { CursorIcon::ResizeNwSe } else { CursorIcon::ResizeNeSw });
    }
    let knob = ui.interact(Rect::from_center_size(turn_at, Vec2::splat(20.0)), Id::new(("editor_turn", now.id)), Sense::drag());
    if knob.drag_started() {
        *grab = Some(now);
    }
    if let (true, Some(g), Some((to, from))) = (knob.dragged(), &grab, drag(ui)) {
        let raw = g.turn + ((to - f.at).angle() - (from - f.at).angle()).to_degrees();
        let raw = (raw + 180.0).rem_euclid(360.0) - 180.0;
        // Straight angles hold on a little; Shift goes in steps.
        let step = (raw / 15.0).round() * 15.0;
        let quarter = (raw / 90.0).round() * 90.0;
        let deg = if ui.input(|i| i.modifiers.shift) { step } else if (raw - quarter).abs() < 3.0 { quarter } else { raw };
        out.turn = Some(if deg <= -180.0 { 180.0 } else { deg });
        let label = format!("{:.0}°", out.turn.unwrap_or(0.0));
        super::parts::bubble(ui, turn_at + Vec2::new(0.0, -16.0), &label);
    }
    ui.painter().line_segment([reach.clamp(mids), turn_at], line);
    dot(ui, turn_at, &knob);
    knob.on_hover_cursor(CursorIcon::Grab);
    out
}

/// Moves along one axis with a pull towards the middle and, for an upright
/// box, its sides towards the frame's. Returns the place and a guide line.
fn pull(at: f32, half: Option<f32>, len: f32) -> (f32, Option<f32>) {
    let near = |a: f32, b: f32| (a - b).abs() * len < SNAP;
    if near(at, 0.5) {
        return (0.5, Some(0.5));
    }
    match half {
        Some(h) if near(at - h, 0.0) => (h, Some(0.0)),
        Some(h) if near(at + h, 1.0) => (1.0 - h, Some(1.0)),
        _ => (at, None),
    }
}

fn guides(ui: &Ui, canvas: Rect, x: Option<f32>, y: Option<f32>) {
    let line = Stroke::new(1.0_f32, color::TEXT_BRIGHT);
    if let Some(x) = x {
        ui.painter().vline(canvas.left() + x * canvas.width(), canvas.y_range(), line);
    }
    if let Some(y) = y {
        ui.painter().hline(canvas.x_range(), canvas.top() + y * canvas.height(), line);
    }
}

/// How far the pointer went since it was pressed, as shares of the picture.
fn travelled(ui: &Ui, canvas: Rect) -> Vec2 {
    ui.input(|i| i.pointer.interact_pos().zip(i.pointer.press_origin())).map_or(Vec2::ZERO, |(a, b)| a - b) / canvas.size()
}

/// Selecting, moving, sizing and turning the pictures shown.
fn picture_box(ui: &mut Ui, e: &mut Editor, back: &Response, canvas: Rect, shape: f32, stage: Rect) {
    let (p, t) = (e.h.shared(), e.preview.pos());
    // The ones on top come first.
    let mut seen: Vec<&Part> = p.layers_at(t).into_iter().rev().map(|l| &l.part).collect();
    seen.extend(p.part_at(t).map(|(i, _)| &p.parts[i]));
    let hit = |at: Option<Pos2>| {
        let at = at.filter(|at| canvas.contains(*at))?;
        seen.iter().copied().find(|q| picture_frame(&p, q, canvas, shape).holds(at))
    };
    if back.clicked() || back.secondary_clicked() {
        let found = hit(back.interact_pointer_pos()).map(|q| q.id);
        (e.sel, e.sel_sound) = (found, None);
        if let (true, Some(at), Some(id)) = (back.secondary_clicked(), back.interact_pointer_pos(), e.sel) {
            e.open_menu(ui.ctx(), id, at);
        }
    }
    if back.drag_started_by(egui::PointerButton::Primary) {
        // What is selected can be held even where something lies over it.
        let from = ui.input(|i| i.pointer.press_origin());
        let held = seen.iter().copied().find(|q| Some(q.id) == e.sel).filter(|q| from.is_some_and(|at| picture_frame(&p, q, canvas, shape).holds(at)));
        if let Some(q) = held.or_else(|| hit(from)) {
            e.preview.pause();
            e.sel = Some(q.id);
            e.grab = Some(Grab { id: q.id, pos: q.pos, size: q.zoom, turn: q.turn });
        }
    }
    let Some(part) = seen.iter().copied().find(|q| Some(q.id) == e.sel) else { return };
    if e.preview.playing() {
        return;
    }
    let f = picture_frame(&p, part, canvas, shape);
    let over = |at: Option<Pos2>| at.is_some_and(|at| canvas.contains(at) && f.holds(at));
    let now = Grab { id: part.id, pos: part.pos, size: part.zoom, turn: part.turn };
    if back.hovered() && over(ui.input(|i| i.pointer.hover_pos())) {
        ui.ctx().set_cursor_icon(CursorIcon::Move);
    }
    let mut moved = handles(ui, &mut e.grab, now, &f, stage, ZOOM);
    if let (true, Some(g)) = (back.dragged(), e.grab.filter(|g| g.id == part.id)) {
        let by = travelled(ui, canvas);
        let half = |v: f32, len: f32| (part.turn == 0.0).then_some(v / 2.0 / len);
        let (x, gx) = pull(g.pos.0 + by.x, half(f.sides.width(), canvas.width()), canvas.width());
        let (y, gy) = pull(g.pos.1 + by.y, half(f.sides.height(), canvas.height()), canvas.height());
        guides(ui, canvas, gx, gy);
        moved.pos = Some((x, y));
    }
    if let Some(size) = &mut moved.size {
        // Whole and filling hold on a little.
        let (fit, fill) = p.fit_and_fill(part);
        for s in [fit, fill] {
            if (*size / s - 1.0).abs() < 0.025 {
                *size = s;
            }
        }
    }
    if moved.pos.is_some() || moved.size.is_some() || moved.turn.is_some() {
        e.h.edit("picture", |p| {
            let Some(p) = p.any_mut(now.id) else { return };
            p.pos = moved.pos.unwrap_or(p.pos);
            p.zoom = moved.size.unwrap_or(p.zoom);
            p.turn = moved.turn.unwrap_or(p.turn);
        });
    }
}

fn title_boxes(ui: &mut Ui, e: &mut Editor, canvas: Rect, stage: Rect) {
    let t = e.preview.pos();
    let ppp = ui.ctx().pixels_per_point();
    let seen: Vec<(Title, Frame)> = e
        .h
        .now()
        .titles
        .iter()
        .filter(|x| shows(x, t))
        .filter_map(|x| {
            let c = e.title_pics.get(&x.id)?;
            let mut f = title_frame(canvas, x, c, ppp)?;
            // The box goes around the letters, not the empty space beside them.
            let s = f.sides;
            let at = |p: Pos2| s.min + p.to_vec2() * s.size();
            f.sides = Rect::from_min_max(at(c.ink.min), at(c.ink.max)).expand(5.0);
            Some((x.clone(), f))
        })
        .collect();
    for (x, f) in seen {
        let id = x.id;
        let hit = Rect::from_points(&f.corners()).intersect(stage);
        if !hit.is_positive() {
            continue;
        }
        let resp = ui.interact(hit, Id::new(("editor_title", id)), Sense::click_and_drag());
        let now = Grab { id, pos: x.pos, size: x.size, turn: x.turn };
        if resp.clicked() || resp.secondary_clicked() || resp.drag_started() {
            e.sel = Some(id);
            e.preview.pause();
            if resp.drag_started() {
                e.grab = Some(now);
            }
            if let (true, Some(at)) = (resp.secondary_clicked(), resp.interact_pointer_pos()) {
                e.open_menu(ui.ctx(), id, at);
            }
        }
        if resp.double_clicked() {
            e.typing = Some(id);
        }
        let mut moved = Moved::default();
        if e.sel == Some(id) && !e.preview.playing() {
            moved = handles(ui, &mut e.grab, now, &f, stage, TITLE_SIZE);
        } else if resp.hovered() {
            ui.painter().add(Shape::closed_line(f.corners().to_vec(), Stroke::new(1.0_f32, color::TEXT_BRIGHT.gamma_multiply(0.5))));
        }
        if let (true, Some(g)) = (resp.dragged(), e.grab.filter(|g| g.id == id)) {
            let by = travelled(ui, canvas);
            let (px, gx) = pull(g.pos.0 + by.x, None, canvas.width());
            let (py, gy) = pull(g.pos.1 + by.y, None, canvas.height());
            guides(ui, canvas, gx, gy);
            moved.pos = Some((px.clamp(0.0, 1.0), py.clamp(0.0, 1.0)));
        }
        resp.on_hover_cursor(CursorIcon::Move);
        if moved.pos.is_some() || moved.size.is_some() || moved.turn.is_some() {
            e.h.edit("title place", |p| {
                for x in p.titles.iter_mut().filter(|x| x.id == id) {
                    x.pos = moved.pos.unwrap_or(x.pos);
                    x.size = moved.size.unwrap_or(x.size);
                    x.turn = moved.turn.unwrap_or(x.turn);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rewarp::editor::Media;

    #[test]
    fn pictures_stay_near_the_playhead_only() {
        let film = |name: &str| Media { secs: 60.0, still: false, ..Media::picture(name.into(), name.into(), 320, 180) };
        let mut p = Project::new(film("a"));
        let ids: Vec<u64> = [0.0, 10.0, 11.5, 57.0].map(|at| {
            let id = p.add_layer(film("b"), at, 1);
            p.any_mut(id).unwrap().end = 1.0;
            id
        }).into();
        p.any_mut(ids[3]).unwrap().end = 3.0;
        let all = || vec![MAIN, ids[0], ids[1], ids[2], ids[3], 999];
        assert_eq!(kept(&p, 10.5, all(), true), [MAIN, ids[1], ids[2]]);
        assert_eq!(kept(&p, 10.5, all(), false), [MAIN, ids[1]], "what shows always stays");
        assert_eq!(kept(&p, 60.0, all(), false), [MAIN, ids[3]], "also at the very end");
    }
}
