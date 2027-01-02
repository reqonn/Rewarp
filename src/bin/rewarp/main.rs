#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod drawing;
#[cfg(any(debug_assertions, feature = "dev"))]
mod dev;
#[cfg(not(any(debug_assertions, feature = "dev")))]
#[path = "no_dev.rs"]
mod dev;
mod game_icon;
mod newest_first;
mod state;
mod ui;
mod window_place;

use rewarp::{store, win32};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

fn main() {
    rewarp::config::this_is_rewarp();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if rewarp::read_text::by_app::answer(&args) {
        return;
    }
    dev::boot_mark("main");
    let scripted = dev::window_pos().is_some();
    if scripted {
        rewarp::audio::out::SILENT.store(true, Ordering::Relaxed);
    }
    if !store::is_ready() && !store::replace_the_website_version() {
        return;
    }
    let role = match photo_to_edit(&args) {
        Some(path) => Role::Photo(path),
        None if scripted || win32::become_the_window() => Role::Window,
        // The one that is open has come to the front.
        None => return,
    };
    rewarp::log::log_panics("ui");
    rewarp::log::starting();
    rewarp::crash::log_crashes_of_the_window();
    std::thread::spawn(rewarp::health::watch_the_window);
    app::run(role, scripted, setup_step(&args));
}

/// What this process is for.
pub(crate) enum Role {
    /// Shows its window right away.
    Window,
    /// Only the photo editor, beside whatever else is open.
    Photo(PathBuf),
}

/// `--photo <file>`, from the card after a screenshot.
fn photo_to_edit(args: &[String]) -> Option<PathBuf> {
    let at = args.iter().position(|a| a == rewarp::photo::PHOTO_ARG)?;
    args.get(at + 1).map(PathBuf::from).filter(|path| path.is_file())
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
#[path = "../../test_dir.rs"]
mod test_dir;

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
