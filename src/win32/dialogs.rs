//! The Windows pickers for files and folders.

use super::{os_to_wide_null, shell_path, long_path, ComApartment};
use std::path::{Path, PathBuf};
use windows::core::{Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

/// A line in the picker's list of file types: its name and its patterns.
type Filter = (&'static str, &'static str);

/// Follows every other filter, for files with an unusual ending.
const ALL_FILES: Filter = ("All Files (*.*)", "*.*");
const VIDEOS: Filter = ("Videos", "*.mp4;*.mkv;*.mov;*.m4v;*.avi;*.wmv;*.webm");
const MEDIA: Filter = ("Videos and pictures", "*.mp4;*.mkv;*.mov;*.m4v;*.avi;*.wmv;*.webm;*.png;*.jpg;*.jpeg;*.bmp;*.webp");
const SOUNDS: Filter = (
    "Music and sounds",
    "*.mp3;*.wav;*.m4a;*.aac;*.flac;*.wma;*.ogg;*.opus;*.mp4;*.mkv;*.mov",
);
const PICTURES: Filter = ("Pictures", "*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif");
const PROGRAMS: Filter = ("Executable Files (*.exe)", "*.exe");

/// What the user may choose.
#[derive(Clone, Copy)]
enum Choice {
    Folder,
    File(Option<Filter>),
    /// One or more.
    Files(Filter),
}

/// Asks where clips should be stored.
pub fn ask_for_folder(initial_dir: &str) -> Option<String> {
    pick("Select Rewarp Clips Folder", Choice::Folder, initial_dir)
}

/// Asks for a backup of settings and library to restore.
pub fn ask_for_backup(initial_dir: &str) -> Option<String> {
    pick("Choose a Rewarp backup", Choice::File(None), initial_dir)
}

/// Asks where the selected clips should be copied to.
pub fn ask_where_to_export() -> Option<String> {
    pick("Export Selected Clips To Folder", Choice::Folder, "")
}

/// Asks for a video.
pub fn ask_for_video() -> Option<String> {
    pick("Choose a video", Choice::File(Some(VIDEOS)), "")
}

/// Asks for things to put into a video. Empty for cancel.
pub fn ask_for_media() -> Vec<String> {
    let _com = ComApartment::enter();
    noted(show("Choose videos and pictures", Choice::Files(MEDIA), ""))
}

/// Asks for music or a sound. Videos are fine too, their sound is used.
pub fn ask_for_sound() -> Option<String> {
    pick("Choose music or a sound", Choice::File(Some(SOUNDS)), "")
}

pub fn ask_for_picture() -> Option<String> {
    pick("Choose a picture", Choice::File(Some(PICTURES)), "")
}

/// Asks for the program of a game.
pub fn ask_for_program() -> Option<String> {
    let choice = Choice::File(Some(PROGRAMS));
    pick("Select Game Executable (.exe)", choice, "")
}

/// What was chosen. Nothing for cancel and for any failure, which is only told
/// apart in the log.
fn noted(chosen: Result<Vec<String>>) -> Vec<String> {
    chosen.unwrap_or_else(|e| {
        if e.code() != ERROR_CANCELLED.to_hresult() {
            crate::log::warn("window", &format!("the window for choosing files did not work: {e}"));
        }
        Vec::new()
    })
}

/// Shows the picker and waits. `None` for cancel and for any failure, since
/// the caller does the same in both cases: nothing.
fn pick(title: &str, choice: Choice, initial_dir: &str) -> Option<String> {
    // Declared here so that COM goes last, after every object made in `show`.
    let _com = ComApartment::enter();
    noted(show(title, choice, initial_dir)).pop()
}

fn show(title: &str, choice: Choice, initial_dir: &str) -> Result<Vec<String>> {
    // SAFETY: COM is ready on this thread. The strings handed over outlive
    // their calls, and Windows copies them.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        options |= match choice {
            Choice::Folder => FOS_PICKFOLDERS | FOS_PATHMUSTEXIST,
            Choice::File(_) => FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST,
            Choice::Files(_) => FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_ALLOWMULTISELECT,
        };
        dialog.SetOptions(options)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        if let Choice::File(Some(filter)) | Choice::Files(filter) = choice {
            set_filters(&dialog, [filter, ALL_FILES])?;
        }
        if let Some(folder) = start_folder(initial_dir).and_then(|path| shell_item(&path)) {
            // Only a convenience, the picker is just as good without.
            let _ = dialog.SetFolder(&folder);
        }
        // Null if the thread has no active window, which means "no owner".
        dialog.Show(GetActiveWindow())?;
        let chosen = dialog.GetResults()?;
        let name = |i| CoText(chosen.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?).read();
        (0..chosen.GetCount()?).map(name).collect()
    }
}

/// Sets the list of file types, with the first one chosen.
fn set_filters(dialog: &IFileOpenDialog, filters: [Filter; 2]) -> Result<()> {
    let texts = filters.map(|(name, pattern)| (HSTRING::from(name), HSTRING::from(pattern)));
    let specs = texts.each_ref().map(|(name, pattern)| COMDLG_FILTERSPEC {
        pszName: PCWSTR(name.as_ptr()),
        pszSpec: PCWSTR(pattern.as_ptr()),
    });
    // SAFETY: `specs` points into `texts`; both outlive the calls and the
    // dialog keeps its own copy.
    unsafe {
        dialog.SetFileTypes(&specs)?;
        dialog.SetFileTypeIndex(1) // Counted from 1.
    }
}

/// Text Windows allocated for us, freed with the value.
struct CoText(PWSTR);

impl CoText {
    fn read(&self) -> Result<String> {
        // SAFETY: Windows gave us valid text with a closing zero, and it is not
        // freed before `self` is dropped.
        Ok(unsafe { self.0.to_string() }?)
    }
}

impl Drop for CoText {
    fn drop(&mut self) {
        // SAFETY: the text came from the COM allocator and we are its only
        // owner.
        unsafe { CoTaskMemFree(Some(self.0.as_ptr() as *const _)) };
    }
}

/// The folder to start in: the given one, else its nearest parent that exists.
fn start_folder(initial_dir: &str) -> Option<PathBuf> {
    Path::new(initial_dir.trim())
        .ancestors()
        .find(|folder| long_path(folder).is_dir())
        .map(shell_path)
}

fn shell_item(path: &Path) -> Option<IShellItem> {
    let name = os_to_wide_null(path.as_os_str());
    // SAFETY: the name ends in a zero and outlives the call.
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_in_the_nearest_folder_that_exists() {
        let temp = std::env::temp_dir();
        let temp = temp.to_str().expect("temp folder").trim_end_matches('\\');
        assert_eq!(start_folder(&format!("  {temp} ")), Some(temp.into()));
        let missing = format!(r"{temp}\no such rewarp folder\deeper");
        assert_eq!(start_folder(&missing), Some(temp.into()));
        let slashes = temp.replace('\\', "/");
        assert_eq!(start_folder(&slashes), Some(temp.into()));
    }

    #[test]
    fn windows_decides_when_there_is_nothing_to_start_in() {
        assert_eq!(start_folder(""), None);
        assert_eq!(start_folder("   "), None);
        assert_eq!(start_folder("no such rewarp folder"), None);
    }

    #[test]
    fn the_shell_accepts_a_start_folder() {
        let _com = ComApartment::enter();
        assert!(start_folder(r"C:\")
            .and_then(|path| shell_item(&path))
            .is_some());
    }
}
