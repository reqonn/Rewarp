//! The right-click menu on the picture, and pictures that are added to it.

use std::path::PathBuf;

use egui::{Context, Event, Id, Key, Pos2};
use image::RgbaImage;
use rewarp::photo::{Kind, Mark, Piece, Point};
use rewarp::ui_kit::theme::text;

use super::{layers, PhotoEditor, Tool};
use crate::ui::tr_ui;
use crate::ui::pages::widgets::{fit, forget_menu, menu_divider, menu_item, popup_menu, ItemKind};

const MENU: &str = "photo_menu";

pub(super) fn show(ctx: &Context, e: &mut PhotoEditor) {
    let Some((at, place)) = e.menu else { return };
    let mut done = false;
    let (on_mark, e_draws) = (e.sel.is_some(), e.goal.is_drawing());
    // The nearest ones do; a list of all would be endless.
    let own = e.sheet();
    let now = e.h.now();
    let mut sheets: Vec<(u32, String)> = now.sheets.iter().rev().filter(|s| s.id != own).map(|s| (s.id, layers::name(now, s.id))).collect();
    sheets.truncate(5);
    let close = popup_menu(ctx, Id::new(MENU), at, 210.0, |ui| {
        let mut item = |ui: &mut egui::Ui, words: &str, kind: ItemKind, act: &mut dyn FnMut(&mut PhotoEditor)| {
            if menu_item(ui, words, kind, None) {
                act(e);
                done = true;
            }
        };
        if on_mark {
            item(ui, "Duplicate", ItemKind::Primary, &mut PhotoEditor::duplicate);
            item(ui, "Bring to front", ItemKind::Normal, &mut |e| e.stack(true));
            item(ui, "Send to back", ItemKind::Normal, &mut |e| e.stack(false));
            menu_divider(ui);
            for (id, name) in sheets {
                let words = format!("{} {}", tr_ui("Move to"), name);
                let words = fit(ui, &words, text::body(), 176.0);
                item(ui, &words, ItemKind::Normal, &mut |e| e.move_to_sheet(Some(id)));
            }
            item(ui, "Move to a new layer", ItemKind::Normal, &mut |e| e.move_to_sheet(None));
            menu_divider(ui);
            item(ui, "Remove", ItemKind::Danger, &mut PhotoEditor::remove_selected);
            return;
        }
        item(ui, "Add image", ItemKind::Primary, &mut |e| e.choose_image(Some(place)));
        item(ui, "Paste image", ItemKind::Normal, &mut |e| e.files.paste(Some(place)));
        menu_divider(ui);
        item(ui, "Copy", ItemKind::Normal, &mut PhotoEditor::copy);
        item(ui, "Copy text from picture", ItemKind::Normal, &mut PhotoEditor::copy_words);
        if e_draws {
            return;
        }
        menu_divider(ui);
        item(ui, "Rotate", ItemKind::Normal, &mut PhotoEditor::turn);
        item(ui, "Flip", ItemKind::Normal, &mut PhotoEditor::flip);
    });
    if done || close {
        forget_menu(ctx, Id::new(MENU));
        e.menu = None;
    }
}

impl PhotoEditor {
    pub(super) fn open_menu(&mut self, ctx: &Context, at: Pos2, place: Point, near: f32) {
        self.settle();
        self.sel = self.h.now().mark_at(place, near);
        forget_menu(ctx, Id::new(MENU));
        self.menu = Some((at, place));
    }

    fn stack(&mut self, on_top: bool) {
        if let Some(id) = self.sel {
            self.settle();
            self.h.change(|p| p.put(id, on_top));
        }
    }

    /// Asks for a file. `at`: where its middle goes.
    pub(super) fn choose_image(&mut self, at: Option<Point>) {
        self.settle();
        if let Some(path) = rewarp::win_ffi::pick_picture_file_dialog() {
            self.files.read_piece(PathBuf::from(path), at);
        }
    }

    /// Pictures dropped on the window, and Ctrl+V.
    pub(super) fn take_images(&mut self, ctx: &Context) {
        for path in ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect::<Vec<_>>()) {
            self.files.read_piece(path, None);
        }
        // Windows' own Ctrl+V only comes with text. Of any other all one sees
        // is a key that goes up and never went down.
        let mut pasted = false;
        ctx.input(|i| {
            for event in &i.events {
                if let Event::Key { key: Key::V, pressed, .. } = event {
                    pasted |= !*pressed && !self.v_down;
                    self.v_down = *pressed;
                }
            }
        });
        if pasted && !ctx.wants_keyboard_input() {
            self.files.paste(None);
        }
    }

    /// Lays a picture on this one, not larger than half of it.
    pub(super) fn add_image(&mut self, picture: RgbaImage, at: Option<Point>) {
        self.settle();
        let [l, t, r, b] = self.h.now().visible();
        let piece = Piece::new(picture);
        let (w, h) = (piece.pixels.width() as f32, piece.pixels.height().max(1) as f32);
        let width = w.min((r - l) * 0.5).min((b - t) * 0.6 * w / h).max(8.0);
        self.tool = Tool::Draw(Kind::Image);
        let mark = self.new_mark(Kind::Image, vec![at.unwrap_or([(l + r) / 2.0, (t + b) / 2.0])]);
        let mark = Mark { width, piece: Some(piece), ..mark };
        self.sel = Some(mark.id);
        self.h.change(|p| p.add(mark));
    }
}
