//! The eraser. The pixel eraser takes away what it goes over, the object eraser
//! all of what it touches. Both only work on the chosen layer.

use egui::{Align2, Color32, CursorIcon, Id, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2};
use rewarp::photo::{Point, Rub, Rubber};

use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::{color, radius, space, text};

use super::canvas::Map;
use super::side::{hint, label, slider, wide};
use super::{layers, pixels, PhotoEditor};
use crate::ui::tr_ui;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Eraser {
    /// 0 to 1.
    pub(super) thick: f32,
    /// The object eraser.
    pub(super) whole: bool,
}

impl Default for Eraser {
    fn default() -> Self {
        Self { thick: 0.35, whole: false }
    }
}

/// Least and most, in a picture 1920 pixels wide.
const WIDTHS: (f32, f32) = (6.0, 400.0);

impl PhotoEditor {
    pub(super) fn eraser_width(&self) -> f32 {
        let (least, most) = WIDTHS;
        (least + (most - least) * self.eraser.thick * self.eraser.thick) * (self.long_side() / 1920.0).max(0.25)
    }

    /// Shows what is new of the stroke in the picture on screen.
    fn rub_to(&mut self, p: Point) {
        let Some(rubber) = &mut self.rubber else { return };
        let Some(part) = rubber.go_to(p) else { return };
        // A picture that is too large for the graphics card is shown smaller;
        // there it is seen when it is done.
        if let Some(texture) = self.texture.as_mut().filter(|t| t.size() == [self.shown.width() as usize, self.shown.height() as usize]) {
            texture.set_partial([part[0] as usize, part[1] as usize], pixels(&rubber.over(&self.shown, part)), super::look_of(self.sharp));
        }
    }

    /// Lets go of the eraser. `rub`: what it did counts.
    pub(super) fn end_rubbing(&mut self, rub: bool) {
        let Some(rubber) = self.rubber.take() else { return };
        let sheet = self.sheet();
        let stroke: Rub = rubber.rub;
        let before = self.h.now().clone();
        let mut any = false;
        if rub {
            self.h.adjust(|p| any = p.rub(sheet, &stroke));
            self.h.keep(before);
        }
        if !any {
            // Away with what is there of it.
            self.drawn = None;
        }
    }
}

pub(super) fn erasing(ui: &Ui, e: &mut PhotoEditor, map: Map, pressed: Option<Point>, held: Option<Point>, over: bool) {
    if over {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    if e.eraser.whole {
        return whole(ui, e, map, held);
    }
    if let Some(p) = pressed {
        e.settle();
        e.sel = None;
        e.rubber = Some(Rubber::new(e.h.now(), &e.base, e.sheet(), e.eraser_width()));
        e.rub_to(p);
    } else if let Some(p) = held.filter(|_| e.rubber.is_some()) {
        // A quick hand moves several times between two pictures of the screen.
        let mut moves: Vec<Point> = ui.input(|i| {
            let at = |e: &egui::Event| if let egui::Event::PointerMoved(p) = e { Some(map.to_picture(*p)) } else { None };
            i.events.iter().filter_map(at).collect()
        });
        moves.push(p);
        for p in moves {
            let last = e.rubber.as_ref().and_then(|r| r.rub.points.last().copied()).unwrap_or(p);
            // Closer together they only cost time.
            if (last[0] - p[0]).hypot(last[1] - p[1]) * map.scale >= 1.5 {
                e.rub_to(p);
            }
        }
    } else {
        e.end_rubbing(true);
    }
}

/// Everything the pointer goes over disappears; all of it is one step.
fn whole(ui: &Ui, e: &mut PhotoEditor, map: Map, held: Option<Point>) {
    let Some(p) = held else { return };
    // All the way since the last picture of the screen: a quick hand would
    // otherwise jump over things.
    let (by, just) = ui.input(|i| (i.pointer.delta(), i.pointer.primary_pressed()));
    let by = if just { egui::Vec2::ZERO } else { by };
    let steps = (by.length() / 4.0).ceil().max(1.0) as usize;
    let sheet = e.sheet();
    for n in 0..=steps {
        let back = by * (n as f32 / steps as f32) / map.scale;
        while let Some(id) = e.h.now().mark_on([p[0] - back.x, p[1] - back.y], 6.0 / map.scale, |m| m.sheet == sheet) {
            e.sel = None;
            e.tune(|photo| photo.marks.retain(|m| m.id != id));
        }
    }
}

/// To choose at once, from small to large.
const READY: [f32; 5] = [0.1, 0.22, 0.35, 0.55, 0.85];

pub(super) fn settings(ui: &mut Ui, e: &mut PhotoEditor) {
    let half = (ui.available_width() - space::SM) / 2.0;
    ui.horizontal(|ui| {
        for (whole, name) in [(false, "Pixel eraser"), (true, "Object eraser")] {
            if kind(ui, whole, name, half, e.eraser.whole == whole) {
                e.eraser.whole = whole;
            }
        }
    });
    ui.add_space(space::MD);
    hint(ui, if e.eraser.whole { "Removes everything it touches." } else { "Erases only where you drag." });
    ui.add_space(space::LG);
    if !e.eraser.whole {
        preview(ui, e);
        ui.add_space(space::LG);
        label(ui, "Size", &format!("{:.0} px", e.eraser_width()));
        slider(ui, &mut e.eraser.thick);
        ready(ui, e);
        ui.add_space(space::LG);
    }
    let sheet = e.sheet();
    if !e.h.now().is_empty_sheet(sheet) {
        let words = format!("{} {}", tr_ui("Clear"), layers::name(e.h.now(), sheet));
        let full = ui.available_width();
        if wide(ui, "clear_layer", Some(icons::TRASH), &words, full, false) {
            e.settle();
            e.sel = None;
            e.h.change(|p| p.clear_sheet(sheet));
        }
    }
}

/// A wave across an area, as points from left to right.
fn wave(r: Rect) -> Vec<Pos2> {
    (0..=40).map(|n| n as f32 / 40.0).map(|k| Pos2::new(r.left() + r.width() * k, r.center().y - (k * std::f32::consts::TAU).sin() * r.height() / 2.0)).collect()
}

/// One of the two erasers, with a picture of what it does.
fn kind(ui: &mut Ui, whole: bool, name: &str, width: f32, on: bool) -> bool {
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 86.0), Sense::hover());
    let resp = ui.interact(r, Id::new(("photo_eraser", whole)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let fill = if on { color::grey_button_hover() } else if resp.hovered() { color::grey_button() } else { color::hover() };
    let p = ui.painter();
    p.rect_filled(r, Rounding::same(radius::MD), fill);
    let ink = if on || resp.hovered() { color::TEXT_BRIGHT } else { color::TEXT_MUTED };
    let area = Rect::from_center_size(r.center() - Vec2::new(0.0, 13.0), Vec2::new(width - 32.0, 20.0));
    let line = wave(area);
    if whole {
        // All of the line goes.
        for l in line.chunks(3) {
            p.line_segment([l[0], l[l.len() - 1]], Stroke::new(2.5_f32, ink.gamma_multiply(0.4)));
        }
    } else {
        // Only a piece of it does.
        let gap = 20..=30;
        for (_, l) in line.windows(2).enumerate().filter(|(n, _)| !gap.contains(n)) {
            p.line_segment([l[0], l[1]], Stroke::new(3.0_f32, ink));
        }
    }
    let at = if whole { line[20] } else { line[25] };
    p.circle(at, 9.0, fill, Stroke::new(1.5_f32, ink));
    if whole {
        icons::paint(p, at, icons::CLOSE, 9.0, ink);
    }
    p.text(Pos2::new(r.center().x, r.bottom() - 17.0), Align2::CENTER_CENTER, tr_ui(name), text::label(), ink);
    resp.clicked() && !on
}

/// How large it is on screen, with a line it goes through.
fn preview(ui: &mut Ui, e: &PhotoEditor) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 88.0), Sense::hover());
    let p = ui.painter().with_clip_rect(r);
    p.rect_filled(r, Rounding::same(radius::MD), color::inset());
    let across = r.shrink2(Vec2::new(20.0, 26.0));
    for l in wave(across).windows(2) {
        p.line_segment([l[0], l[1]], Stroke::new(5.0_f32, color::TEXT));
    }
    let wide = e.eraser_width() * e.view.percent() / ui.ctx().pixels_per_point();
    p.circle(r.center(), (wide / 2.0).max(1.5), color::inset(), Stroke::new(1.5_f32, Color32::WHITE));
}

/// Dots from small to large.
fn ready(ui: &mut Ui, e: &mut PhotoEditor) {
    let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    let each = line.width() / READY.len() as f32;
    for (n, thick) in READY.into_iter().enumerate() {
        let r = Rect::from_min_size(line.min + Vec2::new(n as f32 * each, 0.0), Vec2::new(each, line.height())).shrink(2.0);
        let resp = ui.interact(r, Id::new(("photo_eraser_size", n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = (e.eraser.thick - thick).abs() < 0.01;
        if on || resp.hovered() {
            ui.painter().rect_filled(r, Rounding::same(radius::MD), if on { color::grey_button_hover() } else { color::hover() });
        }
        ui.painter().circle_filled(r.center(), 3.0 + n as f32 * 2.3, if on { color::TEXT_BRIGHT } else { color::TEXT_MUTED });
        if resp.clicked() {
            e.eraser.thick = thick;
        }
    }
}
