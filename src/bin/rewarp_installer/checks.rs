//! The line that says whether this PC can run Rewarp. The check runs on its
//! own thread while the window is up; installing never waits for it.

use std::sync::mpsc::{self, Receiver};

use egui::{Align, Color32, Context, Layout, RichText, Ui, Vec2};
use rewarp::compat::{self, Check, Level, Report};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::icons;

#[derive(Default)]
pub(super) enum PcCheck {
    /// Not asked for (updates by Rewarp itself, removing).
    #[default]
    Off,
    Running(Receiver<Report>),
    Done(Report),
}

impl PcCheck {
    pub(super) fn start(ctx: &Context, clips: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let clips = clips.unwrap_or_else(|| rewarp::config::AppConfig::default().library.folder);
            let mut report = compat::check_this_pc(std::path::Path::new(&clips));
            // For screenshots: `REWARP_DEV_PC=note` or `problem`.
            if let Some(kind) = rewarp::scripted::var("REWARP_DEV_PC") {
                report.checks.insert(0, Check::made_up(kind == "problem"));
            }
            let _ = tx.send(report);
            ctx.request_repaint();
        });
        Self::Running(rx)
    }

    /// Something stops Rewarp from working here.
    pub(super) fn blocks(&self) -> bool {
        matches!(self, Self::Done(r) if r.worst() == Level::Problem)
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if let Self::Running(rx) = self {
            if let Ok(report) = rx.try_recv() {
                *self = Self::Done(report);
            }
        }
        match self {
            Self::Off => {}
            Self::Running(_) => {
                line(ui, |ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(color::TEXT_MUTED));
                    ui.label(RichText::new("Checking your PC").font(text::body()).color(color::TEXT_MUTED));
                });
            }
            Self::Done(report) => result(ui, report),
        }
    }
}

/// One line, or two when the words need it, starting at the edge of the
/// rows above.
fn line(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> egui::Response {
    let width = ui.available_width() - 2.0 * space::MD;
    ui.horizontal(|ui| {
        ui.add_space(space::MD);
        ui.allocate_ui_with_layout(Vec2::new(width, 0.0), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            add(ui);
        })
        .response
    })
    .inner
}

fn result(ui: &mut Ui, report: &Report) {
    let worst = report.worst();
    let shown = report.first(worst);
    let everything = report
        .checks
        .iter()
        .map(|c| c.item.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let ink = |level: Level| -> Color32 {
        match level {
            Level::Problem => color::DANGER,
            _ => color::TEXT_MUTED,
        }
    };
    let words = match (worst, shown) {
        (Level::Fine, _) | (_, None) => "Your PC is ready for Rewarp".to_owned(),
        (_, Some(c)) => c.text.clone(),
    };
    line(ui, |ui| {
        if worst == Level::Fine {
            ui.label(icons::text(icons::CHECK, 14.0, color::ACCENT_DEFAULT));
        }
        ui.label(RichText::new(words).font(text::body()).color(ink(worst)))
            .on_hover_text(RichText::new(&everything).font(text::caption()));
        if let Some(c) = shown.filter(|c| c.fix.is_some()) {
            let label = c.fix.map_or("", |f| f.0);
            if rewarp::ui_kit::button::link(ui, label, text::body()).clicked() {
                compat::open_fix(c);
            }
        }
    });
}
