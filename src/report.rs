//! Sends the log to the Rewarp team, only when somebody presses Send. It goes
//! to rewarp.app, which passes it on to the Rewarp Discord bot. That posts it in a
//! private channel.
//!
//! The code is open, so nothing here is secret. The bot only takes real logs
//! that cost their sender about a second of work (see `proof`), and only a
//! few per hour.

mod pc;
mod private;

pub use private::without_name;

use std::path::Path;

use serde_json::json;

use crate::https::Fail;
use crate::win32::hex;

const REPORT_URL: &str = "https://rewarp.app/report";
/// Leading zero bits of the proof; the bot asks for the same.
const DIFFICULTY: u32 = 20;
/// What is sent at most: the newest part of the last week of logs. The bot
/// takes up to 7 MB.
const MOST_LOG: usize = 6_500_000;
pub const MOST_NOTE: usize = 1_000;

/// The log as it would be sent, with what it says about this PC.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub log: String,
    pub windows: String,
    pub graphics: String,
}

/// Reads the log and takes out what is private. Reads files; call it off the
/// UI thread.
pub fn prepare() -> Prepared {
    let dir = crate::log::log_dir();
    let week = std::time::Duration::from_secs(crate::log::KEEP_DAYS * 24 * 3600);
    let mut files: Vec<_> = crate::log::old_logs(&dir)
        .into_iter()
        .filter(|(_, at, _)| at.elapsed().map_or(true, |age| age <= week))
        .map(|(path, _, _)| path)
        .collect();
    files.push(crate::log::log_path());
    let mut whole = String::new();
    for file in files {
        if let Ok(bytes) = std::fs::read(file) {
            whole.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    let config = crate::config::AppConfig::read_from(&crate::config::AppConfig::rewarp_folder());
    let private = private::Private::of(&whole, &config);
    let log = private.scrub(tail(&whole, MOST_LOG));
    let graphics = graphics_in(&log);
    let windows = crate::log::windows_name();
    let head = private.scrub(&summary(&config, &windows, &graphics, &log));
    Prepared { log: format!("{head}\n{log}"), windows, graphics }
}

/// The graphics card the recorder found, else the one the player uses.
fn graphics_in(log: &str) -> String {
    let lines = || log.lines().rev();
    let hardware = lines().find_map(|l| l.split_once("[hardware] ").map(|(_, rest)| rest.split(" (").next().unwrap_or(rest).to_owned()));
    let player = || lines().find_map(|l| l.split_once("renderer=").map(|(_, rest)| rest.split(&['/', ','][..]).next().unwrap_or(rest).to_owned()));
    hardware.or_else(player).unwrap_or_default()
}

fn is_crash(line: &str) -> bool {
    line.contains("PANIC") || line.contains("] CRASH 0x")
}

/// The first day of a log and the last one. Not every line begins with a day:
/// some entries have more than one line.
fn days_of(log: &str) -> (String, String) {
    let day = |line: &str| crate::log::leading_day(line.as_bytes()).map(str::to_owned);
    (log.lines().find_map(day).unwrap_or_default(), log.lines().rev().find_map(day).unwrap_or_default())
}

/// What a report starts with: this PC, the settings, the clips, and which
/// days the log covers.
fn summary(config: &crate::config::AppConfig, windows: &str, graphics: &str, log: &str) -> String {
    let clips = Path::new(&config.library.folder);
    let free = crate::library::room_on_drive(clips).map_or("unknown".to_owned(), |b| format!("{:.0} GB", b as f64 / 1e9));
    let drive = config.library.folder.chars().take(2).collect::<String>();
    let (first, last) = days_of(log);
    let crashes = log.lines().filter(|l| is_crash(l)).count();
    let problems = log.lines().filter(|l| l.contains(" ERROR ") || l.contains(" WARN ")).count();
    let store = if crate::store::is_store_app() { " (Store)" } else { "" };
    let recorder = std::env::current_exe().map(|me| me.with_file_name(crate::ipc::RECORDER_EXE)).unwrap_or_default();
    let with_windows = if crate::win32::is_start_with_windows_enabled(&recorder) { "yes" } else { "no" };
    [
        format!("Rewarp {}{store} report, made {}", env!("CARGO_PKG_VERSION"), crate::log::now_text()),
        format!("Sender: {} (a random code, the same in each report of this PC)", sender_code()),
        format!("Windows: {windows}"),
        format!("Graphics: {graphics}"),
        format!("Cards and screens: {}", pc::cards_and_screens().join("; ")),
        format!("Starts with Windows: {with_windows}"),
        format!("Clips folder: on {drive}, {free} free"),
        format!("Log: {first} to {last}, {problems} warnings or errors, {crashes} crashes"),
        format!("Last crash: {}", log.lines().rev().find(|l| is_crash(l)).unwrap_or("none")),
        format!("Settings: {}", settings(config)),
        "-".repeat(72),
    ]
    .join("\n")
}

/// The settings as one line, without folders, device names, titles of windows
/// and other things that say who somebody is.
pub fn settings(config: &crate::config::AppConfig) -> String {
    let Ok(mut all) = serde_json::to_value(config) else { return String::new() };
    // Named one by one, so say here when a new setting is private.
    let private = [
        "/library/folder", "/library/folders", "/library/trashed", "/sound/output", "/sound/mic/device",
        "/video/screen", "/app/discord_id", "/cloud/address", "/cloud/region", "/cloud/bucket", "/cloud/key_id",
        "/cloud/folder", "/cloud/public_address",
    ];
    for place in private {
        if let Some(value) = all.pointer_mut(place) {
            let set = !(value.is_null() || value.as_str() == Some("") || value.as_array().is_some_and(Vec::is_empty));
            *value = serde_json::Value::from(if set { "set" } else { "default" });
        }
    }
    // Which sounds were replaced, but not with which files.
    if let Some(own) = all.pointer_mut("/app/own_sounds").and_then(serde_json::Value::as_array_mut) {
        own.iter_mut().for_each(|sound| *sound = sound["sound"].take());
    }
    // Games we do not know are called what their window says.
    if let Some(games) = all.get_mut("games") {
        private::without_titles(games);
    }
    if let Some(all) = all.as_object_mut() {
        all.remove("window");
    }
    all.to_string()
}

/// What changed between two settings, like `video.fps: 60 -> 120`.
pub fn settings_changes(old: &crate::config::AppConfig, new: &crate::config::AppConfig) -> String {
    fn compare(place: &str, old: &serde_json::Value, new: &serde_json::Value, found: &mut Vec<String>) {
        match new {
            _ if old == new => {}
            serde_json::Value::Object(group) if old.is_object() => {
                for (key, value) in group {
                    let inner = if place.is_empty() { key.clone() } else { format!("{place}.{key}") };
                    compare(&inner, &old[key], value, found);
                }
            }
            _ => found.push(format!("{place}: {old} -> {new}")),
        }
    }
    let parse = |c| serde_json::from_str(&settings(c)).unwrap_or_default();
    let mut found = Vec::new();
    compare("", &parse(old), &parse(new), &mut found);
    found.join(", ")
}

/// The last `most` bytes, from the start of a line.
fn tail(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut from = text.len() - most;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let rest = &text[from..];
    rest.find('\n').map_or(rest, |i| &rest[i + 1..])
}

/// A random id made once on this PC. It says nothing about the PC or who
/// uses it; it only lets the bot put reports from one PC in one thread.
fn pc_id() -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let file = crate::config::AppConfig::rewarp_folder().join("report_id");
    let known = std::fs::read_to_string(&file).unwrap_or_default().trim().to_owned();
    if known.len() == 32 && known.bytes().all(|b| b.is_ascii_hexdigit()) {
        return known;
    }
    let mut bytes = [0_u8; 16];
    // SAFETY: fills the buffer it is given.
    if unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_err() {
        return String::new();
    }
    let id = hex(&bytes);
    let _ = std::fs::write(&file, &id);
    id
}

/// A short code for this PC that goes with every report, so that reports of
/// one person can be told apart from others. Made from a random number, so it
/// says nothing about who they are. The bot works it out in the same way.
pub fn sender_code() -> String {
    code_of(&pc_id())
}

fn code_of(id: &str) -> String {
    if id.is_empty() {
        return "?".to_owned();
    }
    hex(&sha256(format!("code:{id}").as_bytes()))[..6].to_uppercase()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    crate::win32::sha256(data).unwrap_or_default()
}

fn zero_bits(hash: &[u8]) -> u32 {
    let mut bits = 0;
    for b in hash {
        if *b == 0 {
            bits += 8;
        } else {
            return bits + b.leading_zeros();
        }
    }
    bits
}

/// The counter that makes the hash of the report start with enough zero
/// bits: about a million tries, a second or so.
pub fn proof(stamp: i64, log: &str, note: &str) -> u64 {
    let digest = hex(&sha256(format!("{log}\n{note}").as_bytes()));
    let mut input = String::with_capacity(96);
    (0..)
        .find(|nonce| {
            use std::fmt::Write;
            input.clear();
            let _ = write!(input, "{stamp}:{nonce}:{digest}");
            zero_bits(&sha256(input.as_bytes())) >= DIFFICULTY
        })
        .unwrap_or(0)
}

/// Sends it. Takes a second or two; call it off the UI thread.
pub fn send(report: &Prepared, note: &str, crash: bool) -> Result<(), String> {
    let note: String = note.trim().chars().take(MOST_NOTE).collect();
    let stamp = crate::win32::unix_time();
    let nonce = proof(stamp, &report.log, &note);
    let body = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "windows": report.windows.chars().take(100).collect::<String>(),
        "graphics": report.graphics.chars().take(120).collect::<String>(),
        "crash": crash,
        "note": note,
        "log": report.log,
        "stamp": stamp,
        "nonce": nonce.to_string(),
        "pc": pc_id(),
    });
    let sent = post(body.to_string().as_bytes());
    match &sent {
        Ok(()) => crate::log::info("report", "log sent"),
        Err((_, why)) => crate::log::warn("report", &format!("log not sent: {why}")),
    }
    sent.map_err(|(said, _)| said)
}

/// On failure: what to tell, and what went wrong.
fn post(body: &[u8]) -> Result<(), (String, String)> {
    crate::https::post_json(REPORT_URL, body, 40).map_err(|fail| (words_for(&fail).to_owned(), fail.to_string()))
}

fn words_for(fail: &Fail) -> &'static str {
    match fail {
        Fail::Status(429) => "Too many reports right now. Try again later.",
        // Mostly the time in it is too far off.
        Fail::Status(400) => "Couldn't send. Check the date and time on your PC.",
        Fail::Status(_) => "Couldn't send right now. Try again later.",
        _ => "Couldn't send. Check your internet connection.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_say_nothing_about_who_it_is() {
        use crate::config::{AppConfig, AppSettings, CloudSettings, LibrarySettings, OwnSound, UiSound};
        let who = "marlo".to_owned();
        let own_sounds = vec![OwnSound { sound: UiSound::ALL[0], name: who.clone(), file: format!("{who}.mp3") }];
        let config = AppConfig {
            library: LibrarySettings { folder: who.clone(), folders: vec![who.clone()], ..Default::default() },
            app: AppSettings { discord_id: who.clone(), own_sounds, ..Default::default() },
            cloud: CloudSettings {
                address: format!("https://{who}.example.com"),
                region: who.clone(),
                bucket: who.clone(),
                key_id: who.clone(),
                folder: who.clone(),
                public_address: format!("https://clips.{who}.com"),
                new_clips_from: 5,
            },
            ..Default::default()
        };
        let sent = settings(&config);
        assert!(!sent.contains(&who), "{sent}");
        assert!(sent.contains(r#""bucket":"set""#) && sent.contains(r#""new_clips_from":5"#), "{sent}");
        assert!(sent.contains(&format!(r#""own_sounds":["{:?}"]"#, UiSound::ALL[0])), "{sent}");
    }

    #[test]
    fn lines_without_a_day_say_nothing_about_the_days() {
        let log = "the end of an entry\n2026-12-21 17:00:38 INFO  a\n1234-1234猫\n2026-12-22 08:00:00 WARN  b\n1234-1234猫\n";
        assert_eq!(days_of(log), ("2026-12-21".into(), "2026-12-22".into()));
        assert_eq!(days_of("nothing"), Default::default());
    }

    #[test]
    fn a_report_that_is_refused_says_why() {
        let said = [Fail::Status(429), Fail::Status(400), Fail::Status(503), Fail::Windows(12_029)].map(|fail| words_for(&fail));
        for (words, part) in said.iter().zip(["Too many", "date and time", "Try again later", "internet"]) {
            assert!(words.contains(part), "{words}");
        }
    }

    #[test]
    fn both_kinds_of_crash_are_counted() {
        assert!(is_crash("2026-12-29 21:05:32 ERROR app      [ui] PANIC at src/a.rs:1:1: b"));
        assert!(is_crash("2026-12-29 21:05:32 ERROR recorder [recorder] CRASH 0xc0000005 in nvwgf2umx.dll+0x1; starting again"));
        assert!(!is_crash("2026-12-29 21:05:32 INFO  recorder [event] A crash of the game"));
    }

    #[test]
    fn the_end_of_a_long_log_is_kept_from_a_line_start() {
        let log = "aaaa\nbbbb\ncccc\n";
        assert_eq!(tail(log, 7), "cccc\n");
        assert_eq!(tail(log, 100), log);
    }

    /// The bot has the same test.
    #[test]
    fn the_code_of_a_pc_is_the_one_the_bot_shows() {
        assert_eq!(code_of("0123456789abcdef0123456789abcdef"), "AF08AA");
        assert_eq!(code_of(""), "?");
    }

    #[test]
    fn the_proof_matches_what_the_bot_checks() {
        let nonce = proof(1_800_000_000, "log", "note");
        let digest = hex(&sha256(b"log\nnote"));
        let hash = sha256(format!("1800000000:{nonce}:{digest}").as_bytes());
        assert!(zero_bits(&hash) >= DIFFICULTY);
        assert_eq!(zero_bits(&[0, 0x1f]), 11);
    }

    /// What this PC would send: the start, its size, and nothing private.
    #[test]
    #[ignore]
    fn what_this_pc_sends() {
        let report = prepare();
        report.log.lines().take(7).for_each(|l| println!("{}", &l[..l.len().min(400)]));
        println!("{} lines, {} KB; graphics: {}", report.log.lines().count(), report.log.len() / 1024, report.graphics);
        let name = std::env::var("USERNAME").unwrap().to_lowercase();
        assert!(!report.log.to_lowercase().contains(&name));
    }

    /// Sends what this PC would send, as a test.
    #[test]
    #[ignore]
    fn the_bot_takes_a_report() {
        let mut report = prepare();
        // A test has no log of its own, and the bot takes nothing without one.
        report.log.push_str("\n2026-01-01 00:00:00 INFO  app      [report] a test\n");
        let t = std::time::Instant::now();
        let sent = send(&report, "Testing reports from one PC going into one thread.", false);
        let said = std::fs::read_to_string(std::env::temp_dir().join("rewarp.log")).unwrap_or_default();
        let last = said.lines().rev().find(|l| l.contains("[report]")).unwrap_or("").to_owned();
        println!("{sent:?} in {:?}; {last}", t.elapsed());
    }
}
