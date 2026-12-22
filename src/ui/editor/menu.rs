//! What a right click offers, on the timeline and on the picture.

use egui::{Context, Id, Pos2};

use super::Editor;
use crate::ui::clean::widgets::{forget_menu, menu_divider, menu_item, popup_menu, ItemKind};
use crate::ui::tr_ui;

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Split,
    Duplicate,
    Mute,
    Detach,
    RemoveSound,
    Turn,
    ResetPicture,
    EditText,
    EditPicture,
    Delete,
}

const MENU: &str = "editor_menu";

impl Editor {
    pub(super) fn open_menu(&mut self, ctx: &Context, id: u64, at: Pos2) {
        forget_menu(ctx, Id::new(MENU));
        self.preview.pause();
        self.menu = Some((id, at));
    }
}

pub(super) fn render(ctx: &Context, e: &mut Editor) {
    let Some((id, at)) = e.menu else { return };
    let p = e.h.now();
    let part = p.any(id).cloned();
    let still = part.as_ref().is_some_and(|q| p.media[q.media].still);
    let edit = if part.as_ref().is_some_and(|q| super::pictures::is_drawing(&p.media[q.media])) { "Edit drawing" } else { "Edit picture" };
    let title = p.titles.iter().any(|t| t.id == id);
    let volume = part.as_ref().map(|p| p.volume).or_else(|| p.music.iter().find(|m| m.id == id).map(|m| m.volume));
    if part.is_none() && !title && volume.is_none() {
        e.menu = None;
        return;
    }
    let sound = e.sound().filter(|_| part.is_some());
    // Rows in groups with a line between them.
    type Entry<'a> = (Act, &'a str, &'a str, bool);
    let mut groups: Vec<Vec<Entry>> = Vec::new();
    if let (Some(i), Some(part)) = (sound, &part) {
        let on = part.sound(i).unwrap_or(0.0) > 0.0;
        groups.push(vec![(Act::Mute, tr_ui(if on { "Mute" } else { "Unmute" }), "M", true), (Act::Detach, tr_ui("Detach sound"), "", true), (Act::RemoveSound, tr_ui("Remove sound"), "", true)]);
    } else {
        let mut first = Vec::new();
        if title {
            first.push((Act::EditText, tr_ui("Edit text"), "", true));
        } else {
            first.push((Act::Split, tr_ui("Split"), "S", e.can_split()));
        }
        first.push((Act::Duplicate, tr_ui("Duplicate"), "Ctrl+D", true));
        groups.push(first);
        if let Some(v) = volume.filter(|_| !still && part.as_ref().is_none_or(|q| e.has_sound(q))) {
            let mut g = vec![(Act::Mute, tr_ui(if v > 0.0 { "Mute" } else { "Unmute" }), "M", true)];
            if part.is_some() {
                g.push((Act::Detach, tr_ui("Detach sound"), "", true));
            }
            groups.push(g);
        }
        if let Some(p) = &part {
            if still {
                groups.push(vec![(Act::EditPicture, tr_ui(edit), "", true)]);
            }
            groups.push(vec![
                (Act::Turn, tr_ui("Rotate"), "90°", true),
                (Act::ResetPicture, tr_ui("Reset position and size"), "", p.picture_moved()),
            ]);
        }
    }
    let mut act = None;
    // Opens upwards when there is no room below.
    let count: usize = groups.iter().map(Vec::len).sum();
    let h = (count + 1) as f32 * 36.0 + groups.len() as f32 * 11.0 + 12.0;
    let at = Pos2::new(at.x, at.y.min(ctx.screen_rect().bottom() - h - 8.0));
    let close = popup_menu(ctx, Id::new(MENU), at, 244.0, |ui| {
        for group in groups {
            for (a, label, key, on) in group {
                let kind = if on { ItemKind::Normal } else { ItemKind::Disabled };
                if menu_item(ui, label, kind, (!key.is_empty()).then_some(key)) && on {
                    act = Some(a);
                }
            }
            menu_divider(ui);
        }
        if menu_item(ui, tr_ui("Delete"), ItemKind::Danger, Some("Del")) {
            act = Some(Act::Delete);
        }
    });
    if close || act.is_some() {
        forget_menu(ctx, Id::new(MENU));
        e.menu = None;
    }
    let Some(act) = act else { return };
    e.sel = Some(id);
    match act {
        Act::Split => e.split(),
        Act::Duplicate => e.duplicate(),
        Act::Delete => e.delete(),
        Act::Mute => e.mute(),
        Act::Detach => e.detach(id, sound),
        Act::RemoveSound => {
            if let Some(i) = sound {
                e.remove_sound(id, i);
            }
        }
        Act::EditText => e.typing = Some(id),
        Act::EditPicture => {
            if let Some(q) = part {
                e.edit_still(&q);
            }
        }
        Act::Turn => e.turn_picture(id),
        Act::ResetPicture => {
            e.h.edit("picture", |p| {
                if let Some(p) = p.any_mut(id) {
                    p.reset_picture();
                }
            });
            e.h.settle();
        }
    }
}
