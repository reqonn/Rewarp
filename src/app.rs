//! The eframe side: opening the window, what happens around each frame, and
//! saving on exit. What is inside the window is in `ui`.

mod idle;

use crate::state::RewarpUiState;
use crate::ui::clean::{send_logs::SendLogs, whats_new::WhatsNew};
use crate::window_place::{self, PxRect, StartPlace};
use crate::{dev, ui, Role};
use eframe::egui::{self, ViewportCommand};
use idle::{IdleStep, IdleTrim};
use rewarp::config::AppConfig;
use rewarp::{standby, win_ffi};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub const TITLE: &str = "Rewarp";
/// Another one than the app's, which is looked for by its title.
pub const PHOTO_TITLE: &str = rewarp::photo::WINDOW_TITLE;
const PHOTO_SIZE: [f32; 2] = [1320.0, 840.0];

/// Left behind when the program ended badly in fullscreen.
const FULLSCREEN_MARKER: &str = ".fullscreen_active";

/// How long closing waits for the recorder to take the last changes.
const LAST_CHANGES: Duration = Duration::from_secs(8);

/// Windows may still adjust the window while it appears, so its place is
/// checked during this many frames.
const PLACING_FRAMES: u32 = 3;

const FRAME_MARKS: [&str; 4] =
    ["frame 1 begins", "frame 2 begins", "frame 3 begins", "frame 4 begins"];

pub fn run(role: Role, scripted: bool, setup_step: Option<usize>) {
    let for_photo = matches!(role, Role::Photo(_));
    let place = match for_photo {
        true if scripted => StartPlace { size: dev::window_size().unwrap_or(PHOTO_SIZE), exact: None },
        true => StartPlace::in_the_middle(PHOTO_SIZE, win_ffi::pointer_place(), &window_place::present_monitors()),
        false => start_place(scripted),
    };
    let title = if for_photo { PHOTO_TITLE } else { TITLE };
    dev::boot_mark("settings read");
    let icon =
        egui::IconData { rgba: rewarp::app_icon::render_icon_rgba(256), width: 256, height: 256 };
    dev::boot_mark("icon drawn");

    let options = eframe::NativeOptions {
        viewport: viewport(place.size).with_title(title).with_icon(icon),
        ..Default::default()
    };
    let opened = eframe::run_native(
        title,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, role, place, scripted, setup_step)))),
    );
    if let Err(error) = opened {
        rewarp::log::info("ui", &format!("the window could not open: {error}"));
        std::process::exit(1);
    }
}

fn start_place(scripted: bool) -> StartPlace {
    let data_dir = AppConfig::app_data_dir();
    let ended_badly = std::fs::remove_file(data_dir.join(FULLSCREEN_MARKER)).is_ok();
    let mut place = if ended_badly {
        StartPlace::DEFAULT
    } else {
        let config = AppConfig::load_from_dir(&data_dir);
        StartPlace::from_config(&config, &window_place::present_monitors())
    };
    if let Some(size) = dev::window_size() {
        place = StartPlace { size, exact: None };
    }
    if scripted || dev::maximized() {
        place.exact = None;
    }
    place
}

/// The smallest size is not set here: eframe would work it out with the scale
/// of the main screen, whichever screen the window is on.
fn viewport(size: [f32; 2]) -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(false)
        .with_inner_size(size);
    if let Some(pos) = dev::window_pos() {
        viewport = viewport.with_position(pos).with_active(false).with_taskbar(false);
    }
    if dev::maximized() {
        viewport = viewport.with_maximized(true);
    }
    viewport
}

struct App {
    state: RewarpUiState,
    /// Only the photo editor: nothing of the app is kept or saved.
    for_photo: bool,
    overrides: dev::DevOverrides,
    /// Present in a scripted run, which gets its input from here.
    script: Option<dev::Script>,
    let_go: ui::let_go::LetGo,
    was_front: bool,
    dev_log: bool,
    woken: bool,
    frame: u32,
    start: Option<PxRect>,
    /// The last place while neither maximized nor fullscreen.
    normal_place: Option<PxRect>,
    is_normal: bool,
    corners_done: bool,
    /// The display scale the smallest size was last set for.
    min_size_scale: f32,
    idle: IdleTrim,
}

impl App {
    fn new(
        ctx: &egui::Context,
        role: Role,
        mut place: StartPlace,
        scripted: bool,
        setup_step: Option<usize>,
    ) -> Self {
        dev::boot_mark("window and OpenGL");
        ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
        ui::install_style(ctx);
        rewarp::player::prewarm_device();
        dev::boot_mark("fonts");

        let woken = matches!(role, Role::Standby(_));
        let photo = if let Role::Photo(path) = &role { Some(path.clone()) } else { None };
        if let Role::Standby(waiting) = role {
            // Another window may have opened while this one was waiting.
            let wanted = waiting.until_shown(standby::PATIENCE);
            if !wanted || !(scripted || win_ffi::become_the_window()) {
                std::process::exit(0);
            }
            dev::boot_mark("woken");
        }
        if woken {
            place = place.checked_again();
        }
        if let Some(rect) = place.exact {
            window_place::move_window_to(rect);
        }

        let mut state = RewarpUiState::connect_and_init();
        dev::boot_mark("recorder answered");
        if let Some(path) = &photo {
            state.photo = Some(Box::new(ui::photo::PhotoEditor::open_file(ctx, path.clone())));
        }
        let (quit, repaint) = (state.frame.quit.clone(), ctx.clone());
        if photo.is_none() {
            // One window hears it, and that has to be the app.
            win_ffi::on_quit(move || {
                quit.store(true, Ordering::Relaxed);
                repaint.request_repaint();
            });
        }
        if !scripted && photo.is_none() {
            let new_here = !state.snapshot.config.app.welcomed;
            state.clean.whats_new = WhatsNew::after_update(&AppConfig::app_data_dir(), new_here);
            state.clean.send_logs = SendLogs::after_crash();
        }
        if let Some(step) = setup_step {
            state.first_run.again = true;
            state.first_run.step = step;
        }

        Self {
            state,
            for_photo: photo.is_some(),
            overrides: dev::DevOverrides::from_env(),
            script: scripted.then(dev::Script::default),
            let_go: Default::default(),
            was_front: false,
            dev_log: scripted && std::env::var_os("REWARP_DEV_LOG").is_some(),
            woken,
            frame: 0,
            start: place.exact,
            normal_place: None,
            is_normal: false,
            corners_done: false,
            min_size_scale: 0.0,
            idle: IdleTrim::default(),
        }
    }

    fn look_after_window(&mut self, ctx: &egui::Context) {
        if (self.woken || self.for_photo) && self.frame == 2 && self.script.is_none() {
            win_ffi::bring_own_window_to_front();
        }
        let front = ctx.input(|i| i.focused);
        let came = front && !std::mem::replace(&mut self.was_front, front);
        if (came || self.frame == 1) && !self.for_photo && self.script.is_none() && ui::go_to::is_wanted() {
            self.state.navigate(crate::state::NavTab::Screenshots);
        }
        if !self.corners_done {
            self.corners_done = win_ffi::apply_win11_rounded_corners_to_active_window();
        }
        if let Some(rect) = self.start {
            if self.frame <= PLACING_FRAMES {
                window_place::move_window_to(rect);
                ctx.request_repaint();
            } else {
                self.start = None;
            }
        }
        self.keep_min_size(ctx);

        self.is_normal = is_normal(ctx, &self.state);
        if self.is_normal {
            self.normal_place = window_place::current().or(self.normal_place);
        }
    }

    /// Zoom does not count: it must not make the smallest window larger.
    fn keep_min_size(&mut self, ctx: &egui::Context) {
        let scale = ctx.native_pixels_per_point().unwrap_or(1.0);
        if scale != self.min_size_scale {
            self.min_size_scale = scale;
            let size = egui::Vec2::from(window_place::MIN_SIZE) / ctx.zoom_factor();
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(size));
        }
    }

    fn give_memory_back(&mut self, ctx: &egui::Context) {
        let (now, used) = ctx.input(|i| (i.time, !i.events.is_empty() || i.pointer.any_down()));
        let clip_open = self.state.viewer.clip.is_some() || self.state.editor.is_some() || self.state.photo.is_some();
        match self.idle.step(now, used, clip_open) {
            IdleStep::Nothing => {}
            IdleStep::LookAgainIn(secs) => {
                ctx.request_repaint_after(Duration::from_secs_f64(secs));
            }
            IdleStep::Trim => win_ffi::trim_working_set(),
        }
    }

    fn config_to_save(&mut self) -> AppConfig {
        if let Some(waiting) = self.state.link.unsent.take() {
            waiting
        } else if self.state.link.answered {
            self.state.snapshot.config.clone()
        } else {
            AppConfig::load_from_dir(&AppConfig::app_data_dir())
        }
    }
}

fn is_normal(ctx: &egui::Context, state: &RewarpUiState) -> bool {
    let special = ctx.input(|i| {
        let window = i.viewport();
        [window.fullscreen, window.maximized, window.minimized].contains(&Some(true))
    });
    // The window may be anywhere between two sizes while it changes.
    let changing = state.frame.fullscreen || state.viewer.fullscreen || state.frame.motion.is_some();
    !special && !changing && !state.frame.fullscreen_applied
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        ui::sync_window(ctx, &mut self.state, raw);
        if let Some(script) = &mut self.script {
            raw.events.retain(|e| matches!(e, egui::Event::Screenshot { .. }));
            script.feed(ctx, raw);
        } else {
            self.let_go.look(ctx, raw);
        }
        if self.dev_log {
            let line = format!(
                "screen {:?}, {} pixels per point, client {:?}",
                raw.screen_rect,
                ctx.pixels_per_point(),
                win_ffi::own_client_size()
            );
            println!("{line}");
            rewarp::log::info("dev", &line);
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        rewarp::limits::follow(&self.state.snapshot.config.limits);
        dev::frame_mark(ctx, frame);
        // The first ones load everything.
        if self.frame > 10 {
            let took = std::time::Duration::from_secs_f32(frame.info().cpu_usage.unwrap_or(0.0));
            rewarp::health::frame_took(took, self.state.place());
        }
        if let Some(mark) = FRAME_MARKS.get(self.frame as usize) {
            dev::boot_mark(mark);
        }
        self.frame = self.frame.saturating_add(1);
        self.look_after_window(ctx);

        let now = ctx.input(|i| i.time);
        self.overrides.apply(ctx, &mut self.state, now);
        if self.for_photo {
            ui::render_photo_window(ctx, &mut self.state);
        } else {
            ui::render_app(ctx, &mut self.state);
        }
        self.give_memory_back(ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if self.script.is_some() || self.for_photo {
            return;
        }
        // The window may have moved since the last frame.
        let now = if self.is_normal { window_place::current() } else { None };
        // The recorder may be busy; nobody should have to look at that.
        rewarp::win_ffi::hide_own_window();
        ui::editor::keep_draft(&self.state);
        self.state.finish_sending(LAST_CHANGES);
        let mut config = self.config_to_save();
        if let Some(place) = now.or(self.normal_place) {
            window_place::remember(&mut config, place);
        }
        config.window.page = Some(self.state.browsing.page.as_str().to_owned());
        // The recorder has a copy of its own, and would save that over ours.
        if self.state.link.answered && rewarp::ipc::hand_over_settings(config.clone()) {
            return;
        }
        if let Err(error) = config.save_to_dir(&AppConfig::app_data_dir()) {
            rewarp::log::info("ui", &format!("settings not saved on exit: {error}"));
        }
    }
}
