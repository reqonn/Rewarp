//! The connected screens.

use super::*;
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFOEXW};

/// A screen connected to this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Its HMONITOR.
    pub handle: isize,
    /// Windows' name for it, like "\\.\DISPLAY1".
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Pictures per second it is set to; 0 is unknown.
    pub hz: u32,
    pub main: bool,
    /// What its maker calls it, like "LG ULTRAGEAR".
    pub model: Option<String>,
    /// The screen of a laptop.
    pub built_in: bool,
}

/// Which screen each graphics card sends its picture to.
fn screens_in_use() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: both lists are as long as told, and Windows says how much it wrote.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).is_err() {
            return Vec::new();
        }
        let mut p = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut m = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p.as_mut_ptr(), &mut modes, m.as_mut_ptr(), None).is_err() {
            return Vec::new();
        }
        p.truncate(paths as usize);
        p
    }
}

fn windows_name_of(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    src.header.size = std::mem::size_of_val(&src) as u32;
    (src.header.adapterId, src.header.id) = (path.sourceInfo.adapterId, path.sourceInfo.id);
    // SAFETY: the header says what it is and how large.
    (unsafe { DisplayConfigGetDeviceInfo(&mut src.header) } == 0).then(|| from_wide_slice(&src.viewGdiDeviceName))
}

/// Windows' name, the maker's name and whether it is built in, of every screen.
pub(super) fn monitor_models() -> Vec<(String, Option<String>, bool)> {
    let about = |path: &DISPLAYCONFIG_PATH_INFO| {
        let name = windows_name_of(path)?;
        let mut to = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        to.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        to.header.size = std::mem::size_of_val(&to) as u32;
        (to.header.adapterId, to.header.id) = (path.targetInfo.adapterId, path.targetInfo.id);
        // SAFETY: as above.
        if unsafe { DisplayConfigGetDeviceInfo(&mut to.header) } != 0 {
            return None;
        }
        let built_in = [DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS]
            .contains(&to.outputTechnology);
        let model = from_wide_slice(&to.monitorFriendlyDeviceName).trim().to_owned();
        Some((name, Some(model).filter(|model| !model.is_empty()), built_in))
    };
    screens_in_use().iter().filter_map(about).collect()
}

/// How bright a screen with HDR shows ordinary white, where 1 is 80 nits. In the
/// settings of Windows it is the slider for the brightness of SDR content.
pub fn ordinary_white(screen: HMONITOR) -> Option<f32> {
    let name = name_of(screen)?;
    let path = screens_in_use().into_iter().find(|path| windows_name_of(path).as_ref() == Some(&name))?;
    let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    white.header.size = std::mem::size_of_val(&white) as u32;
    (white.header.adapterId, white.header.id) = (path.targetInfo.adapterId, path.targetInfo.id);
    // SAFETY: the header says what it is and how large.
    let known = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 && white.SDRWhiteLevel > 0;
    known.then(|| white.SDRWhiteLevel as f32 / 1000.0)
}

/// Windows' name for a screen, like "\\.\DISPLAY1".
fn name_of(screen: HMONITOR) -> Option<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is as large as it says; a screen that is gone gives an error.
    unsafe { GetMonitorInfoW(screen, &mut info.monitorInfo) }.as_bool().then(|| from_wide_slice(&info.szDevice))
}

/// All screens, the main one first, the others from left to right.
pub fn monitors() -> Vec<Monitor> {
    let mut list = plain_monitors();
    let models = monitor_models();
    for m in &mut list {
        let name: Vec<u16> = m.name.encode_utf16().chain([0]).collect();
        m.hz = refresh_hz(PCWSTR(name.as_ptr())).unwrap_or(0);
        if let Some((_, model, built_in)) = models.iter().find(|x| x.0 == m.name) {
            (m.model, m.built_in) = (model.clone(), *built_in);
        }
    }
    list
}

/// The same without `hz`, `model` and `built_in`, which take longer to find out.
fn plain_monitors() -> Vec<Monitor> {
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC};

    unsafe extern "system" fn add(h: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let list = &mut *(out.0 as *mut Vec<(i32, Monitor)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(h, &mut info.monitorInfo).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let name = String::from_utf16_lossy(&info.szDevice).trim_end_matches('\0').to_owned();
            let main = info.monitorInfo.dwFlags & 1 != 0;
            list.push((r.left, Monitor {
                handle: h.0 as isize,
                name,
                width: (r.right - r.left) as u32,
                height: (r.bottom - r.top) as u32,
                hz: 0,
                main,
                model: None,
                built_in: false,
            }));
        }
        TRUE
    }
    let mut list: Vec<(i32, Monitor)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(std::ptr::addr_of_mut!(list) as isize));
    }
    list.sort_by_key(|(left, m)| (!m.main, *left));
    list.into_iter().map(|(_, m)| m).collect()
}

/// The handle of the screen called `name`, or of the main one when that is
/// not connected. Cheap enough to ask every second.
pub fn screen_or_main(name: &str) -> Option<isize> {
    let screens = plain_monitors();
    screens.iter().find(|m| m.name == name).or(screens.first()).map(|m| m.handle)
}

/// Where a screen is on the desktop.
pub fn monitor_rect(screen: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let known = unsafe { GetMonitorInfoW(screen, &mut info) }.as_bool();
    let r = info.rcMonitor;
    (known && r.right > r.left && r.bottom > r.top).then_some(r)
}

/// The screen with our window.
pub struct OurScreen {
    /// Its HMONITOR.
    pub handle: isize,
    /// Windows' name for it, like "\\.\DISPLAY1".
    pub name: String,
    /// Pictures per second it is set to.
    pub hz: u32,
    /// Our window is the one in use.
    pub in_front: bool,
}

/// `None` without a window, or while Windows does not know the screen.
pub fn our_screen() -> Option<OurScreen> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let ours = find_own_main_hwnd()?;
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: only asks. `info` is as large as it says and outlives the calls.
    unsafe {
        let screen = MonitorFromWindow(ours, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(screen, &mut info.monitorInfo).as_bool().then_some(())?;
        Some(OurScreen {
            handle: screen.0 as isize,
            name: from_wide_slice(&info.szDevice),
            hz: refresh_hz(PCWSTR(info.szDevice.as_ptr()))?,
            in_front: GetForegroundWindow() == ours,
        })
    }
}

/// How often the screen with our window (or the main one) shows a picture.
pub fn display_refresh_hz() -> u32 {
    our_screen().map(|s| s.hz).or_else(|| refresh_hz(PCWSTR::null())).unwrap_or(60)
}

fn refresh_hz(screen: PCWSTR) -> Option<u32> {
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: `screen` is null or ends with a zero, and `mode` is writable.
    let known = unsafe { EnumDisplaySettingsW(screen, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
    (known && (24..=1000).contains(&mode.dmDisplayFrequency)).then_some(mode.dmDisplayFrequency)
}
