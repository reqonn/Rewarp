//! Speakers and microphones: their names for the settings, and finding the
//! chosen one again.

use windows::core::{BSTR, GUID, PCWSTR};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

use crate::mf::Com;
use crate::win_ffi::to_wide_null;

pub const DEFAULT_OUTPUT: &str = "Default System Output";
pub const DEFAULT_INPUT: &str = "Default Input Device";

/// What Windows knows about a device: its name, and what it is connected to.
const ABOUT: GUID = GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0);
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: ABOUT, pid: 14 };
const CONNECTED_TO: PROPERTYKEY = PROPERTYKEY { fmtid: ABOUT, pid: 24 };

/// Which way the sound goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Out,
    In,
}

impl Way {
    fn flow(self) -> EDataFlow {
        if self == Way::Out { eRender } else { eCapture }
    }

    fn default_name(self) -> &'static str {
        if self == Way::Out { DEFAULT_OUTPUT } else { DEFAULT_INPUT }
    }
}

/// Names for the settings, "default" first.
pub fn enumerate_output_devices() -> Vec<String> {
    names(Way::Out)
}

pub fn enumerate_input_devices() -> Vec<String> {
    names(Way::In)
}

fn names(way: Way) -> Vec<String> {
    let mut out = vec![way.default_name().to_owned()];
    for name in with_enumerator(|e| Some(list(e, way))).unwrap_or_default().into_iter().map(|(_, n)| n) {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The full name of a device whose name was saved shortened: earlier versions
/// knew only the first 31 letters.
pub fn full_name(devices: &[String], saved: &str) -> Option<String> {
    let full = |d: &&String| d.len() > saved.len() && d.starts_with(saved);
    if saved.len() < 20 || devices.iter().any(|d| d == saved) {
        return None;
    }
    devices.iter().find(full).cloned()
}

pub(super) fn with_enumerator<T>(run: impl FnOnce(&IMMDeviceEnumerator) -> Option<T>) -> Option<T> {
    let _com = Com::start();
    // SAFETY: COM runs on this thread until after `run`.
    let e: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
    run(&e)
}

fn list(e: &IMMDeviceEnumerator, way: Way) -> Vec<(IMMDevice, String)> {
    // SAFETY: plain calls into Windows, here and below.
    unsafe {
        let Ok(devices) = e.EnumAudioEndpoints(way.flow(), DEVICE_STATE_ACTIVE) else { return Vec::new() };
        (0..devices.GetCount().unwrap_or(0))
            .filter_map(|i| devices.Item(i).ok())
            .map(|d| {
                let name = name_of(&d);
                (d, name)
            })
            .collect()
    }
}

unsafe fn name_of(device: &IMMDevice) -> String {
    told_about(device, &FRIENDLY_NAME)
}

unsafe fn told_about(device: &IMMDevice, what: &PROPERTYKEY) -> String {
    device
        .OpenPropertyStore(STGM_READ)
        .and_then(|store| store.GetValue(what))
        .and_then(|v| BSTR::try_from(&v))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Made by software, and not something one can plug in. Mixers like
/// Voicemeeter and Sonar have such devices: what plays there is taken by them
/// and played on a real one.
pub(super) fn is_virtual(id: &str) -> bool {
    let connected_to = with_enumerator(|e| Some(unsafe { told_about(&by_id(e, id)?, &CONNECTED_TO) }));
    connected_to.is_some_and(|to| ["ROOT", "SWD"].iter().any(|nothing| to.eq_ignore_ascii_case(nothing)))
}

pub(super) fn id_of(device: &IMMDevice) -> Option<String> {
    unsafe {
        let id = device.GetId().ok()?;
        let s = id.to_string().ok();
        CoTaskMemFree(Some(id.0.cast()));
        s
    }
}

/// Whether the speakers are those of Windows, and not chosen in the settings.
pub fn is_default_output(chosen: &str) -> bool {
    is_default(Way::Out, chosen)
}

/// Whether it is left to Windows which device that is.
fn is_default(way: Way, chosen: &str) -> bool {
    let chosen = chosen.trim();
    chosen.is_empty() || chosen.eq_ignore_ascii_case(way.default_name())
}

/// The device to use now: the chosen one, or Windows' default when that is
/// unplugged or none was chosen.
fn find(e: &IMMDeviceEnumerator, way: Way, chosen: &str) -> Option<IMMDevice> {
    if !is_default(way, chosen) {
        let devices = list(e, way);
        let names: Vec<&str> = devices.iter().map(|(_, n)| n.as_str()).collect();
        if let Some(i) = best_match(&names, chosen) {
            return devices.into_iter().nth(i).map(|(d, _)| d);
        }
        let what = if way == Way::Out { "speakers are" } else { "microphone is" };
        crate::log::warn_once("sound", &format!("the chosen {what} not there, so those of Windows are used"));
    }
    let roles = if way == Way::Out {
        [eConsole, eMultimedia, eCommunications]
    } else {
        [eMultimedia, eCommunications, eConsole]
    };
    roles.into_iter().find_map(|r| unsafe { e.GetDefaultAudioEndpoint(way.flow(), r) }.ok())
}

/// The id of the device to use now, for [`by_id`]. `chosen` is its name.
pub(super) fn wanted(way: Way, chosen: &str) -> Option<String> {
    with_enumerator(|e| id_of(&find(e, way, chosen)?))
}

pub(super) fn by_id(e: &IMMDeviceEnumerator, id: &str) -> Option<IMMDevice> {
    // SAFETY: the text ends with 0 and outlives the call.
    unsafe { e.GetDevice(PCWSTR(to_wide_null(id).as_ptr())) }.ok()
}

fn best_match(names: &[&str], chosen: &str) -> Option<usize> {
    let chosen = chosen.trim().to_lowercase();
    let names: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let find = |fits: &dyn Fn(&String) -> bool| names.iter().position(|n| !n.is_empty() && fits(n));
    let plain = without_number(&chosen);
    find(&|n| *n == chosen)
        .or_else(|| find(&|n| n.starts_with(&chosen)))
        .or_else(|| find(&|n| without_number(n) == plain))
        .or_else(|| find(&|n| n.contains(&chosen) || chosen.contains(n.as_str())))
}

/// "Microphone (2- Yeti)" as "Microphone (Yeti)": Windows counts a device that
/// is plugged into another port as one more of them.
fn without_number(name: &str) -> String {
    let Some((before, inside)) = name.split_once('(') else { return name.to_owned() };
    let digits = inside.bytes().take_while(u8::is_ascii_digit).count();
    let rest = inside[digits..].strip_prefix("- ").filter(|_| digits > 0);
    format!("{before}({}", rest.unwrap_or(inside))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_that_opens_is_the_chosen_one() {
        for way in [Way::Out, Way::In] {
            for name in names(way).into_iter().skip(1) {
                let id = wanted(way, &name).unwrap();
                let opened = with_enumerator(|e| Some(unsafe { name_of(&by_id(e, &id)?) }));
                assert_eq!(opened, Some(name));
            }
        }
    }

    #[test]
    fn devices_are_found_by_old_short_names() {
        let names = ["Headset (2- Wireless Controller)", "Headset", "Speakers (Realtek High Definition Audio)"];
        assert_eq!(best_match(&names, "headset"), Some(1));
        assert_eq!(best_match(&names, "Speakers (Realtek High Definiti"), Some(2));
        assert_eq!(best_match(&names, "Monitor"), None);
        assert_eq!(best_match(&names, "  headset "), Some(1));

        let names = names.map(str::to_owned);
        assert_eq!(full_name(&names, "Speakers (Realtek High Definiti").as_ref(), Some(&names[2]));
        assert_eq!(full_name(&names, "Headset"), None);
        assert_eq!(full_name(&names, DEFAULT_OUTPUT), None);
    }

    /// The microphone of the laptop was recorded instead.
    #[test]
    fn a_device_is_found_at_another_port() {
        let names = ["Microphone (Realtek)", "Microphone (2- Yeti)", "Microphone (Yeti X)"];
        assert_eq!(best_match(&names, "Microphone (Yeti)"), Some(1));
        assert_eq!(best_match(&names, "Microphone (3- Yeti)"), Some(1));
        assert_eq!(best_match(&names, "Microphone (4- Yeti X)"), Some(2));
        // The very one goes first.
        let both = ["Microphone (2- Yeti)", "Microphone (Yeti)"];
        assert_eq!((best_match(&both, both[0]), best_match(&both, both[1])), (Some(0), Some(1)));
        for (name, plain) in [("a (12- b)", "a (b)"), ("a (2-b)", "a (2-b)"), ("a (2nd)", "a (2nd)"), ("2- a", "2- a"), ("a (", "a (")] {
            assert_eq!(without_number(name), plain);
        }
    }

    #[test]
    fn the_default_goes_by_several_names() {
        for (chosen, is) in [("", true), (" ", true), (DEFAULT_OUTPUT, true), ("default system output", true), ("Speakers", false)] {
            assert_eq!(is_default_output(chosen), is, "{chosen}");
        }
    }
}
