//! Loading everything the recorder starts with.

use std::path::Path;
use std::fs;

use rewarp::audio::{enumerate_input_devices, enumerate_output_devices, full_name, set_sounds};
use rewarp::capture::{detect_hardware, detect_hardware_quickly};
use rewarp::config::{AppConfig, VideoCodec};
use rewarp::library::{rights::when_free, ClipLibrary};
use rewarp::ui_kit::theme::color;
use rewarp::{audio::gate, log, report};

use super::{DaemonCore, DESKTOP};
use crate::hardware::{describe, sanitize_config_for_hardware, use_measurement};

impl DaemonCore {
    /// Loads settings and library and looks at the hardware. The first look
    /// for a game is left to the game watch, which starts with one.
    pub(crate) fn new() -> Self {
        let data_dir = AppConfig::app_data_dir();
        let mut config = AppConfig::load_from_dir(&data_dir);
        gate::set_mic_on(config.sound.mic.on);
        set_sounds(&config);
        color::follow(&config.app);

        // Without AV1 there is nothing to wait for; `watch_hardware` looks closely later.
        let look = if config.video.codec == VideoCodec::Av1 { detect_hardware } else { detect_hardware_quickly };
        let mut hardware = look(&config.video.gpu);
        use_measurement(&mut config, &mut hardware);
        sanitize_config_for_hardware(&mut config, &hardware);
        log::info("hardware", &describe(&hardware, &config));
        log::info("settings", &report::settings(&config));

        let opened = open_library(&data_dir);

        let (outputs, inputs) = (enumerate_output_devices(), enumerate_input_devices());
        complete_name(&mut config.sound.output, &outputs);
        complete_name(&mut config.sound.mic.device, &inputs);

        let on_desktop = config.replay.desktop;
        config.replay.begin();

        let mut core = Self::assemble(data_dir, config, hardware, opened.library);
        core.manual_source = on_desktop.then(|| DESKTOP.to_owned());
        // In memory it is only out of reach: a backup would undo newer changes.
        core.library_was_lost = opened.lost && !opened.in_memory;
        core.library_in_memory = opened.in_memory;
        core.set_sounds(outputs, inputs, Vec::new());
        for notice in AppConfig::take_last_load_warning().into_iter().chain(opened.notice) {
            core.push_event(notice);
        }
        core
    }

    /// Only what a screenshot needs. Leaves the clip list and devices alone.
    pub(crate) fn for_screenshots() -> Result<Self, String> {
        let data_dir = AppConfig::app_data_dir();
        let config = AppConfig::load_from_dir(&data_dir);
        set_sounds(&config);
        color::follow(&config.app);
        let library = ClipLibrary::open(Path::new(":memory:"))?;
        let mut core = Self::assemble(data_dir, config, Default::default(), library);
        core.library_in_memory = true;
        Ok(core)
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
        let hardware = rewarp::capture::HardwareInfo {
            gpu: rewarp::capture::Gpu { name: "Test card".into(), vendor: 0x10DE, ..Default::default() },
            codecs: rewarp::capture::Codecs { h264: true, hevc: true, ..Default::default() },
            ..rewarp::capture::HardwareInfo::default()
        };
        let library = ClipLibrary::open(Path::new(":memory:")).unwrap();
        let mut core = Self::assemble(dir.join("data"), config, hardware, library);
        core.library_in_memory = true;
        core
    }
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

/// Gives a database another name, with what waits to be written into it.
/// Replaces the one that has it. After an error it is where it was.
fn rename_database(from: &Path, to: &Path) -> std::io::Result<()> {
    let beside = |database: &Path, ending: &str| {
        let mut name = database.as_os_str().to_owned();
        name.push(ending);
        std::path::PathBuf::from(name)
    };
    let was_there = |done: std::io::Result<()>| match done {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        done => done.map(|()| true),
    };
    let (waits, place, aside) = (beside(from, "-wal"), beside(to, "-wal"), beside(to, "-wal.old"));
    // That of the other database would be written into this one. It belongs to
    // the one that is replaced, so it stays until that has happened.
    let had = was_there(fs::rename(&place, &aside))?;
    // Before the database, because without it the newest changes would be lost.
    let mut free = true;
    let done = was_there(fs::rename(&waits, &place)).and_then(|moved| {
        fs::rename(from, to).inspect_err(|_| free = !moved || when_free(|| fs::rename(&place, &waits)).is_ok())
    });
    if had && done.is_ok() {
        let _ = when_free(|| fs::remove_file(&aside));
    } else if had && free {
        // Not over changes that could not go back.
        let _ = when_free(|| fs::rename(&aside, &place));
    }
    done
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
    let retried = rename_database(&path, &backup).map_err(|_| first_error).and_then(|()| {
        ClipLibrary::open(&path).inspect_err(|e| {
            // Not the old one's fault then, for example a full drive.
            log::error("library", &format!("a new clips.db cannot be opened either, so the old one stays: {e}"));
            if let Err(e) = rename_database(&backup, &path) {
                log::error("library", &format!("the old clips.db is still clips.db.corrupt: {e}"));
            }
        })
    });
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
                "Your clip list could not be opened, so changes to it are lost when Rewarp closes ({e})"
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
    fn a_library_that_cannot_be_opened_now_is_kept() {
        let dir = TestDir::new();
        let file = |name: &str| dir.path().join(name);
        drop(ClipLibrary::open(&file("clips.db")).unwrap());
        let healthy = fs::read(file("clips.db")).unwrap();
        // Like a drive without room for the files beside it.
        fs::create_dir(file("clips.db-shm")).unwrap();
        for _ in 0..2 {
            let opened = open_library(dir.path());
            assert!(opened.in_memory && opened.notice.is_some());
            assert!(fs::read(file("clips.db")).unwrap() == healthy, "it is still there");
        }
        fs::remove_dir(file("clips.db-shm")).unwrap();
        assert!(!open_library(dir.path()).lost);
    }

    #[test]
    fn what_waits_goes_with_its_database() {
        let dir = TestDir::new();
        let file = |name: &str| dir.path().join(name);
        for (name, text) in [("a", "a"), ("a-wal", "waits"), ("b", "old"), ("b-wal", "old")] {
            fs::write(file(name), text).unwrap();
        }
        rename_database(&file("a"), &file("b")).unwrap();
        assert_eq!(fs::read_to_string(file("b")).unwrap(), "a");
        assert_eq!(fs::read_to_string(file("b-wal")).unwrap(), "waits");
        assert!(!file("a").exists() && !file("a-wal").exists());
        // An old one never stays with another database.
        fs::write(file("c"), "c").unwrap();
        rename_database(&file("c"), &file("b")).unwrap();
        assert!(!file("b-wal").exists());
    }

    #[test]
    fn a_database_that_cannot_take_what_waits_stays() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TestDir::new();
        let file = |name: &str| dir.path().join(name);
        let read = |name: &str| fs::read_to_string(file(name)).unwrap();
        let all = [("a", "a"), ("a-wal", "waits"), ("b", "old"), ("b-wal", "waits for old")];
        for (name, text) in all {
            fs::write(file(name), text).unwrap();
        }
        for (open, _) in all {
            let held = fs::OpenOptions::new().read(true).share_mode(1).open(file(open)).unwrap();
            assert!(rename_database(&file("a"), &file("b")).is_err(), "{open} is open somewhere");
            drop(held);
            assert_eq!(all.map(|(name, _)| read(name)), all.map(|(_, text)| text), "nothing was changed");
        }
        rename_database(&file("a"), &file("b")).unwrap();
        assert_eq!((read("b"), read("b-wal")), ("a".into(), "waits".into()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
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
