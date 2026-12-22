//! The clip's name, edited where it stands.

use rewarp::ipc::ClipChange;
use super::*;
use crate::ui::clean::widgets;
use rewarp::library::is_auto_title;
use rewarp::ui_kit::theme::text;

pub(super) fn render(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, line: Rect) {
    if state.rename_editing && !f.trashed {
        edit(ui, state, f, line);
        return;
    }
    let made_up = is_auto_title(&f.clip.title, &f.clip.game);
    let (name, tint) = if made_up {
        (tr_ui("Untitled").to_owned(), color::TEXT_MUTED)
    } else {
        (friendly_clip_title(&f.clip.title, &f.clip.game), color::TEXT)
    };
    let shown = fit_text_width(ui.painter(), &name, text::title(), line.width());
    let galley = ui.painter().layout_no_wrap(shown, text::title(), tint);
    let words = egui::Align2::LEFT_CENTER.align_size_within_rect(galley.size(), line);
    ui.painter().galley(words.min, galley, tint);
    if f.trashed {
        return;
    }
    let resp = ui.interact(words, Id::new(("viewer_title", f.clip.id)), Sense::click());
    if resp.hovered() {
        f.ctx.set_cursor_icon(CursorIcon::Text);
    }
    if resp.clicked() {
        state.rename_buf = if made_up { String::new() } else { name };
        state.rename_editing = true;
        state.editor_rename_just_opened = true;
        f.ctx.request_repaint();
    }
}

fn edit(ui: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame, line: Rect) {
    let first = std::mem::take(&mut state.editor_rename_just_opened);
    let id = Id::new(("viewer_title_field", f.clip.id));
    let field = widgets::name_field(ui, id, &mut state.rename_buf, line, first);
    let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    if esc {
        state.rename_editing = false;
    } else if enter || (!first && (field.lost_focus() || field.clicked_elsewhere())) {
        state.rename_editing = false;
        if let Some(title) = new_title(f.clip, &state.rename_buf) {
            state.dispatch_ipc(Request::Clip { id: f.clip.id, change: ClipChange::Title(title) }, f.now_secs);
        }
    }
}

/// The typed name, if it is one and not the present one.
pub(super) fn new_title(clip: &ClipRecord, typed: &str) -> Option<String> {
    let typed = typed.trim();
    let same = typed == clip.title || typed == friendly_clip_title(&clip.title, &clip.game);
    (!typed.is_empty() && !same).then(|| typed.to_owned())
}
