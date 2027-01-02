//! How a guide looks: the provider, what to do there in a few steps, and below
//! each step a field for what comes out of it.

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Align2, Color32, CursorIcon, Key, Label, Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Ui, UiBuilder, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

use super::providers::{Does, Field, Provider, Step};
use super::Form;
use crate::ui::pages::settings::settings_field;
use crate::ui::pages::widgets;
use crate::ui::tr_ui;

/// What the guide lies on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    /// A page of the settings.
    Page,
    Window,
}

impl Ground {
    fn tile(self) -> Color32 {
        if self == Self::Page { color::surface() } else { color::hover() }
    }

    fn tile_hovered(self) -> Color32 {
        if self == Self::Page { color::hover() } else { color::grey_button() }
    }

    fn number(self) -> Color32 {
        if self == Self::Page { color::hover() } else { color::grey_button() }
    }

    fn line(self) -> Color32 {
        if self == Self::Page { color::line_soft() } else { color::grey_button() }
    }

    /// Above and below a step. Less in a window, for low screens.
    pub fn pad(self) -> f32 {
        if self == Self::Page { space::LG } else { space::MD }
    }
}

/// Narrower than this, things go below each other.
const WIDE: f32 = 540.0;
const TILE_H: f32 = 56.0;
const NUMBER: f32 = 24.0;
/// Where the words begin, beside the number.
const INDENT: f32 = NUMBER + space::MD;
/// Between the title and what to do.
const BETWEEN: f32 = 2.0;
/// Both together, when that is one line.
const WORDS_H: f32 = NUMBER + BETWEEN + 17.0;

/// One tile for each provider.
pub fn tiles(ui: &mut Ui, on: Ground, form: &mut Form) {
    let wide = ui.available_width();
    let each_row = if wide < WIDE { 2 } else { Provider::ALL.len() };
    let w = (wide - space::SM * (each_row as f32 - 1.0)) / each_row as f32;
    let start = ui.cursor().min;
    for (n, provider) in Provider::ALL.into_iter().enumerate() {
        let at = Vec2::new((n % each_row) as f32 * (w + space::SM), (n / each_row) as f32 * (TILE_H + space::SM));
        let clicked = tile(ui, on, Rect::from_min_size(start + at, Vec2::new(w, TILE_H)), provider, form.provider == provider);
        if clicked && form.asked.is_none() {
            (form.provider, form.problem) = (provider, None);
        }
    }
    let rows = Provider::ALL.len().div_ceil(each_row) as f32;
    ui.allocate_exact_size(Vec2::new(wide, rows * (TILE_H + space::SM) - space::SM), Sense::hover());
}

fn tile(ui: &mut Ui, on: Ground, r: Rect, provider: Provider, chosen: bool) -> bool {
    let resp = ui.interact(r, ui.id().with(("cloud", provider.name())), Sense::click());
    let (p, round) = (ui.painter(), Rounding::same(radius::MD));
    p.rect_filled(r, round, if resp.hovered() && !chosen { on.tile_hovered() } else { on.tile() });
    if chosen {
        p.rect_filled(r, round, color::accent_soft());
    }
    let room = r.width() - space::MD * 2.0;
    let line = |words: &str, y: f32, font: egui::FontId, ink| {
        let words = widgets::fit(ui, tr_ui(words), font.clone(), room);
        p.text(Pos2::new(r.left() + space::MD, r.center().y + y), Align2::LEFT_CENTER, words, font, ink);
    };
    line(provider.name(), -9.0, text::label(), if chosen { color::accent() } else { color::TEXT });
    line(provider.detail(), 10.0, text::caption(), color::TEXT_MUTED);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// What the user wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    Nothing,
    /// The button of a step.
    Step(Does),
    /// The main one at the bottom, or Enter in a field.
    Go,
    Cancel,
}

/// The steps, and a line below each.
pub fn steps(ui: &mut Ui, on: Ground, form: &mut Form) -> Pressed {
    let mut pressed = Pressed::Nothing;
    let steps = form.steps();
    for (n, step) in steps.iter().enumerate() {
        // One with nothing to fill in is done when the next one is.
        let asks = [step].into_iter().chain(&steps[n + 1..]).find(|step| !step.fields.is_empty());
        let done = form.shows_ticks() && asks.is_some_and(|step| step.fields.iter().all(|field| form.has(*field)));
        ui.add_space(on.pad());
        let here = one_step(ui, on, form, n + 1, step, done);
        pressed = if here == Pressed::Nothing { pressed } else { here };
        ui.add_space(on.pad());
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0_f32, on.line()));
    }
    pressed
}

/// What to do, on the right the page to do it on, and below it what to type in.
fn one_step(ui: &mut Ui, on: Ground, form: &mut Form, number: usize, step: &Step, done: bool) -> Pressed {
    let (start, wide) = (ui.cursor().min, ui.available_width());
    let beside = wide >= WIDE;
    let mut pressed = false;
    let mut words_w = wide - INDENT;
    if let Some(button) = step.button.filter(|_| beside) {
        let line = Rect::from_min_size(start, Vec2::new(wide, WORDS_H));
        let mut place = ui.new_child(UiBuilder::new().id_salt((number, "button")).max_rect(line).layout(Layout::right_to_left(Align::Center)));
        pressed = place.add(Button::secondary(tr_ui(button.0))).clicked();
        words_w -= place.min_rect().width() + space::XXL;
    }
    words(ui, on, words_w, number, step, done);
    if let Some(button) = step.button.filter(|_| !beside) {
        ui.add_space(space::SM);
        ui.horizontal(|ui| {
            ui.add_space(INDENT);
            pressed = ui.add(Button::secondary(tr_ui(button.0))).clicked();
        });
    }
    let mut enter = false;
    if !step.fields.is_empty() {
        ui.add_space(space::MD);
        enter = fields(ui, form, step.fields, if beside { step.fields.len() } else { 1 });
    }
    match step.button {
        Some((_, does)) if pressed => Pressed::Step(does),
        _ if enter => Pressed::Go,
        _ => Pressed::Nothing,
    }
}

/// Its number, or a tick once it is done, and what to do.
fn words(ui: &mut Ui, on: Ground, width: f32, number: usize, step: &Step, done: bool) {
    let what = ui.fonts(|fonts| fonts.layout_job(marked(tr_ui(step.text), width)));
    let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), NUMBER + BETWEEN + what.size().y), Sense::hover());
    let p = ui.painter();
    let middle = all.min + Vec2::splat(NUMBER / 2.0);
    if done {
        p.circle_filled(middle, NUMBER / 2.0, color::accent());
        icons::paint(p, middle, icons::CHECK, 13.0, color::on_accent());
    } else {
        p.circle_filled(middle, NUMBER / 2.0, on.number());
        p.text(middle, Align2::CENTER_CENTER, number, text::label(), color::TEXT);
    }
    let left = all.left() + INDENT;
    p.text(Pos2::new(left, middle.y), Align2::LEFT_CENTER, widgets::fit(ui, tr_ui(step.title), text::title(), width), text::title(), color::TEXT);
    p.galley(Pos2::new(left, all.top() + NUMBER + BETWEEN), what, color::TEXT_MUTED);
}

/// What is between stars is the name of a button, and lighter.
fn marked(words: &str, width: f32) -> LayoutJob {
    let mut job = LayoutJob { wrap: TextWrapping { max_width: width, ..Default::default() }, ..Default::default() };
    for (n, part) in words.split('*').enumerate() {
        let (font_id, color) = if n % 2 == 1 { (text::label(), color::TEXT) } else { (text::body(), color::TEXT_MUTED) };
        job.append(part, 0.0, TextFormat { font_id, color, ..Default::default() });
    }
    job
}

/// So many beside each other. True when Enter was pressed in one of them.
fn fields(ui: &mut Ui, form: &mut Form, fields: &[Field], each_row: usize) -> bool {
    let busy = form.asked.is_some();
    let w = (ui.available_width() - INDENT - space::SM * (each_row as f32 - 1.0)) / each_row as f32;
    let mut enter = false;
    for (n, row) in fields.chunks(each_row).enumerate() {
        ui.add_space(if n > 0 { space::SM } else { 0.0 });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            ui.add_space(INDENT);
            for field in row {
                let hint = form.provider.hint(*field);
                let answer = ui.push_id(*field as u8, |ui| ui.add_enabled_ui(!busy, |ui| settings_field(ui, form.value(*field), hint, w, *field == Field::Secret)).inner).inner;
                enter |= answer.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if answer.changed() {
                    form.problem = None;
                }
            }
        });
    }
    enter
}

/// What went wrong on the left, the buttons on the right.
pub fn foot(ui: &mut Ui, on: Ground, form: &Form) -> Pressed {
    let busy = form.asked.is_some();
    let mut pressed = Pressed::Nothing;
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(space::SM, 0.0);
        let go = Button::accent(tr_ui(form.guide.go(busy)));
        if ui.add(go.enabled(!busy && form.is_enough())).clicked() {
            pressed = Pressed::Go;
        }
        if on == Ground::Window && ui.add(Button::secondary(tr_ui("Cancel"))).clicked() {
            pressed = Pressed::Cancel;
        }
        if let Some(why) = &form.problem {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(tr_ui(why.words())).font(text::body()).color(color::DANGER)).wrap());
            });
        }
    });
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_buttons_are_lighter() {
        let job = marked("Press *Create bucket* and wait.", 200.0);
        assert_eq!(job.text, "Press Create bucket and wait.");
        let bright: Vec<&str> = job.sections.iter().filter(|part| part.format.color == color::TEXT).map(|part| &job.text[part.byte_range.clone()]).collect();
        assert_eq!(bright, ["Create bucket"]);
    }
}
