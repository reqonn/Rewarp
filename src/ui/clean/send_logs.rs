//! "Send logs": the log goes to the Rewarp team, only when somebody asks for
//! it. Also offered once after the app crashed.

use std::sync::mpsc::{channel, Receiver};

use egui::{Align, Align2, Id, Layout, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{icons, Button};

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
    /// What the report is known by. Read once, being in a file.
    code: std::sync::OnceLock<String>,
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
                state.banner = Some((tr_ui("Sent. Thanks for helping!").to_owned(), now));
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
        let (title, under, icon) = if dialog.crash {
            ("Rewarp closed unexpectedly", "Sorry about that. Your log can help us fix it.", icons::WARNING)
        } else {
            ("Report a problem", "Tell us what went wrong and we'll take a look.", icons::CHAT)
        };
        head(ui, icon, tr_ui(title), tr_ui(under));
        ui.add_space(space::LG);

        ui.label(RichText::new(tr_ui("What happened?")).font(text::label()).color(color::TEXT));
        ui.add_space(space::SM);
        egui::Frame::none().fill(color::INSET).rounding(Rounding::same(radius::MD)).inner_margin(10.0).show(ui, |ui| {
            let edit = egui::TextEdit::multiline(&mut dialog.note)
                .frame(false)
                .font(text::body())
                .text_color(color::TEXT)
                .hint_text(tr_ui("Optional. Like: my last clip had no sound."))
                .char_limit(rewarp::report::MOST_NOTE)
                .desired_rows(3)
                .desired_width(f32::INFINITY);
            ui.add_enabled(!busy, edit);
        });
        ui.add_space(space::MD);

        // What goes with it, and a look at it.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::SM;
            let (tick, _) = ui.allocate_exact_size(Vec2::new(16.0, 28.0), Sense::hover());
            icons::paint(ui.painter(), tick.center(), icons::CHECK, 14.0, color::TEXT_MUTED);
            let gone = "Your user name and clip names are left out.";
            ui.label(RichText::new(tr_ui(gone)).font(text::caption()).color(color::TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Button::secondary(tr_ui("View log")).small()).clicked() {
                    show_what_is_sent();
                }
            });
        });
        let code = dialog.code.get_or_init(rewarp::report::sender_code);
        let known_by = format!("{} {code}", tr_ui("Your report code:"));
        ui.horizontal(|ui| {
            ui.add_space(16.0 + space::SM);
            ui.label(RichText::new(known_by).font(text::caption()).color(color::TEXT_MUTED))
                .on_hover_text(tr_ui("A random code, so we know which report is yours if you ask about it."));
        });
        if let Some(why) = &dialog.failed {
            ui.add_space(space::SM);
            ui.label(RichText::new(tr_ui(why)).font(text::body()).color(color::DANGER));
        }
        ui.add_space(space::LG);

        let send = if busy { "Sending…" } else { "Send" };
        if ui.add(Button::accent(tr_ui(send)).full_width().enabled(!busy)).clicked() {
            let (tx, rx) = channel();
            let (note, crash) = (dialog.note.clone(), dialog.crash);
            std::thread::spawn(move || {
                let _ = tx.send(rewarp::report::send(&rewarp::report::prepare(), &note, crash));
            });
            dialog.sending = Some(rx);
            dialog.failed = None;
        }
        ui.add_space(space::SM);
        let cancel = if dialog.crash { "Not now" } else { "Cancel" };
        ui.add(Button::secondary(tr_ui(cancel)).full_width()).clicked()
    });
    // A send already on its way finishes in the background.
    if close || (dismissed && !busy) {
        state.clean.send_logs = None;
    }
}

/// An icon tile, the title and one line under it.
fn head(ui: &mut Ui, icon: &str, title: &str, under: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    let tile = Rect::from_min_size(r.min, Vec2::splat(48.0));
    let p = ui.painter();
    p.rect_filled(tile, Rounding::same(radius::LG), color::HOVER);
    icons::paint(p, tile.center(), icon, 20.0, color::TEXT);
    let x = tile.right() + space::MD;
    p.text(Pos2::new(x, r.top() + 1.0), Align2::LEFT_TOP, title, text::heading(), color::TEXT);
    p.text(Pos2::new(x, r.bottom() - 2.0), Align2::LEFT_BOTTOM, under, text::body(), color::TEXT_MUTED);
}
