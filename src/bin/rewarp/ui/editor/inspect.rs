//! The editor's right side: settings of what is selected, or of the clip at
//! the playhead, on tabs at the very edge.

use egui::{Id, Margin, Rect, Rounding, TextEdit, Ui, Vec2};
use rewarp::config::Smoothness;
use rewarp::editor::model::ZOOM;
use rewarp::editor::{Lettering, Look, Music, Part, Title};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

use super::{clock, panels, parts, Editor};
use crate::ui::pages::widgets;
use crate::ui::tr_ui;

const COLORS: [[u8; 3]; 7] = [[255, 255, 255], [20, 20, 22], [255, 212, 59], [182, 240, 60], [77, 208, 255], [255, 107, 181], [255, 77, 77]];

/// Tabs of a clip's settings.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Side {
    #[default]
    Video,
    Sound,
    Color,
}

/// What the settings are of.
enum Of {
    Part(Box<Part>, String, bool),
    Title(Box<Title>),
    Music(Box<Music>),
}

fn subject(e: &Editor) -> Option<Of> {
    let p = e.h.now();
    if let Some(t) = p.titles.iter().find(|t| Some(t.id) == e.sel) {
        return Some(Of::Title(Box::new(t.clone())));
    }
    if let Some(m) = p.music.iter().find(|m| Some(m.id) == e.sel) {
        return Some(Of::Music(Box::new(m.clone())));
    }
    let part = e.target().and_then(|id| p.any(id))?;
    let m = &p.media[part.media];
    Some(Of::Part(Box::new(part.clone()), m.name.clone(), m.still))
}

/// The tabs, under each other at the edge of the window.
pub(super) fn tabs(ui: &mut Ui, e: &mut Editor, r: Rect) {
    const H: f32 = 62.0;
    const VIDEO: (Side, &str, &str) = (Side::Video, icons::EDIT, "Video");
    const SOUND: (Side, &str, &str) = (Side::Sound, icons::AUDIO, "Sound");
    const COLOR: (Side, &str, &str) = (Side::Color, icons::COLORS, "Color");
    let list: &[(Side, &str, &str)] = match subject(e) {
        Some(Of::Part(p, _, _)) if p.hides.is_some() => &[(Side::Video, icons::BLUR, "Blur")],
        Some(Of::Part(_, _, true)) => &[VIDEO, COLOR],
        Some(Of::Part(..)) => &[VIDEO, SOUND, COLOR],
        Some(Of::Title(_)) => &[(Side::Video, icons::TEXT, "Text")],
        Some(Of::Music(_)) => &[(Side::Video, icons::MUSIC, "Sound")],
        None => &[],
    };
    for (i, (side, icon, label)) in list.iter().enumerate() {
        let at = Rect::from_min_size(egui::Pos2::new(r.left() + 6.0, r.top() + i as f32 * (H + space::XS)), Vec2::new(r.width() - 12.0, H));
        let resp = ui.interact(at, Id::new(("editor_side", i)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let chosen = list.len() == 1 || e.side == *side || (i == 0 && !list.iter().any(|t| t.0 == e.side));
        let on = chosen && e.side_open;
        if on || resp.hovered() {
            ui.painter().rect_filled(at, Rounding::same(radius::MD), if on { color::RAISED } else { color::HOVER });
        }
        let fg = if on || resp.hovered() { color::TEXT } else { color::TEXT_MUTED };
        icons::paint(ui.painter(), egui::Pos2::new(at.center().x, at.top() + 24.0), icon, 21.0, if on { color::ACCENT_DEFAULT } else { fg });
        ui.painter().text(egui::Pos2::new(at.center().x, at.bottom() - 15.0), egui::Align2::CENTER_CENTER, tr_ui(label), text::body(), fg);
        if resp.clicked() {
            // Like on the left: a click on the open one closes it.
            e.side_open = !on;
            e.side = *side;
        }
    }
}

/// Whether there is anything to set up.
pub(super) fn any(e: &Editor) -> bool {
    subject(e).is_some()
}

pub(super) fn render(ui: &mut Ui, e: &mut Editor, r: Rect) {
    let Some(of) = subject(e) else { return };
    parts::scroll(ui, r, "editor_side", |ui| match of {
        Of::Part(part, name, still) => {
            name_row(ui, &name, part.len());
            match e.side {
                Side::Sound if !still => sound_tab(ui, e, *part),
                Side::Color if part.hides.is_none() => color_tab(ui, e, *part),
                _ => video_tab(ui, e, *part, still),
            }
        }
        Of::Title(t) => of_title(ui, e, *t),
        Of::Music(m) => of_music(ui, e, *m),
    });
}

fn percent(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

fn secs(v: f32) -> String {
    if v < 0.05 { tr_ui("Off").to_owned() } else { format!("{v:.1} s") }
}

/// Volume from 0 to 200 %, resting at 100 %.
fn volume(ui: &mut Ui, v: &mut f32) -> bool {
    let changed = parts::slider(ui, "Volume", &percent(*v), v, 0.0..=2.0);
    if changed && (*v - 1.0).abs() < 0.04 {
        *v = 1.0;
    }
    changed
}

/// Fade in and out; both together never longer than the whole.
fn fades(ui: &mut Ui, len: f64, a: &mut f32, b: &mut f32) -> bool {
    let max = (len as f32 / 2.0).clamp(0.1, 5.0);
    let mut changed = false;
    for (label, v) in [("Fade in", a), ("Fade out", b)] {
        if parts::slider(ui, label, &secs(*v), v, 0.0..=max) {
            changed = true;
            if *v < 0.05 {
                *v = 0.0;
            }
        }
    }
    changed
}

fn name_row(ui: &mut Ui, name: &str, len: f64) {
    let name = widgets::fit(ui, name, text::title(), ui.available_width() - 60.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, name, text::title(), color::TEXT);
    ui.painter().text(r.right_center(), egui::Align2::RIGHT_CENTER, clock(len), text::caption(), color::TEXT_DIM);
    ui.add_space(space::MD);
}

/// Speeds with a button of their own.
const SPEEDS: [(f32, &str); 4] = [(0.5, "0.5×"), (1.0, "1×"), (1.5, "1.5×"), (2.0, "2×")];

fn set_speed(e: &mut Editor, p: &Part, speed: f32) {
    // The playhead stays on the picture it shows.
    let pos = e.preview.pos();
    let keep = e.h.now().part_at(pos).and_then(|(i, at)| (e.h.now().parts[i].id == p.id).then(|| (at, p.source_at(pos - at))));
    e.h.edit_anew("speed", |x| x.set_speed(p.id, speed));
    e.preview.pause();
    e.sync(false);
    if let Some((at, source)) = keep {
        e.preview.seek(at + (source - p.start) / f64::from(speed));
    }
}

fn put(e: &mut Editor, p: &Part) {
    e.h.edit("part", |x| {
        if let Some(x) = x.any_mut(p.id) {
            *x = p.clone();
        }
    });
}

/// How smooth it looks: the same choice as in the player, and everything
/// between.
fn smoothness(ui: &mut Ui, e: &mut Editor, p: &mut Part) {
    let looks = Smoothness::ALL.map(|look| (look.amount(), look.label()));
    if let Some(much) = parts::pills(ui, "smoothness", &looks, Some(p.blur), 3) {
        p.blur = much;
        put(e, p);
        e.h.settle();
    }
    let mut much = p.blur;
    if parts::slider(ui, "Amount", &percent(p.blur), &mut much, 0.0..=1.0) {
        much = (much * 20.0).round() / 20.0;
        if much != p.blur {
            p.blur = much;
            put(e, p);
        }
    }
    if e.h.now().blurs_differ() && ui.add(Button::secondary(tr_ui("Use for all clips")).full_width()).clicked() {
        e.h.edit("smoothness", |x| x.blur_all(p.blur));
        e.h.settle();
    }
    if p.blur > 0.0 && e.preview.blur_rests() {
        ui.add_space(space::SM);
        ui.label(egui::RichText::new(tr_ui("Only shown when paused. This PC is too slow to play it.")).font(text::caption()).color(color::TEXT_DIM));
    }
}

fn video_tab(ui: &mut Ui, e: &mut Editor, mut p: Part, still: bool) {
    let id = p.id;
    if e.cropped() == Some(id) {
        return super::crop::panel(ui, e);
    }
    let speed = |ui: &mut Ui, e: &mut Editor| {
        if let Some(s) = parts::pills(ui, "speed", &SPEEDS, Some(p.speed), 4) {
            set_speed(e, &p, s);
            e.h.settle();
            return;
        }
        let mut speed = p.speed;
        if parts::slider(ui, "Custom speed", &format!("{:.2}×", p.speed), &mut speed, 0.25..=4.0) {
            speed = (speed * 20.0).round() / 20.0;
            if speed != p.speed {
                set_speed(e, &p, speed);
            }
        }
    };
    if !still {
        parts::group(ui, "Speed", |ui| speed(ui, e));
        parts::group(ui, "Smoothness", |ui| smoothness(ui, e, &mut p));
    }
    if let Some(how) = p.hides {
        super::hidden::settings(ui, e, &p, how);
    }
    if still && p.hides.is_none() {
        let words = if e.h.now().media.get(p.media).is_some_and(super::pictures::is_drawing) { "Edit drawing" } else { "Edit picture" };
        if ui.add(Button::secondary(tr_ui(words)).icon(icons::EDIT).full_width()).clicked() {
            e.edit_still(&p);
        }
        ui.add_space(space::LG);
    }
    if still {
        parts::group(ui, "Shows for", |ui| shows_for(ui, e, &p));
    }
    parts::group(ui, "Picture", |ui| {
        let mut size = p.zoom.clamp(0.1, 4.0);
        let mut changed = parts::slider(ui, "Size", &percent(p.zoom), &mut size, 0.1..=4.0);
        if changed {
            p.zoom = if (size - 1.0).abs() < 0.04 { 1.0 } else { size.clamp(ZOOM.0, ZOOM.1) };
        }
        changed |= turn(ui, &mut p.turn);
        if changed {
            put(e, &p);
        }
        // A drawing is changed with its own tools.
        if p.hides.is_some() || !e.is_drawn(&p) {
            ui.add_space(space::SM);
            if ui.add(Button::secondary(tr_ui(if p.hides.is_some() { "Change the area" } else { "Crop" })).icon(icons::FRAME).full_width()).clicked() {
                e.begin_crop(&p);
            }
        }
    });
    let drawn = e.is_drawn(&p);
    let begun = e.h.now().media[p.media].blur;
    let fresh = p.speed == 1.0 && p.blur == begun && !e.picture_moved(&p) && (drawn || p.crop.is_none());
    if reset(ui, fresh) {
        e.h.edit("reset", |x| {
            x.set_speed(id, 1.0);
            if let Some(x) = x.any_mut(id) {
                x.blur = begun;
                x.crop = x.crop.filter(|_| drawn);
            }
        });
        e.reset_picture(id);
    }
}

/// How long a picture or a drawing is there, in seconds.
#[derive(Clone, Copy, PartialEq)]
enum For {
    Frame,
    Secs(f64),
    All,
}

fn shows_for(ui: &mut Ui, e: &mut Editor, p: &Part) {
    let now = e.h.now();
    let (above, total, frame) = (now.layer(p.id).is_some(), now.total(), 1.0 / f64::from(now.top_fps()));
    let same = |secs: f64| (p.len() - secs).abs() < 0.004;
    let mut all = vec![(For::Secs(1.0), "1 s"), (For::Secs(3.0), "3 s"), (For::Secs(5.0), "5 s"), (For::Secs(10.0), "10 s")];
    if above {
        all.insert(0, (For::Frame, "1 frame"));
        all.push((For::All, "Always"));
    }
    let on = all.iter().map(|o| o.0).find(|o| match o {
        For::Frame => same(frame),
        For::Secs(s) => same(*s),
        For::All => same(total),
    });
    let Some(chosen) = parts::pills(ui, "shows_for", &all, on, if above { 3 } else { 4 }) else { return };
    e.preview.pause();
    let at = e.preview.pos();
    let head = e.h.edit("shows for", |x| match chosen {
        For::Frame => {
            // The one that is looked at, if the picture is there now.
            let from = x.layer(p.id).map_or(at, |l| if l.shows(at) { at } else { l.at });
            Some(x.show_in_one_frame(p.id, from))
        }
        For::Secs(s) => {
            x.show_for(p.id, Some(s));
            None
        }
        For::All => {
            x.show_for(p.id, None);
            None
        }
    });
    e.h.settle();
    e.sync(false);
    if let Some(head) = head {
        e.preview.seek(head);
    }
}

/// Ready-made looks.
const LOOKS: [(Look, &str); 9] = {
    const fn look(light: f32, contrast: f32, color: f32, warmth: f32) -> Look {
        Look { light, contrast, color, warmth }
    }
    [
        (look(0.0, 0.0, 0.0, 0.0), "Original"),
        (look(0.04, 0.22, 0.4, 0.05), "Vivid"),
        (look(0.02, 0.1, 0.12, 0.6), "Warm"),
        (look(0.0, 0.12, 0.05, -0.6), "Cold"),
        (look(0.02, 0.2, -1.0, 0.0), "Gray"),
        (look(-0.02, 0.6, -1.0, 0.0), "Noir"),
        (look(0.18, -0.35, -0.3, 0.2), "Faded"),
        (look(-0.18, 0.35, 0.1, -0.15), "Dark"),
        (look(0.22, 0.1, 0.2, 0.0), "Bright"),
    ]
};

fn color_tab(ui: &mut Ui, e: &mut Editor, mut p: Part) {
    parts::group(ui, "Filters", |ui| {
        if let Some(l) = parts::pills(ui, "look", &LOOKS, Some(p.look), 3) {
            p.look = l;
            put(e, &p);
            e.h.settle();
        }
    });
    parts::group(ui, "Adjust", |ui| {
        let mut changed = false;
        let l = &mut p.look;
        for (label, v) in [("Brightness", &mut l.light), ("Contrast", &mut l.contrast), ("Saturation", &mut l.color), ("Warmth", &mut l.warmth)] {
            if parts::slider(ui, label, &format!("{:+.0}", *v * 100.0), v, -1.0..=1.0) {
                // The middle holds on a little.
                if v.abs() < 0.04 {
                    *v = 0.0;
                }
                changed = true;
            }
        }
        if changed {
            put(e, &p);
        }
    });
    if reset(ui, p.look.is_plain()) {
        p.look = Look::default();
        put(e, &p);
        e.h.settle();
    }
}

fn sound_tab(ui: &mut Ui, e: &mut Editor, mut p: Part) {
    let id = p.id;
    let Some(path) = e.h.now().media.get(p.media).map(|m| m.path.clone()) else { return };
    let names = e.strips.tracks(ui.ctx(), &path);
    if !e.has_sound(&p) {
        // All of it was detached or removed.
        if ui.add(Button::secondary(tr_ui("Restore audio")).icon(icons::RESTORE).full_width()).clicked() {
            p.volume = 1.0;
            p.sounds.clear();
            put(e, &p);
            e.h.settle();
        }
        return;
    }
    // The sound that was clicked comes first.
    if let Some(i) = e.sound().filter(|_| !names.is_empty()) {
        let name = names.get(i).map_or("Sound", String::as_str);
        parts::group(ui, name, |ui| one_sound(ui, e, &mut p, i, "Volume"));
    }
    parts::group(ui, "This clip", |ui| {
        let mut changed = volume(ui, &mut p.volume);
        changed |= fades(ui, p.len(), &mut p.fade_in, &mut p.fade_out);
        if changed {
            put(e, &p);
        }
        if ui.add(Button::secondary(tr_ui("Detach audio")).icon(icons::DETACH).full_width()).clicked() {
            e.detach(id, None);
        }
    });
    if !names.is_empty() && e.sound().is_none() {
        parts::group(ui, "Audio tracks", |ui| {
            for (i, name) in names.iter().enumerate() {
                one_sound(ui, e, &mut p, i, name);
            }
        });
    }
    let fresh = p.volume == 1.0 && p.fade_in == 0.0 && p.fade_out == 0.0 && p.sounds.is_empty();
    if reset(ui, fresh) {
        (p.volume, p.fade_in, p.fade_out) = (1.0, 0.0, 0.0);
        p.sounds.clear();
        put(e, &p);
        e.h.settle();
    }
}

/// Volume of one sound track of a part.
fn one_sound(ui: &mut Ui, e: &mut Editor, p: &mut Part, i: usize, label: &str) {
    let mut v = p.sound(i).unwrap_or(0.0);
    if parts::slider(ui, label, &percent(v), &mut v, 0.0..=2.0) {
        p.set_sound(i, Some(if (v - 1.0).abs() < 0.04 { 1.0 } else { v }));
        put(e, p);
    }
}

fn reset(ui: &mut Ui, fresh: bool) -> bool {
    ui.add(Button::secondary(tr_ui("Reset")).icon(icons::RESTORE).enabled(!fresh).full_width()).clicked() && !fresh
}

fn turn(ui: &mut Ui, deg: &mut f32) -> bool {
    let changed = parts::slider(ui, "Rotation", &format!("{deg:.0}°"), deg, -180.0..=180.0);
    if changed {
        // Straight angles hold on a little.
        let quarter = (*deg / 90.0).round() * 90.0;
        *deg = if (*deg - quarter).abs() < 4.0 { quarter } else { deg.round() };
    }
    changed
}

fn of_title(ui: &mut Ui, e: &mut Editor, mut t: Title) {
    let id = t.id;
    let before = t.clone();
    name_row(ui, tr_ui("Text"), t.secs);
    egui::Frame::none().fill(color::INSET).rounding(Rounding::same(radius::MD)).inner_margin(Margin::same(10.0)).show(ui, |ui| {
        let edit = ui.add(
            TextEdit::multiline(&mut t.text)
                .id(Id::new(("editor_title_text", id)))
                .frame(false)
                .margin(Margin::ZERO)
                .font(text::body())
                .text_color(color::TEXT)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        // Just added: type right away.
        if e.typing == Some(id) {
            e.typing = None;
            edit.request_focus();
            if let Some(mut s) = egui::TextEdit::load_state(ui.ctx(), edit.id) {
                let end = egui::text::CCursor::new(t.text.chars().count());
                s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
                s.store(ui.ctx(), edit.id);
            }
        }
    });
    ui.add_space(space::MD);
    parts::group(ui, "Size and position", |ui| {
        const NORMAL: (f32, (f32, f32)) = (0.08, (0.5, 0.82));
        parts::slider(ui, "Size", &percent(t.size / NORMAL.0), &mut t.size, super::stage::TITLE_SIZE.0..=super::stage::TITLE_SIZE.1);
        turn(ui, &mut t.turn);
        let spots = [((0.5, 0.14), "Top"), ((0.5, 0.5), "Middle"), (NORMAL.1, "Bottom")];
        if let Some(to) = parts::pills(ui, "title_place", &spots, Some(t.pos), 3) {
            t.pos = to;
        }
        if reset(ui, (t.size, t.pos, t.turn) == (NORMAL.0, NORMAL.1, 0.0)) {
            (t.size, t.pos, t.turn) = (NORMAL.0, NORMAL.1, 0.0);
        }
    });
    parts::group(ui, "Style", |ui| {
        if let Some(s) = parts::pills(ui, "title_style", &panels::STYLES, Some(t.style), 2) {
            // A colour nobody chose goes with the style.
            if t.color == panels::color_of(t.style) {
                t.color = panels::color_of(s);
            }
            t.style = s;
        }
        ui.add_space(space::SM);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            for (i, c) in COLORS.into_iter().enumerate() {
                if parts::swatch(ui, i, c, t.color == c) {
                    t.color = c;
                }
            }
        });
    });
    parts::group(ui, "Font", |ui| {
        let fonts: Vec<(Lettering, &str)> = Lettering::ALL.into_iter().map(|l| (l, l.name())).collect();
        if let Some(l) = parts::pills(ui, "title_font", &fonts, Some(t.lettering.unwrap_or(t.style.lettering())), 2) {
            t.lettering = Some(l);
        }
    });
    if t != before {
        // Typing and dragging are one step each; a click is its own.
        let what = if t.text != before.text { "title text" } else { "title look" };
        e.h.edit(what, |p| p.titles.iter_mut().filter(|x| x.id == id).for_each(|x| *x = t.clone()));
    }
    remove(ui, e);
}

fn of_music(ui: &mut Ui, e: &mut Editor, mut m: Music) {
    let id = m.id;
    name_row(ui, &m.name, m.secs);
    let mut changed = false;
    parts::group(ui, "Sound", |ui| {
        changed = volume(ui, &mut m.volume);
        changed |= fades(ui, m.secs, &mut m.fade_in, &mut m.fade_out);
    });
    if changed {
        e.h.edit("music", |p| p.music.iter_mut().filter(|x| x.id == id).for_each(|x| *x = m.clone()));
    }
    remove(ui, e);
}

fn remove(ui: &mut Ui, e: &mut Editor) {
    ui.add_space(space::SM);
    if ui.add(Button::secondary(tr_ui("Remove")).icon(icons::TRASH).full_width()).clicked() {
        crate::ui::second_click::once(ui.ctx());
        e.delete();
    }
}
