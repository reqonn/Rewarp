//! What the keys do in the editor, and the list that shows them.

use egui::{Id, Key, Modifiers, Pos2, Rect, Ui, Vec2};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{close_button_at, modal, place};

use super::{save, Editor};
use crate::state::RewarpUiState;
use crate::ui::pages::widgets::{keycap, keycap_width};
use crate::ui::tr;

/// One click on the buttons or one press of the keys.
pub(super) const ZOOM: f64 = 1.5;

type Keys = (&'static str, &'static [&'static str]);

/// In two columns.
const LIST: [[(&str, &[Keys]); 2]; 2] = [
    [
        (
            "Timeline",
            &[
                ("Move the timeline", &["Right click+Drag"]),
                ("Zoom", &["Wheel", "+", "-"]),
                ("Scroll left and right", &["Shift+Wheel"]),
                ("Show everything", &["Shift+Z"]),
                ("Snapping on or off", &["N"]),
            ],
        ),
        (
            "Playing",
            &[
                ("Play or pause", &["Space"]),
                ("Previous or next cut", &["Up", "Down"]),
                ("Previous or next frame", &["Left", "Right"]),
                ("Skip one second", &["Shift+Left", "Shift+Right"]),
                ("Start or end", &["Home", "End"]),
            ],
        ),
    ],
    [
        (
            "Cutting",
            &[
                ("Split", &["S"]),
                ("Start here", &["Q"]),
                ("End here", &["W"]),
                ("Delete", &["Del"]),
                ("Duplicate", &["Ctrl+D"]),
                ("Select everything", &["Ctrl+A"]),
                ("Mute", &["M"]),
            ],
        ),
        ("Edit", &[("Undo", &["Ctrl+Z"]), ("Redo", &["Ctrl+Y"]), ("Save", &["Ctrl+S"])]),
    ],
];

impl Editor {
    /// Returns true when the editor should close.
    pub(super) fn keys(&mut self, ctx: &egui::Context, state: &mut RewarpUiState) -> bool {
        let asked = state.frame.close_notice || save::asks_to_close(ctx);
        if asked || ctx.wants_keyboard_input() || self.picker.is_some() || self.menu.is_some() || self.media_menu.is_some() || self.lists_keys {
            return false;
        }
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if self.cropping.is_some() {
            if hit(Modifiers::NONE, Key::Enter) {
                self.end_crop(true);
            } else if hit(Modifiers::NONE, Key::Escape) {
                self.end_crop(false);
            }
            return false;
        }
        let (none, ctrl, shift) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::SHIFT);
        let either = |k: Key| hit(none, k) || hit(ctrl, k);
        let frame = 1.0 / f64::from(self.h.now().top_fps());
        if hit(ctrl | shift, Key::Z) || hit(ctrl, Key::Y) {
            self.h.redo();
        } else if hit(ctrl, Key::Z) {
            self.h.undo();
        } else if hit(shift, Key::Z) {
            self.line.fit = true;
        } else if either(Key::Plus) || either(Key::Equals) {
            self.line.zoom_by = ZOOM;
        } else if either(Key::Minus) {
            self.line.zoom_by = 1.0 / ZOOM;
        } else if hit(none, Key::N) {
            self.prefs.snap = !self.prefs.snap;
        } else if hit(none, Key::F1) {
            self.lists_keys = true;
        } else if hit(ctrl, Key::A) {
            self.pick_everything();
        } else if hit(ctrl, Key::D) {
            self.duplicate();
        } else if hit(ctrl, Key::S) {
            save::save(ctx, self, state);
        } else if hit(ctrl, Key::B) || hit(none, Key::S) {
            self.split();
        } else if hit(none, Key::Q) {
            self.trim(true);
        } else if hit(none, Key::W) {
            self.trim(false);
        } else if hit(none, Key::M) {
            self.mute();
        } else if hit(none, Key::Delete) || hit(none, Key::Backspace) {
            self.delete();
        } else if hit(none, Key::Space) {
            self.play_pause();
        } else if hit(none, Key::ArrowUp) {
            self.to_cut(true);
        } else if hit(none, Key::ArrowDown) {
            self.to_cut(false);
        } else if hit(shift, Key::ArrowLeft) {
            self.step(-1.0);
        } else if hit(shift, Key::ArrowRight) {
            self.step(1.0);
        } else if hit(none, Key::ArrowLeft) || hit(none, Key::Comma) {
            self.step(-frame);
        } else if hit(none, Key::ArrowRight) || hit(none, Key::Period) {
            self.step(frame);
        } else if hit(none, Key::Home) {
            self.go_to(0.0);
        } else if hit(none, Key::End) {
            self.go_to(self.h.now().total());
        } else if hit(none, Key::Escape) && self.sel.take().is_none() && self.panel.take().is_none() {
            return true;
        }
        false
    }

    /// Moves the playhead, also into view.
    fn go_to(&mut self, t: f64) {
        self.preview.seek(t);
        self.line.show_head = true;
    }

    pub(super) fn step(&mut self, secs: f64) {
        self.preview.pause();
        self.go_to(self.preview.pos() + secs);
    }

    /// To where the previous or the next part begins or ends, on any track.
    pub(super) fn to_cut(&mut self, back: bool) {
        self.preview.pause();
        let (p, now) = (self.h.now(), self.preview.pos());
        let layers = p.layers.iter().flat_map(|l| [l.at, l.at + l.part.len()]);
        let cuts = p.starts().chain([0.0, p.total()]).chain(layers);
        // Where it stands already does not count.
        let near = 0.5 / f64::from(p.top_fps());
        let next = if back { cuts.filter(|t| *t < now - near).reduce(f64::max) } else { cuts.filter(|t| *t > now + near).reduce(f64::min) };
        if let Some(t) = next {
            self.go_to(t);
        }
    }
}

/// The list of all keys, while it is open.
pub(super) fn list(ctx: &egui::Context, e: &mut Editor) {
    const W: f32 = 720.0;
    if !e.lists_keys {
        return;
    }
    let (closed, dismissed) = modal(ctx, Id::new("editor_keys"), W, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let top = place::strip(ui, 28.0);
        ui.painter().text(top.left_center(), egui::Align2::LEFT_CENTER, tr("Shortcuts"), text::heading(), color::TEXT);
        let closed = close_button_at(ui, Pos2::new(top.right() - 14.0, top.center().y), 28.0).clicked();
        ui.add_space(space::MD);
        let most = LIST.iter().map(|column| column.iter().map(|(_, rows)| GROUP_H + rows.len() as f32 * ROW_H).sum::<f32>()).fold(0.0, f32::max);
        let all = place::strip(ui, most);
        let w = (all.width() - space::XL * 2.0) / 2.0;
        for (n, column) in LIST.iter().enumerate() {
            let left = all.left() + n as f32 * (w + space::XL * 2.0);
            draw(ui, Rect::from_min_size(Pos2::new(left, all.top()), Vec2::new(w, all.height())), column);
        }
        closed
    });
    if closed || dismissed || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
        e.lists_keys = false;
    }
}

const ROW_H: f32 = 34.0;
const GROUP_H: f32 = 42.0;

fn draw(ui: &Ui, r: Rect, groups: &[(&str, &[Keys])]) {
    use egui::Align2;
    let mut y = r.top();
    for (name, rows) in groups {
        ui.painter().text(Pos2::new(r.left(), y + GROUP_H - 10.0), Align2::LEFT_BOTTOM, tr(name), text::title(), color::TEXT);
        y += GROUP_H;
        for (what, keys) in *rows {
            let mid = y + ROW_H / 2.0;
            ui.painter().text(Pos2::new(r.left(), mid), Align2::LEFT_CENTER, tr(what), text::body(), color::text_muted());
            let mut x = r.right();
            for key in keys.iter().rev() {
                x -= keycap_width(ui, key);
                keycap(ui, Pos2::new(x, mid), key);
                x -= space::SM;
            }
            y += ROW_H;
        }
    }
}
