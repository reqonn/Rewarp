//! The apps that are open, with their pictures, for a menu to choose from.

use std::sync::{Arc, OnceLock};

use egui::{ColorImage, TextureHandle, TextureOptions, Ui};
use rewarp::config::same_app;
use rewarp::game_detector::{enumerate_running_window_apps, running_app, RunningWindowApp};
use rewarp::ui_kit::icons;
use rewarp::ui_kit::theme::color;

use super::kit;

/// Size of the picture in front of a name.
pub(super) const ICON: f32 = 18.0;

pub(super) struct OpenApp {
    pub(super) name: String,
    pub(super) exe: String,
    /// It has sound, as far as was known when the menu was opened.
    pub(super) plays: bool,
    icon: Option<ColorImage>,
}

/// The apps that were open when the menu was. Looked up in the background:
/// names and icons are read from their files.
#[derive(Default)]
pub struct OpenApps {
    asked: bool,
    found: Arc<OnceLock<Vec<OpenApp>>>,
    icons: Vec<Option<TextureHandle>>,
}

impl OpenApps {
    /// `playing`: programs with sound. They are found without a window too.
    pub(super) fn look(ctx: &egui::Context, playing: Vec<String>) -> Self {
        let me = Self { asked: true, ..Self::default() };
        let (out, ctx) = (Arc::clone(&me.found), ctx.clone());
        let side = (ICON * ctx.pixels_per_point() * 2.0).round() as i32;
        std::thread::spawn(move || {
            let mut apps = enumerate_running_window_apps();
            for exe in &playing {
                if !apps.iter().any(|app| same_app(&app.exe_name, exe)) {
                    apps.extend(running_app(exe));
                }
            }
            let one = |app: RunningWindowApp| OpenApp {
                name: app.name(),
                plays: playing.iter().any(|exe| same_app(exe, &app.exe_name)),
                icon: app.file.as_deref().and_then(|f| rewarp::local_game_icons::program_icon(f, side)).map(|p| {
                    ColorImage::from_rgba_unmultiplied([p.width() as usize, p.height() as usize], p.as_raw())
                }),
                exe: app.exe_name,
            };
            let mut apps: Vec<OpenApp> = apps.into_iter().map(one).collect();
            apps.sort_by_cached_key(|a| a.name.to_lowercase());
            let _ = out.set(apps);
            ctx.request_repaint();
        });
        me
    }

    pub(super) fn is_asked(&self) -> bool {
        self.asked
    }

    fn load(&mut self, ctx: &egui::Context) {
        let Some(apps) = self.found.get().filter(|_| self.icons.is_empty()) else { return };
        let load = |i: &ColorImage| ctx.load_texture("open_app", i.clone(), TextureOptions::LINEAR);
        self.icons = apps.iter().map(|a| a.icon.as_ref().map(load)).collect();
    }

    /// The picture of a program, if it was open.
    pub(super) fn picture(&mut self, ctx: &egui::Context, exe: &str) -> Option<TextureHandle> {
        self.load(ctx);
        let at = self.found.get()?.iter().position(|app| same_app(&app.exe, exe))?;
        self.icons.get(at)?.clone()
    }

    /// Whether any app is `wanted`; `None` while they are looked up.
    pub(super) fn has(&self, wanted: impl Fn(&OpenApp) -> bool) -> Option<bool> {
        self.found.get().map(|apps| apps.iter().any(wanted))
    }

    /// A line for every app that is `wanted`, ticked if it is `on`. Returns the
    /// program that was clicked.
    pub(super) fn rows(
        &mut self,
        ui: &mut Ui,
        wanted: impl Fn(&OpenApp) -> bool,
        on: impl Fn(&OpenApp) -> bool,
    ) -> Option<String> {
        self.load(ui.ctx());
        let apps = self.found.get()?;
        let mut picked = None;
        for (app, icon) in apps.iter().zip(&self.icons).filter(|(app, _)| wanted(app)) {
            let paint = |ui: &mut Ui, r: egui::Rect| match icon {
                Some(icon) => crate::ui::editor::picture(ui, r, Some(icon), None),
                None => {
                    icons::paint(ui.painter(), r.center(), icons::WINDOW, ICON, color::TEXT_DIM);
                }
            };
            if kit::app_option(ui, ICON, &app.name, &app.exe, on(app), false, paint) {
                picked = Some(app.exe.clone());
            }
        }
        picked
    }
}
