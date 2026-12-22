//! Windows opens the app for "ms-screenclip" when Win+Shift+S or Print Screen
//! is pressed, and lets the user choose which one that is. Here Rewarp signs up
//! for it, so that it can be chosen in the settings of Windows.

use std::path::Path;

use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

use crate::win_ffi::{reg_delete_key, reg_delete_value, reg_set_string, reg_string};

const USER: HKEY = HKEY_CURRENT_USER;
const NAME: &str = "Rewarp";
const LINK: &str = "ms-screenclip";
const CLASS: &str = "Rewarp.Screenshot";
const APPS: &str = r"Software\RegisteredApplications";
const ABOUT: &str = r"Software\Rewarp\Capabilities";
const CHOSEN: &str = r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\ms-screenclip\UserChoice";
/// What the recorder is started with when Windows wants a screenshot.
pub const ARGUMENT: &str = "--snip";
/// The page of the Windows settings where it is chosen.
const PAGE: &str = "ms-settings:defaultapps?registeredAppUser=Rewarp";

fn command(recorder: &Path) -> String {
    format!("\"{}\" {ARGUMENT}", recorder.display())
}

/// Everything that is written: key, name, text.
fn entries(recorder: &Path) -> Vec<(String, &'static str, String)> {
    let class = format!(r"Software\Classes\{CLASS}");
    let icon = format!("{},0", recorder.display());
    vec![
        (class.clone(), "", "URL:Rewarp screenshots".into()),
        (class.clone(), "URL Protocol", String::new()),
        (format!(r"{class}\DefaultIcon"), "", icon.clone()),
        (format!(r"{class}\shell\open\command"), "", command(recorder)),
        (ABOUT.into(), "ApplicationName", NAME.into()),
        (ABOUT.into(), "ApplicationDescription", "Screenshots with Rewarp".into()),
        (ABOUT.into(), "ApplicationIcon", icon),
        (format!(r"{ABOUT}\UrlAssociations"), LINK, CLASS.into()),
        (APPS.into(), NAME, ABOUT.into()),
    ]
}

pub fn sign_up(recorder: &Path) {
    let there = reg_string(USER, &format!(r"Software\Classes\{CLASS}\shell\open\command"), "");
    if there.as_deref() == Some(command(recorder).as_str()) && reg_string(USER, APPS, NAME).is_some() {
        return;
    }
    let failed = entries(recorder).iter().any(|(key, name, text)| !reg_set_string(USER, key, name, text));
    if failed {
        crate::log::warn("hotkeys", "Windows does not offer Rewarp for screenshots: the registry could not be written");
    }
    tell_windows();
}

/// Windows then goes back to its own tool.
pub fn sign_off() {
    if reg_string(USER, APPS, NAME).is_none() {
        return;
    }
    reg_delete_value(USER, APPS, NAME);
    reg_delete_key(USER, ABOUT);
    reg_delete_key(USER, &format!(r"Software\Classes\{CLASS}"));
    tell_windows();
}

/// Whether the user has chosen Rewarp in Windows.
pub fn is_chosen() -> bool {
    reg_string(USER, CHOSEN, "ProgId").as_deref() == Some(CLASS)
}

/// Opens that page.
pub fn open_page() {
    if let Err(e) = std::process::Command::new("explorer.exe").arg(PAGE).spawn() {
        crate::log::warn("hotkeys", &format!("the Windows settings did not open: {e}"));
    }
}

fn tell_windows() {
    // SAFETY: with these flags nothing is read through the pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_it_is_for_this_user_and_belongs_together() {
        let all = entries(Path::new(r"C:\Some Where\rewarp-recorder.exe"));
        assert!(all.iter().all(|(key, ..)| key.starts_with(r"Software\")));
        let text = |name: &str| all.iter().find(|e| e.1 == name).unwrap().2.clone();
        assert_eq!((text(LINK), text(NAME)), (CLASS.to_owned(), ABOUT.to_owned()));
        assert!(all.iter().any(|e| e.2 == r#""C:\Some Where\rewarp-recorder.exe" --snip"#));
    }
}
