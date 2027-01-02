//! The graphics cards of this PC, their drivers and the screens on them.

use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput, IDXGIOutput6, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_OUTPUT_DESC,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use crate::win32::{text_of_wide, monitors, Monitor};

/// One line for each card, like `NVIDIA GeForce RTX 5060, driver 32.0.15.9186,
/// 1920x1080 at 239 Hz (100%)`.
pub(super) fn cards_and_screens() -> Vec<String> {
    // SAFETY: only asks; every result is owned.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    let screens = monitors();
    (0..).map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok()).filter_map(|card| describe(&card, &screens)).collect()
}

fn describe(card: &IDXGIAdapter1, screens: &[Monitor]) -> Option<String> {
    // SAFETY: calls on a live object.
    let (desc, driver) = unsafe { (card.GetDesc1().ok()?, card.CheckInterfaceSupport(&IDXGIDevice::IID)) };
    if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
        return None;
    }
    let mut parts = vec![text_of_wide(&desc.Description).trim().to_owned()];
    parts.push(driver.map_or_else(|_| "driver unknown".to_owned(), |version| format!("driver {}", version_text(version))));
    // SAFETY: past the last screen this is an error, which ends the list.
    let outputs = (0..).map_while(|i| unsafe { card.EnumOutputs(i) }.ok());
    parts.extend(outputs.filter_map(|output| screen_on(&output, screens)));
    Some(parts.join(", "))
}

/// Four numbers of 16 bits each.
fn version_text(version: i64) -> String {
    [48, 32, 16, 0].map(|bits| ((version >> bits) & 0xffff).to_string()).join(".")
}

fn screen_on(output: &IDXGIOutput, screens: &[Monitor]) -> Option<String> {
    // SAFETY: calls on a live object.
    let desc: DXGI_OUTPUT_DESC = unsafe { output.GetDesc() }.ok()?;
    let screen = screens.iter().find(|screen| screen.handle == desc.Monitor.0 as isize)?;
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the numbers outlive the call.
    let _ = unsafe { GetDpiForMonitor(desc.Monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
    // SAFETY: as above.
    let colors = output.cast::<IDXGIOutput6>().and_then(|output| unsafe { output.GetDesc1() });
    let hdr = colors.is_ok_and(|desc| desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
    Some(format!(
        "{}{}x{} at {} Hz ({}%{})",
        if screen.main { "main screen " } else { "" },
        screen.width,
        screen.height,
        screen.hz,
        dpi * 100 / 96,
        if hdr { ", HDR" } else { "" },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_version_is_readable() {
        assert_eq!(version_text((32 << 48) | (15 << 16) | 9186), "32.0.15.9186");
    }

    #[test]
    fn every_card_is_named_with_its_driver() {
        for card in cards_and_screens() {
            println!("{card}");
            assert!(card.contains(", driver "), "{card}");
        }
    }
}
