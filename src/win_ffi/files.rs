//! Files as the user meets them in Explorer: show, copy, hide, throw away.

use super::{find_own_main_hwnd, os_to_wide_null, to_wide_null, verbatim_path, windows_dir, ComApartment};
use std::ffi::OsString;
use std::fs::{self, File, FileTimes};
use std::io::ErrorKind;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::FileTimesExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Storage::FileSystem::{
    CopyFileW, GetFileAttributesW, MoveFileExW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN,
    FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES, MOVE_FILE_FLAGS,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    SHFileOperationW, SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Opens a page of the Windows settings, like `ms-settings:startupapps`. Only
/// ones named in our code, never text from elsewhere.
pub fn open_windows_settings(page: &str) {
    if !page.starts_with("ms-settings:") {
        return;
    }
    let page = to_wide_null(page);
    // SAFETY: the text lives until the call returns.
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(page.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

/// Clipboard format for a list of files.
const CF_HDROP: u32 = 15;
/// A bitmap without a file header.
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

/// Size of the `DROPFILES` header in front of the file list.
const DROPFILES_BYTES: u32 = 20;

/// Takes `\\?\` or `\\?\UNC\` off, because the shell does not accept them.
///
/// Prefixed paths without a plain form, such as `\\?\Volume{..}`, stay as they
/// are: cut short they would name something else.
fn plain_path(path: &Path) -> PathBuf {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let Some(rest) = wide.strip_prefix(verbatim.as_slice()) else {
        return path.to_path_buf();
    };
    let is = |at: usize, c: u8| rest.get(at).is_some_and(|&u| u == u16::from(c));
    let is_letter = |at: usize, c: u8| is(at, c) || is(at, c.to_ascii_lowercase());
    if is_letter(0, b'U') && is_letter(1, b'N') && is_letter(2, b'C') && is(3, b'\\') {
        let mut network: Vec<u16> = r"\\".encode_utf16().collect();
        network.extend_from_slice(&rest[4..]);
        return OsString::from_wide(&network).into();
    }
    if is(1, b':') {
        return OsString::from_wide(rest).into();
    }
    path.to_path_buf()
}

/// The path as the shell wants it: plain, full, with backslashes.
pub(super) fn shell_path(path: &Path) -> PathBuf {
    let plain = plain_path(path);
    std::path::absolute(&plain).unwrap_or(plain)
}

/// Opens an Explorer window with the file selected, or its folder if the file
/// is gone. False when there is nothing left to show.
pub fn reveal_in_explorer(file_path: &str) -> bool {
    let plain = plain_path(Path::new(file_path));
    if verbatim_path(&plain).exists() {
        let full = shell_path(&plain);
        return select_through_shell(&full) || start_explorer(&select_argument(&full));
    }
    match plain.parent() {
        Some(folder) if verbatim_path(folder).is_dir() => {
            start_explorer(&quoted(&shell_path(folder)))
        }
        _ => false,
    }
}

/// An item id list the shell gave us, freed with the value.
struct ItemIdList(*mut ITEMIDLIST);

impl ItemIdList {
    fn of(path: &Path) -> Option<Self> {
        let name = os_to_wide_null(path.as_os_str());
        // Made first, so that whatever Windows stores is freed on every path.
        let mut list = Self(std::ptr::null_mut());
        // SAFETY: `name` ends in a zero and outlives the call, and the result
        // goes into a valid pointer owned by `list`.
        unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut list.0, 0, None) }.ok()?;
        (!list.0.is_null()).then_some(list)
    }
}

impl Drop for ItemIdList {
    fn drop(&mut self) {
        // SAFETY: the shell allocates these with the COM allocator; null is
        // allowed and we are the only owner.
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

/// The good way: reuses an Explorer window that already shows the folder.
fn select_through_shell(path: &Path) -> bool {
    let _com = ComApartment::enter();
    let Some(item) = ItemIdList::of(path) else {
        return false;
    };
    // SAFETY: `item` stays alive during the call. Without a child list, the
    // item itself is what gets selected in its folder.
    unsafe { SHOpenFolderAndSelectItems(item.0, None, 0) }.is_ok()
}

fn quoted(path: &Path) -> OsString {
    let mut text = OsString::from("\"");
    text.push(path);
    text.push("\"");
    text
}

fn select_argument(path: &Path) -> OsString {
    let mut text = OsString::from("/select,");
    text.push(quoted(path));
    text
}

/// Starts Explorer with an argument it gets letter for letter. Explorer reads
/// its command line in its own way and does not know escaped quotes.
fn start_explorer(argument: &OsString) -> bool {
    Command::new(windows_dir().join("explorer.exe"))
        .raw_arg(argument)
        .spawn()
        .is_ok()
}

/// Movable global memory, freed with the value unless it was given away.
struct GlobalMemory(HGLOBAL);

impl GlobalMemory {
    fn holding(bytes: &[u8]) -> Option<Self> {
        // SAFETY: a plain allocation; the value returned owns it.
        let memory = Self(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.ok()?);
        // SAFETY: the handle is valid and nobody else knows it. The lock gives
        // at least `bytes.len()` writable bytes until the unlock.
        unsafe {
            let target = GlobalLock(memory.0);
            if target.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            // Reports an "error" when the last lock is gone, which is the goal.
            let _ = GlobalUnlock(memory.0);
        }
        Some(memory)
    }

    /// Hands the memory to the open clipboard, which then owns it.
    fn give_to_clipboard(self, format: u32, _clipboard: &OpenedClipboard) -> bool {
        // SAFETY: the clipboard is open (see the argument) and the handle is
        // valid movable memory that is not locked.
        let taken = unsafe { SetClipboardData(format, HANDLE(self.0 .0)) }.is_ok();
        if taken {
            // Windows frees it from here on.
            std::mem::forget(self);
        }
        taken
    }
}

impl Drop for GlobalMemory {
    fn drop(&mut self) {
        // SAFETY: we still own the handle, otherwise `drop` would not run.
        let _ = unsafe { GlobalFree(self.0) };
    }
}

/// The clipboard, open for us and closed with the value. Left open, no other
/// program could use it.
struct OpenedClipboard;

impl OpenedClipboard {
    fn open() -> Option<Self> {
        // An owner window is what Windows asks for before new content is set,
        // though it also works without one on a background thread.
        let owner = find_own_main_hwnd().unwrap_or_default();
        // SAFETY: the owner is a window of this thread or null, both allowed.
        unsafe { OpenClipboard(owner) }.ok()?;
        Some(Self)
    }

    /// Another program may be looking into it for a moment.
    fn open_patiently() -> Option<Self> {
        (0..10).find_map(|n| {
            std::thread::sleep(std::time::Duration::from_millis(n * 5));
            Self::open()
        })
    }

    /// A copy of what is there in this form.
    fn read(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open as long as `self` lives, and owns the
        // memory. It is only read between the lock and the unlock, and not
        // beyond its size.
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let from = GlobalLock(memory);
            if from.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(from.cast::<u8>(), GlobalSize(memory)).to_vec();
            let _ = GlobalUnlock(memory);
            Some(bytes)
        }
    }

    fn clear(&self) -> bool {
        // SAFETY: the clipboard is open as long as `self` lives.
        unsafe { EmptyClipboard() }.is_ok()
    }
}

impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        // SAFETY: closes what `open` opened, on the same thread.
        let _ = unsafe { CloseClipboard() };
    }
}

/// What is on the clipboard, when that is a picture.
pub enum PastedPicture {
    /// The bytes of a picture file, or of a bitmap without its file header.
    Bytes(Vec<u8>, bool),
    /// A file that was copied in Explorer.
    File(PathBuf),
}

pub fn picture_on_clipboard() -> Option<PastedPicture> {
    // SAFETY: a constant name. Every program that asks gets the same number.
    let as_png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let clipboard = OpenedClipboard::open()?;
    let bytes = |format| clipboard.read(format).filter(|b| !b.is_empty());
    bytes(as_png)
        .map(|b| PastedPicture::Bytes(b, false))
        .or_else(|| dropped_file(&bytes(CF_HDROP)?).map(PastedPicture::File))
        .or_else(|| bytes(CF_DIB).map(|b| PastedPicture::Bytes(b, true)))
}

/// The first file of a list as [`file_drop_bytes`] makes it.
fn dropped_file(list: &[u8]) -> Option<PathBuf> {
    let number = |at: usize| Some(u32::from_le_bytes(*list.get(at..)?.first_chunk()?));
    let names = list.get(number(0)? as usize..)?;
    if number(16)? == 0 {
        return None;
    }
    let units: Vec<u16> = names.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
    (!units.is_empty()).then(|| PathBuf::from(String::from_utf16_lossy(&units)))
}

/// Puts the file on the clipboard, ready to paste in Explorer or Discord.
pub fn copy_file_to_clipboard(file_path: &str) -> bool {
    copy_files_to_clipboard(&[file_path])
}

/// The same for several. Those that are gone are left out; false when none is
/// there.
pub fn copy_files_to_clipboard(files: &[impl AsRef<Path>]) -> bool {
    let there: Vec<&Path> = files.iter().map(AsRef::as_ref).filter(|f| verbatim_path(f).exists()).collect();
    if there.is_empty() {
        return false;
    }
    // Made before opening, so the old content survives if memory runs out.
    let Some(memory) = GlobalMemory::holding(&file_drop_bytes(&there)) else {
        return false;
    };
    let Some(clipboard) = OpenedClipboard::open_patiently() else {
        return false;
    };
    clipboard.clear() && memory.give_to_clipboard(CF_HDROP, &clipboard)
}

/// Puts a picture on the clipboard, ready to paste anywhere. `png` is the
/// same picture as a file, which some programs like better.
pub fn copy_picture_to_clipboard(width: u32, height: u32, bgra: &[u8], png: &[u8]) -> bool {
    // SAFETY: a constant name. Every program that asks gets the same number.
    let as_png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    put_on_clipboard(&[(as_png, png), (CF_DIB, &bitmap_bytes(width, height, bgra))])
}

pub fn copy_text_to_clipboard(text: &str) -> bool {
    let wide: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    put_on_clipboard(&[(CF_UNICODETEXT, &wide)])
}

/// The same thing in several forms; empty ones are left out. False when none
/// arrived.
fn put_on_clipboard(forms: &[(u32, &[u8])]) -> bool {
    // Made before opening, so the old content survives if memory runs out.
    let ready: Vec<_> = forms
        .iter()
        .filter(|(format, bytes)| *format != 0 && !bytes.is_empty())
        .filter_map(|(format, bytes)| Some((*format, GlobalMemory::holding(bytes)?)))
        .collect();
    if ready.is_empty() {
        return false;
    }
    let Some(clipboard) = OpenedClipboard::open_patiently() else {
        return false;
    };
    let arrived = |(format, memory): (u32, GlobalMemory)| memory.give_to_clipboard(format, &clipboard);
    clipboard.clear() && ready.into_iter().map(arrived).fold(false, |any, one| any | one)
}

/// A bitmap as the clipboard wants it: header, then blue, green and red from
/// the bottom row up, each row filled to a multiple of four bytes. Without the
/// fourth byte, which some programs would take for "see-through".
fn bitmap_bytes(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    const HEADER_BYTES: u32 = 40;
    const PLANES_AND_BITS: u32 = 1 | (24 << 16);
    let row = (width as usize * 3).next_multiple_of(4);
    let size = row * height as usize;
    let header = [HEADER_BYTES, width, height, PLANES_AND_BITS, 0, size as u32, 0, 0, 0, 0];
    let mut out: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
    out.reserve_exact(size);
    for line in bgra.chunks_exact((width as usize * 4).max(4)).rev() {
        let begin = out.len();
        out.extend(line.as_chunks::<4>().0.iter().flat_map(|[b, g, r, _]| [*b, *g, *r]));
        out.resize(begin + row, 0);
    }
    out
}

/// A `DROPFILES` header and a list with these files.
fn file_drop_bytes(files: &[&Path]) -> Vec<u8> {
    // Offset of the list, drop point x and y, "point is outside the client
    // area", "text is UTF-16".
    let header: [u32; 5] = [DROPFILES_BYTES, 0, 0, 0, 1];
    // A zero ends each path, and one more the list.
    let list = files.iter().flat_map(|file| file.as_os_str().encode_wide().chain([0])).chain([0]);
    header
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(list.flat_map(u16::to_le_bytes))
        .collect()
}

/// Hides a file or folder from view in Explorer. Only cosmetic, so a failure
/// is ignored.
pub fn hide_path(path: &Path) {
    let name = os_to_wide_null(verbatim_path(path).as_os_str());
    let name = PCWSTR(name.as_ptr());
    // SAFETY: the name ends in a zero and lives until the end of the function.
    let current = unsafe { GetFileAttributesW(name) };
    if current == INVALID_FILE_ATTRIBUTES || current & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
        return;
    }
    let wanted = FILE_FLAGS_AND_ATTRIBUTES(current) | FILE_ATTRIBUTE_HIDDEN;
    // SAFETY: as above.
    let _ = unsafe { SetFileAttributesW(name, wanted) };
}

/// Whether there is nothing at this path.
///
/// Names that no file can have count too. That matters: the shell would take
/// `*` as "all files", and would stop reading at a zero character.
fn is_missing(path: &Path) -> bool {
    match verbatim_path(path).symlink_metadata() {
        Ok(_) => false,
        Err(error) => matches!(
            error.kind(),
            ErrorKind::NotFound | ErrorKind::InvalidFilename | ErrorKind::InvalidInput
        ),
    }
}

/// Renames a file. Other than `std::fs::rename` this never replaces one that has
/// the name already, however late that came.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    // SAFETY: both texts end with a zero and live until the call returns.
    on_two_files(from, to, |from, to| unsafe { MoveFileExW(from, to, MOVE_FILE_FLAGS(0)) })
}

/// The same, but the new place may be on another drive.
pub fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    const ANOTHER_DRIVE: i32 = 17;
    match rename_new(from, to) {
        Err(e) if e.raw_os_error() == Some(ANOTHER_DRIVE) => copy_over(from, to),
        done => done,
    }
}

/// Windows can do this by itself (`MOVEFILE_COPY_ALLOWED`), but then says that
/// all went well when the old file could not be deleted, and there are two.
fn copy_over(from: &Path, to: &Path) -> std::io::Result<()> {
    // SAFETY: as above.
    on_two_files(from, to, |from, to| unsafe { CopyFileW(from, to, true) })?;
    let made = verbatim_path(from).metadata().and_then(|about| about.created());
    if let Ok(made) = made {
        let times = FileTimes::new().set_created(made);
        let _ = File::options().write(true).open(verbatim_path(to)).and_then(|f| f.set_times(times));
    }
    fs::remove_file(verbatim_path(from)).inspect_err(|_| {
        let _ = fs::remove_file(verbatim_path(to));
    })
}

fn on_two_files(from: &Path, to: &Path, call: impl FnOnce(PCWSTR, PCWSTR) -> windows::core::Result<()>) -> std::io::Result<()> {
    let [from, to] = [from, to].map(|path| os_to_wide_null(verbatim_path(path).as_os_str()));
    // The lower half is the number that Windows itself gives, as in all errors of files.
    call(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())).map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

/// Moves a file or folder to the Recycle Bin without asking anything.
///
/// A path that is gone already is fine. On a drive without a Recycle Bin,
/// Windows deletes for good.
pub fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
    if is_missing(path) {
        return Ok(());
    }
    let (code, aborted) = shell_delete(&shell_path(path));
    // The shell sometimes reports success and leaves the file, so look.
    if code == 0 && !aborted && is_missing(path) {
        return Ok(());
    }
    Err(format!(
        "Failed to move {} to Recycle Bin (rc={code})",
        path.display()
    ))
}

/// Asks the shell to recycle one full path: its return code, and whether
/// anything was left out.
fn shell_delete(path: &Path) -> (i32, bool) {
    let mut from = os_to_wide_null(path.as_os_str());
    from.push(0); // The list of paths needs its own closing zero.
    let mut flags = FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    if !crate::config::runs_tests() {
        flags |= FOF_ALLOWUNDO;
    }
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    // SAFETY: `from` ends in two zeros and outlives the call; all other
    // pointers are null, which means "not used".
    let code = unsafe { SHFileOperationW(&mut operation) };
    (code, operation.fAnyOperationsAborted.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// A folder of its own for one test, removed afterwards.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("rewarp-files-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("temp folder");
            Self(folder)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(verbatim_path(&self.0));
        }
    }

    fn attributes(path: &Path) -> u32 {
        use std::os::windows::fs::MetadataExt;
        verbatim_path(path)
            .metadata()
            .expect("file")
            .file_attributes()
    }

    #[test]
    fn a_copied_file_is_found_again() {
        let path = Path::new(r"C:\Bilder\ä b.png");
        assert_eq!(dropped_file(&file_drop_bytes(&[path])).as_deref(), Some(path));
        assert_eq!(dropped_file(&file_drop_bytes(&[path, Path::new("b.png")])).as_deref(), Some(path));
        assert_eq!(dropped_file(&[1, 2, 3]), None);
    }

    #[test]
    fn a_bitmap_for_the_clipboard_is_upside_down_with_full_rows() {
        // Two rows of one pixel.
        let bytes = bitmap_bytes(1, 2, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(bytes[..4], 40_u32.to_le_bytes());
        assert_eq!(bytes[14..16], [24, 0]);
        assert_eq!(bytes[40..], [4, 5, 6, 0, 1, 2, 3, 0]);
    }

    #[test]
    fn prefixes_are_taken_off_for_the_shell() {
        let cases = [
            (r"\\?\C:\clips\a.mp4", r"C:\clips\a.mp4"),
            (r"\\?\UNC\server\share\a.mp4", r"\\server\share\a.mp4"),
            (r"C:\clips\a.mp4", r"C:\clips\a.mp4"),
            (r"\\?\Volume{1}\a.mp4", r"\\?\Volume{1}\a.mp4"),
        ];
        for (given, expected) in cases {
            assert_eq!(plain_path(Path::new(given)).to_str(), Some(expected));
        }
        assert_eq!(shell_path(Path::new("C:/a/b")).to_str(), Some(r"C:\a\b"));
    }

    #[test]
    fn explorer_gets_unescaped_quotes() {
        let argument = select_argument(Path::new(r"C:\my clips\a,b.mp4"));
        assert_eq!(argument.to_str(), Some(r#"/select,"C:\my clips\a,b.mp4""#));
    }

    #[test]
    fn nothing_is_opened_for_paths_without_a_folder() {
        assert!(!reveal_in_explorer(""));
        assert!(!reveal_in_explorer(r"C:\no such folder rewarp\x\a.mp4"));
        assert!(!copy_file_to_clipboard(r"C:\no such folder rewarp\a.mp4"));
    }

    #[test]
    fn clipboard_data_has_header_and_closing_zeros() {
        let bytes = file_drop_bytes(&[Path::new("C:")]);
        assert_eq!(bytes.len(), 20 + 8);
        assert_eq!(bytes[..4], [20, 0, 0, 0]);
        assert_eq!(bytes[16..20], [1, 0, 0, 0]);
        assert_eq!(bytes[20..], [b'C', 0, b':', 0, 0, 0, 0, 0]);
        let bytes = file_drop_bytes(&[Path::new("a"), Path::new("b")]);
        assert_eq!(bytes[20..], [b'a', 0, 0, 0, b'b', 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_new_name_never_replaces_a_file() {
        let folder = TempFolder::new("rename");
        let file = |name: &str| folder.0.join(name);
        fs::write(file("a"), "a").expect("file");
        fs::write(file("b"), "b").expect("file");
        assert_eq!(rename_new(&file("a"), &file("b")).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!((fs::read(file("a")).unwrap(), fs::read(file("b")).unwrap()), (b"a".to_vec(), b"b".to_vec()));
        assert_eq!(rename_new(&file("none"), &file("c")).unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(move_new(&file("a"), &file("b")).unwrap_err().kind(), ErrorKind::AlreadyExists);
        // The same words as from the standard library, which others wait for.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(file("a")).expect("open");
        assert_eq!(rename_new(&file("a"), &file("c")).unwrap_err().raw_os_error(), Some(32));
        drop(held);
        // Only other letters, and a long path.
        rename_new(&file("a"), &file("A")).unwrap();
        assert!(fs::read_dir(&folder.0).unwrap().flatten().any(|e| e.file_name() == "A"));
        let deep = file(&"d".repeat(120)).join("e".repeat(120));
        fs::create_dir_all(verbatim_path(&deep)).expect("deep folder");
        rename_new(&file("A"), &deep.join("a")).unwrap();
        assert_eq!(fs::read(verbatim_path(&deep.join("a"))).unwrap(), b"a");
    }

    /// As if the new place was on another drive.
    #[test]
    fn what_is_copied_over_is_there_once() {
        let folder = TempFolder::new("drive");
        let [a, b, c] = ["a", "b", "c"].map(|name| folder.0.join(name));
        fs::write(&a, "a").expect("file");
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(90 * 86_400);
        File::options().write(true).open(&a).unwrap().set_times(FileTimes::new().set_created(long_ago)).unwrap();
        let made = |file: &Path| file.metadata().unwrap().created().unwrap();
        let before = made(&a);
        copy_over(&a, &b).unwrap();
        assert!(!a.exists() && fs::read(&b).unwrap() == b"a" && made(&b) == before);
        fs::write(&c, "c").expect("file");
        assert_eq!(copy_over(&b, &c).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!((fs::read(&b).unwrap(), fs::read(&c).unwrap()), (b"a".to_vec(), b"c".to_vec()));
        fs::remove_file(&c).unwrap();
        // Another program has it open and does not let it go.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(&b).expect("open");
        assert_eq!(copy_over(&b, &c).unwrap_err().raw_os_error(), Some(32));
        assert!(b.exists() && !c.exists());
        drop(held);
    }

    #[test]
    fn hiding_keeps_other_attributes_and_handles_long_paths() {
        let folder = TempFolder::new("hide");
        let deep = folder.0.join("d".repeat(120)).join("e".repeat(120));
        std::fs::create_dir_all(verbatim_path(&deep)).expect("deep folder");
        let file = deep.join("a.txt");
        std::fs::write(verbatim_path(&file), b"x").expect("file");
        let before = attributes(&file);
        hide_path(&file);
        hide_path(&file);
        assert_eq!(attributes(&file), before | FILE_ATTRIBUTE_HIDDEN.0);
        hide_path(&folder.0.join("missing"));
    }

    #[test]
    fn recycling_something_missing_is_fine() {
        let folder = TempFolder::new("bin");
        std::fs::write(folder.0.join("keep.txt"), b"x").expect("file");
        assert_eq!(move_to_recycle_bin(&folder.0.join("missing.mp4")), Ok(()));
        // Must not be read as "everything in the folder".
        assert_eq!(move_to_recycle_bin(&folder.0.join("*")), Ok(()));
        assert_eq!(move_to_recycle_bin(&folder.0.join("keep.txt\0")), Ok(()));
        assert!(folder.0.join("keep.txt").exists());
    }
}
