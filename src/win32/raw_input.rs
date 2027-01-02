//! Raw input: what Windows does with mice and keyboards besides the messages
//! for one window.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::{RegisterRawInputDevices, RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RIDEV_NOHOTKEYS, RIDEV_REMOVE};

/// The numbers of the desktop devices, and of mice and keyboards among them.
const DESKTOP: u16 = 1;
const MOUSE: u16 = 2;
const KEYBOARD: u16 = 6;

/// winit asks for all of it when it starts. While the window had the focus, each
/// move of the mouse drew it anew, also a move on another screen.
pub fn stop_raw_input() {
    ask_for(&[MOUSE, KEYBOARD], RIDEV_REMOVE);
}

/// While a hotkey is being chosen, the ones there are already do nothing and
/// their keys come to the window like any other, no matter which program they
/// belong to. Only while a window of ours has the focus.
pub fn hold_hotkeys_back(on: bool) {
    ask_for(&[KEYBOARD], if on { RIDEV_NOHOTKEYS } else { RIDEV_REMOVE });
}

fn ask_for(devices: &[u16], flags: RAWINPUTDEVICE_FLAGS) {
    // No window: it goes by the focus.
    let device = |&usage: &u16| RAWINPUTDEVICE { usUsagePage: DESKTOP, usUsage: usage, dwFlags: flags, hwndTarget: HWND::default() };
    let devices: Vec<_> = devices.iter().map(device).collect();
    // SAFETY: only reads the list.
    if let Err(e) = unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) } {
        crate::log::warn("window", &format!("raw input: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::GetRegisteredRawInputDevices;

    fn asked_for() -> Vec<(u16, u32)> {
        let (mut list, mut count) = ([RAWINPUTDEVICE::default(); 8], 8);
        // SAFETY: `count` says how many fit into the list.
        let found = unsafe { GetRegisteredRawInputDevices(Some(list.as_mut_ptr()), &mut count, size_of::<RAWINPUTDEVICE>() as u32) };
        list[..found as usize].iter().map(|device| (device.usUsage, device.dwFlags.0)).collect()
    }

    #[test]
    fn hotkeys_are_held_back_only_while_one_is_chosen() {
        ask_for(&[MOUSE, KEYBOARD], RAWINPUTDEVICE_FLAGS(0));
        assert_eq!(asked_for().len(), 2, "as winit does it");
        stop_raw_input();
        assert!(asked_for().is_empty());
        hold_hotkeys_back(true);
        assert_eq!(asked_for(), [(KEYBOARD, RIDEV_NOHOTKEYS.0)]);
        hold_hotkeys_back(false);
        assert!(asked_for().is_empty());
    }
}
