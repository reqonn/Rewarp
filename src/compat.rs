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

const MEDIA_MISSING: (&str, &str) = (
    "Media Feature Pack missing (Windows N)",
    "Windows media features are missing, which Windows N leaves out. Add the Media Feature Pack in Optional features",
);
const NO_ENCODER: (&str, &str) = (
    "Records on the processor, up to 1080p 60 fps",
    "This graphics card has no video encoder. Rewarp records on the processor instead, up to 1080p at 60 fps",
);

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
    /// A few words, for one line.
    pub short: String,
    /// The whole sentence.
    pub text: String,
    /// A page that fixes it, if there is one.
    pub fix: Option<&'static str>,
}

impl Check {
    fn new(level: Level, (short, text): (impl Into<String>, impl Into<String>)) -> Self {
        Self { level, short: short.into(), text: text.into(), fix: None }
    }

    fn fine(text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(Level::Fine, (text.clone(), text))
    }

    fn note(words: (impl Into<String>, impl Into<String>)) -> Self {
        Self::new(Level::Note, words)
    }

    fn problem(words: (impl Into<String>, impl Into<String>), fix: Option<&'static str>) -> Self {
        Self { fix, ..Self::new(Level::Problem, words) }
    }

    /// What a PC without an encoder or without media features would see; for
    /// screenshots of Setup.
    pub fn made_up(problem: bool) -> Self {
        if problem {
            Self::problem(MEDIA_MISSING, Some("ms-settings:optionalfeatures"))
        } else {
            Self::note(NO_ENCODER)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
    /// For the line under the result, like "Windows 11 · NVIDIA GeForce RTX 5060".
    pub windows: String,
    pub graphics: Option<String>,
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
    let build = windows_build(&mut report);
    report.checks.push(build);
    let media = MediaFoundation::load();
    report.checks.push(match &media {
        Some(_) => Check::fine("Windows media features are there"),
        None => Check::problem(MEDIA_MISSING, Some("ms-settings:optionalfeatures")),
    });
    let card = graphics_card();
    report.graphics = card.as_ref().ok().cloned();
    report.checks.push(match card {
        Ok(name) => Check::fine(format!("Graphics card: {name}")),
        Err(words) => Check::problem(words, None),
    });
    if let Some(mf) = &media {
        report.checks.extend(video_checks(mf));
    }
    report.checks.push(free_space(clips));
    for c in &report.checks {
        crate::log::info("compat", &format!("{:?}: {}", c.level, c.text));
    }
    report
}

fn windows_build(report: &mut Report) -> Check {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = crate::win_ffi::reg_string(HKEY_LOCAL_MACHINE, key, "CurrentBuild")
        .and_then(|b| b.parse::<u32>().ok())
        .unwrap_or(0);
    match build {
        22_000.. => {
            report.windows = "Windows 11".to_owned();
            Check::fine("Windows 11")
        }
        19_041.. => {
            report.windows = "Windows 10".to_owned();
            Check::note((
                "Made for Windows 11, not tested on Windows 10",
                "Rewarp is made for Windows 11. It should run on Windows 10, but it is not tested there",
            ))
        }
        _ => {
            report.windows = "Windows".to_owned();
            let words = ("Needs Windows 10 version 2004 or newer", "Rewarp needs Windows 10 version 2004 or newer, best Windows 11");
            Check::problem(words, Some("ms-settings:windowsupdate"))
        }
    }
}

/// The first real graphics card (not Windows' stand-in) that can do D3D11.
fn graphics_card() -> Result<String, (String, String)> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
        .map_err(|e| ("DirectX is not working".to_owned(), format!("DirectX is not working: {e}")))?;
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
    let (short, text) = if software_only {
        ("No graphics driver installed", "No graphics driver is installed. Install the driver for your graphics card first")
    } else {
        ("No DirectX 11 graphics card", "No graphics card with DirectX 11 was found")
    };
    Err((short.to_owned(), text.to_owned()))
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
        checks.push(Check::fine("Records on the graphics card"));
    } else {
        checks.push(Check::note(NO_ENCODER));
    }
    let plays_hevc = mf.count(MFT_CATEGORY_VIDEO_DECODER, false, MFVideoFormat_HEVC) > 0;
    if hevc && !plays_hevc {
        let mut c = Check::note((
            "Saves H.264, HEVC Video Extensions missing",
            "Clips are saved as H.264. Get HEVC Video Extensions from the Microsoft Store for smaller clips",
        ));
        c.fix = Some("ms-windows-store://search/?query=HEVC%20Video%20Extensions");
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
        Check::note((
            format!("Only {gb:.1} GB free on {drive}"),
            format!("Only {gb:.1} GB free on {drive}. Clips need room; you can pick another folder later"),
        ))
    } else {
        Check::fine(format!("{gb:.0} GB free on {drive}"))
    }
}

/// Opens the Windows page that fixes a check. Only the pages named in this
/// file, never text from elsewhere.
pub fn open_fix(check: &Check) {
    let Some(page) = check.fix else { return };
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
            Some(Self { lib, enumerate: std::mem::transmute(enumerate), shutdown: std::mem::transmute(shutdown), com })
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
        assert!(report.graphics.is_some());
    }
}
