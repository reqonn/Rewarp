//! Finds icons of games on this PC and keeps them as small PNG files.

mod epic;
mod exe_icon;
mod installed;
mod names;
mod steam;
mod window_icon;

pub use names::{installed_names, suggest, InstalledName};
pub use steam::steam_libraries;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use image::RgbaImage;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};

use crate::config::AppConfig;
use crate::game_finder::RunningGame;

const ICON_SIZE: i32 = 128;
const ASK_AGAIN: Duration = Duration::from_secs(10 * 60);
const MAX_FOLDER_ENTRIES: usize = 500;
/// Some games show their frame rate in the title, so it is another one all the
/// time.
const NAMES_PER_WINDOW: usize = 5;

/// Longest first, so that the whole ending is cut off.
const ANTI_CHEAT_ENDINGS: [&str; 4] = ["_battleye", "_eac_eos", "_eac", "_be"];
const ANTI_CHEAT_BEGINNINGS: [&str; 4] = [
    "easyanticheat",
    "start_protected_game",
    "beservice",
    "belauncher",
];
const BROWSERS: [&str; 11] = [
    "brave",
    "chrome",
    "msedge",
    "firefox",
    "opera",
    "opera_gx",
    "vivaldi",
    "arc",
    "zen",
    "librewolf",
    "waterfox",
];

/// False for names that stand for "no game".
pub fn is_fetchable_game(game_name: &str) -> bool {
    let name = game_name.trim();
    !name.is_empty()
        && !["desktop", "unknown", "general"]
            .iter()
            .any(|none| name.eq_ignore_ascii_case(none))
}

/// Saves the game's icon in the background: that of its program, or what can be
/// found without it.
pub fn queue_exe_icon(game: &RunningGame) {
    static QUEUE: Mutex<Queue> = Mutex::new(Queue {
        recent: Vec::new(),
        jobs: None,
    });
    if game.hwnd == 0 || !is_fetchable_game(&game.display_name) {
        return;
    }
    let job = Job {
        name: game.display_name.clone(),
        window: game.hwnd,
    };
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    if queue.is_new(&job) {
        queue.send(job);
    }
}

/// The icon file of a game: saved before, or found now by its name. Reads the
/// disk, so never call it from the UI thread.
pub fn resolve_local_icon(game_name: &str) -> Option<PathBuf> {
    if !is_fetchable_game(game_name) {
        return None;
    }
    let file = icon_file(&icon_folder(), game_name);
    if file.is_file() {
        return Some(file);
    }
    save_icon(&file, named_icon(game_name)?).then_some(file)
}

/// The icon of an installed game: from Steam, from Epic or from Windows' list.
fn named_icon(game_name: &str) -> Option<RgbaImage> {
    steam::cached_icon(game_name)
        .or_else(|| epic::icon(game_name))
        .or_else(|| installed::installed_program_icon(game_name, ICON_SIZE))
}

// ---- Background thread ----

struct Job {
    name: String,
    window: isize,
}

struct Queue {
    recent: Vec<(String, isize, Instant)>,
    jobs: Option<Sender<Job>>,
}

impl Queue {
    fn is_new(&mut self, job: &Job) -> bool {
        self.recent.retain(|(_, _, at)| at.elapsed() < ASK_AGAIN);
        let of_window = || self.recent.iter().filter(|(_, window, _)| *window == job.window);
        let is_new = of_window().all(|(name, _, _)| *name != job.name) && of_window().count() < NAMES_PER_WINDOW;
        if is_new {
            self.recent
                .push((job.name.clone(), job.window, Instant::now()));
        }
        is_new
    }

    fn send(&mut self, job: Job) {
        if self.jobs.is_none() {
            let (jobs, waiting) = channel();
            let started = std::thread::Builder::new()
                .name("game-icons".to_owned())
                .spawn(move || work(waiting));
            if started.is_err() {
                return;
            }
            self.jobs = Some(jobs);
        }
        // A failed send means the thread is gone; the next job starts a new one.
        if self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(job).is_err())
        {
            self.jobs = None;
        }
    }
}

fn work(jobs: Receiver<Job>) {
    // SAFETY: the pseudo handle of this thread is always valid.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
    let folder = icon_folder();
    for job in jobs {
        let program = crate::game_finder::shown_pid(job.window)
            .and_then(crate::game_finder::program_path);
        let file = icon_file(&folder, &job.name);
        if let Some(program) = &program {
            save_program_icon(&file, program);
        }
        if !file.is_file() {
            save_other_icon(&file, &job, program.as_deref());
        }
    }
}

/// Anti-cheat programs may keep everybody away from the game's own program. Its
/// name and its window have to do then.
fn save_other_icon(file: &Path, job: &Job, program: Option<&Path>) {
    let shows_game = program.is_none_or(|program| !is_browser(program) && !is_anti_cheat(program));
    let of_window = || if shows_game { window_icon::read(job.window) } else { None };
    if let Some(icon) = named_icon(&job.name).or_else(of_window) {
        save_icon(file, icon);
    }
}

/// Saves the game's own icon. One that is there already stays, unless it is the
/// logo of an anti-cheat program, which older versions saved by mistake.
fn save_program_icon(file: &Path, program: &Path) {
    let Some(game) = own_program(program) else {
        return;
    };
    let exists = file.is_file();
    if exists && !shows_anti_cheat_logo(file, &game) {
        return;
    }
    if let Some(icon) = extract_file_icon(&game, 0, ICON_SIZE) {
        save_icon(file, icon);
    }
}

// ---- Anti-cheat programs and browsers ----

fn program_name(program: &Path) -> Option<String> {
    let is_exe = program.extension()?.eq_ignore_ascii_case("exe");
    is_exe.then(|| Some(program.file_stem()?.to_str()?.to_lowercase()))?
}

fn is_anti_cheat(program: &Path) -> bool {
    program_name(program).is_some_and(|name| {
        ANTI_CHEAT_ENDINGS.iter().any(|end| name.ends_with(end))
            || ANTI_CHEAT_BEGINNINGS
                .iter()
                .any(|start| name.starts_with(start))
    })
}

/// The icon of any program, for a list of them.
pub fn program_icon(file: &Path, size: i32) -> Option<RgbaImage> {
    exe_icon::read_icon(file, 0, size)
}

fn is_browser(program: &Path) -> bool {
    program_name(program).is_some_and(|name| BROWSERS.contains(&name.as_str()))
}

/// The game itself for its anti-cheat program, else the program as it is.
fn own_program(program: &Path) -> Option<PathBuf> {
    if is_anti_cheat(program) {
        game_beside(program)
    } else {
        Some(program.to_path_buf())
    }
}

/// `Game.exe` for `Game_EAC.exe`, if it is there.
fn game_beside(anti_cheat: &Path) -> Option<PathBuf> {
    let name = program_name(anti_cheat)?;
    let game = ANTI_CHEAT_ENDINGS
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .filter(|game| !game.is_empty())?;
    let game = anti_cheat.with_file_name(format!("{game}.exe"));
    (game.is_file() && !is_anti_cheat(&game)).then_some(game)
}

fn shows_anti_cheat_logo(icon_file: &Path, game: &Path) -> bool {
    let entries = game.parent().and_then(|folder| folder.read_dir().ok());
    let mut programs = entries
        .into_iter()
        .flatten()
        .take(MAX_FOLDER_ENTRIES)
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_anti_cheat(path))
        .peekable();
    if programs.peek().is_none() {
        return false;
    }
    let Ok(saved) = image::open(icon_file) else {
        return false;
    };
    let saved = saved.into_rgba8();
    programs
        .filter_map(|program| extract_file_icon(&program, 0, ICON_SIZE))
        .any(|logo| logo == saved)
}

/// The icon of a program or icon file. A browser is never a game, so its icon
/// is refused here, where every way to an icon file passes.
fn extract_file_icon(file: &Path, index: i32, size: i32) -> Option<RgbaImage> {
    if is_browser(file) {
        return None;
    }
    exe_icon::read_icon(file, index, size)
}

// ---- Files and names ----

fn icon_folder() -> PathBuf {
    AppConfig::rewarp_folder().join("game_icons").join("local")
}

fn icon_file(folder: &Path, game_name: &str) -> PathBuf {
    folder.join(format!("{}.png", icon_name(game_name)))
}

/// Existing files are found by this name, so it must never change.
fn icon_name(game_name: &str) -> String {
    let game_name = game_name.trim();
    let mut plain = String::with_capacity(game_name.len());
    for part in game_name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
    {
        if !plain.is_empty() {
            plain.push('_');
        }
        plain.push_str(&part.to_ascii_lowercase());
    }
    if game_name.is_ascii() && !plain.is_empty() {
        return plain;
    }
    if plain.is_empty() {
        plain.push_str("game");
    }
    format!("{plain}_{:08x}", fnv1a(game_name.to_lowercase().as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}

/// Letters and digits only, in lower case, to compare names from two sources.
fn normalize_game_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Writes beside the target and renames, since the window and the recorder may
/// save the same icon at the same time.
fn save_icon(file: &Path, icon: RgbaImage) -> bool {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let icon = fit(icon);
    if let Some(folder) = file.parent() {
        if std::fs::create_dir_all(folder).is_err() {
            return false;
        }
    }
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let temporary = file.with_extension(format!("{}-{number}.tmp", std::process::id()));
    let saved = icon
        .save_with_format(&temporary, image::ImageFormat::Png)
        .is_ok()
        && std::fs::rename(&temporary, file).is_ok();
    if !saved {
        let _ = std::fs::remove_file(&temporary);
    }
    saved
}

fn fit(icon: RgbaImage) -> RgbaImage {
    let size = ICON_SIZE.unsigned_abs();
    if icon.width() <= size && icon.height() <= size {
        return icon;
    }
    image::imageops::resize(&icon, size, size, image::imageops::FilterType::CatmullRom)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An own empty folder that is removed at the end.
    pub(super) struct Folder(pub PathBuf);

    impl Folder {
        pub(super) fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("rewarp-icons-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn windows_program(name: &str) -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(name)
    }

    fn open(file: &Path) -> RgbaImage {
        image::open(file).unwrap().into_rgba8()
    }

    #[test]
    fn names_without_a_game_are_not_fetched() {
        for name in ["", "  ", "Desktop", " unknown ", "GENERAL"] {
            assert!(!is_fetchable_game(name), "{name}");
        }
        assert!(is_fetchable_game("Hades"));
    }

    #[test]
    fn names_are_compared_by_letters_and_digits() {
        assert_eq!(normalize_game_name("Counter-Strike 2"), "counterstrike2");
        assert_eq!(normalize_game_name("  ELDEN RING™ "), "eldenring");
        assert_eq!(normalize_game_name("Baldur's Gate 3"), "baldursgate3");
        assert_eq!(normalize_game_name("原神"), "原神");
    }

    #[test]
    fn icon_names_stay_the_same() {
        assert_eq!(icon_name("Counter-Strike 2"), "counter_strike_2");
        assert_eq!(icon_name("  --Hades!! "), "hades");
        // FNV-1a's published value for "a", and one worked out from it.
        assert_eq!(fnv1a(b"a"), 0xe40c_292c);
        assert_eq!(fnv1a(b"foobar"), 0xbf9c_f968);
        let hash = fnv1a("elden ring™".as_bytes());
        assert_eq!(icon_name(" ELDEN RING™ "), format!("elden_ring_{hash:08x}"));
        assert!(icon_name("原神").starts_with("game_"));
        assert_ne!(icon_name("原神"), icon_name("鳴潮"));
        assert!(icon_name("!!!").starts_with("game_"));
        assert_eq!(
            icon_file(Path::new("x"), "Counter-Strike 2"),
            Path::new(r"x\counter_strike_2.png")
        );
    }

    #[test]
    fn anti_cheat_programs_are_known() {
        for name in [
            "Game_EAC_EOS.exe",
            "game_eac.EXE",
            "Game_BE.exe",
            "game_BattlEye.exe",
            "EasyAntiCheat_EOS_Setup.exe",
            "start_protected_game.exe",
            "BEService_x64.exe",
            "BELauncher.exe",
        ] {
            assert!(is_anti_cheat(Path::new(name)), "{name}");
        }
        for name in ["Game.exe", "maybe.exe", "game_eac.dll"] {
            assert!(!is_anti_cheat(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn game_icon_is_saved_when_its_starter_is_seen() {
        let folder = Folder::new("starter");
        let game = folder.0.join("Game.exe");
        let starter = folder.0.join("Game_EAC_EOS.exe");
        std::fs::copy(windows_program("explorer.exe"), &game).unwrap();
        std::fs::copy(windows_program("regedit.exe"), &starter).unwrap();
        let own = extract_file_icon(&game, 0, ICON_SIZE).unwrap();
        let logo = extract_file_icon(&starter, 0, ICON_SIZE).unwrap();
        assert_ne!(own, logo);

        let file = folder.0.join("icons").join("game.png");
        save_program_icon(&file, &starter);
        assert_eq!(open(&file), own);

        for seen in [&starter, &game] {
            assert!(save_icon(&file, logo.clone()));
            save_program_icon(&file, seen);
            assert_eq!(open(&file), own);
        }

        // Any other icon stays.
        let other = RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        assert!(save_icon(&file, other.clone()));
        save_program_icon(&file, &game);
        assert_eq!(open(&file), other);
        let left = file.parent().unwrap().read_dir().unwrap().count();
        assert_eq!(left, 1, "no temporary files");
    }

    #[test]
    fn a_starter_without_its_game_saves_nothing() {
        let folder = Folder::new("alone");
        let file = folder.0.join("icon.png");
        for name in ["Game_EAC.exe", "start_protected_game.exe"] {
            let starter = folder.0.join(name);
            std::fs::copy(windows_program("regedit.exe"), &starter).unwrap();
            save_program_icon(&file, &starter);
            assert!(!file.exists(), "{name}");
        }
    }

    #[test]
    fn a_browser_icon_is_never_saved() {
        let folder = Folder::new("browser");
        let file = folder.0.join("icon.png");
        for name in BROWSERS {
            let program = folder.0.join(format!("{}.EXE", name.to_uppercase()));
            std::fs::copy(windows_program("explorer.exe"), &program).unwrap();
            save_program_icon(&file, &program);
            assert!(!file.exists(), "{name}");
        }
        let starter = folder.0.join("chrome_eac.exe");
        std::fs::copy(windows_program("regedit.exe"), &starter).unwrap();
        save_program_icon(&file, &starter);
        assert!(!file.exists());
    }

    #[test]
    fn a_name_nobody_knows_and_no_window_give_nothing() {
        let folder = Folder::new("unknown");
        let file = folder.0.join("icon.png");
        let job = Job { name: "No game is called this 7431".to_owned(), window: 0 };
        save_other_icon(&file, &job, None);
        assert!(!file.exists());
    }

    #[test]
    fn same_name_and_window_is_asked_once() {
        let mut queue = Queue {
            recent: Vec::new(),
            jobs: None,
        };
        let job = |name: &str, window| Job {
            name: name.to_owned(),
            window,
        };
        assert!(queue.is_new(&job("Hades", 1)));
        assert!(!queue.is_new(&job("Hades", 1)));
        assert!(queue.is_new(&job("Hades", 2)));
        assert!(queue.is_new(&job("Celeste", 1)));
    }

    #[test]
    fn a_title_that_always_changes_is_not_asked_for_ever() {
        let mut queue = Queue { recent: Vec::new(), jobs: None };
        let mut asked = |window, fps: usize| queue.is_new(&Job { name: format!("Quake - {fps} FPS"), window });
        assert_eq!((0..200).filter(|fps| asked(1, *fps)).count(), NAMES_PER_WINDOW);
        assert!(asked(2, 0));
    }

    #[test]
    fn large_icons_are_made_smaller() {
        assert_eq!(fit(RgbaImage::new(300, 200)).dimensions(), (128, 128));
        assert_eq!(fit(RgbaImage::new(64, 32)).dimensions(), (64, 32));
    }
}
