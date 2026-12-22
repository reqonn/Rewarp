//! The rules that tell a game from other windows, by title, class and program
//! name. Nothing here asks Windows, so all of it can be tested.

const MAX_NAME_CHARS: usize = 36;

const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "#32770", // dialogs
];

const APP_TITLES: &[&str] = &["rewarp", "rewarp setup", "rewind", "rewind setup", "steam"];

const APP_TITLE_PARTS: &[&str] = &[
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

const APP_CLASSES: &[&str] = &[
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

/// (in the title, shown as). The first match wins.
const KNOWN_GAMES: &[(&str, &str)] = &[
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

const ENGINE_CLASSES: &[&str] = &[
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

const ROBLOX_PROGRAMS: &[&str] = &["RobloxPlayerBeta.exe", "RobloxPlayer.exe"];

const BROWSERS: &[&str] = &[
    "arc",
    "brave",
    "chrome",
    "chromium",
    "duckduckgo",
    "firefox",
    "floorp",
    "iexplore",
    "librewolf",
    "maxthon",
    "msedge",
    "opera",
    "opera_gx",
    "palemoon",
    "thorium",
    "vivaldi",
    "waterfox",
    "zen",
];

/// Endings Unreal Engine gives its programs, longest first.
const UNREAL_ENDINGS: &[&str] =
    &["-win64-shipping", "_win64_shipping", "-shipping", "_shipping", "-win64", "_win64"];

/// Endings that say what a program is rather than which game it belongs to.
const ROLE_ENDINGS: &[&str] = &["client", "application", "launcher", "game"];

/// How a found game is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) exe_name: String,
    pub(super) display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Whatever program it belongs to.
    Never,
    /// Not by its look; the program may still say otherwise.
    No,
    Game(Look),
}

/// Judges a window by what can be seen of it.
pub(super) fn judge_look(
    title: &str,
    class: &str,
    fullscreen: bool,
    custom: &[String],
    ignored: &[String],
) -> Verdict {
    let title = title.trim();
    if title.is_empty() || is_one_of(class, SHELL_CLASSES) {
        return Verdict::Never;
    }
    let listed = |entry: &&String| entry_matches(entry, title) || entry_matches(entry, class);
    if ignored.iter().any(|entry| listed(&entry)) {
        return Verdict::Never;
    }
    if let Some(entry) = custom.iter().find(listed) {
        return Verdict::Game(Look {
            exe_name: normalize_game_entry(entry),
            display_name: readable_name(entry),
        });
    }

    let lower = title.to_ascii_lowercase();
    let app_class = is_one_of(class, APP_CLASSES) && lower != "roblox";
    if app_class
        || APP_TITLES.contains(&lower.as_str())
        || APP_TITLE_PARTS.iter().any(|part| lower.contains(part))
    {
        return Verdict::No;
    }

    let known = KNOWN_GAMES.iter().find(|(part, _)| lower.contains(part));
    let display_name = match known {
        Some((_, name)) => (*name).to_owned(),
        None if fullscreen || is_one_of(class, ENGINE_CLASSES) => shortened(title),
        None => return Verdict::No,
    };
    Verdict::Game(Look { exe_name: class.to_owned(), display_name })
}

/// Settles a verdict with the program's file name, when it could be found.
pub(super) fn judge_program(
    look: Verdict,
    exe: Option<&str>,
    custom: &[String],
    ignored: &[String],
) -> Option<Look> {
    let by_look = match look {
        Verdict::Never => return None,
        Verdict::No => None,
        Verdict::Game(look) => Some(look),
    };
    let Some(exe) = exe else { return by_look };
    if is_browser(exe) || ignored.iter().any(|entry| entry_matches(entry, exe)) {
        return None;
    }
    let program = |display_name| Look { exe_name: normalize_game_entry(exe), display_name };
    if custom.iter().any(|entry| entry_matches(entry, exe)) {
        return Some(program(readable_name(exe)));
    }
    let roblox = is_one_of(&normalize_game_entry(exe), ROBLOX_PROGRAMS)
        && !ignored.iter().any(|entry| entry.to_ascii_lowercase().contains("roblox"));
    by_look.or_else(|| roblox.then(|| program("Roblox".to_owned())))
}

/// Browsers go full screen for videos and show game names in their titles,
/// but are never a game.
pub(super) fn is_browser(exe: &str) -> bool {
    let name = normalize_game_entry(exe);
    is_one_of(without_ending(&name, &[".exe"]), BROWSERS)
}

/// The file name of a path, or the entry itself.
pub fn normalize_game_entry(raw: &str) -> String {
    let raw = raw.trim();
    raw.rsplit(['\\', '/']).next().unwrap_or(raw).trim().to_owned()
}

/// Makes a program's file name fit to show.
fn readable_name(entry: &str) -> String {
    let entry = normalize_game_entry(entry);
    let words = bare_name(&entry).replace(['-', '_'], " ");
    let name = shortened(&words.split_whitespace().collect::<Vec<_>>().join(" "));
    if name.is_empty() {
        entry
    } else {
        name
    }
}

/// Whether an entry of the user's list means the thing called `name`.
fn entry_matches(entry: &str, name: &str) -> bool {
    let (entry, name) = (match_key(entry), match_key(name));
    if entry.len() >= 2 && name.contains(&entry) {
        return true;
    }
    ROLE_ENDINGS
        .iter()
        .find_map(|ending| entry.strip_suffix(ending))
        .is_some_and(|rest| rest.len() >= 4 && name.contains(rest))
}

/// Lower case letters and digits of the bare name.
fn match_key(text: &str) -> String {
    let text = normalize_game_entry(text);
    bare_name(&text)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn bare_name(file_name: &str) -> &str {
    without_ending(without_ending(file_name, &[".exe"]), UNREAL_ENDINGS)
}

/// Removes the first ending that fits, ignoring case.
fn without_ending<'a>(text: &'a str, endings: &[&str]) -> &'a str {
    endings
        .iter()
        .find_map(|ending| {
            let (start, end) = text.split_at_checked(text.len().checked_sub(ending.len())?)?;
            end.eq_ignore_ascii_case(ending).then_some(start)
        })
        .unwrap_or(text)
}

fn shortened(name: &str) -> String {
    let short: String = name.chars().take(MAX_NAME_CHARS).collect();
    short.trim().to_owned()
}

fn is_one_of(text: &str, list: &[&str]) -> bool {
    list.iter().any(|item| item.eq_ignore_ascii_case(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|e| (*e).to_owned()).collect()
    }

    /// The shown name, judged by look alone and without user lists.
    fn shown(title: &str, class: &str, fullscreen: bool) -> Option<String> {
        name_of(judge_look(title, class, fullscreen, &[], &[]))
    }

    fn name_of(verdict: Verdict) -> Option<String> {
        judge_program(verdict, None, &[], &[]).map(|look| look.display_name)
    }

    #[test]
    fn windows_are_judged_by_their_look() {
        assert_eq!(shown("VALORANT  ", "UnrealWindow", true).as_deref(), Some("Valorant"));
        assert_eq!(shown("Old Game", "SomethingElse", true).as_deref(), Some("Old Game"));
        assert_eq!(shown("Small Game", "sdl_APP", false).as_deref(), Some("Small Game"));
        assert_eq!(shown("Roblox", "ApplicationFrameWindow", false).as_deref(), Some("Roblox"));
        assert_eq!(shown("Notes", "Notepad", false), None);
        assert_eq!(shown("Minecraft Wiki - Brave", "Chrome_WidgetWin_1", true), None);
        assert_eq!(shown("Rewarp", "x", true), None);
        assert_eq!(shown("Steam", "SDL_app", false), None);
        assert_eq!(shown("OBS Studio 31", "x", true), None);
    }

    #[test]
    fn the_shell_and_dialogs_are_never_games() {
        let custom = list(&["setup.exe"]);
        for (title, class) in [("", "UnrealWindow"), ("Setup", "Progman"), ("Setup", "#32770")] {
            let look = judge_look(title, class, true, &custom, &[]);
            assert_eq!(look, Verdict::Never);
            assert_eq!(judge_program(look, Some("setup.exe"), &custom, &[]), None);
        }
    }

    #[test]
    fn long_titles_are_shortened() {
        let name = shown(&"ab ".repeat(30), "x", true).unwrap();
        assert!(name.chars().count() <= MAX_NAME_CHARS);
        assert_eq!(shown(&"é".repeat(50), "x", true).unwrap().chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn the_users_lists_win_over_the_look() {
        let look = judge_look("Notes", "Notepad", false, &list(&["notes.exe"]), &[]);
        let expected = Look { exe_name: "notes.exe".into(), display_name: "notes".into() };
        assert_eq!(look, Verdict::Game(expected));

        let ignored = list(&[r"C:\Riot\VALORANT.exe"]);
        assert_eq!(judge_look("VALORANT", "UnrealWindow", true, &[], &ignored), Verdict::Never);
    }

    #[test]
    fn the_program_decides_in_the_end() {
        let game = judge_look("Old Game", "SomeClass", true, &[], &[]);
        let decide = |look: &Verdict, exe, custom: &[&str], ignored: &[&str]| {
            judge_program(look.clone(), exe, &list(custom), &list(ignored))
        };
        // The class stays when the look was enough.
        assert_eq!(decide(&game, Some("old.exe"), &[], &[]).unwrap().exe_name, "SomeClass");
        assert_eq!(decide(&game, None, &[], &[]).unwrap().display_name, "Old Game");
        assert_eq!(decide(&game, Some("old.exe"), &[], &["old.exe"]), None);

        let custom = decide(&Verdict::No, Some("My_Tool-Win64.exe"), &["my_tool"], &[]).unwrap();
        assert_eq!(custom.display_name, "My Tool");
        assert_eq!(custom.exe_name, "My_Tool-Win64.exe");
        assert_eq!(decide(&Verdict::No, Some("other.exe"), &["my_tool"], &[]), None);
    }

    #[test]
    fn roblox_is_known_by_its_program() {
        let decide = |ignored: &[&str]| {
            judge_program(Verdict::No, Some("robloxplayerbeta.exe"), &[], &list(ignored))
        };
        assert_eq!(decide(&[]).unwrap().display_name, "Roblox");
        assert_eq!(decide(&["Roblox Studio"]), None);
    }

    #[test]
    fn browsers_are_never_games() {
        assert!(is_browser(r"C:\Program Files\Google\Chrome.EXE"));
        assert!(is_browser("opera_gx"));
        assert!(!is_browser("archeage.exe"));
        let video = judge_look("Elden Ring trailer", "SomeClass", true, &[], &[]);
        assert_eq!(judge_program(video, Some("firefox.exe"), &list(&["firefox.exe"]), &[]), None);
    }

    #[test]
    fn entries_are_reduced_to_a_file_name() {
        assert_eq!(normalize_game_entry(" C:/a/b.exe "), "b.exe");
        assert_eq!(normalize_game_entry(r"D:\x/y\z.exe"), "z.exe");
        assert_eq!(normalize_game_entry("plain"), "plain");
    }

    #[test]
    fn file_names_become_readable() {
        assert_eq!(readable_name(r"D:\Games\My_Game-Win64-Shipping.exe"), "My Game");
        assert_eq!(readable_name("VALORANT-Win64-Shipping.EXE"), "VALORANT");
        assert_eq!(readable_name("a--b__c.exe"), "a b c");
        assert_eq!(readable_name("-.exe"), "-.exe");
        assert_eq!(readable_name("é.exe"), "é");
    }

    #[test]
    fn entries_match_loosely() {
        assert!(entry_matches("MinecraftLauncher.exe", "Minecraft 1.21"));
        assert!(entry_matches("my-game", "MyGame-Win64-Shipping.exe"));
        assert!(!entry_matches("OsuGame.exe", "osu"));
        assert!(!entry_matches("x", "xbox"));
        assert!(!entry_matches("", "anything"));
    }
}
