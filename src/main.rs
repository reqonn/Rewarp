#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod art;
mod dev;
mod game_icon;
mod state;
mod ui;
mod window_place;

use rewarp::{standby, store, win_ffi};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if has(&args, standby::SCAN_ARG) {
        return;
    }
    dev::boot_mark("main");
    let scripted = dev::window_pos().is_some();
    if scripted {
        rewarp::audio_out::SILENT.store(true, Ordering::Relaxed);
    }
    if !store::is_ready() {
        // The hidden one that the recorder starts says nothing.
        if !has(&args, standby::ARG) {
            store::ask_to_remove_the_website_version();
        }
        return;
    }
    let photo = photo_to_edit(&args);
    let role = match photo {
        Some(path) => Some(Role::Photo(path)),
        None => claim_role(has(&args, standby::ARG), scripted),
    };
    let Some(role) = role else {
        return;
    };
    rewarp::log::install_panic_hook("ui");
    rewarp::log::starting();
    if !scripted && win_ffi::is_elevated() {
        // A recorder that runs already has fewer rights and could not do it.
        std::thread::spawn(|| {
            use rewarp::config::AppConfig;
            let folder = AppConfig::load_from_dir(&AppConfig::app_data_dir()).library.folder;
            rewarp::library::rights::let_user_change(std::path::Path::new(&folder));
        });
    }
    std::thread::spawn(|| {
        let mut health = rewarp::health::Health::default();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            health.look(String::new);
        }
    });
    app::run(role, scripted, setup_step(&args));
}

fn has(args: &[String], wanted: &str) -> bool {
    args.iter().any(|a| a == wanted)
}

/// What this process is for.
pub(crate) enum Role {
    /// Shows its window right away.
    Window,
    /// Loads everything, then stays hidden until somebody asks for a window.
    Standby(standby::Waiting),
    /// Only the photo editor, beside whatever else is open.
    Photo(PathBuf),
}

/// `--photo <file>`, from the card after a screenshot.
fn photo_to_edit(args: &[String]) -> Option<PathBuf> {
    let at = args.iter().position(|a| a == standby::PHOTO_ARG)?;
    args.get(at + 1).map(PathBuf::from).filter(|path| path.is_file())
}

/// `None` means another process already does the job and this one ends.
fn claim_role(ready: bool, scripted: bool) -> Option<Role> {
    if ready {
        let waiting = standby::Waiting::new()?;
        if !scripted && win_ffi::is_rewarp_ui_open() {
            return None;
        }
        return Some(Role::Standby(waiting));
    }
    if !scripted && (standby::wake() || !win_ffi::become_the_window()) {
        return None;
    }
    Some(Role::Window)
}

/// The step asked for with `--onboarding` or `--onboarding=N`.
fn setup_step(args: &[String]) -> Option<usize> {
    args.iter().find_map(|arg| {
        let rest = arg.strip_prefix("--onboarding")?;
        if rest.is_empty() {
            return Some(0);
        }
        rest.strip_prefix('=').map(|n| n.parse().unwrap_or(0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_has_to_exist() {
        let photo = |args: &[&str]| photo_to_edit(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>());
        let here = std::env::current_exe().unwrap();
        assert_eq!(photo(&["--photo", &here.to_string_lossy()]), Some(here));
        assert_eq!(photo(&["--photo", "C:/no/such.png"]), None);
        assert_eq!(photo(&["--photo"]), None);
    }

    #[test]
    fn setup_argument() {
        let step = |arg: &str| setup_step(&["--other".into(), arg.into()]);
        assert_eq!(step("--onboarding"), Some(0));
        assert_eq!(step("--onboarding=3"), Some(3));
        assert_eq!(step("--onboarding=x"), Some(0));
        assert_eq!(step("--onboardings"), None);
        assert_eq!(step("onboarding"), None);
    }
}
