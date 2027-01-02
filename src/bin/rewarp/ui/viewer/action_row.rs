//! The buttons at the bottom of the window view.

use super::*;
use egui::UiBuilder;
use rewarp::ui_kit::place;
use rewarp::ui_kit::{icons, Button};

pub(super) use super::save::save_edits;

const GAP: f32 = 8.0;

/// How much the buttons say.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Step {
    Words,
    /// Compress and Delete are only their icons.
    ShortEnds,
    /// Copy, Edit and Reset too.
    Icons,
}

/// Widths of the buttons with their words, and of one that is only an icon.
#[derive(Debug, Clone, Copy)]
pub(super) struct Widths {
    pub copy: f32,
    pub edit: f32,
    pub compress: f32,
    pub reset: f32,
    pub replace: f32,
    pub save: f32,
    pub delete: f32,
    pub icon: f32,
}

impl Widths {
    /// Counts every button, shown or not, so none changes when edits appear.
    pub(super) fn step(&self, room: f32) -> Step {
        let gaps = 6.0 * GAP + 16.0;
        let always = self.replace + self.save + gaps;
        let middle = self.copy + self.edit + self.reset;
        if always + middle + self.compress + self.delete <= room {
            Step::Words
        } else if always + middle + 2.0 * self.icon <= room {
            Step::ShortEnds
        } else {
            Step::Icons
        }
    }

    /// Measured once per scale, then remembered.
    fn measured(ui: &mut Ui) -> Self {
        let ppp = ui.ctx().pixels_per_point().to_bits();
        let slot = Id::new(("viewer_row_widths", ppp));
        if let Some(kept) = ui.data(|d| d.get_temp::<Self>(slot)) {
            return kept;
        }
        let mut width = |button: Button| {
            let place = Rect::from_min_size(Pos2::ZERO, Vec2::new(2000.0, layout::ROW_H));
            let hidden = UiBuilder::new().max_rect(place).sizing_pass().invisible();
            ui.new_child(hidden).add(button).rect.width()
        };
        let widths = Self {
            copy: width(Button::secondary(tr("Copy")).icon(icons::COPY)),
            edit: width(Button::secondary(tr("Edit")).icon(icons::TRIM)),
            compress: width(Button::secondary(&format!("{} 100%", tr("Compressing"))).icon(icons::COPY)),
            reset: width(Button::ghost(tr("Reset"))),
            replace: width(Button::secondary(tr("Replace original"))),
            save: width(Button::accent(tr("Save as new clip"))),
            delete: width(Button::danger(tr("Delete")).icon(icons::TRASH)),
            icon: width(Button::secondary("").icon(icons::TRASH)),
        };
        ui.data_mut(|d| d.insert_temp(slot, widths));
        widths
    }
}

pub(super) fn render(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    l: &ModalLayout,
    row: Rect,
) -> Option<Action> {
    let mut side = |name: &str, layout: Layout| {
        let mut child = ui.new_child(UiBuilder::new().id_salt(name).max_rect(row).layout(layout));
        child.spacing_mut().item_spacing.x = GAP;
        child
    };
    let mut left = side("row_left", Layout::left_to_right(Align::Center));
    let mut right = side("row_right", place::from_right());
    let chosen = if f.trashed {
        trash_buttons(&mut left, &mut right, state, f)
    } else {
        let step = Widths::measured(ui).step(row.width());
        // Of one that cannot be opened there is nothing to copy or to edit.
        let chosen = if f.is_broken { None } else { clip_buttons(&mut left, state, f, l, step) };
        chosen.or(edit_buttons(&mut right, state, f, l, step))
    };
    crate::ui::toast::keep_between(f.ctx, l.places.dock, l.places.row, &left, &right);
    chosen
}

fn trash_buttons(left: &mut Ui, right: &mut Ui, state: &mut RewarpUiState, f: &ViewerFrame) -> Option<Action> {
    if right.add(Button::danger(tr("Delete forever")).icon(icons::TRASH)).clicked() {
        state.pages.forever = Some(crate::ui::pages::trash::Forever::Clip(f.clip.id));
    }
    let restore = left.add(Button::accent(tr("Restore")).icon(icons::RESTORE));
    restore.clicked().then_some(Action::Restore)
}

fn clip_buttons(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    l: &ModalLayout,
    step: Step,
) -> Option<Action> {
    let word = |s| if step == Step::Icons { "" } else { tr(s) };
    let copy = Button::secondary(word("Copy")).icon(icons::COPY).enabled(!state.is_copying());
    let about_copy = if f.has_edits { "Copy the video with your changes" } else { "Copy the video, ready to paste" };
    if ui.add(copy).on_hover_text(tr(about_copy)).clicked() {
        save::copy(state, f, l);
    }
    let edit = ui.add(Button::secondary(word("Edit")).icon(icons::TRIM));
    let edit = edit.on_hover_text(tr("Cut, add text and music"));
    compress::button(ui, state, f, step > Step::Words);
    edit.clicked().then_some(Action::Edit)
}

/// Delete, and with edits what to do with them. From right to left.
fn edit_buttons(
    ui: &mut Ui,
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    l: &ModalLayout,
    step: Step,
) -> Option<Action> {
    let word = if step > Step::Words { "" } else { tr("Delete") };
    let delete = ui.add(Button::danger(word).icon(icons::TRASH)).on_hover_ui(|ui| {
        ui.label(format!("{} (Del)", tr("Delete")));
    });
    let mut chosen = delete.clicked().then_some(Action::Delete);

    let fade = Id::new(("viewer_edit_buttons", f.clip.id));
    let shown = f.ctx.animate_bool_with_time(fade, f.has_edits, 0.14);
    if shown <= 0.0 {
        return chosen;
    }
    ui.multiply_opacity(shown);
    ui.add_space(16.0);
    // Barely visible buttons must not take a click meant for something else.
    let live = f.has_edits && shown >= 0.5;
    if ui.add(Button::accent(tr("Save as new clip"))).clicked() && live {
        chosen = Some(Action::Save { overwrite: false });
    }
    if ui.add(Button::secondary(tr("Replace original"))).clicked() && live {
        state.viewer.trim.ask_replace = Some(f.clip.id);
    }
    let reset = match step {
        Step::Icons => Button::ghost("").icon(icons::RESTORE),
        _ => Button::ghost(tr("Reset")),
    };
    if ui.add(reset).on_hover_text(tr("Undo all changes")).clicked() && f.has_edits {
        save::reset(state, f, l);
    }
    chosen
}
