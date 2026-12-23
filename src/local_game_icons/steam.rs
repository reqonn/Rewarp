//! Icons of games from Steam's own folders.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use image::{ImageReader, RgbaImage};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use super::normalize_game_name;

const KEEP_LIST: Duration = Duration::from_secs(5 * 60);
const MAX_PICTURE: u32 = 1024;

/// Steam's folders with games, its own first.
pub fn steam_libraries() -> Vec<PathBuf> {
    steam_folder().map_or_else(Vec::new, |steam| libraries(&steam))
}

/// The names of the installed games.
pub(super) fn names() -> Vec<String> {
    let games = steam_folder().map(|steam| installed_games(&steam));
    games.iter().flat_map(|games| games.iter()).map(|game| game.title.clone()).collect()
}

/// The picture Steam keeps for a game that is installed.
pub(super) fn cached_icon(game_name: &str) -> Option<RgbaImage> {
    let steam = steam_folder()?;
    let games = installed_games(&steam);
    let game = find_game(&games, game_name)?;
    icon_files(&steam, &game.id)
        .iter()
        .find_map(|file| read_picture(file))
}

fn steam_folder() -> Option<PathBuf> {
    [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ]
    .into_iter()
    .filter_map(|(root, key, value)| crate::win_ffi::reg_string(root, key, value))
    .filter(|path| !path.trim().is_empty())
    .map(|path| PathBuf::from(path.replace('/', "\\")))
    .find(|folder| folder.join("steamapps").is_dir() || folder.join("appcache").is_dir())
}

fn libraries(steam: &Path) -> Vec<PathBuf> {
    let list = ["steamapps", "config"]
        .iter()
        .find_map(|folder| read_text(&steam.join(folder).join("libraryfolders.vdf")))
        .unwrap_or_default();
    let mut found = vec![steam.to_path_buf()];
    let mut seen = vec![folder_key(steam)];
    for (key, value) in vdf_pairs(&list) {
        if !key.eq_ignore_ascii_case("path") || value.is_empty() {
            continue;
        }
        let folder = PathBuf::from(value.replace('/', "\\"));
        let key = folder_key(&folder);
        if !seen.contains(&key) {
            seen.push(key);
            found.push(folder);
        }
    }
    found
}

/// The same for two spellings of one folder.
fn folder_key(folder: &Path) -> String {
    let text = folder.to_string_lossy().to_lowercase().replace('/', "\\");
    text.trim_end_matches('\\').to_owned()
}

/// An installed game; name and folder are normalised.
#[derive(Debug, PartialEq)]
struct SteamGame {
    id: String,
    title: String,
    name: String,
    folder: String,
}

fn installed_games(steam: &Path) -> Arc<Vec<SteamGame>> {
    static LIST: Mutex<Option<(Instant, Arc<Vec<SteamGame>>)>> = Mutex::new(None);
    let kept = LIST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|(at, _)| at.elapsed() < KEEP_LIST)
        .map(|(_, games)| Arc::clone(games));
    if let Some(games) = kept {
        return games;
    }
    // Read without the lock; at worst two threads read the same files once.
    let games = Arc::new(read_games(&libraries(steam)));
    *LIST.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((Instant::now(), Arc::clone(&games)));
    games
}

fn read_games(libraries: &[PathBuf]) -> Vec<SteamGame> {
    libraries
        .iter()
        .filter_map(|library| library.join("steamapps").read_dir().ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let id = manifest_id(entry.file_name().to_str()?)?.to_owned();
            parse_manifest(id, &read_text(&entry.path())?)
        })
        .collect()
}

fn manifest_id(file_name: &str) -> Option<&str> {
    let id = file_name
        .strip_prefix("appmanifest_")?
        .strip_suffix(".acf")?;
    let digits = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    digits.then_some(id)
}

fn parse_manifest(id: String, text: &str) -> Option<SteamGame> {
    let pairs = vdf_pairs(text);
    let first = |wanted: &str| {
        pairs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.clone())
    };
    let title = first("name");
    let name = title.as_deref().map(normalize_game_name);
    let folder = first("installdir").as_deref().map(normalize_game_name);
    if name.is_none() && folder.is_none() {
        return None;
    }
    Some(SteamGame {
        id,
        title: title.unwrap_or_default(),
        name: name.unwrap_or_default(),
        folder: folder.unwrap_or_default(),
    })
}

fn find_game<'a>(games: &'a [SteamGame], game_name: &str) -> Option<&'a SteamGame> {
    let wanted = normalize_game_name(game_name);
    if wanted.chars().count() < 2 {
        return None;
    }
    games
        .iter()
        .find(|game| game.name == wanted)
        .or_else(|| games.iter().find(|game| game.folder == wanted))
}

/// Where the icon may be: the old place, then the new one.
fn icon_files(steam: &Path, id: &str) -> Vec<PathBuf> {
    let cache = steam.join("appcache").join("librarycache");
    let mut hashed: Vec<PathBuf> = cache
        .join(id)
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_hash_picture))
        .map(|entry| entry.path())
        .collect();
    hashed.sort();
    let mut files = vec![cache.join(format!("{id}_icon.jpg"))];
    files.append(&mut hashed);
    files
}

fn is_hash_picture(file_name: &str) -> bool {
    file_name
        .strip_suffix(".jpg")
        .is_some_and(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn read_picture(file: &Path) -> Option<RgbaImage> {
    // The size is read first, so a huge picture is never unpacked.
    let (width, height) = open_picture(file)?.into_dimensions().ok()?;
    if width.max(height) > MAX_PICTURE || width.min(height) == 0 {
        return None;
    }
    let picture = open_picture(file)?.decode().ok()?;
    Some(super::fit(picture.into_rgba8()))
}

fn open_picture(file: &Path) -> Option<ImageReader<BufReader<std::fs::File>>> {
    ImageReader::open(file).ok()?.with_guessed_format().ok()
}

fn read_text(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// All `"key" "value"` pairs of Valve's text format, whatever block they are in.
fn vdf_pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut key: Option<String> = None;
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '"' => {
                let word = vdf_word(&mut rest);
                match key.take() {
                    Some(key) => pairs.push((key, word)),
                    None => key = Some(word),
                }
            }
            // The word before a block is its name, not a key.
            '{' | '}' => key = None,
            _ => {}
        }
    }
    pairs
}

/// The rest of a quoted word; a backslash keeps the character after it.
fn vdf_word(rest: &mut std::str::Chars) -> String {
    let mut word = String::new();
    while let Some(c) = rest.next() {
        match c {
            '"' => break,
            '\\' => word.extend(rest.next()),
            _ => word.push(c),
        }
    }
    word
}

#[cfg(test)]
mod tests {
    use super::super::tests::Folder;
    use super::*;

    const LIBRARIES: &str = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		"path"
		"apps" { "730" "123" }
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
	"2" { "path" "d:/steamlibrary/" }
}"#;

    const MANIFEST: &str = r#"
"AppState"
{
	"appid"		"730"
	"name"		"Counter-Strike 2"
	"installdir"		"Counter-Strike Global Offensive"
	"UserConfig" { "name" "other" }
}"#;

    #[test]
    fn libraries_are_read_once_each() {
        let folder = Folder::new("libraries");
        for place in ["config", "steamapps"] {
            let paths: Vec<PathBuf> = {
                std::fs::create_dir_all(folder.0.join(place)).unwrap();
                std::fs::write(folder.0.join(place).join("libraryfolders.vdf"), LIBRARIES).unwrap();
                libraries(&folder.0)
            };
            assert_eq!(
                paths,
                [
                    folder.0.clone(),
                    PathBuf::from(r"C:\Program Files (x86)\Steam"),
                    PathBuf::from(r"D:\SteamLibrary"),
                ]
            );
        }
        let same = folder_key(Path::new(r"c:/program files (x86)/steam/"));
        assert_eq!(same, folder_key(Path::new(r"C:\Program Files (x86)\Steam")));
    }

    #[test]
    fn games_are_found_by_name_or_folder() {
        let folder = Folder::new("manifests");
        let apps = folder.0.join("steamapps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("appmanifest_730.acf"), MANIFEST).unwrap();
        std::fs::write(apps.join("appmanifest_x.acf"), MANIFEST).unwrap();
        let games = read_games(std::slice::from_ref(&folder.0));
        assert_eq!(games.len(), 1);
        for name in ["Counter Strike 2", "counter-strike global offensive"] {
            assert_eq!(find_game(&games, name).unwrap().id, "730", "{name}");
        }
        assert!(find_game(&games, "Valorant").is_none());
        assert!(find_game(&games, "2").is_none());
        assert!(find_game(&games, "").is_none());
    }

    #[test]
    fn broken_lists_do_no_harm() {
        for text in ["", "\"", "\"path\"", "\"path\" \"C:\\", "}}{{\"a\"{\"b\""] {
            vdf_pairs(text);
        }
        assert_eq!(vdf_pairs(r#""a" "b\"c""#), [("a".into(), "b\"c".into())]);
    }

    fn save_jpeg(file: &Path, width: u32, height: u32) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 10, 10]))
            .save_with_format(file, image::ImageFormat::Jpeg)
            .unwrap();
    }

    #[test]
    fn icons_are_found_in_both_places() {
        let folder = Folder::new("cache");
        let cache = folder.0.join(r"appcache\librarycache");
        let find = |id: &str| {
            icon_files(&folder.0, id)
                .iter()
                .find_map(|file| read_picture(file))
        };
        save_jpeg(&cache.join("10_icon.jpg"), 32, 32);
        assert_eq!(find("10").unwrap().dimensions(), (32, 32));
        save_jpeg(&cache.join("20").join("header.jpg"), 32, 32);
        assert!(find("20").is_none());
        let hash = "0123456789abcdef0123456789abcdef01234567";
        save_jpeg(&cache.join("20").join(format!("{hash}.jpg")), 256, 256);
        assert_eq!(find("20").unwrap().dimensions(), (128, 128));
        save_jpeg(&cache.join("30_icon.jpg"), 1025, 32);
        assert!(find("30").is_none());
    }
}
