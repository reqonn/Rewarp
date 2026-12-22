//! Work in their own temp folders, never in the real log.

use super::*;

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rewarp-log-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn put(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }
    fn has(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn opened(path: &Path, today: &str) -> Journal {
    let mut journal = Journal::at(path.to_owned());
    journal.open(Some(today));
    journal
}

#[test]
fn a_log_of_another_day_is_put_away() {
    let dir = TempFolder::new("day");
    let path = dir.put(LOG_NAME, "2026-12-19 10:00:00 INFO  app      [x] y\n");
    opened(&path, "2026-12-19");
    assert!(old_logs(&dir.0).is_empty());
    opened(&path, "2026-12-20");
    assert!(dir.has("rewarp-2026-12-19.log"));
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    dir.put(LOG_NAME, "2026-12-19 11:00:00 INFO  app      [x] z\n");
    opened(&path, "2026-12-20");
    assert!(dir.has("rewarp-2026-12-19-2.log"));
    assert_eq!(old_logs(&dir.0).len(), 2);
}

#[test]
fn undated_lines_are_skipped() {
    let dir = TempFolder::new("undated");
    let old = "[1797780671][INFO][daemon] x\n";
    let path = dir.put(LOG_NAME, &format!("{old}2026-12-20 10:00:00 INFO\n"));
    opened(&path, "2026-12-21");
    assert!(dir.has("rewarp-2026-12-20.log"));
    dir.put(LOG_NAME, old);
    opened(&path, "2026-12-21");
    assert!(dir.has("rewarp-old.log"));
}

#[test]
fn entries_keep_their_format_and_the_day_may_change() {
    let dir = TempFolder::new("format");
    let path = dir.0.join(LOG_NAME);
    let mut journal = Journal::at(path.clone());
    journal.program = "app";
    journal.add("2026-12-21 17:00:38", Level::Info, "start", "a\nb");
    journal.add("2026-12-21 17:00:39", Level::Error, "hardware", "c");
    let day_one = "2026-12-21 17:00:38 INFO  app      [start] a\nb\n\
                   2026-12-21 17:00:39 ERROR app      [hardware] c\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), day_one);
    journal.add("2026-12-22 00:00:00", Level::Warn, "x", "d");
    let put_away = fs::read_to_string(dir.0.join("rewarp-2026-12-21.log")).unwrap();
    assert_eq!(put_away, day_one);
    let day_two = "2026-12-22 00:00:00 WARN  app      [x] d\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), day_two);
}

#[test]
fn a_full_log_is_put_away_or_kept_if_no_name_is_free() {
    let dir = TempFolder::new("full");
    let text = format!("2026-12-21 {}", "x".repeat(MAX_LOG_BYTES as usize));
    let path = dir.put(LOG_NAME, &text);
    assert_eq!(opened(&path, "2026-12-21").size, 0);
    assert!(dir.has("rewarp-2026-12-21.log"));
    while reserve_name(&dir.0, "2026-12-21").is_some() {}
    assert!(dir.has("rewarp-2026-12-21-99.log"));
    dir.put(LOG_NAME, &text);
    assert_eq!(opened(&path, "2026-12-21").size, 0);
    assert_eq!(fs::metadata(&path).unwrap().len(), text.len() as u64);
}

#[test]
fn old_and_excess_logs_are_removed() {
    let dir = TempFolder::new("excess");
    let now = SystemTime::now();
    for (name, days, size) in [("a", 8, 1), ("b", 3, 30), ("c", 2, 20), ("d", 1, 20)] {
        let file = File::create(dir.0.join(format!("rewarp-{name}.log"))).unwrap();
        file.set_len(size * 1024 * 1024).unwrap();
        file.set_modified(now - Duration::from_secs(days * 86_400))
            .unwrap();
    }
    remove_excess(&dir.0, now);
    let left: Vec<_> = old_logs(&dir.0).into_iter().map(|log| log.0).collect();
    assert_eq!(
        left,
        [dir.0.join("rewarp-c.log"), dir.0.join("rewarp-d.log")]
    );
    assert!(old_logs(&dir.0.join("missing")).is_empty());
}

#[test]
fn tidying_moves_and_deletes_old_files() {
    let dir = TempFolder::new("tidy");
    for name in LEFTOVERS {
        dir.put(name, "2026-12-18 1\n");
    }
    dir.put("settings.json", "{}");
    fs::create_dir_all(dir.0.join("kws")).unwrap();
    fs::create_dir_all(dir.0.join("logs")).unwrap();
    dir.put("logs/rewarp.old.log", "2026-12-17 1\n");
    tidy(&dir.0);
    assert!(dir.has("logs/rewarp.log") && dir.has("logs/rewarp-2026-12-17.log"));
    assert!(dir.has("settings.json") && !dir.has("kws"));
    assert!(LEFTOVERS.iter().all(|name| !dir.has(name)));
}

#[test]
fn programs_are_told_apart() {
    assert!(is_test_program());
    assert!(!is_cargo_test_stem("rewarp-0123456789abcde"));
    assert!(!is_cargo_test_stem("Rewarp"));
    assert_eq!(program_from_stem("Rewarp-Recorder"), "recorder");
    assert_eq!(program_from_stem("Rewarp-SETUP-x64"), "installer");
    assert_eq!(program_from_stem("Rewarp"), "app");
}

#[test]
fn texts_are_put_together() {
    let name = describe_windows("Windows 10 Home", "24H2", "26100");
    assert_eq!(name, "Windows 11 Home 24H2 build 26100");
    assert!(describe_windows("Windows 10 Pro", "22H2", "19045").starts_with("Windows 10"));
    assert_eq!(
        describe_panic(Some("a.rs:1:2"), &"no"),
        "PANIC at a.rs:1:2: no"
    );
    assert_eq!(
        describe_panic(None, &7),
        "PANIC at unknown: non-string panic payload"
    );
}

#[test]
fn a_thread_that_is_writing_does_not_wait_for_itself() {
    let mark = WritingMark::set();
    assert!(mark.is_some());
    // Asking in vain must not end the first mark either.
    assert!(WritingMark::set().is_none() && WritingMark::set().is_none());
    drop(mark);
    assert!(WritingMark::set().is_some());
}
