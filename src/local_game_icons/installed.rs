//! Icon source 3: Windows' installed-programs list.
//!
//! Games from launchers other than Steam (Riot, Epic, Battle.net, EA, ...)
//! register an entry under the `Uninstall` keys with a `DisplayName`, usually
//! a `DisplayIcon` and often an `InstallLocation`. The game name is matched
//! against `DisplayName` (exact first, then "starts with"), and the icon is
//! taken, in order of preference, from:
//!
//! 1. `DisplayIcon`, when its file is named after the game;
//! 2. an exe under `InstallLocation` named after the game (two folders deep,
//!    so `VALORANT\live\VALORANT.exe` is found);
//! 3. `DisplayIcon` otherwise, unless it is an uninstaller or a launcher
//!    (a Riot or Epic logo is worse than the letter badge).
//!
//! Runs on the UI's icon worker thread; the registry list is cached.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use image::RgbaImage;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ,
};

use super::{extract_file_icon, normalize_game_name};
use crate::win_ffi::{reg_number, reg_string};

/// How long the parsed registry list is reused.
const INDEX_TTL: Duration = Duration::from_secs(5 * 60);
/// Most `DisplayName` matches tried per game.
const MAX_MATCHES: usize = 3;
/// Most directory entries looked at under one `InstallLocation`.
const MAX_SCAN_ENTRIES: usize = 4000;
/// Folder levels below `InstallLocation` searched for the game's exe.
const MAX_SCAN_DEPTH: usize = 2;

/// Launcher / store clients whose icon must never stand in for a game.
const LAUNCHER_STEMS: &[&str] = &[
    "riotclientservices",
    "riotclient",
    "epicgameslauncher",
    "battlenet",
    "battlenetlauncher",
    "eadesktop",
    "origin",
    "upc",
    "uplay",
    "ubisoftconnect",
    "steam",
    "galaxyclient",
    "rockstargameslauncher",
    "bethesdanetlauncher",
    "amazongames",
    "playnite",
];

/// Words that, after the game name, mark a different program
/// ("Valorant Launcher", "Foo Dedicated Server").
const NON_GAME_SUFFIXES: &[&str] = &[
    "launcher", "uninstall", "updater", "server", "editor", "sdk", "tools", "redist",
    "benchmark", "soundtrack", "demo",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Program {
    name: String,
    /// A part of something else, which Windows does not list.
    hidden: bool,
    name_norm: String,
    display_icon: Option<String>,
    install_location: Option<PathBuf>,
}

/// The names of all programs Windows lists.
pub(super) fn names() -> Vec<String> {
    cached_programs().iter().filter(|p| !p.hidden).map(|p| p.name.clone()).collect()
}

/// The icon of an installed program whose name matches `game_name`.
pub(super) fn installed_program_icon(game_name: &str, size: i32) -> Option<RgbaImage> {
    let target = normalize_game_name(game_name);
    if target.len() < 2 {
        return None;
    }
    let programs = cached_programs();
    for program in matching_programs(&programs, &target) {
        for (path, index) in icon_candidates(program, &target) {
            if !path.is_file() {
                continue;
            }
            if let Some(img) = extract_file_icon(&path, index, size) {
                return Some(img);
            }
            if index != 0 {
                if let Some(img) = extract_file_icon(&path, 0, size) {
                    return Some(img);
                }
            }
        }
    }
    None
}

fn cached_programs() -> Arc<Vec<Program>> {
    static INDEX: OnceLock<Mutex<Option<(Instant, Arc<Vec<Program>>)>>> = OnceLock::new();
    let mut slot = INDEX
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match slot.as_ref() {
        Some((at, list)) if at.elapsed() < INDEX_TTL => list.clone(),
        _ => {
            let list = Arc::new(read_programs());
            *slot = Some((Instant::now(), list.clone()));
            list
        }
    }
}

/// Programs whose name matches, best first: exact matches, then names that
/// start with the game's name (shortest first), skipping launchers, servers
/// and the like.
fn matching_programs<'a>(programs: &'a [Program], target: &str) -> Vec<&'a Program> {
    let mut exact: Vec<&Program> = programs.iter().filter(|p| p.name_norm == target).collect();
    if target.len() >= 4 {
        let mut prefixed: Vec<&Program> = programs
            .iter()
            .filter(|p| {
                p.name_norm.len() > target.len()
                    && p.name_norm.starts_with(target)
                    && !NON_GAME_SUFFIXES
                        .iter()
                        .any(|w| p.name_norm[target.len()..].contains(w))
            })
            .collect();
        prefixed.sort_by_key(|p| p.name_norm.len());
        exact.extend(prefixed);
    }
    exact.truncate(MAX_MATCHES);
    exact
}

/// Icon files to try for one program, best first.
fn icon_candidates(program: &Program, target: &str) -> Vec<(PathBuf, i32)> {
    let icon = program
        .display_icon
        .as_deref()
        .and_then(parse_display_icon)
        .filter(|(p, _)| !is_uninstaller(p));
    let mut out = Vec::new();
    let icon_named_after_game = icon
        .as_ref()
        .is_some_and(|(p, _)| stem_matches_game(&file_stem_norm(p), target));
    if icon_named_after_game {
        out.extend(icon.clone());
    }
    let dir = program.install_location.clone().or_else(|| {
        icon.as_ref()
            .and_then(|(p, _)| p.parent().map(Path::to_path_buf))
    });
    if let Some(exe) = dir.and_then(|d| find_game_exe(&d, target)) {
        if !out.iter().any(|(p, _)| p == &exe) {
            out.push((exe, 0));
        }
    }
    if let Some((path, index)) = icon {
        if !icon_named_after_game && !is_launcher(&path) {
            out.push((path, index));
        }
    }
    out
}

/// Parses a `DisplayIcon` value: `C:\x\game.exe`, `C:\x\game.exe,0`,
/// `"C:\x\game.exe",-101` or `C:\x\game.ico`. Returns the file and the icon
/// index (0 when none is given).
fn parse_display_icon(raw: &str) -> Option<(PathBuf, i32)> {
    let s = raw.trim();
    let (path, index) = if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let tail = rest[end + 1..].trim();
        let index = match tail.strip_prefix(',') {
            Some(i) => i.trim().parse().ok()?,
            None => 0,
        };
        (&rest[..end], index)
    } else {
        match s.rsplit_once(',') {
            Some((p, i)) => match i.trim().parse::<i32>() {
                Ok(n) => (p, n),
                Err(_) => (s, 0),
            },
            None => (s, 0),
        }
    };
    let path = path.trim().trim_matches('"').trim();
    if path.is_empty() {
        return None;
    }
    // Riot writes `C:/ProgramData/...`; the shell APIs want backslashes.
    let path = PathBuf::from(path.replace('/', "\\"));
    let ext_ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("ico") || e.eq_ignore_ascii_case("dll")
    });
    ext_ok.then_some((path, index))
}

fn file_stem_norm(path: &Path) -> String {
    path.file_stem()
        .map(|s| normalize_game_name(&s.to_string_lossy()))
        .unwrap_or_default()
}

/// `VALORANT.exe` or `VALORANT-Win64-Shipping.exe` for "Valorant".
fn stem_matches_game(stem_norm: &str, target: &str) -> bool {
    !target.is_empty() && stem_norm.starts_with(target)
}

/// `unins000.exe`, `uninstall.exe`, `Uninstaller.exe`, msiexec.
fn is_uninstaller(path: &Path) -> bool {
    let stem = file_stem_norm(path);
    stem.starts_with("unins") || stem.contains("uninstall") || stem == "msiexec"
}

fn is_launcher(path: &Path) -> bool {
    let stem = file_stem_norm(path);
    LAUNCHER_STEMS.contains(&stem.as_str()) || stem.contains("launcher")
}

/// The exe under `dir` (at most [`MAX_SCAN_DEPTH`] folders down) named after
/// the game: an exact name beats a prefix (`VALORANT.exe` over
/// `VALORANT-Win64-Shipping.exe`), then the shallower one wins.
fn find_game_exe(dir: &Path, target: &str) -> Option<PathBuf> {
    let mut best: Option<((u8, usize, usize), PathBuf)> = None;
    let mut level = vec![dir.to_path_buf()];
    let mut seen = 0_usize;
    for depth in 0..=MAX_SCAN_DEPTH {
        let mut next = Vec::new();
        for d in &level {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_SCAN_ENTRIES {
                    return best.map(|(_, p)| p);
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if ft.is_dir() {
                    next.push(path);
                    continue;
                }
                let is_exe = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
                if !is_exe || is_uninstaller(&path) {
                    continue;
                }
                let stem = file_stem_norm(&path);
                if !stem_matches_game(&stem, target)
                    || ["crash", "report", "setup", "launcher"]
                        .iter()
                        .any(|w| stem[target.len()..].contains(w))
                {
                    continue;
                }
                let rank = (u8::from(stem != target), depth, stem.len());
                if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                    best = Some((rank, path));
                }
            }
        }
        if best.as_ref().is_some_and(|((exact, _, _), _)| *exact == 0) {
            break;
        }
        level = next;
    }
    best.map(|(_, p)| p)
}

fn read_programs() -> Vec<Program> {
    const ROOTS: [(bool, &str); 3] = [
        (true, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (true, "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (false, "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
    ];
    let mut out = Vec::new();
    for (machine, root) in ROOTS {
        let hive = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        for sub in subkey_names(hive, root) {
            let key = format!("{root}\\{sub}");
            let Some(name) = reg_string(hive, &key, "DisplayName") else {
                continue;
            };
            let name_norm = normalize_game_name(&name);
            if name_norm.len() < 2 {
                continue;
            }
            let install_location = reg_string(hive, &key, "InstallLocation")
                .map(|s| s.trim().trim_matches('"').replace('/', "\\"))
                .map(|s| s.trim_end_matches('\\').to_owned())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let program = Program {
                name,
                hidden: reg_number(hive, &key, "SystemComponent") == Some(1),
                name_norm,
                display_icon: reg_string(hive, &key, "DisplayIcon"),
                install_location,
            };
            if !out.contains(&program) {
                out.push(program);
            }
        }
    }
    out
}

fn subkey_names(hive: HKEY, path: &str) -> Vec<String> {
    let path_w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(hive, PCWSTR(path_w.as_ptr()), 0, KEY_READ, &mut key) };
    if rc != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names = Vec::new();
    for i in 0..20_000_u32 {
        let mut buf = [0_u16; 256];
        let mut len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                key,
                i,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        if rc == ERROR_SUCCESS && len > 0 {
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, icon: Option<&str>, dir: Option<&Path>) -> Program {
        Program {
            name: name.to_owned(),
            hidden: false,
            name_norm: normalize_game_name(name),
            display_icon: icon.map(str::to_owned),
            install_location: dir.map(Path::to_path_buf),
        }
    }

    #[test]
    fn parses_display_icon_forms() {
        let p = |s: &str| parse_display_icon(s);
        assert_eq!(
            p(r"C:\Games\Foo\foo.exe"),
            Some((PathBuf::from(r"C:\Games\Foo\foo.exe"), 0))
        );
        assert_eq!(
            p(r"C:\Games\Foo\foo.exe,2"),
            Some((PathBuf::from(r"C:\Games\Foo\foo.exe"), 2))
        );
        assert_eq!(
            p(r#""C:\Program Files\Foo, Inc\foo.exe",-101"#),
            Some((PathBuf::from(r"C:\Program Files\Foo, Inc\foo.exe"), -101))
        );
        assert_eq!(
            p(r#"  "C:\Riot Games\Riot Client\RiotClientServices.exe"  "#),
            Some((PathBuf::from(r"C:\Riot Games\Riot Client\RiotClientServices.exe"), 0))
        );
        assert_eq!(
            p(r"C:\Games\Foo\foo.ico"),
            Some((PathBuf::from(r"C:\Games\Foo\foo.ico"), 0))
        );
        assert_eq!(
            p("C:/ProgramData/Riot Games/Metadata/valorant.live/valorant.live.ico"),
            Some((
                PathBuf::from(r"C:\ProgramData\Riot Games\Metadata\valorant.live\valorant.live.ico"),
                0
            ))
        );
        assert_eq!(p(r"C:\Games\Foo\readme.txt"), None);
        assert_eq!(p(""), None);
        assert_eq!(p(r#""""#), None);
    }

    #[test]
    fn spots_uninstallers_and_launchers() {
        assert!(is_uninstaller(Path::new(r"C:\Games\Foo\unins000.exe")));
        assert!(is_uninstaller(Path::new(r"C:\Games\Foo\Uninstall Foo.exe")));
        assert!(!is_uninstaller(Path::new(r"C:\Games\Foo\foo.exe")));
        assert!(is_launcher(Path::new(r"C:\Riot Games\Riot Client\RiotClientServices.exe")));
        assert!(is_launcher(Path::new(r"C:\Games\Foo\FooLauncher.exe")));
        assert!(!is_launcher(Path::new(r"C:\Riot Games\VALORANT\live\VALORANT.exe")));
    }

    #[test]
    fn prefers_exact_name_and_skips_non_games() {
        let programs = vec![
            program("Valorant Launcher", None, None),
            program("Diablo IV (Battle.net)", None, None),
            program("VALORANT", None, None),
            program("Diablo IV", None, None),
            program("Satisfactory Dedicated Server", None, None),
        ];
        let names = |game: &str| -> Vec<String> {
            matching_programs(&programs, &normalize_game_name(game))
                .into_iter()
                .map(|p| p.name_norm.clone())
                .collect()
        };
        assert_eq!(names("Valorant"), vec!["valorant"]);
        assert_eq!(names("Diablo IV"), vec!["diabloiv", "diabloivbattlenet"]);
        assert!(names("Satisfactory").is_empty());
        // Too short for a prefix match.
        assert!(names("Dia").is_empty());
    }

    #[test]
    fn launcher_display_icon_loses_to_game_exe() {
        let root = std::env::temp_dir().join(format!("rewarp_icon_test_{}", std::process::id()));
        let live = root.join("VALORANT").join("live");
        std::fs::create_dir_all(live.join("ShooterGame")).unwrap();
        std::fs::write(live.join("VALORANT.exe"), b"").unwrap();
        std::fs::write(live.join("ShooterGame").join("VALORANT-Win64-Shipping.exe"), b"").unwrap();
        std::fs::write(live.join("VALORANTCrashHandler.exe"), b"").unwrap();

        let riot = r"C:\Riot Games\Riot Client\RiotClientServices.exe";
        let target = normalize_game_name("Valorant");
        let with_dir = program("VALORANT", Some(riot), Some(&root.join("VALORANT")));
        assert_eq!(
            icon_candidates(&with_dir, &target),
            vec![(live.join("VALORANT.exe"), 0)]
        );
        // A launcher icon alone is no icon at all.
        let no_dir = program("VALORANT", Some(riot), None);
        assert!(icon_candidates(&no_dir, &target).is_empty());
        // An icon named after the game is taken first; a neutral one last.
        let own = live.join("VALORANT.exe").to_string_lossy().into_owned();
        let own_icon = program("VALORANT", Some(&format!("\"{own}\",0")), None);
        assert_eq!(icon_candidates(&own_icon, &target)[0], (live.join("VALORANT.exe"), 0));
        let other = program("VALORANT", Some(r"C:\Games\x\game.ico"), Some(&live));
        assert_eq!(
            icon_candidates(&other, &target),
            vec![
                (live.join("VALORANT.exe"), 0),
                (PathBuf::from(r"C:\Games\x\game.ico"), 0)
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_installed_programs_without_panicking() {
        let _ = read_programs();
    }}
