//! The row that says whether this PC can run Rewarp. The check runs on its
//! own thread while the window is up; installing never waits for it.

use std::sync::mpsc::{self, Receiver};

use egui::{Align, Context, Layout, RichText, Ui};
use rewarp::compat::{self, Level, Report};
use rewarp::ui_kit::theme::{color, space, text};
use rewarp::ui_kit::{icons, Button};

use super::{row, two_lines};

#[derive(Default)]
pub(super) enum PcCheck {
    /// Not asked for (updates and removing).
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
            let clips = clips.unwrap_or_else(|| rewarp::config::AppConfig::default().clips_folder);
            let mut report = compat::check_this_pc(std::path::Path::new(&clips));
            // For screenshots: `REWARP_DEV_PC=note` or `problem`.
            if let Some(kind) = rewarp::scripted::var("REWARP_DEV_PC") {
                report.checks.insert(0, compat::Check::made_up(kind == "problem"));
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
            Self::Running(_) => row(ui, |ui| {
                ui.add(egui::Spinner::new().size(16.0).color(color::TEXT_MUTED));
                ui.add_space(space::SM);
                two_lines(ui, "Checking this PC", "Windows, graphics card and video encoder");
            }),
            Self::Done(report) => result(ui, report),
        }
    }
}

fn result(ui: &mut Ui, report: &Report) {
    let worst = report.worst();
    let (icon, tint) = match worst {
        Level::Fine => (icons::CHECK, color::ACCENT_DEFAULT),
        Level::Note => (icons::INFO, color::WARNING),
        Level::Problem => (icons::WARNING, color::DANGER),
    };
    let heading = match worst {
        Level::Fine => "This PC can run Rewarp",
        Level::Note => "Rewarp runs here, with a note",
        Level::Problem => "Rewarp will not work yet",
    };
    let first = report.first(worst);
    let line = match first {
        Some(c) if worst != Level::Fine => c.short.clone(),
        _ => [Some(report.windows.clone()), report.graphics.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
    };
    let details = report
        .checks
        .iter()
        .map(|c| match c.level {
            Level::Fine => c.text.clone(),
            Level::Note => format!("Note: {}", c.text),
            Level::Problem => format!("Problem: {}", c.text),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let fix = first.filter(|c| c.fix.is_some() && worst != Level::Fine);
    row(ui, |ui| {
        ui.label(icons::text(icon, 18.0, tint));
        ui.add_space(space::XS);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(c) = fix {
                if ui.add(Button::secondary("Fix").small()).clicked() {
                    compat::open_fix(c);
                }
                ui.add_space(space::SM);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                two_lines(ui, heading, &line).on_hover_text(RichText::new(details).font(text::caption()));
            });
        });
    });
}
