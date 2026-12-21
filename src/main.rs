#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod art;
mod dev;
mod game_icon;
mod gl_interop;
mod state;
mod ui;

use egui::{Color32, Rounding, Stroke, Visuals};
use state::RewarpUiState;

struct RewarpApp {
    state: RewarpUiState,
    /// Was ready before it was asked for, so it must come to the front itself.
    woken: bool,
    frames: u32,
    corners_applied: bool,
    last_inner_rect: Option<egui::Rect>,
    last_client_size: Option<(i32, i32)>,
    last_outer_pos: Option<(i32, i32)>,
    dev: dev::DevOverrides,
    script: dev::Script,
    /// Last time somebody used the window; `None` once its spare memory is given back.
    used_at: Option<std::time::Instant>,
}

impl RewarpApp {
    fn new(cc: &eframe::CreationContext<'_>, waiting: Option<rewarp::standby::Waiting>) -> Self {
        dev::boot_mark("window and OpenGL");
        setup_fonts(&cc.egui_ctx);
        dev::boot_mark("fonts");
        apply_dark_fluent_visuals(&cc.egui_ctx);
        let zc_ok = cc.gl.as_deref().is_some_and(gl_interop::probe_support);
        dev::boot_mark("video support");
        rewarp::player::prewarm_device();
        let woken = waiting.is_some();
        if let Some(w) = waiting {
            // Everything slow is done; the rest happens once it is wanted.
            if !w.until_shown(rewarp::standby::PATIENCE) || !alone() {
                std::process::exit(0);
            }
            dev::boot_mark("woken");
        }
        let mut state = RewarpUiState::connect_and_init();
        dev::boot_mark("recorder answered");
        let (quit, ctx) = (state.quit.clone(), cc.egui_ctx.clone());
        rewarp::win_ffi::on_quit(move || {
            quit.store(true, std::sync::atomic::Ordering::Release);
            ctx.request_repaint();
        });
        state.player.zero_copy_works.store(zc_ok, std::sync::atomic::Ordering::Release);
        if dev::window_pos().is_none() {
            let data = rewarp::config::AppConfig::app_data_dir();
            let cfg = rewarp::config::AppConfig::load_from_dir(&data);
            state.clean.whats_new = ui::clean::whats_new::WhatsNew::after_update(&data, !cfg.onboarding_completed);
            state.clean.send_logs = ui::clean::send_logs::SendLogs::after_crash();
        }
        for arg in std::env::args().skip(1) {
            if arg == "--onboarding" {
                state.force_onboarding_preview = true;
                state.onboarding_step = 0;
            } else if let Some(v) = arg.strip_prefix("--onboarding=") {
                state.force_onboarding_preview = true;
                state.onboarding_step = v.parse::<usize>().unwrap_or(0);
            }
        }
        Self {
            state,
            woken,
            frames: 0,
            corners_applied: false,
            last_inner_rect: None,
            last_client_size: None,
            last_outer_pos: None,
            dev: dev::DevOverrides::from_env(),
            script: Default::default(),
            used_at: Some(std::time::Instant::now()),
        }
    }

    /// Loading the window takes a lot of memory that is not needed afterwards.
    /// Windows gets it back once the window rests; clips and projects that are
    /// open keep theirs, so playing never stutters.
    fn give_back_memory(&mut self, ctx: &egui::Context) {
        const REST: std::time::Duration = std::time::Duration::from_secs(4);
        let busy = self.state.selected_clip_id.is_some() || self.state.editor.is_some();
        if busy || ctx.input(|i| !i.events.is_empty() || i.pointer.any_down()) {
            self.used_at = Some(std::time::Instant::now());
        }
        let Some(at) = self.used_at else { return };
        match REST.checked_sub(at.elapsed()) {
            Some(left) if !left.is_zero() => ctx.request_repaint_after(left),
            _ => {
                self.used_at = None;
                rewarp::win_ffi::trim_working_set();
            }
        }
    }
}

/// The window can be made this small; every screen still fits.
const MIN_SIZE: [f32; 2] = [820.0, 540.0];

fn big_enough(w: i32, h: i32) -> bool {
    w as f32 >= MIN_SIZE[0] - 20.0 && h as f32 >= MIN_SIZE[1] - 20.0
}

impl eframe::App for RewarpApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        ui::sync_window(ctx, &mut self.state, raw);
        if dev::window_pos().is_some() {
            // Whatever is typed or clicked is never meant for a scripted run.
            raw.events.retain(|e| matches!(e, egui::Event::Screenshot { .. }));
            self.script.feed(ctx, raw);
            if std::env::var_os("REWARP_DEV_LOG").is_some() {
                eprintln!("{:?} {} {:?}", raw.screen_rect, ctx.pixels_per_point(), rewarp::win_ffi::own_client_size());
                rewarp::log::info("dev", &format!("{:?} {} {:?}", raw.screen_rect, ctx.pixels_per_point(), rewarp::win_ffi::own_client_size()));
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.frames < 4 {
            self.frames += 1;
            dev::boot_mark(&format!("frame {} begins", self.frames));
            if self.woken && self.frames == 2 && dev::window_pos().is_none() {
                rewarp::win_ffi::bring_own_window_to_front();
            }
        }
        if !self.corners_applied {
            self.corners_applied = rewarp::win_ffi::apply_win11_rounded_corners_to_active_window();
        }
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !self.state.viewport_fullscreen_applied && !is_maximized {
            if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
                if r.width() >= MIN_SIZE[0] - 20.0 && r.height() >= MIN_SIZE[1] - 20.0 {
                    self.last_inner_rect = Some(r);
                }
            }
            if let Some((w, h)) = rewarp::win_ffi::own_client_size() {
                if big_enough(w, h) {
                    self.last_client_size = Some((w, h));
                }
            }
            if let Some((x, y, _, _)) = rewarp::win_ffi::own_window_rect() {
                self.last_outer_pos = Some((x, y));
            }
        }
        let now = ctx.input(|i| i.time);
        self.dev.apply(ctx, &mut self.state, now);
        ui::render_app(ctx, &mut self.state);
        self.give_back_memory(ctx);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if dev::window_pos().is_some() {
            // Scripted dev run: leave the user's saved settings alone.
            return;
        }
        ui::editor::keep_draft(&self.state);
        if let Some(gl_ctx) = gl {
            gl_interop::cleanup(gl_ctx);
        }
        let dir = rewarp::config::AppConfig::app_data_dir();
        let mut cfg = if let Some(pending) = self.state.pending_config_update.take() {
            pending
        } else if self.state.snapshot_loaded {
            self.state.snapshot.config.clone()
        } else {
            rewarp::config::AppConfig::load_from_dir(&dir)
        };
        if !self.state.viewport_fullscreen_applied {
            if let Some((w, h)) = rewarp::win_ffi::own_client_size()
                .filter(|&(w, h)| big_enough(w, h))
                .or(self.last_client_size)
            {
                cfg.window_width = Some(w.clamp(MIN_SIZE[0] as i32, 3840));
                cfg.window_height = Some(h.clamp(MIN_SIZE[1] as i32, 2160));
                if let Some((x, y)) = rewarp::win_ffi::own_window_rect()
                    .map(|(x, y, _, _)| (x, y))
                    .or(self.last_outer_pos)
                {
                    cfg.window_x = Some(x);
                    cfg.window_y = Some(y);
                }
            }
        }
        cfg.last_tab = Some(self.state.active_tab.as_str().to_owned());
        let _ = cfg.save_to_dir(&dir);
    }
}

fn setup_fonts(ctx: &egui::Context) {
    ctx.set_fonts(rewarp::ui_kit::fonts::definitions());
}

fn apply_dark_fluent_visuals(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(12, 12, 14);
    visuals.window_fill = Color32::from_rgb(24, 24, 28);
    visuals.extreme_bg_color = Color32::from_rgb(18, 18, 21);
    visuals.window_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(44, 44, 50));
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(24, 24, 28);
    visuals.widgets.noninteractive.bg_stroke =
        Stroke::new(1.0_f32, Color32::from_rgb(44, 44, 50));
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 30, 34);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(50, 50, 56));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(40, 40, 46);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(72, 72, 80));
    ctx.set_visuals(visuals);
}

/// Only one window may be open; another one is brought to the front instead.
/// Scripted off-screen runs live next to the user's own window and must not
/// touch it.
fn alone() -> bool {
    dev::window_pos().is_some() || rewarp::win_ffi::become_the_window()
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == rewarp::standby::SCAN_ARG) {
        return Ok(());
    }
    dev::boot_mark("main");
    if dev::window_pos().is_some() {
        rewarp::audio_out::SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let ready = std::env::args().any(|a| a == rewarp::standby::ARG);
    let waiting = if ready { rewarp::standby::Waiting::new() } else { None };
    let go = if ready {
        waiting.is_some() && !(dev::window_pos().is_none() && rewarp::win_ffi::is_rewarp_ui_open())
    } else {
        // A window that is ready already only has to be shown.
        !(dev::window_pos().is_none() && rewarp::standby::wake()) && alone()
    };
    if !go {
        return Ok(());
    }
    rewarp::log::install_panic_hook("ui");
    rewarp::log::starting();
    let app_dir = rewarp::config::AppConfig::app_data_dir();
    let cfg = rewarp::config::AppConfig::load_from_dir(&app_dir);
    dev::boot_mark("settings read");
    let icon_rgba = rewarp::app_icon::render_icon_rgba(256);

    dev::boot_mark("icon drawn");
    let fs_marker = app_dir.join(".fullscreen_active");
    let stale_fullscreen = fs_marker.exists();
    if stale_fullscreen {
        let _ = std::fs::remove_file(&fs_marker);
    }
    #[cfg(target_os = "windows")]
    let (screen_w, screen_h) = unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
        };
        (
            GetSystemMetrics(SM_CXSCREEN).max(1280) as f32,
            GetSystemMetrics(SM_CYSCREEN).max(720) as f32,
        )
    };
    #[cfg(not(target_os = "windows"))]
    let (screen_w, screen_h) = (1920.0_f32, 1080.0_f32);
    let raw_w = (cfg.window_width.unwrap_or(1280) as f32).clamp(MIN_SIZE[0], 3840.0);
    let raw_h = (cfg.window_height.unwrap_or(800) as f32).clamp(MIN_SIZE[1], 2160.0);
    let oversized_saved = raw_w >= screen_w - 40.0 && raw_h >= screen_h - 60.0;
    let saved_size_bogus = cfg.window_width.is_some_and(|w| w < MIN_SIZE[0] as i32)
        && cfg.window_height.is_some_and(|h| h < MIN_SIZE[1] as i32);
    let reset_size = stale_fullscreen || oversized_saved || saved_size_bogus;
    let win_w = if reset_size { 1280.0 } else { raw_w };
    let win_h = if reset_size { 800.0 } else { raw_h };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Rewarp")
        .with_inner_size([win_w, win_h])
        .with_min_inner_size(MIN_SIZE)
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(false)
        .with_icon(std::sync::Arc::new(egui::IconData {
            rgba: icon_rgba,
            width: 256,
            height: 256,
        }));
    if !reset_size {
        if let (Some(wx), Some(wy)) = (cfg.window_x, cfg.window_y) {
            let wx = wx as f32;
            let wy = wy as f32;
            #[cfg(target_os = "windows")]
            let (vx, vy, vr, vb) = unsafe {
                use windows::Win32::Foundation::RECT;
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetSystemMetrics, SystemParametersInfoW, SM_CXVIRTUALSCREEN,
                    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA,
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                };
                let mut work = RECT::default();
                if SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some((&mut work as *mut RECT).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
                .is_ok()
                    && work.right > work.left
                    && work.bottom > work.top
                {
                    (
                        work.left as f32,
                        work.top as f32,
                        work.right as f32,
                        work.bottom as f32,
                    )
                } else {
                    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN) as f32;
                    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN) as f32;
                    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1280) as f32;
                    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(720) as f32;
                    (vx, vy, vx + vw, vy + vh)
                }
            };
            #[cfg(not(target_os = "windows"))]
            let (vx, vy, vr, vb) = (0.0_f32, 0.0_f32, 3840.0_f32, 2160.0_f32);
            if wy >= vy && wy + 46.0 <= vb && wx + win_w - 40.0 >= vx {
                let max_x = (vr - win_w).max(vx);
                let max_y = (vb - win_h).max(vy);
                viewport = viewport.with_position([wx.clamp(vx, max_x), wy.clamp(vy, max_y)]);
            }
        }
    }

    if let Some(pos) = dev::window_pos() {
        viewport = viewport.with_position(pos).with_active(false).with_taskbar(false);
    }
    if let Some(size) = dev::window_size() {
        viewport = viewport.with_inner_size(size);
    }
    if dev::maximized() {
        viewport = viewport.with_maximized(true);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Rewarp",
        options,
        Box::new(move |cc| Ok(Box::new(RewarpApp::new(cc, waiting)))),
    )
}
