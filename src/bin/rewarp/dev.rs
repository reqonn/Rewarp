//! Switches for scripted UI checks (see `tools/shot.ps1`). Active in debug
//! builds, or in release builds with the `dev` feature.
//!
//! | Variable              | Example            | Effect                              |
//! |-----------------------|--------------------|-------------------------------------|
//! | `REWARP_DEV_POS`      | `-3000,40`         | Window position; window opens without taking focus. |
//! | `REWARP_DEV_SIZE`     | `900x600`          | Window size. |
//! | `REWARP_DEV_TAB`      | `clips`            | `home`, `clips`, `favorites`, `settings`. |
//! | `REWARP_DEV_SETTINGS` | `storage`          | Settings category to open.          |
//! | `REWARP_DEV_VIEW`     | `trash`            | Library view: `favorites`, `trash` or `folder:<name>`. |
//! | `REWARP_DEV_CLIP`     | `0`                | Open the n-th newest clip.          |
//! | `REWARP_DEV_EDITOR`   | `1`                | Open the full editor for that clip. |
//! | `REWARP_DEV_HOVER`    | `0.6`              | Act as if the pointer hovered the trim strip there (0-1). |
//! | `REWARP_DEV_TRIM`     | `1`                | Open the clip already trimmed. |
//! | `REWARP_DEV_HUD`      | `1`                | Keep the player controls on screen. |
//! | `REWARP_DEV_SETUP`    | `0`                | Show first-run setup at this step (0-4). |
//! | `REWARP_DEV_FULL`     | `2`                | Open the clip and go fullscreen after that many seconds (stays off-screen). |
//! | `REWARP_DEV_MOTION`   | `0.4`              | Freeze the fullscreen motion there (0-1). |
//! | `REWARP_DEV_TOAST`    | `Clip deleted`     | Show this message at the bottom (a delete gets Undo). |
//! | `REWARP_DEV_ZOOM`     | `1`                | Keep the zoom notice on screen. |
//! | `REWARP_DEV_UPDATE`   | `9.0.0`            | Act as if this version was out. |
//! | `REWARP_DEV_BOOT`    | `C:/x/boot.txt`    | Write how long each step of opening the window took. |
//! | `REWARP_DEV_FRAMES`   | `C:/x/frames.txt`  | Write when each frame began and how long the one before took. |
//! | `REWARP_DEV_STEADY`   | `1`                | Draw all the time, as on a screen that follows the window. |
//! | `REWARP_DEV_NO_VSYNC` | `1`                | As with V-Sync switched off in the graphics driver. |
//! | `REWARP_DEV_INPUT`    | `w 500;m 90 40;d;u;k S` | Pointer and keys for this window only, see [`Script`]. |
//! | `REWARP_DEV_POPOUT`   | `recorder`         | Open a top-bar pop-out: `recorder`, `clips`, `record`, `news` or `compress` (with a clip). |

pub use rewarp::scripted::{window_pos, Script};
use rewarp::scripted::var;

use crate::state::{MainPage, RewarpUiState, SettingsTab};

#[derive(Default)]
pub struct DevOverrides {
    tab: Option<MainPage>,
    settings: Option<SettingsTab>,
    view: Option<crate::ui::pages::LibraryView>,
    clip: Option<usize>,
    editor: bool,
    setup: Option<usize>,
    popout: Option<String>,
    applied: bool,
    applied_at: f64,
    full_at: Option<f64>,
}

pub fn logging() -> bool {
    var("REWARP_DEV_LOG").is_some()
}

/// Notes the time since Windows started the program (`REWARP_DEV_BOOT`).
pub fn boot_mark(step: &str) {
    let Some(path) = var("REWARP_DEV_BOOT") else { return };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{:>7.1} ms  {step}", rewarp::win32::process_age_ms());
    }
}

/// Notes when a frame begins and how long the one before took to make, in ms
/// (`REWARP_DEV_FRAMES`).
pub fn frame_mark(ctx: &eframe::egui::Context, frame: &eframe::Frame) {
    use std::io::Write;
    use std::sync::{Mutex, OnceLock};
    static OUT: OnceLock<Option<Mutex<std::io::BufWriter<std::fs::File>>>> = OnceLock::new();
    let out = OUT.get_or_init(|| Some(Mutex::new(std::io::BufWriter::new(std::fs::File::create(var("REWARP_DEV_FRAMES")?).ok()?))));
    if let Some(Ok(mut f)) = out.as_ref().map(Mutex::lock) {
        let took = frame.info().cpu_usage.unwrap_or(0.0) * 1000.0;
        let _ = writeln!(f, "{:.2} {took:.2}", ctx.input(|i| i.time) * 1000.0);
        let _ = f.flush();
    }
}

/// `REWARP_DEV_STEADY=1`: as if the screen followed the window.
pub fn steady() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| var("REWARP_DEV_STEADY").is_some())
}

/// `REWARP_DEV_NO_VSYNC=1`: as with V-Sync switched off in the graphics driver.
pub fn v_sync() -> bool {
    var("REWARP_DEV_NO_VSYNC").is_none()
}

/// `REWARP_DEV_MAX=1`: start maximized.
pub fn maximized() -> bool {
    var("REWARP_DEV_MAX").is_some()
}

/// `REWARP_DEV_SIZE=900x600`: window size for this run.
pub fn window_size() -> Option<[f32; 2]> {
    let v = var("REWARP_DEV_SIZE")?;
    let (w, h) = v.split_once('x')?;
    Some([w.parse().ok()?, h.parse().ok()?])
}

/// `REWARP_DEV_HOVER=<0-1>`: where the trim strip pretends to be hovered.
pub fn strip_hover() -> Option<f32> {
    static AT: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| var("REWARP_DEV_HOVER").and_then(|s| s.parse().ok()))
}

/// `REWARP_DEV_MOTION=<0-1>`: freezes the fullscreen motion at that point.
pub fn motion_at() -> Option<f32> {
    static AT: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| var("REWARP_DEV_MOTION").and_then(|s| s.parse().ok()))
}

const HUD_PIN: &str = "dev_hud_pinned";

/// `REWARP_DEV_HUD=1`: the player controls stay up without a pointer.
pub fn hud_pinned(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(HUD_PIN))).unwrap_or(false)
}

/// Pictures to lay on the one in the photo editor, for screenshots of it.
pub fn pictures() -> impl Iterator<Item = std::path::PathBuf> {
    let all = var("REWARP_DEV_PICTURES").unwrap_or_default();
    all.split(';').filter(|p| !p.is_empty()).map(Into::into).collect::<Vec<_>>().into_iter()
}

impl DevOverrides {
    pub fn from_env() -> Self {
        use crate::ui::pages::LibraryView;
        let tab = var("REWARP_DEV_TAB").and_then(|s| match s.to_ascii_lowercase().as_str() {
            "home" => Some(MainPage::Home),
            "clips" | "library" | "folders" => Some(MainPage::AllClips),
            "screenshots" => Some(MainPage::Screenshots),
            "projects" => Some(MainPage::Projects),
            "favorites" => Some(MainPage::Favorites),
            "settings" => Some(MainPage::Settings),
            _ => None,
        });
        let settings = var("REWARP_DEV_SETTINGS").and_then(|s| {
            SettingsTab::ALL
                .into_iter()
                .find(|c| format!("{c:?}").eq_ignore_ascii_case(&s))
        });
        let view = var("REWARP_DEV_VIEW").and_then(|s| match s.as_str() {
            "favorites" => Some(LibraryView::Favorites),
            "trash" => Some(LibraryView::Trash),
            _ => s.strip_prefix("folder:").map(|n| LibraryView::Folder(n.to_owned())),
        });
        Self {
            tab,
            settings,
            view,
            clip: var("REWARP_DEV_CLIP").and_then(|s| s.parse().ok()),
            editor: var("REWARP_DEV_EDITOR").is_some(),
            setup: var("REWARP_DEV_SETUP").and_then(|s| s.parse().ok()),
            popout: var("REWARP_DEV_POPOUT"),
            applied: false,
            applied_at: 0.0,
            full_at: None,
        }
    }

    fn later(&mut self, ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
        if let Some(msg) = var("REWARP_DEV_TOAST") {
            if msg.starts_with("Clip deleted") {
                state.snapshot.library.undo = Some(-1);
            }
            state.banner = Some((msg, now));
        }
        if let Some(v) = var("REWARP_DEV_UPDATE") {
            let info = rewarp::updater::ReleaseInfo { tag: format!("v{v}"), version: v, ..Default::default() };
            state.settings.update = crate::state::UpdateStep::Available(info);
        }
        if var("REWARP_DEV_ZOOM").is_some() {
            crate::ui::hold_zoom_notice(ctx);
        }
        if let Some(wait) = self.full_at {
            if now - self.applied_at >= wait {
                self.full_at = None;
                state.viewer.fullscreen = true;
            }
            ctx.request_repaint();
        }
    }

    /// Call every frame; applies one-shot overrides once the library loaded.
    pub fn apply(&mut self, ctx: &egui::Context, state: &mut RewarpUiState, now_secs: f64) {
        if self.applied {
            self.later(ctx, state, now_secs);
            return;
        }
        if !state.link.answered {
            return;
        }
        self.applied = true;
        self.applied_at = now_secs;
        self.full_at = var("REWARP_DEV_FULL").and_then(|s| s.parse().ok());
        if let Some([x, y]) = window_pos() {
            let _ = rewarp::win32::FULLSCREEN_AT.set((x as i32, y as i32));
        }
        if var("REWARP_DEV_HUD").is_some() {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(HUD_PIN), true));
        }
        if let Some(tab) = self.tab {
            state.navigate(tab);
        }
        match self.popout.as_deref() {
            Some("recorder") => state.pages.recorder_open = true,
            Some("clips") => state.pages.clips_open = true,
            Some("record") => state.pages.record_open = true,
            Some("updates") => state.pages.updates_open = true,
            Some("news") => state.pages.whats_new = Some(crate::ui::pages::whats_new::WhatsNew::all()),
            Some("sendlogs") => state.pages.send_logs = Some(crate::ui::pages::send_logs::SendLogs::asked()),
            Some("compress") => {}
            _ => {}
        }
        if let Some(step) = self.setup {
            state.first_run.again = true;
            state.first_run.step = step;
        }
        if let Some(cat) = self.settings {
            state.settings.category = cat;
            state.settings.tab = var("REWARP_DEV_SETTINGS_TAB").and_then(|s| s.parse().ok()).unwrap_or(0);
        }
        if let Some(view) = self.view.take() {
            state.pages.view = view;
        }
        if let Some(n) = self.clip {
            let mut clips: Vec<_> = state.snapshot.library.clips.iter().collect();
            clips.sort_by_key(|c| std::cmp::Reverse(c.made_at));
            if let Some(clip) = clips.get(n).map(|c| (*c).clone()) {
                if self.editor {
                    crate::ui::editor::open(ctx, state, &clip);
                    return;
                }
                state.open_clip(ctx, &clip, now_secs);
                if var("REWARP_DEV_TRIM").is_some() {
                    state.viewer.trim.from = clip.secs * 0.2;
                }
                state.viewer.compress_open = self.popout.as_deref() == Some("compress");
            }
        }
    }
}
