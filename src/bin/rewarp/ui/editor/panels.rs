//! The editor's left side: a narrow row of tools, and the panel of the one
//! that is open. Everything that can be added to an edit comes from here.

use egui::{Align2, Color32, ColorImage, Id, Pos2, Rect, RichText, Rounding, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use rewarp::editor::{titles, Edges, Shape, Title, TitleStyle};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

use super::{parts, Editor};
use crate::state::RewarpUiState;
use crate::ui::tr_ui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Clips,
    Text,
    Music,
    Frame,
}

const ITEMS: [(Panel, &str, &str); 4] = [
    (Panel::Clips, icons::CLIPS, "Media"),
    (Panel::Text, icons::TEXT, "Text"),
    (Panel::Music, icons::MUSIC, "Music"),
    (Panel::Frame, icons::FRAME, "Frame"),
];

pub(super) const STYLES: [(TitleStyle, &str); 8] = [
    (TitleStyle::Plain, "Plain"),
    (TitleStyle::Clean, "Shadow"),
    (TitleStyle::Bold, "Bold"),
    (TitleStyle::Hollow, "Outline"),
    (TitleStyle::Boxed, "Box"),
    (TitleStyle::Marker, "Marker"),
    (TitleStyle::Neon, "Neon"),
    (TitleStyle::Meme, "Meme"),
];

/// The colour a style looks best in.
pub(super) fn color_of(style: TitleStyle) -> [u8; 3] {
    match style {
        TitleStyle::Marker => [182, 240, 60],
        TitleStyle::Neon => [77, 208, 255],
        _ => [255; 3],
    }
}

pub(super) fn rail(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let rows = ITEMS.len() as f32 + 1.0;
    let h = (r.height() / rows - space::XS).min(62.0);
    for (i, (panel, icon, label)) in ITEMS.into_iter().enumerate() {
        let at = Rect::from_min_size(Pos2::new(r.left() + 6.0, r.top() + i as f32 * (h + space::XS)), Vec2::new(r.width() - 12.0, h));
        let resp = ui.interact(at, Id::new(("editor_rail", i)), Sense::click());
        let on = e.panel == Some(panel);
        if on || resp.hovered() {
            ui.painter().rect_filled(at, Rounding::same(radius::MD), if on { color::RAISED } else { color::HOVER });
        }
        let fg = if on || resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
        entry(ui, at, icon, if on { color::ACCENT_DEFAULT } else { fg }, label, fg);
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            e.panel = (!on).then_some(panel);
        }
    }
    draw_button(ui, e, Rect::from_min_size(Pos2::new(r.left() + 6.0, r.top() + ITEMS.len() as f32 * (h + space::XS)), Vec2::new(r.width() - 12.0, h)));
}

/// An icon over its name. Over a high timeline there is little room: then both
/// are smaller, so that they stay apart.
fn entry(ui: &Ui, at: Rect, icon: &str, icon_color: Color32, label: &str, fg: Color32) {
    let (size, up, font) = if at.height() < 52.0 { (16.0, 0.31, text::caption()) } else { (22.0, 0.39, text::body()) };
    icons::paint(ui.painter(), Pos2::new(at.center().x, at.top() + at.height() * up), icon, size, icon_color);
    ui.painter().text(Pos2::new(at.center().x, at.bottom() - at.height() * 0.24), Align2::CENTER_CENTER, tr_ui(label), font, fg);
}

/// No panel: the tools of the photo editor, over the video.
fn draw_button(ui: &mut Ui, e: &mut Editor, at: Rect) {
    let can = !e.h.now().is_empty();
    let resp = ui.interact(at, Id::new("editor_rail_draw"), if can { Sense::click() } else { Sense::hover() });
    let lit = can && resp.hovered();
    if lit {
        ui.painter().rect_filled(at, Rounding::same(radius::MD), color::HOVER);
    }
    let fg = if lit { color::TEXT } else if can { color::TEXT_MUTED } else { color::TEXT_DIM };
    entry(ui, at, icons::PEN, fg, "Draw", fg);
    let resp = resp.on_hover_text(tr_ui("Arrows, shapes, blur and more on your video"));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        e.draw_here();
    }
}

pub(super) fn render(ui: &mut Ui, e: &mut Editor, state: &mut RewarpUiState, r: Rect) {
    let Some(panel) = e.panel else { return };
    match panel {
        Panel::Clips => parts::scroll(ui, r, "editor_clips", |ui| super::clips::render(ui, e, state)),
        Panel::Text => parts::scroll(ui, r, "editor_styles", |ui| styles(ui, e)),
        Panel::Music => parts::scroll(ui, r, "editor_music", |ui| music(ui, e)),
        Panel::Frame => parts::scroll(ui, r, "editor_frame", |ui| frame(ui, e)),
    }
}

fn hint(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(tr_ui(s)).font(text::caption()).color(color::TEXT_DIM));
}

// --- text ------------------------------------------------------------------

/// A sample of a title style, drawn by the engine itself.
fn sample(ui: &Ui, style: TitleStyle, px: u32) -> Option<TextureHandle> {
    let key = Id::new(("editor_style", style as u8, px, tr_ui("Text").len()));
    if let Some(t) = ui.data(|d| d.get_temp::<TextureHandle>(key)) {
        return Some(t);
    }
    let t = Title {
        id: 0,
        text: tr_ui("Text").to_owned(),
        at: 0.0,
        secs: 1.0,
        pos: (0.5, 0.5),
        size: 0.5,
        style,
        color: color_of(style),
        turn: 0.0,
        lettering: None,
    };
    let d = titles::draw(&t, 5.0, px * 2)?;
    let img = ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], &d.rgba);
    let tex = ui.ctx().load_texture("editor_style", img, TextureOptions::LINEAR);
    ui.data_mut(|m| m.insert_temp(key, tex.clone()));
    Some(tex)
}

fn styles(ui: &mut Ui, e: &mut Editor) {
    parts::heading(ui, "Add text");
    let ppp = ui.ctx().pixels_per_point();
    let w = ((ui.available_width() - space::SM) / 2.0).floor();
    for (row, pair) in STYLES.chunks(2).enumerate() {
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 84.0), Sense::hover());
        for (col, (style, name)) in pair.iter().enumerate() {
            let r = Rect::from_min_size(line.min + Vec2::new(col as f32 * (w + space::SM), 0.0), Vec2::new(w, line.height()));
            let resp = parts::card(ui, Id::new(("editor_add_text", row * 2 + col)), r, false);
            if let Some(t) = sample(ui, *style, (30.0 * ppp) as u32) {
                let size = t.size_vec2() / ppp;
                let at = Rect::from_center_size(r.center() - Vec2::new(0.0, 10.0), size * ((r.width() - 8.0) / size.x).min(1.0));
                ui.painter().image(t.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            ui.painter().text(Pos2::new(r.center().x, r.bottom() - 14.0), Align2::CENTER_CENTER, tr_ui(name), text::caption(), color::TEXT_MUTED);
            if resp.clicked() {
                crate::ui::second_click::once(ui.ctx());
                e.add_title(*style);
            }
        }
        ui.add_space(space::SM);
    }
    ui.add_space(space::XS);
    hint(ui, "Move, size and turn it right on the picture.");
}

// --- music -----------------------------------------------------------------

fn music(ui: &mut Ui, e: &mut Editor) {
    parts::heading(ui, "Add music");
    if ui.add(Button::secondary(tr_ui("From your PC")).icon(icons::FOLDER_OPEN).full_width()).clicked() {
        if let Some(path) = rewarp::win_ffi::pick_sound_file_dialog() {
            e.add_sound_file(ui.ctx(), path);
        }
    }
    ui.add_space(space::MD);
    hint(ui, "MP3, WAV, M4A, FLAC, or the sound of any video. It starts at the playhead.");
}

// --- frame -----------------------------------------------------------------

const SHAPES: [(Shape, &str, &str, f32); 5] = [
    (Shape::Original, "Original", "Same as clip", 1.45),
    (Shape::Wide, "16:9", "YouTube, TV", 16.0 / 9.0),
    (Shape::Tall, "9:16", "TikTok, Shorts, Reels", 9.0 / 16.0),
    (Shape::Square, "1:1", "Posts", 1.0),
    (Shape::Portrait, "4:5", "Feeds on phones", 0.8),
];

fn frame(ui: &mut Ui, e: &mut Editor) {
    parts::heading(ui, "Shape");
    let now = e.h.now().shape;
    for (i, (shape, name, what, ratio)) in SHAPES.into_iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
        let on = now == shape;
        let resp = parts::card(ui, Id::new(("editor_shape", i)), r, on);
        let size = if ratio > 1.0 { Vec2::new(24.0, 24.0 / ratio) } else { Vec2::new(24.0 * ratio, 24.0) };
        let mark = Rect::from_center_size(Pos2::new(r.left() + 26.0, r.center().y), size);
        ui.painter().rect_stroke(mark, Rounding::same(2.5), Stroke::new(1.6_f32, if on { color::ACCENT_DEFAULT } else { color::TEXT_MUTED }));
        let x = r.left() + 50.0;
        ui.painter().text(Pos2::new(x, r.center().y - 8.0), Align2::LEFT_CENTER, tr_ui(name), text::label(), color::TEXT);
        ui.painter().text(Pos2::new(x, r.center().y + 9.0), Align2::LEFT_CENTER, tr_ui(what), text::caption(), color::TEXT_MUTED);
        if resp.clicked() && !on {
            e.h.edit("shape", |p| p.shape = shape);
            e.h.settle();
        }
        ui.add_space(6.0);
    }
    ui.add_space(space::MD);
    parts::heading(ui, "Around the clip");
    let options = [(Edges::Black, "Black"), (Edges::Blur, "Blur"), (Edges::Fill, "Fill")];
    if let Some(edges) = parts::choice(ui, "editor_edges", &options, e.h.now().edges) {
        e.h.edit("edges", |p| p.edges = edges);
        e.h.settle();
    }
    hint(ui, "Fill zooms in until nothing is left around it.");
}
