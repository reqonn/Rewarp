//! Rewarp Setup: one small window that installs or updates Rewarp. The work is
//! done in `install.rs`. `--uninstall` shows the one that removes it.
//! With `--quiet` either happens without a window. With `--dir`, which is how
//! Rewarp updates itself, it starts at once and closes by itself. `--portable`
//! keeps the settings in the app folder and makes no shortcuts.

#![windows_subsystem = "windows"]

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align, Context, CursorIcon, Id, Layout, Margin, Pos2, Rect, RichText, Rounding, Sense, Ui, Vec2,
    ViewportCommand,
};
use rewarp::scripted::{self, Script};
use rewarp::ui_kit::theme::{color, radius, space, text};
use rewarp::ui_kit::{close_button_at, icons, Button, Toggle};
use rewarp::win_ffi::{apply_win11_rounded_corners_to_active_window, pick_install_folder_dialog};

mod checks;
mod install;

use install::Target;

const SIZE: Vec2 = Vec2::new(520.0, 572.0);
/// The strip at the top that moves the window.
const BAR_H: f32 = 44.0;
/// Setup closes itself this long after it is done.
const STAY_SECS: f64 = 20.0;
const HOME: &str = "https://github.com/reqonn/Rewarp";

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Install,
    Remove,
}

enum Phase {
    Ready,
    Working { progress: Arc<AtomicU32>, result: Receiver<Result<(), String>> },
    Done { at: f64 },
    Failed(String),
}

struct Setup {
    job: Job,
    /// Rewarp was there before.
    update: bool,
    /// Rewarp asked for this update: nothing is left to choose.
    by_itself: bool,
    /// When removing: settings and backups stay.
    keep: bool,
    /// Where the clips are, to say that they stay.
    clips: Option<String>,
    target: Target,
    phase: Phase,
    logo: egui::TextureHandle,
    rounded: bool,
    script: Script,
    /// What the check of this PC found; it runs while the window is up.
    pc: checks::PcCheck,
}

impl Setup {
    fn new(ctx: &Context, job: Job) -> Self {
        ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
        ctx.style_mut(|s| {
            s.visuals = egui::Visuals::dark();
            s.interaction.selectable_labels = false;
        });
        let logo = rewarp::app_icon::render_icon_rgba(192);
        let logo = egui::ColorImage::from_rgba_unmultiplied([192, 192], &logo);
        let target = with_options(install::find_target());
        let mut setup = Self {
            job,
            update: target.exists(),
            by_itself: job == Job::Install && install::asked_to_update(&target),
            keep: true,
            clips: install::clips_folder().map(|p| p.to_string_lossy().into_owned()),
            target,
            phase: Phase::Ready,
            logo: ctx.load_texture("logo", logo, egui::TextureOptions::LINEAR),
            rounded: false,
            script: Script::default(),
            pc: checks::PcCheck::default(),
        };
        if setup.by_itself {
            setup.start(ctx);
        } else if job == Job::Install {
            setup.pc = checks::PcCheck::start(ctx, setup.clips.clone());
        }
        setup
    }

    fn start(&mut self, ctx: &Context) {
        self.update = self.target.exists();
        let progress = Arc::new(AtomicU32::new(0));
        let (tx, result) = mpsc::channel();
        std::thread::spawn({
            let (target, progress, ctx) = (self.target.clone(), progress.clone(), ctx.clone());
            let (job, keep) = (self.job, self.keep);
            move || {
                let _ = tx.send(match job {
                    Job::Install => install::install(&target, &progress, true),
                    Job::Remove => install::uninstall(keep, &progress),
                });
                ctx.request_repaint();
            }
        });
        self.phase = Phase::Working { progress, result };
    }

    fn ready(&mut self, ui: &mut Ui) {
        // `REWARP_DEV_FRESH`: shows what a first install looks like, for screenshots.
        let update = self.target.exists() && scripted::var("REWARP_DEV_FRESH").is_none();
        title(ui, if update { "Update Rewarp" } else { "Install Rewarp" }, concat!("Version ", env!("CARGO_PKG_VERSION")));
        row(ui, |ui| {
            ui.label(icons::text(icons::FOLDER, 18.0, color::TEXT_MUTED));
            ui.add_space(space::XS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Button::secondary("Change").small()).clicked() {
                    if let Some(dir) = pick_install_folder_dialog(&self.target.dir) {
                        // Always a folder of its own.
                        let dir = Path::new(&dir);
                        let own = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Rewarp"));
                        let dir = if own || Target::at(dir).exists() { dir.to_owned() } else { dir.join("Rewarp") };
                        let found = Target::at(&dir);
                        let portable = if found.exists() { found.portable } else { self.target.portable };
                        let Target { desktop, start_menu, start_with_windows, .. } = self.target;
                        self.target = Target { portable, desktop, start_menu, start_with_windows, ..found };
                    }
                }
                ui.add_space(space::SM);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    two_lines(ui, "Folder", &self.target.dir).on_hover_text(&self.target.dir);
                });
            });
        });
        // An update keeps what was chosen before.
        if !update && !self.target.portable {
            ui.add_space(space::SM);
            toggle_row(ui, "Desktop shortcut", &mut self.target.desktop);
            ui.add_space(space::SM);
            toggle_row(ui, "Start menu shortcut", &mut self.target.start_menu);
            ui.add_space(space::SM);
            toggle_row(ui, "Start with Windows", &mut self.target.start_with_windows);
        }
        ui.add_space(space::MD);
        self.pc.show(ui);

        let label = if update { "Update" } else { "Install" };
        let button = if self.pc.blocks() { Button::secondary("Install anyway") } else { Button::accent(label) };
        if bottom(ui, |ui| ui.add(button.full_width()).clicked()) {
            self.start(&ui.ctx().clone());
        }
    }

    fn ready_to_remove(&mut self, ui: &mut Ui) {
        title(ui, "Remove Rewarp?", "Your clips stay on this PC");
        if let Some(clips) = &self.clips {
            row(ui, |ui| {
                ui.label(icons::text(icons::FOLDER, 18.0, color::TEXT_MUTED));
                ui.add_space(space::XS);
                two_lines(ui, "Your clips", clips).on_hover_text(clips);
            });
            ui.add_space(space::SM);
        }
        let what = "Everything is back if you install Rewarp again.";
        switch_row(ui, "Keep settings and backups", what, &mut self.keep);
        if bottom(ui, |ui| ui.add(Button::danger("Remove").full_width()).clicked()) {
            self.start(&ui.ctx().clone());
        }
    }

    fn working(&self, ui: &mut Ui, progress: &AtomicU32) {
        let heading = match self.job {
            Job::Remove => "Removing Rewarp",
            Job::Install if self.update => "Updating Rewarp",
            Job::Install => "Installing Rewarp",
        };
        title(ui, heading, "This takes a few seconds");
        ui.add_space(space::XXL);
        let done = progress.load(Ordering::Acquire) as f32 / 100.0;
        let done = ui.ctx().animate_value_with_time(Id::new("progress"), done, 0.3);
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
        let round = Rounding::same(3.0);
        ui.painter().rect_filled(bar, round, color::RAISED);
        let filled = Vec2::new((bar.width() * done).max(6.0), 6.0);
        ui.painter().rect_filled(Rect::from_min_size(bar.min, filled), round, color::ACCENT_DEFAULT);
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }

    fn done(&self, ui: &mut Ui) -> bool {
        if self.job == Job::Remove {
            title(ui, "Rewarp is removed", "Your clips are still there");
            return bottom(ui, |ui| ui.add(Button::secondary("Close").full_width()).clicked());
        }
        let heading = if self.update { "Rewarp is up to date" } else { "Thanks for installing Rewarp" };
        let line = if self.update { concat!("Version ", env!("CARGO_PKG_VERSION")) } else { "Have fun clipping your games" };
        title(ui, heading, line);
        row(ui, |ui| {
            two_lines(ui, "Free and open source", "The code is on GitHub for everyone to see");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Button::secondary("GitHub").small()).clicked() {
                    rewarp::updater::open_url(HOME);
                }
            });
        });
        bottom(ui, |ui| ui.add(Button::accent("Done").full_width()).clicked())
    }
}

/// The logo with a heading and a line under it.
fn title(ui: &mut Ui, heading: &str, line: &str) {
    ui.spacing_mut().item_spacing.y = space::XS;
    ui.label(RichText::new(heading).font(text::heading()).color(color::TEXT_BRIGHT));
    ui.label(RichText::new(line).font(text::body()).color(color::TEXT_MUTED));
    ui.add_space(space::XL);
}

fn row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::SURFACE);
    let inner = rect.shrink2(Vec2::new(space::MD, 0.0));
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center))));
}

/// What a row is about, with a smaller line under it.
fn two_lines(ui: &mut Ui, name: &str, what: &str) -> egui::Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.add_space(9.0);
        ui.label(RichText::new(name).font(text::label()).color(color::TEXT));
        ui.add(egui::Label::new(RichText::new(what).font(text::caption()).color(color::TEXT_MUTED)).truncate());
    })
    .response
}

/// A switch with only a name.
fn toggle_row(ui: &mut Ui, name: &str, on: &mut bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(radius::MD), color::SURFACE);
    let inner = rect.shrink2(Vec2::new(space::MD, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    child.label(RichText::new(name).font(text::label()).color(color::TEXT));
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(Toggle::new(on, color::ACCENT_DEFAULT));
    });
}

fn switch_row(ui: &mut Ui, name: &str, what: &str, on: &mut bool) {
    row(ui, |ui| {
        two_lines(ui, name, what);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(Toggle::new(on, color::ACCENT_DEFAULT));
        });
    });
}

/// The buttons keep their place whatever is above them.
fn bottom<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::bottom_up(Align::Center), add).inner
}

impl eframe::App for Setup {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        if scripted::window_pos().is_some() {
            raw.events.retain(|e| matches!(e, egui::Event::Screenshot { .. }));
            self.script.feed(ctx, raw);
        }
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.rounded = self.rounded || apply_win11_rounded_corners_to_active_window();
        let now = ctx.input(|i| i.time);
        if let Phase::Working { result, .. } = &self.phase {
            if let Ok(done) = result.try_recv() {
                self.phase = done.map_or_else(Phase::Failed, |()| Phase::Done { at: now });
            }
        }
        let mut close = false;
        if let Phase::Done { at } = self.phase {
            close = self.by_itself || now - at > STAY_SECS;
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        let frame = egui::Frame::none().fill(color::BG).inner_margin(Margin::same(space::XXL));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let window = ctx.screen_rect();
            let bar = Rect::from_min_size(window.min, Vec2::new(window.width(), BAR_H));
            if ui.interact(bar, Id::new("move"), Sense::drag()).drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            let busy = matches!(self.phase, Phase::Working { .. });
            if !busy {
                let at = Pos2::new(window.right() - BAR_H / 2.0, BAR_H / 2.0);
                close |= close_button_at(ui, at, 30.0).on_hover_cursor(CursorIcon::PointingHand).clicked();
            }

            ui.vertical_centered(|ui| {
                ui.add_space(space::XL);
                ui.add(egui::Image::new((self.logo.id(), Vec2::splat(72.0))));
                ui.add_space(space::MD);
                match &self.phase {
                    Phase::Ready if self.job == Job::Remove => self.ready_to_remove(ui),
                    Phase::Ready => self.ready(ui),
                    Phase::Working { progress, .. } => self.working(ui, progress),
                    Phase::Done { .. } => close |= self.done(ui),
                    Phase::Failed(why) => {
                        let what = if self.job == Job::Remove { "Rewarp was not removed" } else { "Rewarp was not installed" };
                        title(ui, "That did not work", what);
                        ui.label(RichText::new(why).font(text::body()).color(color::DANGER));
                        if bottom(ui, |ui| ui.add(Button::primary("Try again").full_width()).clicked()) {
                            self.phase = Phase::Ready;
                        }
                    }
                }
            });
        });
        if close {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

/// `--portable`: settings in the app folder and no shortcuts, for a USB
/// stick. Few need it, so it is not a switch in the window.
fn with_options(mut target: Target) -> Target {
    if std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case("--portable")) {
        target.portable = true;
    }
    target
}

fn main() -> eframe::Result<()> {
    rewarp::win_ffi::harden_dll_search_order();
    let asked = |names: &[&str]| std::env::args().skip(1).any(|a| names.iter().any(|n| a.eq_ignore_ascii_case(n)));
    if asked(&[install::END_PROGRAMS]) {
        install::end_asked(std::env::args().skip(1));
        return Ok(());
    }
    let job = if asked(&["--uninstall"]) { Job::Remove } else { Job::Install };
    if asked(&["--silent", "--quiet", "/S"]) {
        let progress = AtomicU32::new(0);
        let done = match job {
            Job::Install => install::install(&with_options(install::find_target()), &progress, false),
            Job::Remove => install::uninstall(true, &progress),
        };
        if done.is_err() {
            std::process::exit(1);
        }
        return Ok(());
    }
    if install::goes_on_as_admin() {
        return Ok(());
    }
    let icon = egui::IconData { rgba: rewarp::app_icon::render_icon_rgba(256), width: 256, height: 256 };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(if job == Job::Remove { "Remove Rewarp" } else { "Rewarp Setup" })
        .with_inner_size(SIZE)
        .with_resizable(false)
        .with_decorations(false)
        .with_icon(icon);
    let at = scripted::window_pos();
    if let Some(at) = at {
        viewport = viewport.with_position(at).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions { viewport, centered: at.is_none(), ..Default::default() };
    eframe::run_native("Rewarp Setup", options, Box::new(move |cc| Ok(Box::new(Setup::new(&cc.egui_ctx, job)))))
}
