//! Sends the log to the Rewarp team, only when somebody presses Send. It goes
//! to the Rewarp Discord bot, which posts it in a private channel.
//!
//! The code is open, so nothing here is secret. The bot only takes real logs
//! that cost their sender about a second of work (see `proof`), and only a
//! few per hour.

use std::os::windows::process::CommandExt;
use std::path::Path;

use serde_json::json;

const REPORT_URL: &str = "https://bot-production-4779a9a1.up.railway.app/report";
/// Leading zero bits of the proof; the bot asks for the same.
const DIFFICULTY: u32 = 20;
/// What is sent at most: the end of the log, where the problem is.
const MOST_LOG: usize = 900_000;
pub const MOST_NOTE: usize = 1_000;
const NO_WINDOW: u32 = 0x0800_0000;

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
    let read = |name: &str| std::fs::read(dir.join(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let (old, now) = (read("rewarp.old.log"), read("rewarp.log"));
    let whole = if now.len() < MOST_LOG { format!("{old}{now}") } else { now };
    let log = scrub(tail(&whole, MOST_LOG), &private_words());
    let graphics = log
        .lines()
        .rev()
        .find_map(|l| l.split_once("[hardware] ").map(|(_, rest)| rest.split(" (").next().unwrap_or(rest).to_owned()))
        .unwrap_or_default();
    Prepared { log, windows: crate::log::windows_name(), graphics }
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

/// The user folder and the Windows user name of this PC.
fn private_words() -> Vec<(String, &'static str)> {
    let mut words = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").map(|h| h.to_string_lossy().into_owned()) {
        words.push((home.replace('/', "\\"), "%USERPROFILE%"));
        words.push((home.replace('\\', "/"), "%USERPROFILE%"));
    }
    if let Some(name) = std::env::var_os("USERNAME").map(|n| n.to_string_lossy().into_owned()) {
        // A very short name would also hit ordinary words.
        if name.chars().count() >= 3 {
            words.push((name, "<user>"));
        }
    }
    words
}

/// What people named their clips, and lines saying what a file is called.
const NAMED: [&str; 6] = ["Saved clip: ", "Recording saved: ", "Renamed clip to ", "Exported edited clip: ", "Edited clip saved: ", "Screenshot saved: "];

/// Takes out the user name, the user folder and clip names.
pub fn scrub(log: &str, private: &[(String, &str)]) -> String {
    let mut out = String::with_capacity(log.len());
    for line in log.split_inclusive('\n') {
        let mut line = line.to_owned();
        for (word, instead) in private {
            line = replace_ignoring_case(&line, word, instead);
        }
        if let Some(start) = NAMED.iter().find_map(|n| line.find(n).map(|i| i + n.len())) {
            let end = if line.ends_with('\n') { "\n" } else { "" };
            line = format!("{}<name>{end}", &line[..start]);
        }
        out.push_str(&line);
    }
    out
}

fn replace_ignoring_case(text: &str, word: &str, instead: &str) -> String {
    if word.is_empty() {
        return text.to_owned();
    }
    let (low_text, low_word) = (text.to_lowercase(), word.to_lowercase());
    // Lowercase can change lengths outside ASCII; then only exact matches.
    if low_text.len() != text.len() || low_word.len() != word.len() {
        return text.replace(word, instead);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in low_text.match_indices(&low_word) {
        if i < last || !text.is_char_boundary(i) || !text.is_char_boundary(i + word.len()) {
            continue;
        }
        out.push_str(&text[last..i]);
        out.push_str(instead);
        last = i + word.len();
    }
    out.push_str(&text[last..]);
    out
}

fn sha256(data: &[u8]) -> [u8; 32] {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut hash = [0_u8; 32];
    // SAFETY: a fixed algorithm and buffers of the right size.
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    hash
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
    let stamp = crate::win_ffi::unix_now_secs();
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
    });
    let file = std::env::temp_dir().join(format!("rewarp-report-{}.json", std::process::id()));
    std::fs::write(&file, body.to_string()).map_err(|e| format!("report file: {e}"))?;
    let sent = post(&file);
    let _ = std::fs::remove_file(&file);
    match &sent {
        Ok(()) => crate::log::info("report", "log sent"),
        Err((_, why)) => crate::log::warn("report", &format!("log not sent: {why}")),
    }
    sent.map_err(|(said, _)| said)
}

/// On failure: what to tell, and what curl said.
fn post(file: &Path) -> Result<(), (String, String)> {
    let out = std::process::Command::new(crate::win_ffi::system_exe("curl.exe"))
        .args(["-fsS", "--proto", "=https", "-A", "Rewarp", "--max-time", "40"])
        .args(["-H", "Content-Type: application/json"])
        .arg("--data-binary")
        .arg(format!("@{}", file.display()))
        .args(["--", REPORT_URL])
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| ("Couldn't send. Check your internet connection.".to_owned(), format!("curl: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let said = if why.contains("429") { "Too many reports right now. Try again later." } else { "Couldn't send. Check your internet connection." };
    Err((said.to_owned(), why))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_words_and_clip_names_are_taken_out() {
        let private = vec![(r"C:\Users\Deltu".to_owned(), "%USERPROFILE%"), ("deltu".to_owned(), "<user>")];
        let log = "2026-12-21 17:00:38 WARN  recorder [library] all clips are missing in c:\\users\\DELTU\\Desktop\\vid\n\
                   2026-12-21 17:00:39 INFO  recorder [event] Saved clip: deltu's ace on Bind\n\
                   2026-12-21 17:00:40 INFO  app      [start] Rewarp 2.1.2 app starting\n";
        let clean = scrub(log, &private);
        assert!(clean.contains(r"missing in %USERPROFILE%\Desktop\vid"), "{clean}");
        assert!(clean.contains("Saved clip: <name>\n"), "{clean}");
        assert!(!clean.to_lowercase().contains("deltu"), "{clean}");
        assert!(clean.ends_with("app starting\n"));
    }

    #[test]
    fn the_end_of_a_long_log_is_kept_from_a_line_start() {
        let log = "aaaa\nbbbb\ncccc\n";
        assert_eq!(tail(log, 7), "cccc\n");
        assert_eq!(tail(log, 100), log);
    }

    #[test]
    fn the_proof_matches_what_the_bot_checks() {
        let nonce = proof(1_800_000_000, "log", "note");
        let digest = hex(&sha256(b"log\nnote"));
        let hash = sha256(format!("1800000000:{nonce}:{digest}").as_bytes());
        assert!(zero_bits(&hash) >= DIFFICULTY);
        assert_eq!(zero_bits(&[0, 0x1f]), 11);
    }

    /// Sends a made-up report to the bot. It answers 503 while no channel is
    /// set, which still shows the report was taken.
    #[test]
    #[ignore]
    fn the_bot_takes_a_report() {
        let log = "2026-12-21 21:00:00 INFO  app      [start] a test report, please ignore\n".to_owned();
        let report = Prepared { log, windows: "Windows 11 test".into(), graphics: "test".into() };
        let t = std::time::Instant::now();
        let sent = send(&report, "test", false);
        let said = std::fs::read_to_string(std::env::temp_dir().join("rewarp.log")).unwrap_or_default();
        let last = said.lines().rev().find(|l| l.contains("[report]")).unwrap_or("").to_owned();
        println!("{sent:?} in {:?}; {last}", t.elapsed());
    }
}
