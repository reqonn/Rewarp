//! Loading everything the recorder starts with.

use std::path::Path;
use std::{env, fs};

use rewarp::audio::{enumerate_input_devices, enumerate_output_devices, full_name, set_sounds};
use rewarp::capture::{detect_hardware, HardwareInfo};
use rewarp::config::AppConfig;
use rewarp::library::ClipLibrary;
use rewarp::win_ffi::is_start_with_windows_enabled;
use rewarp::{log, mic_fx, report};

use super::{DaemonCore, DESKTOP};
use crate::hardware::sanitize_config_for_hardware;

const DESKTOP_ARG: &str = "--source=Desktop";

impl DaemonCore {
    /// Loads settings and library and looks at the hardware. The first look
    /// for a game is left to the game watch, which starts with one.
    pub(crate) fn new() -> Self {
        let data_dir = AppConfig::app_data_dir();
        let mut config = load_settings(&data_dir);
        mic_fx::set_mic_on(config.sound.mic.on);
        set_sounds(&config);

        let mut hardware = detect_hardware();
        // A measurement is only worth something for the card it was made on.
        if config.speed.pixels_per_sec > 0 && config.speed.measured_on == hardware.measured_as() {
            hardware.pixels_per_sec = config.speed.pixels_per_sec;
        }
        sanitize_config_for_hardware(&mut config, &hardware);
        log::info("hardware", &describe(&hardware, &config));
        log::info("settings", &report::settings(&config));

        let opened = open_library(&data_dir);

        let (outputs, inputs) = (enumerate_output_devices(), enumerate_input_devices());
        complete_name(&mut config.sound.output, &outputs);
        complete_name(&mut config.sound.mic.device, &inputs);

        let on_desktop = config.replay.desktop || env::args().any(|arg| arg == DESKTOP_ARG);
        config.replay.on |= config.replay.desktop;

        let mut core = Self::assemble(data_dir, config, hardware, opened.library);
        core.manual_source = on_desktop.then(|| DESKTOP.to_owned());
        core.library_was_lost = opened.lost;
        core.library_in_memory = opened.in_memory;
        core.set_sounds(outputs, inputs, Vec::new());
        for notice in AppConfig::take_last_load_warning().into_iter().chain(opened.notice) {
            core.push_event(notice);
        }
        core
    }

    /// A state for tests, with everything in `dir`.
    #[cfg(test)]
    pub(crate) fn for_tests(dir: &Path) -> Self {
        let config = AppConfig {
            library: rewarp::config::LibrarySettings {
                folder: dir.join("clips").to_string_lossy().into_owned(),
                ..Default::default()
            },
            app: rewarp::config::AppSettings { sounds: false, ..Default::default() },
            replay: rewarp::config::ReplaySettings { follow_games: true, countdown_secs: 0, ..Default::default() },
            ..AppConfig::default()
        };
        // Tests make no noise.
        set_sounds(&config);
        let hardware = HardwareInfo {
            gpu: rewarp::capture::Gpu { name: "Test card".into(), vendor: 0x10DE, ..Default::default() },
            codecs: rewarp::capture::Codecs { h264: true, hevc: true, ..Default::default() },
            ..HardwareInfo::default()
        };
        let library = ClipLibrary::open(Path::new(":memory:")).unwrap();
        let mut core = Self::assemble(dir.join("data"), config, hardware, library);
        core.library_in_memory = true;
        core
    }
}

fn load_settings(data_dir: &Path) -> AppConfig {
    let known = AppConfig::exists_in(data_dir);
    let mut config = AppConfig::load_from_dir(data_dir);
    // Without settings of our own, what Windows does today is what the user
    // chose, in the installer or before the settings were lost.
    if !known || AppConfig::last_load_failed() {
        config.app.start_with_windows = is_start_with_windows_enabled();
    }
    config
}

fn describe(hardware: &HardwareInfo, config: &AppConfig) -> String {
    let yes_no = |able: bool| if able { "yes" } else { "no" };
    format!(
        "{} ({} MB), video encoders: H.264 {}, HEVC {}, AV1 {}; capture {} at {} fps, {}",
        hardware.gpu.name,
        hardware.gpu.vram_mb,
        yes_no(hardware.codecs.h264),
        yes_no(hardware.codecs.hevc),
        yes_no(hardware.codecs.av1),
        config.video.resolution.label(),
        config.video.fps.as_u32(),
        config.video.codec.short_name(),
    )
}

/// Older versions saved device names cut short.
fn complete_name(saved: &mut String, devices: &[String]) {
    if let Some(full) = full_name(devices, saved) {
        *saved = full;
    }
}

struct Opened {
    library: ClipLibrary,
    /// The old list is gone, so the clips folder must be read again.
    lost: bool,
    in_memory: bool,
    notice: Option<String>,
}

/// Opens the clip list. A damaged one is put aside, and if there is no way to
/// have one on disk it is kept in memory, so that recording still works.
fn open_library(data_dir: &Path) -> Opened {
    let path = data_dir.join("clips.db");
    let opened = fs::create_dir_all(data_dir)
        .map_err(|e| e.to_string())
        .and_then(|()| ClipLibrary::open(&path));
    let first_error = match opened {
        Ok(library) => return Opened { library, lost: false, in_memory: false, notice: None },
        Err(e) => e,
    };
    log::error("library", &format!("clips.db cannot be opened: {first_error}"));

    let backup = data_dir.join("clips.db.corrupt");
    // Renaming replaces an older backup.
    let retried = fs::rename(&path, &backup)
        .map_err(|_| first_error)
        .and_then(|()| ClipLibrary::open(&path));
    match retried {
        Ok(library) => Opened {
            library,
            lost: true,
            in_memory: false,
            notice: Some(format!(
                "clips.db was corrupt (backed up to {}); rebuilt index from clips folder.",
                backup.display()
            )),
        },
        Err(e) => Opened {
            library: ClipLibrary::open(Path::new(":memory:"))
                .expect("a clip list in memory needs no disk"),
            lost: true,
            in_memory: true,
            notice: Some(format!(
                "clips.db could not be opened on disk ({e}); using temporary in-memory library."
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    #[test]
    fn a_damaged_library_is_put_aside() {
        let dir = TestDir::new();
        fs::write(dir.path().join("clips.db.corrupt"), "older").unwrap();
        fs::write(dir.path().join("clips.db"), "corrupt").unwrap();
        let opened = open_library(dir.path());
        assert!(opened.lost && !opened.in_memory);
        assert!(opened.notice.unwrap().starts_with("clips.db was corrupt (backed up to "));
        assert_eq!(fs::read_to_string(dir.path().join("clips.db.corrupt")).unwrap(), "corrupt");
    }

    #[test]
    fn without_a_folder_the_library_lives_in_memory() {
        let dir = TestDir::new();
        let blocked = dir.path().join("file");
        fs::write(&blocked, "").unwrap();
        let opened = open_library(&blocked);
        assert!(opened.in_memory && opened.lost && opened.notice.is_some());
    }

    #[test]
    fn a_fine_library_gives_no_notice() {
        let dir = TestDir::new();
        let opened = open_library(dir.path());
        assert!(!opened.lost && !opened.in_memory && opened.notice.is_none());
    }

    #[test]
    fn short_device_names_are_completed() {
        let mut name = "Speakers (A very long dev".to_owned();
        complete_name(&mut name, &["Speakers (A very long device)".into()]);
        assert_eq!(name, "Speakers (A very long device)");
        complete_name(&mut name, &[]);
        assert_eq!(name, "Speakers (A very long device)");
    }
}
