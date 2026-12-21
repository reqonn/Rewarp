//! "Send logs": the log goes to the Rewarp team, only when somebody asks for
//! it. Also offered once after the app crashed.

use std::sync::mpsc::{channel, Receiver};

use egui::{Id, RichText, Rounding};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::Button;

use crate::state::RewarpUiState;
use crate::ui::tr_ui;

/// The dialog as long as it is open.
#[derive(Default)]
pub struct SendLogs {
    /// Opened because the app crashed last time.
    crash: bool,
    note: String,
    sending: Option<Receiver<Result<(), String>>>,
    failed: Option<String>,
}

impl SendLogs {
    pub fn asked() -> Self {
        Self::default()
    }

    /// After a crash, once.
    pub fn after_crash() -> Option<Self> {
        rewarp::log::take_crash_mark().then(|| Self { crash: true, ..Self::default() })
    }
}

/// Opens the log as it would be sent, in Notepad.
fn show_what_is_sent() {
    std::thread::spawn(|| {
        let file = std::env::temp_dir().join("rewarp-log-to-send.txt");
        if std::fs::write(&file, rewarp::report::prepare().log).is_ok() {
            let _ = std::process::Command::new(rewarp::win_ffi::system_exe("notepad.exe")).arg(&file).spawn();
        }
    });
}

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let Some(dialog) = &mut state.clean.send_logs else { return };
    if let Some(rx) = &dialog.sending {
        match rx.try_recv() {
            Ok(Ok(())) => {
                state.clean.send_logs = None;
                state.status_banner = Some((tr_ui("Sent. Thanks for helping!").to_owned(), now));
                return;
            }
            Ok(Err(why)) => {
                dialog.failed = Some(why);
                dialog.sending = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => dialog.sending = None,
        }
    }
    let busy = dialog.sending.is_some();
    let (close, dismissed) = rewarp::ui_kit::modal(ctx, Id::new("send_logs"), 440.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let title = if dialog.crash { "Rewarp closed unexpectedly" } else { "Send logs" };
        ui.label(RichText::new(tr_ui(title)).font(text::heading()).color(color::TEXT));
        ui.add_space(space::SM);
        let about = "Send the log to the Rewarp team so it can be fixed. Your Windows user name and clip names are left out.";
        ui.label(RichText::new(tr_ui(about)).font(text::body()).color(color::TEXT_MUTED));
        ui.add_space(space::LG);

        egui::Frame::none().fill(color::INSET).rounding(Rounding::same(radius::MD)).inner_margin(10.0).show(ui, |ui| {
            let edit = egui::TextEdit::multiline(&mut dialog.note)
                .frame(false)
                .font(text::body())
                .text_color(color::TEXT)
                .hint_text(tr_ui("What happened? (optional)"))
                .char_limit(rewarp::report::MOST_NOTE)
                .desired_rows(3)
                .desired_width(f32::INFINITY);
            ui.add_enabled(!busy, edit);
        });
        ui.add_space(space::SM);
        if rewarp::ui_kit::button::link(ui, tr_ui("See what's sent"), text::caption()).clicked() {
            show_what_is_sent();
        }
        if let Some(why) = &dialog.failed {
            ui.add_space(space::SM);
            ui.label(RichText::new(tr_ui(why)).font(text::body()).color(color::DANGER));
        }
        ui.add_space(space::LG);

        let mut close = false;
        ui.columns(2, |half| {
            let send = if busy { "Sending…" } else { "Send" };
            if half[0].add(Button::accent(tr_ui(send)).full_width().enabled(!busy)).clicked() {
                let (tx, rx) = channel();
                let (note, crash) = (dialog.note.clone(), dialog.crash);
                std::thread::spawn(move || {
                    let _ = tx.send(rewarp::report::send(&rewarp::report::prepare(), &note, crash));
                });
                dialog.sending = Some(rx);
                dialog.failed = None;
            }
            let cancel = if dialog.crash { "Not now" } else { "Cancel" };
            close = half[1].add(Button::ghost(tr_ui(cancel)).full_width()).clicked();
        });
        close
    });
    // A send already on its way finishes in the background.
    if close || (dismissed && !busy) {
        state.clean.send_logs = None;
    }
}
