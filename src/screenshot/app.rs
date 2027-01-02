//! Rewarp as the app Windows opens for screenshots. Win+Shift+S and Print
//! Screen open whichever app is the default for `ms-screenclip`. An app can
//! only offer itself for that; the user chooses it in the Windows settings.

use std::path::Path;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{
    AssocQueryStringW, SHChangeNotify, ASSOCF_NONE, ASSOCSTR, ASSOCSTR_APPID, ASSOCSTR_PROGID, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

use crate::ipc::{self, Request};
use crate::win32::{open_windows_settings, reg_set_string, reg_string};
use crate::{log, store};

const LINK: &str = "ms-screenclip:";
/// Windows only shows a hint with this one.
const HINT: &str = "ms-screenclip://discover";
const ID: &str = "Rewarp.Screenshot";
const APP: &str = r"Software\Rewarp";
const APPS: &str = r"Software\RegisteredApplications";
const CHOICE: &str = "ms-settings:defaultapps?registeredAppUser=Rewarp";
/// The argument in the shortcut of the snipping tool, and the shortcut's own
/// name for Windows. Both are in installer/setup.iss too.
pub const TOOL: &str = "--snipping-tool";
pub const TOOL_ID: &str = "Rewarp.SnippingTool";

fn command(recorder: &Path) -> String {
    format!("\"{}\" \"%1\"", recorder.display())
}

/// Whether Windows would start this very recorder, and not that of another
/// Rewarp on the PC, as a portable one. Setup takes all of it back when it
/// removes Rewarp.
fn is_offered(recorder: &Path) -> bool {
    let now = reg_string(HKEY_CURRENT_USER, &format!(r"Software\Classes\{ID}\shell\open\command"), "");
    now.is_some_and(|now| now.eq_ignore_ascii_case(&command(recorder)))
}

/// Puts Rewarp on the list in the Windows settings. Only when
/// the user asks for it. `recorder` is the program Windows is to start.
fn offer(recorder: &Path) {
    if store::is_store_app() {
        // The package says so itself, see tools/store.xml.
        return;
    }
    if is_offered(recorder) && reg_string(HKEY_CURRENT_USER, APPS, "Rewarp").is_some() {
        return;
    }
    let command = command(recorder);
    let class = format!(r"Software\Classes\{ID}");
    let open = format!(r"{class}\shell\open\command");
    let icon = format!("{},0", recorder.with_file_name("rewarp.exe").display());
    let about = format!(r"{APP}\Capabilities");
    let all = [
        (class.clone(), "", "Rewarp"),
        (class.clone(), "URL Protocol", ""),
        (format!(r"{class}\DefaultIcon"), "", &icon),
        (format!(r"{class}\Application"), "ApplicationName", "Rewarp"),
        (format!(r"{class}\Application"), "ApplicationIcon", &icon),
        (open, "", &command),
        (about.clone(), "ApplicationName", "Rewarp"),
        (about.clone(), "ApplicationDescription", "Screenshots and clips"),
        (about.clone(), "ApplicationIcon", &icon),
        (format!(r"{about}\UrlAssociations"), LINK.trim_end_matches(':'), ID),
        (APPS.to_owned(), "Rewarp", &about),
    ];
    if !all.iter().all(|(key, name, text)| reg_set_string(HKEY_CURRENT_USER, key, name, text)) {
        log::warn("screenshot", "Windows does not take Rewarp as an app for screenshots");
    }
    // SAFETY: this notice comes without data.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Whether the user chose Rewarp.
pub fn is_chosen() -> bool {
    if let Some(family) = store::family() {
        return current(ASSOCSTR_APPID).is_some_and(|app| app.starts_with(family));
    }
    current(ASSOCSTR_PROGID).is_some_and(|id| id == ID)
}

/// What Windows says about the app it opens now.
fn current(what: ASSOCSTR) -> Option<String> {
    // Without COM on this thread the answer may come from a part of Windows
    // that another thread is just putting away.
    let _com = crate::mf::Com::start();
    let mut text = [0_u16; 512];
    let mut length = text.len() as u32;
    // SAFETY: `length` is the room in `text`.
    let found = unsafe { AssocQueryStringW(ASSOCF_NONE, what, w!("ms-screenclip"), PCWSTR::null(), PWSTR(text.as_mut_ptr()), &mut length) };
    let text = text.get(..(length as usize).saturating_sub(1))?;
    found.is_ok().then(|| String::from_utf16_lossy(text))
}

/// What the taskbar knows Rewarp by. A program that gives itself no other name goes by its path.
pub fn taskbar_id(window: &Path) -> String {
    store::family().map_or_else(|| window.display().to_string(), |family| format!("{family}!Rewarp"))
}

/// The page of the Windows settings where the user chooses.
pub fn open_choice() {
    std::thread::spawn(|| {
        if let Ok(me) = std::env::current_exe() {
            offer(&me.with_file_name(ipc::RECORDER_EXE));
        }
        match store::family() {
            Some(family) => open_windows_settings(&format!("ms-settings:defaultapps?registeredAUMID={family}!Rewarp")),
            None => open_windows_settings(CHOICE),
        }
    });
}

/// What this program was started for, if not as the recorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// A screenshot right away, for Windows.
    Snip,
    /// The window of the snipping tool, from the Start menu.
    Tool,
}

pub fn wish(mut args: impl Iterator<Item = String>) -> Option<Wish> {
    args.find_map(|arg| {
        let link = arg.get(..LINK.len()).is_some_and(|start| start.eq_ignore_ascii_case(LINK));
        if arg == TOOL { Some(Wish::Tool) } else { link.then_some(Wish::Snip) }
    })
}

/// Whether it only asks for the hint of Windows, which Rewarp does not have.
pub fn is_hint(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|arg| arg.to_ascii_lowercase().starts_with(HINT))
}

/// Has the recorder that runs do it. Any page on the web can open such a link,
/// so nothing else in it counts.
pub fn pass_on(wish: Wish) {
    let request = match wish {
        Wish::Snip => Request::Screenshot,
        Wish::Tool => Request::SnippingTool,
    };
    let ask = || {
        // SAFETY: lets the recorder put its window in front, as we now could.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        ipc::ask_and_wait(&request)
    };
    if ask().is_ok() {
        return;
    }
    ipc::keep_recorder_running();
    if let Err(e) = ask() {
        log::warn("screenshot", &format!("the recorder does not open the snipping tool: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win32::{reg_delete_key, reg_delete_value};

    #[test]
    fn only_the_link_of_windows_and_the_shortcut_count() {
        let asked = |arg: &str| wish(["--x", arg].map(str::to_owned).into_iter());
        for link in ["ms-screenclip:", "MS-ScreenClip:?source=HotKey", "ms-screenclip://capture/image", "ms-screenclip:--snipping-tool"] {
            assert_eq!(asked(link), Some(Wish::Snip), "{link}");
        }
        for other in ["--restart", "ms-screen", "ms-settings:", "größe größe größe", "--snipping"] {
            assert_eq!(asked(other), None, "{other}");
        }
        assert_eq!(asked(TOOL), Some(Wish::Tool));
    }

    #[test]
    fn the_shortcut_starts_the_tool() {
        let setup = include_str!("../../installer/setup.iss");
        let line = setup.lines().find(|line| line.starts_with("Name:") && line.contains(r"\Rewarp Snipping Tool")).unwrap();
        assert!(line.contains(&format!("Parameters: \"{TOOL}\"")) && line.contains(&format!("AppUserModelID: \"{TOOL_ID}\"")), "{line}");
    }

    #[test]
    fn windows_names_an_app() {
        assert_ne!(current(ASSOCSTR_PROGID).as_deref(), Some(""));
        let app = current(ASSOCSTR_APPID);
        println!("{app:?}");
        assert!(is_chosen() || current(ASSOCSTR_PROGID).as_deref() != Some(ID));
    }

    /// Changes what Windows knows about Rewarp on this PC, and takes it back.
    #[test]
    #[ignore = "registers an app for the user"]
    fn it_comes_and_goes() {
        let (one, other) = (Path::new(r"C:\Nowhere\rewarp-recorder.exe"), Path::new(r"D:\Nowhere\rewarp-recorder.exe"));
        assert!(reg_string(HKEY_CURRENT_USER, APPS, "Rewarp").is_none(), "Rewarp is offered already");
        offer(one);
        assert!(is_offered(one) && !is_offered(other) && !is_chosen());
        let about = reg_string(HKEY_CURRENT_USER, APPS, "Rewarp").unwrap();
        assert_eq!(reg_string(HKEY_CURRENT_USER, &(about + r"\UrlAssociations"), "ms-screenclip").as_deref(), Some(ID));
        // As Setup does.
        reg_delete_value(HKEY_CURRENT_USER, APPS, "Rewarp");
        reg_delete_key(HKEY_CURRENT_USER, APP);
        reg_delete_key(HKEY_CURRENT_USER, &format!(r"Software\Classes\{ID}"));
        assert!(!is_offered(one) && reg_string(HKEY_CURRENT_USER, APPS, "Rewarp").is_none());
    }
}
