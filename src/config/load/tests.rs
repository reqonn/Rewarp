use super::*;
use crate::config::{
    FrameRate, GameProfile, ReplayLength, Resolution, TrashedFolder, TrashedSubfolder,
};
use crate::test_dir::TestDir;
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;

const BROKEN: &str = "{ = broken";

/// Loads with a private warning slot, since tests run side by side.
fn load_quietly(dir: &Path) -> (AppConfig, Option<String>) {
    let slot = WarningSlot::new();
    let cfg = load(dir, &slot);
    let warning = slot.get().take();
    (cfg, warning)
}

fn put(dir: &Path, name: &str, text: &str) {
    fs::write(dir.join(name), text).unwrap();
}

fn text_of(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

/// Opens a file the way that keeps everyone else out.
fn lock(dir: &Path, name: &str) -> File {
    let mut options = File::options();
    options.read(true).share_mode(0);
    options.open(dir.join(name)).unwrap()
}

fn names_with(dir: &Path, part: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains(part))
        .collect();
    names.sort();
    names
}

fn full_settings(dir: &Path) -> AppConfig {
    AppConfig { library: crate::config::LibrarySettings { folder: dir.join("clips").to_string_lossy().into_owned(), trashed: vec![TrashedFolder {
            name: "Old".into(),
            clip_ids: vec![1, 2],
            deleted_at_unix: 1_766_400_000,
            subfolders: vec![TrashedSubfolder {
                path: r"a\b".into(),
                clip_ids: vec![3],
            }],
            with_clips: true,
        }], ..Default::default() }, replay: crate::config::ReplaySettings {
            length: ReplayLength::Custom(90),
            ..Default::default()
        }, window: crate::config::WindowSettings {
            x: Some(-8),
            page: Some("Library".into()),
            ..Default::default()
        }, games: crate::config::GameSettings { profiles: vec![GameProfile {
            game: "Ελλάδα \"2\"".into(),
            clip_length: Some(ReplayLength::Custom(45)),
            resolution: Some(Resolution::Native),
            fps: None,
            post_buffer: Some(5),
        }], ..Default::default() }, ..Default::default() }
}

#[test]
fn everything_comes_back_from_either_file() {
    let dir = TestDir::new("cfg-round");
    let cfg = full_settings(&dir);
    cfg.write_to(&dir).unwrap();
    assert_eq!(load_quietly(&dir), (cfg.clone(), None));
    fs::remove_file(dir.join(MAIN_FILE)).unwrap();
    assert_eq!(load_quietly(&dir), (cfg, None));
    assert!(!dir.join(MAIN_FILE).exists());
}

#[test]
fn the_main_file_wins() {
    let dir = TestDir::new("cfg-main");
    put(&dir, MAIN_FILE, "\u{feff}sound.mic.volume = 1");
    for spare in [r#"{"sound":{"mic":{"volume":2}}}"#, BROKEN] {
        put(&dir, SPARE_FILE, spare);
        let (cfg, warning) = load_quietly(&dir);
        assert_eq!((cfg.sound.mic.volume, warning), (1, None));
        fs::remove_file(dir.join(SPARE_FILE)).unwrap();
    }
}

#[test]
fn a_damaged_main_file_is_covered_by_the_spare() {
    let dir = TestDir::new("cfg-spare");
    put(&dir, MAIN_FILE, BROKEN);
    put(&dir, SPARE_FILE, r#"{"sound":{"mic":{"volume":2}}}"#);
    let (cfg, warning) = load_quietly(&dir);
    assert_eq!((cfg.sound.mic.volume, warning), (2, None));
    assert_eq!(text_of(&dir, MAIN_FILE), BROKEN);
}

#[test]
fn an_empty_folder_gets_the_defaults() {
    let dir = TestDir::new("cfg-empty");
    assert_eq!(load_quietly(&dir), (AppConfig::default(), None));
    assert_eq!(names_with(&dir, ""), [SPARE_FILE, MAIN_FILE]);
}

#[test]
fn a_lone_damaged_file_is_set_aside() {
    for name in [MAIN_FILE, SPARE_FILE] {
        let dir = TestDir::new("cfg-bad");
        put(&dir, name, BROKEN);
        let (cfg, warning) = load_quietly(&dir);
        assert_eq!(cfg, AppConfig::default());
        let backups = names_with(&dir, ".bad.");
        assert_eq!(backups.len(), 1);
        assert!(backups[0].starts_with(&format!("{name}.bad.")));
        assert_eq!(text_of(&dir, &backups[0]), BROKEN);
        let warning = warning.unwrap();
        assert!(warning.starts_with(&format!("{name} is damaged (")));
        let end = format!("), so the settings are back to their defaults. The old file is now {}", dir.join(&backups[0]).display());
        assert!(warning.ends_with(&end), "{warning}");
        assert_eq!(load_quietly(&dir), (AppConfig::default(), None));
    }
}

#[test]
fn with_two_damaged_files_the_user_hears_about_the_main_one() {
    let dir = TestDir::new("cfg-both");
    fs::write(dir.join(MAIN_FILE), [0xff, 0xfe, 0x00]).unwrap();
    put(&dir, SPARE_FILE, "");
    let (cfg, warning) = load_quietly(&dir);
    assert_eq!(cfg, AppConfig::default());
    assert!(warning.unwrap().starts_with(MAIN_FILE));
    assert_eq!(names_with(&dir, ".bad.").len(), 2);
}

#[test]
fn one_bad_value_does_not_touch_the_file() {
    let dir = TestDir::new("cfg-value");
    let text = "[video]\nfps = \"Fps240\"\nresolution = \"K4\"";
    put(&dir, MAIN_FILE, text);
    let (cfg, warning) = load_quietly(&dir);
    assert_eq!(
        (cfg.video.fps, cfg.video.resolution),
        (FrameRate::Fps60, Resolution::K4)
    );
    assert_eq!(warning, None);
    assert_eq!(text_of(&dir, MAIN_FILE), text);
    assert_eq!(names_with(&dir, "").len(), 1);
}

#[test]
fn a_locked_main_file_is_covered_by_the_spare() {
    let dir = TestDir::new("cfg-lockspare");
    put(&dir, MAIN_FILE, "sound.mic.volume = 1");
    put(&dir, SPARE_FILE, r#"{"sound":{"mic":{"volume":2}}}"#);
    let held = lock(&dir, MAIN_FILE);
    let (cfg, warning) = load_quietly(&dir);
    drop(held);
    assert_eq!((cfg.sound.mic.volume, warning), (2, None));
    // What was in it may be newer, so the first save keeps a copy.
    cfg.write_to(&dir).unwrap();
    let kept: Vec<_> = names_with(&dir, ".kept.").into_iter().filter(|name| name.starts_with(MAIN_FILE)).collect();
    assert_eq!(kept.iter().map(|name| text_of(&dir, name)).collect::<Vec<_>>(), ["sound.mic.volume = 1"]);
}

#[test]
fn a_file_that_is_free_again_soon_is_waited_for() {
    let dir = TestDir::new("cfg-lockshort");
    put(&dir, MAIN_FILE, "sound.mic.volume = 1");
    put(&dir, SPARE_FILE, r#"{"sound":{"mic":{"volume":2}}}"#);
    let held = lock(&dir, MAIN_FILE);
    let cfg = thread::scope(|scope| {
        scope.spawn(move || {
            thread::sleep(std::time::Duration::from_millis(120));
            drop(held);
        });
        load_quietly(&dir).0
    });
    assert_eq!(cfg.sound.mic.volume, 1);
}

#[test]
fn locked_files_are_never_lost() {
    for (name, text) in [
        (MAIN_FILE, "sound.mic.volume = 1"),
        (SPARE_FILE, r#"{"sound":{"mic":{"volume":1}}}"#),
    ] {
        let dir = TestDir::new("cfg-locked");
        put(&dir, name, text);
        let held = lock(&dir, name);
        let (cfg, warning) = load_quietly(&dir);
        assert_eq!(cfg, AppConfig::default());
        assert!(warning
            .unwrap()
            .starts_with(&format!("{name} could not be read")));
        assert!(cfg.write_to(&dir).is_err());
        drop(held);
        assert_eq!(names_with(&dir, ""), [name]);
        assert_eq!(text_of(&dir, name), text);

        // Once it is free again, a save goes through but keeps a copy.
        cfg.write_to(&dir).unwrap();
        cfg.write_to(&dir).unwrap();
        let kept = names_with(&dir, ".kept.");
        assert_eq!(kept.len(), 1);
        assert_eq!(text_of(&dir, &kept[0]), text);
    }
}

#[test]
fn a_locked_spare_also_protects_a_damaged_main_file() {
    let dir = TestDir::new("cfg-lockbad");
    put(&dir, MAIN_FILE, BROKEN);
    put(&dir, SPARE_FILE, r#"{"sound":{"mic":{"volume":1}}}"#);
    let held = lock(&dir, SPARE_FILE);
    load_quietly(&dir);
    drop(held);
    assert_eq!(text_of(&dir, MAIN_FILE), BROKEN);
    assert_eq!(load_quietly(&dir).0.sound.mic.volume, 1);
}

/// The only test that uses the warning shared by the whole process.
#[test]
fn the_warning_is_handed_out_once() {
    let dir = TestDir::new("cfg-warning");
    put(&dir, MAIN_FILE, BROKEN);
    AppConfig::read_from(&dir);
    assert!(AppConfig::last_load_failed());
    assert!(AppConfig::take_load_warning().is_some());
    assert!(!AppConfig::last_load_failed());
    assert_eq!(AppConfig::take_load_warning(), None);
}

#[test]
fn the_first_warning_stays_even_after_a_panic() {
    let slot = WarningSlot::new();
    slot.report("first".into());
    let panicked = thread::scope(|scope| {
        let holder = scope.spawn(|| {
            let _held = slot.get();
            panic!("on purpose");
        });
        holder.join().is_err()
    });
    assert!(panicked);
    slot.report("second".into());
    assert_eq!(slot.get().take().as_deref(), Some("first"));
}

#[test]
fn settings_of_an_older_version_are_taken_over_once() {
    let dir = TestDir::new("cfg-former");
    let old = "mic_volume = 1\nfps = \"Fps30\"";
    put(&dir, FORMER_FILE, old);
    put(&dir, MAIN_FILE, BROKEN);
    let (cfg, warning) = load_quietly(&dir);
    assert_eq!((cfg.sound.mic.volume, cfg.video.fps), (1, FrameRate::Fps30));
    assert!(warning.is_some() && names_with(&dir, ".bad.").len() == 1);
    // From now on the new file counts, and the old one stays as it was.
    put(&dir, MAIN_FILE, "sound.mic.volume = 2");
    assert_eq!(load_quietly(&dir).0.sound.mic.volume, 2);
    assert_eq!(text_of(&dir, FORMER_FILE), old);
}

#[test]
fn old_settings_do_not_stand_in_for_locked_ones() {
    let dir = TestDir::new("cfg-formerlock");
    put(&dir, FORMER_FILE, "mic_volume = 1");
    put(&dir, MAIN_FILE, "sound.mic.volume = 2");
    let held = lock(&dir, MAIN_FILE);
    let (cfg, warning) = load_quietly(&dir);
    drop(held);
    assert_eq!((cfg, warning.is_some()), (AppConfig::default(), true));
    assert_eq!(load_quietly(&dir).0.sound.mic.volume, 2);
}
