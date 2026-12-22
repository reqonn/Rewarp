#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod art;
mod dev;
mod game_icon;
mod state;
mod ui;
mod window_place;

use rewarp::{standby, win_ffi};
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
    let Some(role) = claim_role(has(&args, standby::ARG), scripted) else {
        return;
    };
    rewarp::log::install_panic_hook("ui");
    rewarp::log::starting();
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
    fn setup_argument() {
        let step = |arg: &str| setup_step(&["--other".into(), arg.into()]);
        assert_eq!(step("--onboarding"), Some(0));
        assert_eq!(step("--onboarding=3"), Some(3));
        assert_eq!(step("--onboarding=x"), Some(0));
        assert_eq!(step("--onboardings"), None);
        assert_eq!(step("onboarding"), None);
    }
}
