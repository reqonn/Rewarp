//! The icon a window has in the taskbar. Windows itself knows it, and the file
//! it is from, so a game that keeps everybody away from its program is neither
//! opened nor asked.

use std::path::Path;

use image::RgbaImage;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, HICON};

use super::exe_icon::{read_loaded, Loaded};
use super::{extract_file_icon, is_browser, own_program, ICON_SIZE};

pub(super) fn read(window: isize) -> Option<RgbaImage> {
    // The large one, else the small one.
    [GCLP_HICON, GCLP_HICONSM].into_iter().find_map(|which| {
        // SAFETY: only asks. A window that is gone has no icon.
        let icon = HICON(unsafe { GetClassLongPtrW(HWND(window as *mut _), which) } as *mut _);
        if icon.is_invalid() { None } else { best(read_loaded(icon)?) }
    })
}

/// The same icon in a good size from its file, or as it is. Not that of an anti-cheat program or
/// a browser, and not the plain one Windows gives to programs without an own.
fn best(Loaded { picture, from }: Loaded) -> Option<RgbaImage> {
    let Some((file, number)) = from else { return Some(picture) };
    // The icon of a browser may also be in its library.
    if is_browser(&file.with_extension("exe")) || is_part_of_windows(&file) {
        return None;
    }
    let own = own_program(&file)?;
    let numbered = number.filter(|_| own == file).and_then(|number| extract_file_icon(&own, -i32::from(number), ICON_SIZE));
    let large = numbered.or_else(|| extract_file_icon(&own, 0, ICON_SIZE));
    large.or((own == file).then_some(picture))
}

fn is_part_of_windows(file: &Path) -> bool {
    // System files are also named without their folder.
    let Some(folder) = file.parent().filter(|folder| !folder.as_os_str().is_empty()) else { return true };
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let small = |path: &Path| path.to_string_lossy().to_lowercase();
    Path::new(&small(folder)).starts_with(small(Path::new(&windows)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{BOOL, HMODULE, LPARAM, LRESULT, TRUE, WPARAM};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryExW, DONT_RESOLVE_DLL_REFERENCES};
    use windows::Win32::UI::WindowsAndMessaging::*;

    use super::*;
    use crate::test_dir::TestDir;

    /// A program of Windows under another name, and its first icon with a number.
    struct Program(PathBuf, HMODULE, u16);

    impl Program {
        fn copied(from: &str, to: PathBuf) -> Self {
            std::fs::copy(PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(from), &to).unwrap();
            // As it is when it runs, without running it.
            let module = unsafe { LoadLibraryExW(&HSTRING::from(to.as_os_str()), None, DONT_RESOLVE_DLL_REFERENCES) }.unwrap();
            let number = (1..2000).find(|n| unsafe { LoadIconW(module, PCWSTR(*n as usize as _)) }.is_ok()).unwrap();
            Self(to, module, number)
        }

        fn icon(&self) -> HICON {
            unsafe { LoadIconW(self.1, PCWSTR(self.2 as usize as _)) }.unwrap()
        }

        fn found(&self) -> Option<RgbaImage> {
            best(read_loaded(self.icon()).unwrap())
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            // Else the folder cannot be removed.
            let _ = unsafe { windows::Win32::Foundation::FreeLibrary(self.1) };
        }
    }

    unsafe extern "system" fn on_message(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }

    /// A window nobody can see, with this icon.
    fn with_window<T>(class: PCWSTR, icon: HICON, look: impl FnOnce(isize) -> T) -> T {
        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let description = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: instance, hIcon: icon, lpszClassName: class, ..Default::default() };
            assert_ne!(RegisterClassW(&description), 0);
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, None, WINDOW_STYLE(0), 0, 0, 1, 1, HWND_MESSAGE, None, instance, None).unwrap();
            let seen = look(hwnd.0 as isize);
            DestroyWindow(hwnd).unwrap();
            seen
        }
    }

    #[test]
    fn the_icon_comes_in_full_size_from_the_file_of_the_window() {
        let folder = TestDir::new("icons-window");
        let game = Program::copied("explorer.exe", folder.join("Game.exe"));
        let icon = with_window(w!("RewarpIconTest"), game.icon(), read).unwrap();
        assert_eq!(icon.dimensions(), (128, 128));
        assert_eq!(Some(icon), extract_file_icon(&game.0, -i32::from(game.2), ICON_SIZE));
        assert!(read(0).is_none());
    }

    #[test]
    fn an_icon_without_a_file_is_taken_as_it_is() {
        // Copied, so nobody knows where it is from.
        let folder = TestDir::new("icons-window-copy");
        let game = Program::copied("regedit.exe", folder.join("Game.exe"));
        let mut copy = ICONINFO::default();
        unsafe { GetIconInfo(game.icon(), &mut copy) }.unwrap();
        let icon = unsafe { CreateIconIndirect(&copy) }.unwrap();
        let loaded = read_loaded(icon).unwrap();
        assert!(loaded.from.is_none());
        let side = unsafe { GetSystemMetrics(SM_CXICON) } as u32;
        assert_eq!(best(loaded).unwrap().dimensions(), (side, side));
    }

    #[test]
    fn plain_browser_and_anti_cheat_icons_are_not_taken() {
        let plain = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap();
        assert!(best(read_loaded(plain).unwrap()).is_none());
        let folder = TestDir::new("icons-window-others");
        assert!(Program::copied("regedit.exe", folder.join("Chrome.exe")).found().is_none());
        // The game beside it is better, if there is one.
        let starter = Program::copied("regedit.exe", folder.join("Game_EAC.exe"));
        assert!(starter.found().is_none());
        let game = Program::copied("explorer.exe", folder.join("Game.exe"));
        assert_eq!(starter.found(), extract_file_icon(&game.0, 0, ICON_SIZE));
        for file in [r"C:\Windows\System32\user32.dll", "USER32", r"c:\windows\explorer.exe"] {
            assert!(is_part_of_windows(Path::new(file)), "{file}");
        }
        assert!(!is_part_of_windows(Path::new(r"C:\Windows Games\game.exe")));
    }

    /// Dev aid: the icons of all open windows that are no game, in `REWARP_DUMP_DIR`.
    #[test]
    #[ignore = "needs REWARP_DUMP_DIR"]
    fn icons_of_open_windows() {
        unsafe extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
            (*(list.0 as *mut Vec<HWND>)).push(hwnd);
            TRUE
        }
        let folder = PathBuf::from(std::env::var("REWARP_DUMP_DIR").unwrap());
        let mut windows: Vec<HWND> = Vec::new();
        unsafe { EnumWindows(Some(add), LPARAM(&raw mut windows as isize)) }.unwrap();
        for hwnd in windows.into_iter().filter(|hwnd| unsafe { IsWindowVisible(*hwnd) }.as_bool()) {
            let mut class = [0_u16; 64];
            let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
            let class = String::from_utf16_lossy(&class[..len]);
            let is_app = ["Chrome_WidgetWin_1", "CabinetWClass", "CASCADIA_HOSTING_WINDOW_CLASS", "Notepad"].contains(&class.as_str());
            if !is_app && !class.starts_with("Qt") && !class.starts_with("Hwnd") {
                continue;
            }
            let icon = HICON(unsafe { GetClassLongPtrW(hwnd, GCLP_HICON) } as *mut _);
            let from = read_loaded(icon).map(|loaded| (loaded.picture.dimensions(), loaded.from));
            let found = read(hwnd.0 as isize);
            println!("{class}: {from:?} -> {:?}", found.as_ref().map(RgbaImage::dimensions));
            if let Some(found) = found {
                found.save(folder.join(format!("{class}-{}.png", hwnd.0 as usize))).unwrap();
            }
        }
    }
}
