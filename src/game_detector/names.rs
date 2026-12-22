//! Which windows are games, and what they are called.

use super::*;

/// What Unreal adds to the names of its programs, longest first.
const BUILD_SUFFIXES: [&str; 6] = ["-win64-shipping", "_win64_shipping", "-shipping", "_shipping", "-win64", "_win64"];

/// Longest name shown for a game.
const NAME_MOST: usize = 36;

/// Windows of Windows itself; never a game, whatever the user's lists say.
const SHELL: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Windows of other programs that can fill the screen: Explorer, consoles,
/// store apps, browsers and what is built like one.
const NOT_GAMES: [&str; 10] = [
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "CabinetWClass",
    "ConsoleWindowClass",
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "ApplicationFrameWindow",
    "Windows.UI.Core.CoreWindow",
    "Chrome_WidgetWin_1",
    "MozillaWindowClass",
    "TaskManagerWindow",
];

/// The dialogs of Windows, which any program can open.
const DIALOG: &str = "#32770";

/// Browsers. Their windows carry the titles of pages, also pages about games.
const BROWSERS: [&str; 11] = [
    "brave", "chrome", "msedge", "firefox", "opera", "opera_gx", "vivaldi", "arc", "zen", "librewolf", "waterfox",
];

pub(super) fn is_browser(exe: &str) -> bool {
    BROWSERS.iter().any(|b| b.eq_ignore_ascii_case(bare_name(exe)))
}

/// Pop-ups of Windows that come to the front for a moment (taskbar, Snipping
/// Tool), and programs that are often next to games.
const NOT_GAME_TITLES: [&str; 14] = [
    "taskbarextendeduiflyout",
    "snipping tool",
    "xaml explorer",
    "program manager",
    "notification center",
    "visual studio",
    "antigravity",
    "discord",
    "spotify",
    "epic games launcher",
    "riot client",
    "obs studio",
    "bloxstrap",
    "fishstrap",
];

/// Games known by the title of their window.
const KNOWN: [(&str, &str); 14] = [
    ("valorant", "Valorant"),
    ("fortnite", "Fortnite"),
    ("counter-strike 2", "CS2"),
    ("minecraft", "Minecraft"),
    ("spider-man", "Spider-Man"),
    ("rocket league", "Rocket League"),
    ("apex legends", "Apex Legends"),
    ("overwatch", "Overwatch 2"),
    ("league of legends", "League of Legends"),
    ("grand theft auto v", "GTA V"),
    ("gta v", "GTA V"),
    ("elden ring", "Elden Ring"),
    ("cyberpunk 2077", "Cyberpunk 2077"),
    ("roblox", "Roblox"),
];

/// The windows game engines make.
const ENGINES: [&str; 9] = [
    "UnrealWindow",
    "UnityWndClass",
    "RiotWindowClass",
    "Valve001",
    "SDL_app",
    "GLFW30",
    "CryENGINE",
    "LWJGL",
    "WINDOWSCLIENT",
];

/// An entry of the user's lists: a path becomes the file name.
pub fn normalize_game_entry(raw: &str) -> String {
    raw.trim().rsplit(['\\', '/']).next().unwrap_or_default().trim().to_owned()
}

/// `name` without ".exe" and without what Unreal adds.
fn bare_name(name: &str) -> &str {
    let without = |s: &str, end: &str| {
        let cut = s.len().checked_sub(end.len())?;
        s.get(cut..)?.eq_ignore_ascii_case(end).then_some(cut)
    };
    let name = without(name, ".exe").map_or(name, |cut| &name[..cut]);
    BUILD_SUFFIXES.iter().find_map(|end| without(name, end)).map_or(name, |cut| &name[..cut])
}

/// "My_Game-Win64-Shipping.exe" as "My Game".
pub(super) fn clean_display_name(entry: &str) -> String {
    let name = normalize_game_entry(entry);
    let words = bare_name(&name).replace(['-', '_'], " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = if words.is_empty() { name } else { words };
    shown.chars().take(NAME_MOST).collect()
}

/// Only the letters and digits that tell one name from another.
fn token(raw: &str) -> String {
    let name = normalize_game_entry(raw).to_ascii_lowercase();
    bare_name(&name).chars().filter(char::is_ascii_alphanumeric).collect()
}

/// Whether an entry of the user's lists means a program or window with this
/// name. "GameClient.exe" also means "Game".
pub(super) fn entry_matches(entry: &str, name: &str) -> bool {
    let (entry, name) = (token(entry), token(name));
    let stem = ["client", "application", "launcher", "game"].iter().find_map(|end| entry.strip_suffix(end));
    entry.len() >= 2 && (name.contains(&entry) || stem.is_some_and(|s| s.len() >= 4 && name.contains(s)))
}

/// The game in a window, going by its title, its kind and the user's lists.
pub(super) fn classify_game_window(window: &Window, custom: &[String], ignored: &[String]) -> Option<DetectedGame> {
    let Window { title, class, fullscreen, .. } = window;
    let class = class.as_str();
    if title.is_empty() || SHELL.contains(&class) {
        return None;
    }
    let found = |exe_name: String, display_name: String| {
        Some(DetectedGame { hwnd: window.hwnd.0 as isize, exe_name, display_name })
    };
    let means_this = |entry: &&String| entry_matches(entry, title) || entry_matches(entry, class);
    if ignored.iter().any(|e| means_this(&e)) {
        return None;
    }
    if let Some(entry) = custom.iter().find(means_this) {
        return found(normalize_game_entry(entry), clean_display_name(entry));
    }

    let lower = title.to_ascii_lowercase();
    let other_program = ["rewarp", "rewarp setup", "rewind", "rewind setup", "steam"].contains(&lower.as_str())
        || NOT_GAME_TITLES.iter().any(|t| lower.contains(t))
        || class == DIALOG
        || (NOT_GAMES.contains(&class) && lower != "roblox");
    if other_program {
        return None;
    }
    if let Some((_, name)) = KNOWN.iter().find(|(words, _)| lower.contains(words)) {
        return found(class.to_owned(), (*name).to_owned());
    }
    let engine = ENGINES.iter().any(|e| e.eq_ignore_ascii_case(class));
    if engine || *fullscreen { found(class.to_owned(), title.chars().take(NAME_MOST).collect()) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_of(title: &str, class: &str, fullscreen: bool, custom: &[&str], ignored: &[&str]) -> Option<String> {
        let list = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let window = Window { hwnd: HWND(8 as *mut _), title: title.into(), class: class.into(), fullscreen };
        classify_game_window(&window, &list(custom), &list(ignored)).map(|g| g.display_name)
    }

    #[test]
    fn games_are_told_from_programs() {
        let plain = |title, class, fullscreen| name_of(title, class, fullscreen, &[], &[]);
        assert_eq!(plain("VALORANT  ", "UnrealWindow", true).as_deref(), Some("Valorant"));
        assert_eq!(plain("Some Indie Game", "UnityWndClass", false).as_deref(), Some("Some Indie Game"));
        assert_eq!(plain("Old Game", "Whatever", true).as_deref(), Some("Old Game"));
        assert_eq!(plain("Notes", "Notepad", false), None);
        // Was once a dialog of a browser.
        assert_eq!(plain("Roblox", "#32770", false), None);
        assert!(is_browser("Brave.exe") && !is_browser("RobloxPlayerBeta.exe"));
        // A browser in full screen, showing a page about a game.
        assert_eq!(plain("Minecraft Wiki - Brave", "Chrome_WidgetWin_1", true), None);
        assert_eq!(plain("Roblox", "ApplicationFrameWindow", false).as_deref(), Some("Roblox"));
        assert_eq!(plain("Rewarp", "Window Class", true), None);
        assert_eq!(plain("Steam", "SDL_app", false), None);
    }

    #[test]
    fn the_users_lists_come_first() {
        assert_eq!(name_of("Notes", "Notepad", false, &["notes.exe"], &[]).as_deref(), Some("notes"));
        assert_eq!(name_of("VALORANT", "UnrealWindow", true, &[], &[r"C:\Riot\VALORANT.exe"]), None);
        assert!(!entry_matches("OsuGame.exe", "osu"), "three letters are too few to go by");
        assert!(entry_matches("MinecraftLauncher.exe", "Minecraft 1.21"));
        assert!(!entry_matches("x", "xbox"), "one letter says nothing");
    }

    #[test]
    fn program_names_become_readable() {
        assert_eq!(clean_display_name(r"D:\Games\My_Game-Win64-Shipping.exe"), "My Game");
        assert_eq!(clean_display_name("VALORANT-Win64-Shipping.EXE"), "VALORANT");
        assert_eq!(clean_display_name("-.exe"), "-.exe");
        assert_eq!(normalize_game_entry(" C:/a/b.exe "), "b.exe");
    }
}
