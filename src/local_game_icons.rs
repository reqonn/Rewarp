//! Game icons that need no network and no API key.
//!
//! Three local sources, all written once as PNGs under
//! `<app data>\game_icons\local\<slug>.png`:
//!
//! 1. The game's own executable. The daemon calls [`queue_exe_icon`] for each
//!    detected game; a single low-priority background thread pulls the icon
//!    out of the exe (`PrivateExtractIconsW`) the first time that game is seen.
//! 2. Steam's local library cache, for games that are installed through Steam
//!    but not running. The game name is matched against the `name` /
//!    `installdir` of `steamapps\appmanifest_*.acf` in every Steam library.
//! 3. Windows' installed-programs list (the `Uninstall` registry keys), for
//!    games from other launchers (Riot, Epic, Battle.net, ...). See
//!    `installed.rs`.
//!
//! The UI never calls into this module on the paint path: its icon worker
//! thread calls [`resolve_local_icon`] and hands back a decoded image.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::RgbaImage;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

use crate::config::AppConfig;
use crate::game_detector::{game_program_path, DetectedGame};
use crate::win_ffi::{reg_string, window_pid};

mod installed;

/// Edge length of icons pulled from an exe. Big enough for HiDPI badges.
const EXE_ICON_PX: i32 = 128;
/// How long the daemon waits before it looks at a game it has already
/// handled again (covers the user wiping the icon cache).
const REQUEUE_AFTER: Duration = Duration::from_secs(10 * 60);
/// How long the parsed Steam manifests are reused.
const STEAM_INDEX_TTL: Duration = Duration::from_secs(5 * 60);

/// False for the placeholders that are not games (desktop, unknown).
pub fn is_fetchable_game(game_name: &str) -> bool {
    let trimmed = game_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !matches!(lower.as_str(), "desktop" | "unknown" | "general")
}

/// File-name-safe form of a game name; names with non-ASCII letters get a hash.
fn game_slug(game_name: &str) -> String {
    let mut slug = String::with_capacity(game_name.len());
    let mut has_non_ascii = false;
    for ch in game_name.trim().chars() {
        if !ch.is_ascii() {
            has_non_ascii = true;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() || has_non_ascii {
        let mut h: u32 = 0x811c_9dc5;
        for b in game_name.trim().to_lowercase().as_bytes() {
            h ^= u32::from(*b);
            h = h.wrapping_mul(0x0100_0193);
        }
        let base = if trimmed.is_empty() { "game" } else { trimmed };
        format!("{base}_{h:08x}")
    } else {
        trimmed.to_owned()
    }
}

/// Where the icon taken from a game's exe (or Steam's cache) is stored.
pub fn local_icon_path_for_game(game_name: &str) -> PathBuf {
    AppConfig::app_data_dir()
        .join("game_icons")
        .join("local")
        .join(format!("{}.png", game_slug(game_name)))
}

/// Letters and digits only, lowercased: "Counter-Strike 2" -> "counterstrike2".
/// Used to match detected game names against Steam manifest names.
pub fn normalize_game_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Daemon side: make sure the icon of a detected game exists on disk. Returns
/// at once; the work runs on one low-priority background thread, and each game
/// is looked at no more than once every ten minutes.
pub fn queue_exe_icon(game: &DetectedGame) {
    if game.hwnd == 0 || !is_fetchable_game(&game.display_name) {
        return;
    }
    // Per window: some games open another program's window first.
    static SEEN: OnceLock<Mutex<HashMap<(String, isize), Instant>>> = OnceLock::new();
    {
        let mut seen = SEEN
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if seen
            .get(&(game.display_name.clone(), game.hwnd))
            .is_some_and(|t| t.elapsed() < REQUEUE_AFTER)
        {
            return;
        }
        seen.retain(|_, t| t.elapsed() < REQUEUE_AFTER);
        seen.insert((game.display_name.clone(), game.hwnd), Instant::now());
    }
    static JOBS: OnceLock<Mutex<mpsc::Sender<(String, isize)>>> = OnceLock::new();
    let tx = JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(String, isize)>();
        let _ = std::thread::Builder::new()
            .name("game-icons".to_owned())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                }
                while let Ok((name, hwnd)) = rx.recv() {
                    if let Some(exe) = window_pid(hwnd).and_then(game_program_path) {
                        save_icon_of(&exe, &local_icon_path_for_game(&name));
                    }
                }
            });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send((game.display_name.clone(), game.hwnd));
    }
}

/// Saves the icon of the game `exe` belongs to, unless there is one already.
/// An anti-cheat program that starts the game has its own logo: it is never
/// saved, and replaced where an older version saved it.
fn save_icon_of(exe: &Path, out: &Path) {
    let guard = if is_anti_cheat(exe) { Some(exe.to_path_buf()) } else { neighbours(exe).into_iter().find(|p| is_anti_cheat(p)) };
    if out.exists() {
        let logo = guard.as_ref().and_then(|g| extract_exe_icon(g, EXE_ICON_PX));
        let saved = logo.is_some().then(|| image::open(out).ok()).flatten().map(|i| i.to_rgba8());
        if logo.is_none() || saved != logo {
            return;
        }
        let _ = std::fs::remove_file(out);
    }
    let game = if is_anti_cheat(exe) { protected_game(exe) } else { Some(exe.to_path_buf()) };
    if let Some(img) = game.and_then(|g| extract_exe_icon(&g, EXE_ICON_PX)) {
        let _ = save_png(&img, out);
    }
}

fn stem_of(exe: &Path) -> String {
    exe.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

const GUARD_ENDINGS: [&str; 4] = ["_eac_eos", "_eac", "_be", "_battleye"];

fn is_anti_cheat(exe: &Path) -> bool {
    let stem = stem_of(exe);
    GUARD_ENDINGS.iter().any(|e| stem.ends_with(e))
        || ["easyanticheat", "start_protected_game", "beservice", "belauncher"].iter().any(|n| stem.starts_with(n))
}

/// The other programs in the same folder.
fn neighbours(exe: &Path) -> Vec<PathBuf> {
    let files = exe.parent().and_then(|dir| std::fs::read_dir(dir).ok());
    let paths = files.into_iter().flatten().flatten().take(500).map(|f| f.path());
    paths.filter(|p| p != exe && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))).collect()
}

/// "Game_EAC.exe" starts "Game.exe" next to it.
fn protected_game(guard: &Path) -> Option<PathBuf> {
    let stem = stem_of(guard);
    let game = GUARD_ENDINGS.iter().find_map(|e| stem.strip_suffix(e))?;
    neighbours(guard).into_iter().find(|p| stem_of(p) == game)
}

/// UI worker side: the local icon for `game_name`, if there is one. Checks the
/// exe icon written by the daemon, then Steam's library cache, then the
/// installed-programs list (copying a hit into the local folder so the next
/// lookup is a single file check).
/// Touches the disk, so call it from a background thread only.
pub fn resolve_local_icon(game_name: &str) -> Option<PathBuf> {
    if !is_fetchable_game(game_name) {
        return None;
    }
    let out = local_icon_path_for_game(game_name);
    if out.exists() {
        return Some(out);
    }
    if let Some(src) = steam_icon_for_game(game_name) {
        if let Some(p) = save_image_file(&src, &out) {
            return Some(p);
        }
    }
    let img = installed::installed_program_icon(game_name, EXE_ICON_PX)?;
    save_png(&img, &out)
}

/// Copies an image file (Steam's jpg) into the cache as a PNG, scaled down to
/// [`EXE_ICON_PX`] when larger.
fn save_image_file(src: &Path, out: &Path) -> Option<PathBuf> {
    let img = image::open(src).ok()?;
    if img.width() > 1024 || img.height() > 1024 {
        return None;
    }
    let mut rgba = img.to_rgba8();
    if rgba.width() > EXE_ICON_PX as u32 || rgba.height() > EXE_ICON_PX as u32 {
        rgba = image::imageops::resize(
            &rgba,
            EXE_ICON_PX as u32,
            EXE_ICON_PX as u32,
            FilterType::CatmullRom,
        );
    }
    save_png(&rgba, out)
}

fn save_png(img: &RgbaImage, out: &Path) -> Option<PathBuf> {
    let parent = out.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    let tmp = out.with_extension(format!("png.tmp.{}", std::process::id()));
    if img.save_with_format(&tmp, image::ImageFormat::Png).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(out.to_path_buf())
}

/// Pulls the main icon out of an exe as RGBA at `size` x `size`. Returns None
/// when the exe has no icon of its own (we never want Windows' generic one).
fn extract_exe_icon(exe: &Path, size: i32) -> Option<RgbaImage> {
    extract_file_icon(exe, 0, size)
}

/// [`extract_exe_icon`] for any file PrivateExtractIconsW reads (.exe, .dll,
/// .ico). `index` follows the `DisplayIcon` convention: zero or positive is
/// the n-th icon, negative is a resource id.
fn extract_file_icon(exe: &Path, index: i32, size: i32) -> Option<RgbaImage> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = exe.as_os_str().encode_wide().collect();
    if wide.len() >= 260 {
        return None;
    }
    let mut name = [0_u16; 260];
    name[..wide.len()].copy_from_slice(&wide);
    let mut icons = [HICON::default(); 1];
    let mut ids = [0_u32; 1];
    let got = unsafe {
        PrivateExtractIconsW(&name, index, size, size, Some(&mut icons), Some(ids.as_mut_ptr()), 0)
    };
    if got == 0 || got == u32::MAX || icons[0].is_invalid() {
        return None;
    }
    let img = unsafe { hicon_to_rgba(icons[0]) };
    unsafe {
        let _ = DestroyIcon(icons[0]);
    }
    img
}

unsafe fn bitmap_bgra(hdc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0_u8; w as usize * h as usize * 4];
    let lines = GetDIBits(
        hdc,
        bmp,
        0,
        h as u32,
        Some(buf.as_mut_ptr().cast()),
        &mut info,
        DIB_RGB_COLORS,
    );
    (lines == h).then_some(buf)
}

unsafe fn hicon_to_rgba(icon: HICON) -> Option<RgbaImage> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let color = info.hbmColor;
    let mask = info.hbmMask;
    let result = (|| {
        if color.is_invalid() {
            return None;
        }
        let mut bm = BITMAP::default();
        if GetObjectW(
            color,
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || h <= 0 || w > 512 || h > 512 {
            return None;
        }
        let hdc = GetDC(HWND::default());
        if hdc.is_invalid() {
            return None;
        }
        let bgra = bitmap_bgra(hdc, color, w, h);
        // Old-style icons carry no alpha; their transparency is in the mask.
        let needs_mask = bgra
            .as_ref()
            .is_some_and(|b| b.chunks_exact(4).all(|p| p[3] == 0));
        let mask_bits = if needs_mask && !mask.is_invalid() {
            bitmap_bgra(hdc, mask, w, h)
        } else {
            None
        };
        ReleaseDC(HWND::default(), hdc);
        let mut px = bgra?;
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            p.swap(0, 2);
            if needs_mask {
                let transparent = mask_bits
                    .as_ref()
                    .is_some_and(|m| m[i * 4] != 0);
                p[3] = if transparent { 0 } else { 255 };
            }
        }
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            return None;
        }
        RgbaImage::from_raw(w as u32, h as u32, px)
    })();
    if !color.is_invalid() {
        let _ = DeleteObject(color);
    }
    if !mask.is_invalid() {
        let _ = DeleteObject(mask);
    }
    result
}

// ---------------------------------------------------------------- Steam ---

#[derive(Debug, Clone, PartialEq, Eq)]
struct SteamApp {
    appid: String,
    name_norm: String,
    dir_norm: String,
}

struct SteamIndex {
    root: PathBuf,
    apps: Vec<SteamApp>,
}

fn steam_icon_for_game(game_name: &str) -> Option<PathBuf> {
    static INDEX: OnceLock<Mutex<Option<(Instant, Arc<SteamIndex>)>>> = OnceLock::new();
    let index = {
        let mut slot = INDEX
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some((at, idx)) if at.elapsed() < STEAM_INDEX_TTL => idx.clone(),
            _ => {
                let idx = Arc::new(build_steam_index()?);
                *slot = Some((Instant::now(), idx.clone()));
                idx
            }
        }
    };
    let appid = find_steam_appid(&index.apps, game_name)?;
    steam_cached_icon(&index.root, &appid)
}

fn find_steam_appid(apps: &[SteamApp], game_name: &str) -> Option<String> {
    let target = normalize_game_name(game_name);
    if target.len() < 2 {
        return None;
    }
    apps.iter()
        .find(|a| a.name_norm == target)
        .or_else(|| apps.iter().find(|a| a.dir_norm == target))
        .map(|a| a.appid.clone())
}

/// Steam's library folders on this PC, its own folder first. Empty without
/// Steam.
pub fn steam_libraries() -> Vec<PathBuf> {
    let Some(root) = steam_root() else { return Vec::new() };
    let mut libs = vec![root.clone()];
    for vdf in [
        root.join("steamapps").join("libraryfolders.vdf"),
        root.join("config").join("libraryfolders.vdf"),
    ] {
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            for lib in parse_library_paths(&text) {
                if !libs.iter().any(|l| paths_equal(l, &lib)) {
                    libs.push(lib);
                }
            }
            break;
        }
    }
    libs
}

fn build_steam_index() -> Option<SteamIndex> {
    let libs = steam_libraries();
    let root = libs.first()?.clone();
    let mut apps = Vec::new();
    for lib in libs {
        let Ok(rd) = std::fs::read_dir(lib.join("steamapps")) else {
            continue;
        };
        for entry in rd.flatten() {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            let Some(appid) = file
                .strip_prefix("appmanifest_")
                .and_then(|s| s.strip_suffix(".acf"))
            else {
                continue;
            };
            if appid.is_empty() || !appid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Some(app) = parse_app_manifest(appid, &text) {
                apps.push(app);
            }
        }
    }
    Some(SteamIndex { root, apps })
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// `"key"   "value"` on one VDF line, with `\\` unescaped.
fn vdf_pair(line: &str) -> Option<(&str, String)> {
    let mut parts = line.trim().split('"').filter(|s| !s.trim().is_empty());
    let key = parts.next()?;
    let value = parts.next()?;
    Some((key, value.replace("\\\\", "\\")))
}

fn parse_library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(vdf_pair)
        .filter(|(k, _)| k.eq_ignore_ascii_case("path"))
        .map(|(_, v)| PathBuf::from(v))
        .collect()
}

fn parse_app_manifest(appid: &str, acf: &str) -> Option<SteamApp> {
    let mut name = None;
    let mut dir = None;
    for (k, v) in acf.lines().filter_map(vdf_pair) {
        if name.is_none() && k.eq_ignore_ascii_case("name") {
            name = Some(v);
        } else if dir.is_none() && k.eq_ignore_ascii_case("installdir") {
            dir = Some(v);
        }
    }
    let name_norm = normalize_game_name(&name?);
    let dir_norm = dir.map(|d| normalize_game_name(&d)).unwrap_or_default();
    Some(SteamApp {
        appid: appid.to_owned(),
        name_norm,
        dir_norm,
    })
}

/// Steam keeps the small app icon either as `<appid>_icon.jpg` (older
/// clients) or as `<appid>\<sha1>.jpg` (2024+ clients).
fn steam_cached_icon(root: &Path, appid: &str) -> Option<PathBuf> {
    let cache = root.join("appcache").join("librarycache");
    let flat = cache.join(format!("{appid}_icon.jpg"));
    if flat.is_file() {
        return Some(flat);
    }
    std::fs::read_dir(cache.join(appid))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let ext_ok = p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jpg"));
            let stem_ok = p
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            ext_ok && stem_ok && p.is_file()
        })
}

fn steam_root() -> Option<PathBuf> {
    let candidates = [
        (HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"),
    ];
    for (hive, key, value) in candidates {
        if let Some(p) = reg_string(hive, key, value) {
            let p = PathBuf::from(p.replace('/', "\\"));
            if p.join("steamapps").is_dir() || p.join("appcache").is_dir() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names_for_matching() {
        assert_eq!(normalize_game_name("Counter-Strike 2"), "counterstrike2");
        assert_eq!(normalize_game_name("  ELDEN RING™ "), "eldenring");
        assert_eq!(normalize_game_name("Baldur's Gate 3"), "baldursgate3");
    }

    #[test]
    fn the_anti_cheat_logo_is_never_the_icon_of_a_game() {
        let dir = std::env::temp_dir().join(format!("rewarp-icons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let windir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
        let (game, guard, out) = (dir.join("Game-Shipping.exe"), dir.join("Game-Shipping_EAC_EOS.exe"), dir.join("game.png"));
        std::fs::copy(windir.join("explorer.exe"), &game).unwrap();
        std::fs::copy(windir.join("regedit.exe"), &guard).unwrap();
        let icon = |exe: &Path| extract_exe_icon(exe, EXE_ICON_PX).unwrap();
        let saved = || image::open(&out).unwrap().to_rgba8();
        assert!(is_anti_cheat(&guard) && !is_anti_cheat(&game));

        save_icon_of(&guard, &out);
        assert!(saved() == icon(&game), "started by the anti-cheat");
        save_png(&icon(&guard), &out).unwrap();
        save_icon_of(&game, &out);
        assert!(saved() == icon(&game), "a wrong one is replaced");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn local_icon_file_name_uses_slug() {
        let p = local_icon_path_for_game("Counter-Strike 2");
        assert_eq!(p.file_name().unwrap(), "counter_strike_2.png");
        assert_eq!(p.parent().unwrap().file_name().unwrap(), "local");
    }

    #[test]
    fn extracts_icon_from_system_exe() {
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        let exe = PathBuf::from(windir).join("explorer.exe");
        let img = extract_exe_icon(&exe, EXE_ICON_PX).expect("explorer.exe has an icon");
        assert_eq!(img.dimensions(), (EXE_ICON_PX as u32, EXE_ICON_PX as u32));
        assert!(img.pixels().any(|p| p.0[3] == 255));
        assert!(img.pixels().any(|p| p.0[3] == 0), "background should be transparent");
    }

    #[test]
    fn parses_steam_library_folders() {
        let vdf = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
}"#;
        assert_eq!(
            parse_library_paths(vdf),
            vec![
                PathBuf::from("C:\\Program Files (x86)\\Steam"),
                PathBuf::from("D:\\SteamLibrary")
            ]
        );
    }

    #[test]
    fn matches_manifest_by_name_or_installdir() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}";
        let app = parse_app_manifest("730", acf).unwrap();
        let apps = vec![app];
        assert_eq!(find_steam_appid(&apps, "Counter Strike 2").as_deref(), Some("730"));
        assert_eq!(
            find_steam_appid(&apps, "Counter-Strike Global Offensive").as_deref(),
            Some("730")
        );
        assert_eq!(find_steam_appid(&apps, "Valorant"), None);
    }
}
