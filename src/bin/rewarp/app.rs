//! The eframe side: opening the window, what happens around each frame, and
//! saving on exit. What is inside the window is in `ui`.

mod idle;
mod no_window;
mod pace;

use crate::state::RewarpUiState;
use crate::ui::pages::{send_logs::SendLogs, whats_new::WhatsNew};
use crate::window_place::{self, Left, PxRect, Settled, StartPlace};
use crate::{dev, ui, Role};
use eframe::egui::{self, ViewportCommand};
use idle::{Idle, IdleStep};
use rewarp::config::{AppConfig, Smoothness, WindowSettings};
use rewarp::health::{self, Frames};
use rewarp::ipc::Request;
use rewarp::{player, screen, win_ffi};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub const TITLE: &str = "Rewarp";
/// Another one than the app's, which is looked for by its title.
pub const PHOTO_TITLE: &str = rewarp::photo::WINDOW_TITLE;
const PHOTO_SIZE: [f32; 2] = [1320.0, 840.0];


/// How long closing waits for the recorder to take the last changes.
const LAST_CHANGES: Duration = Duration::from_secs(8);

/// Windows may still adjust the window while it appears, so its place is
/// checked during this many frames.
const PLACING_FRAMES: u32 = 3;

/// The first is drawn before eframe shows the window. The second is on the
/// screen for sure.
const UNSEEN_FRAMES: u32 = 2;

const FRAME_MARKS: [&str; 4] =
    ["frame 1 begins", "frame 2 begins", "frame 3 begins", "frame 4 begins"];

pub fn run(role: Role, scripted: bool, setup_step: Option<usize>) {
    let for_photo = matches!(role, Role::Photo(_));
    let place = match for_photo {
        true if scripted => StartPlace { size: dev::window_size().unwrap_or(PHOTO_SIZE), ..StartPlace::DEFAULT },
        true => StartPlace::in_the_middle(PHOTO_SIZE, win_ffi::pointer_place(), &window_place::present_monitors()),
        false => start_place(scripted),
    };
    let title = if for_photo { PHOTO_TITLE } else { TITLE };
    dev::boot_mark("settings read");
    let icon =
        egui::IconData { rgba: rewarp::app_icon::render_icon_rgba(256), width: 256, height: 256 };
    dev::boot_mark("icon drawn");

    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            builder.with_msg_hook(|msg| {
                // SAFETY: winit supplies a Win32 MSG valid during the hook.
                let msg = unsafe { &*msg.cast::<windows::Win32::UI::WindowsAndMessaging::MSG>() };
                ui::hotkey_capture::message(msg);
                false
            });
        })),
        viewport: viewport(place.size).with_title(title).with_icon(icon),
        vsync: dev::v_sync(),
        ..Default::default()
    };
    let opened = eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            log_the_card(cc);
            Ok(Box::new(App::new(&cc.egui_ctx, role, place, scripted, setup_step)))
        }),
    );
    if let Err(error) = opened {
        rewarp::log::error("ui", &format!("the window could not open: {error}"));
        if !scripted {
            no_window::tell();
        }
        std::process::exit(1);
    }
}

/// Which card draws the window. A report looks for the name in this line.
fn log_the_card(cc: &eframe::CreationContext<'_>) {
    use eframe::glow::{HasContext, RENDERER, VERSION};
    if let Some(gl) = &cc.gl {
        // SAFETY: the context is the current one while the app is made.
        let [renderer, version] = [RENDERER, VERSION].map(|what| unsafe { gl.get_parameter_string(what) });
        rewarp::log::info("window", &format!("renderer={renderer}, OpenGL {version}"));
    }
}

fn start_place(scripted: bool) -> StartPlace {
    let config = AppConfig::load_from_dir(&AppConfig::app_data_dir());
    let saved = StartPlace::from_config(&config, &window_place::present_monitors());
    if !scripted && dev::window_size().is_none() && !dev::maximized() {
        return saved;
    }
    StartPlace {
        size: dev::window_size().unwrap_or(saved.size),
        maximized: dev::maximized(),
        ..StartPlace::DEFAULT
    }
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
    frame: u32,
    start: Option<PxRect>,
    /// Still being drawn where nobody sees it.
    unseen: bool,
    left: Left,
    settled: Settled,
    corners_done: bool,
    /// The display scale the smallest size was last set for.
    min_size_scale: f32,
    idle: Idle,
    limit: pace::Limit,
    frames: Frames,
}

impl App {
    fn new(
        ctx: &egui::Context,
        role: Role,
        place: StartPlace,
        scripted: bool,
        setup_step: Option<usize>,
    ) -> Self {
        dev::boot_mark("window and OpenGL");
        win_ffi::stop_raw_input();
        ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
        ui::install_style(ctx);
        player::prewarm_device();
        let repaint = ctx.clone();
        screen::watch(move || repaint.request_repaint());
        dev::boot_mark("fonts");

        let photo = if let Role::Photo(path) = &role { Some(path.clone()) } else { None };
        if let Some(rect) = place.exact {
            window_place::move_window_to(rect);
        }

        let mut state = RewarpUiState::connect_and_init(photo.is_some());
        dev::boot_mark("recorder answered");
        ui::follow_theme(ctx, &state.snapshot.config.app);
        if photo.is_none() && state.snapshot.config.app.smoothness != Smoothness::Off {
            // So that it does not take a moment when the first clip is opened.
            rewarp::motion_blur::ready();
        }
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
            state.pages.whats_new = WhatsNew::after_update(&AppConfig::app_data_dir(), new_here);
            state.pages.send_logs = SendLogs::after_crash();
        }
        if let Some(step) = setup_step {
            state.first_run.again = true;
            state.first_run.step = step;
        }

        // What crashed in full screen may do so again.
        let fullscreen = place.fullscreen && state.pages.send_logs.is_none();
        let unseen = (place.maximized || fullscreen) && window_place::show_unseen(place.maximized);
        // Full screen has another edge, so this one comes first.
        let corners_done = unseen && win_ffi::apply_win11_rounded_corners_to_active_window();
        if unseen && fullscreen {
            state.frame.fullscreen = win_ffi::set_active_window_borderless_fullscreen(true);
            state.frame.fullscreen_applied = state.frame.fullscreen;
        }

        Self {
            state,
            for_photo: photo.is_some(),
            overrides: dev::DevOverrides::from_env(),
            script: scripted.then(dev::Script::default),
            let_go: Default::default(),
            was_front: false,
            dev_log: scripted && dev::logging(),
            frame: 0,
            start: place.exact.filter(|_| !unseen),
            unseen,
            left: Left { maximized: place.maximized, ..Left::default() },
            settled: Settled::default(),
            corners_done,
            min_size_scale: 0.0,
            idle: Idle::default(),
            limit: Default::default(),
            frames: Frames::default(),
        }
    }

    fn look_after_window(&mut self, ctx: &egui::Context) {
        let asks = std::mem::take(&mut self.state.frame.want_front);
        if (asks || self.frame == 2) && self.script.is_none() {
            win_ffi::bring_own_window_to_front();
        }
        let front = ctx.input(|i| i.focused);
        let came = front && !std::mem::replace(&mut self.was_front, front);
        if came {
            self.state.ask_soon();
        }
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
        if self.unseen {
            if self.frame <= UNSEEN_FRAMES {
                ctx.request_repaint();
            } else {
                window_place::let_see();
                self.unseen = false;
            }
        }
        self.keep_min_size(ctx);
        self.keep_place(ctx.input(|i| i.time));
    }

    fn look_where_it_is(&mut self) {
        let frame = &self.state.frame;
        self.left.fullscreen = frame.fullscreen;
        // The window may be anywhere between two sizes while it changes.
        let full = frame.fullscreen || self.state.viewer.fullscreen || frame.fullscreen_applied;
        if !full && frame.motion.is_none() {
            self.left.look();
        }
    }

    /// Saves the place while the window runs, too: when the PC is shut down
    /// there is no `on_exit`.
    fn keep_place(&mut self, now: f64) {
        self.look_where_it_is();
        let ours = self.script.is_none() && !self.for_photo && self.state.link.answered;
        if ours && self.settled.is_new(self.left, now) {
            let window = self.window_to_save(&self.state.snapshot.config.window);
            if window != self.state.snapshot.config.window {
                self.state.dispatch_ipc(Request::Window(window), now);
            }
        }
    }

    fn window_to_save(&self, saved: &WindowSettings) -> WindowSettings {
        let mut window = saved.clone();
        self.left.put_into(&mut window);
        window.page = Some(self.state.browsing.page.as_str().to_owned());
        window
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

    fn free_memory(&mut self, ctx: &egui::Context) {
        let (now, used) = ctx.input(|i| (i.time, !i.events.is_empty() || i.pointer.any_down()));
        let clip_open = self.state.viewer.clip.is_some() || self.state.editor.is_some() || self.state.photo.is_some();
        match self.idle.step(now, used, clip_open) {
            IdleStep::Nothing => {}
            IdleStep::LookAgainIn(secs) => {
                ctx.request_repaint_after(Duration::from_secs_f64(secs));
            }
            IdleStep::Free => player::free_frames(),
        }
    }

    /// For the log: what a report shows when the window was slow.
    fn watch_frames(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let place = self.state.place();
        let shown = ctx.input(|i| i.viewport().minimized != Some(true));
        self.frames.begin(shown && ctx.requested_repaint_last_pass(), place);
        // The first ones load everything.
        if self.frame > 10 {
            health::frame_took(Duration::from_secs_f32(frame.info().cpu_usage.unwrap_or(0.0)), place);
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


impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.limit.wait();
        screen::window_draws();
        ui::sync_window(ctx, &mut self.state, raw);
        if let Some(script) = &mut self.script {
            raw.events.retain(|e| matches!(e, egui::Event::Screenshot { .. }));
            script.feed(ctx, raw);
        } else {
            self.let_go.look(ctx, raw);
        }
        ui::second_click::leave_out(ctx, raw);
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
        ui::follow_theme(ctx, &self.state.snapshot.config.app);
        dev::frame_mark(ctx, frame);
        self.watch_frames(ctx, frame);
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
        self.free_memory(ctx);
        if (screen::wants_steady_drawing() || dev::steady()) && ctx.input(|i| i.focused) {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // Without waiting for the drive.
        self.state.player.close();
        self.state.pages.hover = None;
        rewarp::log::info("window", "closed");
        if self.script.is_some() || self.for_photo {
            return;
        }
        // The window may have moved since the last frame.
        self.look_where_it_is();
        // The recorder may be busy; nobody should have to look at that.
        rewarp::win_ffi::hide_own_window();
        ui::editor::keep_draft(&self.state);
        self.state.finish_sending(LAST_CHANGES);
        let mut config = self.config_to_save();
        config.window = self.window_to_save(&config.window);
        let last_words = self.state.last_words(&config);
        // The recorder has a copy of its own, and would save that over ours.
        if self.state.link.answered && rewarp::ipc::hand_over(&last_words) {
            return;
        }
        // What a backup brings is not overwritten here either.
        let Request::Settings(config) = last_words else { return };
        if let Err(error) = config.save_to_dir(&AppConfig::app_data_dir()) {
            rewarp::log::warn("ui", &format!("settings not saved on exit: {error}"));
        }
    }
}
