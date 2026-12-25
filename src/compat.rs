//! Can this PC run Rewarp? Setup asks before it installs, so nobody installs
//! the app just to find out it cannot record.
//!
//! Setup must start on every PC, also on Windows "N" editions without the
//! media features: Media Foundation is only loaded here, never linked.

use std::path::Path;

use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Media::MediaFoundation::{
    MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_REGISTER_TYPE_INFO, MFMediaType_Video, MFVideoFormat_AV1,
    MFVideoFormat_H264, MFVideoFormat_HEVC,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

/// A way to fix a check: the words on the button and the Windows page.
pub type Fix = (&'static str, &'static str);

const ADD_MEDIA: Fix = ("Add them", "ms-settings:optionalfeatures");
const GET_HEVC: Fix = ("Get it", "ms-windows-store://search/?query=HEVC%20Video%20Extensions");
const UPDATE_WINDOWS: Fix = ("Update Windows", "ms-settings:windowsupdate");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Fine,
    /// Works, with something worth knowing.
    Note,
    /// Rewarp will not work until this is fixed.
    Problem,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    /// What it means for the person, in a sentence.
    pub text: String,
    /// A few words for the list of everything that was checked.
    pub item: String,
    pub fix: Option<Fix>,
}

impl Check {
    fn fine(item: impl Into<String>) -> Self {
        let item = item.into();
        Self { level: Level::Fine, text: item.clone(), item, fix: None }
    }

    fn note(item: impl Into<String>, text: impl Into<String>) -> Self {
        Self { level: Level::Note, text: text.into(), item: item.into(), fix: None }
    }

    fn problem(item: impl Into<String>, text: impl Into<String>, fix: Option<Fix>) -> Self {
        Self { level: Level::Problem, text: text.into(), item: item.into(), fix }
    }

    fn media_missing() -> Self {
        Self::problem("Windows media features: missing", "Windows media features are missing on this PC.", Some(ADD_MEDIA))
    }

    fn no_encoder() -> Self {
        Self::note(
            "Video encoder: none, uses the processor",
            "Your graphics card can't encode video, so Rewarp uses the processor (up to 1080p, 60 fps).",
        )
    }

    /// What a PC without an encoder or without media features would see; for
    /// screenshots of Setup.
    pub fn made_up(problem: bool) -> Self {
        if problem {
            Self::media_missing()
        } else {
            Self::no_encoder()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn worst(&self) -> Level {
        self.checks.iter().map(|c| c.level).max().unwrap_or(Level::Fine)
    }

    /// The most important finding first.
    pub fn first(&self, level: Level) -> Option<&Check> {
        self.checks.iter().find(|c| c.level == level)
    }
}

/// Runs every check. Takes up to a second; call it off the UI thread.
/// `clips` is where the clips will go, for the free space.
pub fn check_this_pc(clips: &Path) -> Report {
    let mut report = Report::default();
    report.checks.push(windows_build());
    let media = MediaFoundation::load();
    report.checks.push(match &media {
        Some(_) => Check::fine("Windows media features"),
        None => Check::media_missing(),
    });
    report.checks.push(match graphics_card() {
        Ok(name) => Check::fine(name),
        Err(problem) => problem,
    });
    if let Some(mf) = &media {
        report.checks.extend(video_checks(mf));
    }
    report.checks.push(free_space(clips));
    for c in &report.checks {
        crate::log::info("compat", &format!("{:?}: {}", c.level, c.item));
    }
    report
}

fn windows_build() -> Check {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = crate::win_ffi::reg_string(HKEY_LOCAL_MACHINE, key, "CurrentBuild")
        .and_then(|b| b.parse::<u32>().ok())
        .unwrap_or(0);
    match build {
        22_000.. => Check::fine("Windows 11"),
        19_041.. => Check::note("Windows 10", "Rewarp is made for Windows 11. It should work on Windows 10 too."),
        _ => Check::problem("Windows: too old", "Rewarp needs Windows 10 (version 2004) or newer.", Some(UPDATE_WINDOWS)),
    }
}

/// The first real graphics card (not Windows' stand-in) that can do D3D11.
fn graphics_card() -> Result<String, Check> {
    let broken = || Check::problem("DirectX: not working", "DirectX isn't working. Update your graphics driver.", None);
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|_| broken())?;
    let mut software_only = false;
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        // 0x1414 is Microsoft: the basic display driver.
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || desc.VendorId == 0x1414 {
            software_only = true;
            continue;
        }
        if can_do_d3d11(&adapter) {
            return Ok(crate::win_ffi::from_wide_slice(&desc.Description).trim().to_owned());
        }
    }
    Err(if software_only {
        Check::problem("Graphics driver: missing", "No graphics driver found. Install the one for your graphics card.", None)
    } else {
        Check::problem("Graphics card: no DirectX 11", "Rewarp needs a graphics card with DirectX 11.", None)
    })
}

fn can_do_d3d11(adapter: &IDXGIAdapter1) -> bool {
    let levels = [D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&levels),
            D3D11_SDK_VERSION,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

fn video_checks(mf: &MediaFoundation) -> Vec<Check> {
    let encodes = |format| mf.count(MFT_CATEGORY_VIDEO_ENCODER, true, format) > 0;
    let (h264, hevc, av1) = (encodes(MFVideoFormat_H264), encodes(MFVideoFormat_HEVC), encodes(MFVideoFormat_AV1));
    let mut checks = Vec::new();
    if h264 || hevc || av1 {
        checks.push(Check::fine("Video encoder on the graphics card"));
    } else {
        checks.push(Check::no_encoder());
    }
    let plays_hevc = mf.count(MFT_CATEGORY_VIDEO_DECODER, false, MFVideoFormat_HEVC) > 0;
    if hevc && !plays_hevc {
        let mut c = Check::note(
            "HEVC Video Extensions: missing",
            "Clips will be saved as H.264. HEVC Video Extensions make them smaller.",
        );
        c.fix = Some(GET_HEVC);
        checks.push(c);
    }
    checks
}

/// Under 5 GB free, clips soon have no room.
fn free_space(clips: &Path) -> Check {
    // The folder may not be there yet; its drive is.
    let probe = clips.ancestors().find(|p| p.exists()).unwrap_or(clips);
    let Some(free) = crate::library::free_disk_space_bytes(probe) else {
        return Check::fine("Space for clips");
    };
    let gb = free as f64 / 1_073_741_824.0;
    let drive = probe.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    if gb < 5.0 {
        Check::note(
            format!("{gb:.1} GB free on {drive}"),
            format!("Only {gb:.1} GB free on {drive}. You can pick another folder for clips later."),
        )
    } else {
        Check::fine(format!("{gb:.0} GB free on {drive}"))
    }
}

/// Opens the Windows page that fixes a check.
pub fn open_fix(check: &Check) {
    if let Some((_, page)) = check.fix {
        open_page(page);
    }
}

/// A page of Windows. Only ones named in our code, never text from elsewhere.
pub(crate) fn open_page(page: &'static str) {
    if !(page.starts_with("ms-settings:") || page.starts_with("ms-windows-store:")) {
        return;
    }
    use windows::core::w;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let target = crate::win_ffi::to_wide_null(page);
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

type StartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
type ShutdownFn = unsafe extern "system" fn() -> HRESULT;
type EnumFn = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut *mut std::ffi::c_void,
    *mut u32,
) -> HRESULT;

/// Media Foundation, loaded by hand: if it is missing, Setup still runs.
struct MediaFoundation {
    lib: HMODULE,
    enumerate: EnumFn,
    shutdown: ShutdownFn,
    com: bool,
}

impl MediaFoundation {
    fn load() -> Option<Self> {
        let name: Vec<u16> = "mfplat.dll\0".encode_utf16().collect();
        let other: Vec<u16> = "mfreadwrite.dll\0".encode_utf16().collect();
        unsafe {
            // The app needs both to start at all.
            let reader = LoadLibraryExW(PCWSTR(other.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let _ = FreeLibrary(reader);
            let lib = LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let find = |n: &[u8]| GetProcAddress(lib, windows::core::PCSTR(n.as_ptr()));
            let (Some(start), Some(enumerate), Some(shutdown)) =
                (find(b"MFStartup\0"), find(b"MFTEnumEx\0"), find(b"MFShutdown\0"))
            else {
                let _ = FreeLibrary(lib);
                return None;
            };
            let start: StartupFn = std::mem::transmute(start);
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            // MF_VERSION, MFSTARTUP_FULL.
            if start(0x0002_0070, 0).is_err() {
                if com {
                    CoUninitialize();
                }
                let _ = FreeLibrary(lib);
                return None;
            }
            let enumerate: EnumFn = std::mem::transmute(enumerate);
            let shutdown: ShutdownFn = std::mem::transmute(shutdown);
            Some(Self { lib, enumerate, shutdown, com })
        }
    }

    /// How many encoders or decoders there are for a format. `hardware`:
    /// only the graphics card's.
    fn count(&self, category: GUID, hardware: bool, format: GUID) -> usize {
        let video = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format };
        let encoder = category == MFT_CATEGORY_VIDEO_ENCODER;
        let (takes, makes) = if encoder { (std::ptr::null(), &raw const video) } else { (&raw const video, std::ptr::null()) };
        let flags = if hardware {
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT
        } else {
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SYNCMFT
        };
        let (mut list, mut n) = (std::ptr::null_mut(), 0_u32);
        // SAFETY: the list and what is in it are ours to free.
        unsafe {
            let flags = (flags | MFT_ENUM_FLAG_SORTANDFILTER).0 as u32;
            if (self.enumerate)(category, flags, takes, makes, &mut list, &mut n).is_err() || list.is_null() {
                return 0;
            }
            for i in 0..n as usize {
                let item = *list.add(i);
                if !item.is_null() {
                    drop(<windows::core::IUnknown as windows::core::Interface>::from_raw(item));
                }
            }
            CoTaskMemFree(Some(list.cast_const().cast()));
        }
        n as usize
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
            if self.com {
                CoUninitialize();
            }
            let _ = FreeLibrary(self.lib);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real graphics card, so not on CI.
    /// `cargo test --lib this_pc_passes -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn this_pc_passes() {
        let report = check_this_pc(&std::env::temp_dir());
        for c in &report.checks {
            println!("{:?}: {}", c.level, c.text);
        }
        assert_ne!(report.worst(), Level::Problem);
    }
}
