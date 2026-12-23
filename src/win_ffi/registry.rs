//! Small values in the Windows registry.

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY, REG_DWORD, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ,
};

use super::to_wide_null;

/// The text of a value. `None` if it is missing or empty. Some programs
/// (NVIDIA's) keep their texts as plain bytes; those are read too.
pub fn reg_string(hive: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (to_wide_null(key), to_wide_null(name));
    let mut buf = [0_u16; 1024];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the buffer is as long as `bytes` says.
    unsafe {
        let kinds = RRF_RT_REG_SZ | RRF_RT_REG_BINARY;
        let data = Some(buf.as_mut_ptr().cast());
        RegGetValueW(hive, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), kinds, None, data, Some(&mut bytes))
            .ok()
            .ok()?;
    }
    let text = String::from_utf16_lossy(&buf[..(bytes as usize / 2).min(buf.len())]);
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// A number. `None` when it is not there.
pub fn reg_number(hive: HKEY, key: &str, name: &str) -> Option<u32> {
    let (key, name) = (to_wide_null(key), to_wide_null(name));
    let (mut number, mut bytes) = (0_u32, 4_u32);
    // SAFETY: `bytes` is the size of `number`, and all live through the call.
    let read = unsafe { RegGetValueW(hive, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_DWORD, None, Some((&raw mut number).cast()), Some(&mut bytes)) };
    read.is_ok().then_some(number)
}

/// The first byte of a value that is plain bytes.
pub fn reg_first_byte(hive: HKEY, key: &str, name: &str) -> Option<u8> {
    let (key, name) = (to_wide_null(key), to_wide_null(name));
    let (mut data, mut bytes) = ([0_u8; 64], 64_u32);
    // SAFETY: `bytes` is the size of `data`, and all live through the call.
    let read = unsafe { RegGetValueW(hive, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr().cast()), Some(&mut bytes)) };
    (read.is_ok() && bytes > 0).then_some(data[0])
}

/// Writes a text; the key is made if needed.
pub fn reg_set_string(hive: HKEY, key: &str, name: &str, text: &str) -> bool {
    let text = to_wide_null(text);
    let bytes = std::mem::size_of_val(&text[..]) as u32;
    reg_set(hive, key, name, REG_SZ.0, text.as_ptr().cast(), bytes)
}

pub fn reg_set_number(hive: HKEY, key: &str, name: &str, number: u32) -> bool {
    reg_set(hive, key, name, REG_DWORD.0, std::ptr::from_ref(&number).cast(), 4)
}

fn reg_set(hive: HKEY, key: &str, name: &str, kind: u32, data: *const std::ffi::c_void, bytes: u32) -> bool {
    let (key, name) = (to_wide_null(key), to_wide_null(name));
    // SAFETY: `data` points to `bytes` bytes, see the two callers.
    unsafe { RegSetKeyValueW(hive, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), kind, Some(data), bytes).is_ok() }
}

pub fn reg_delete_value(hive: HKEY, key: &str, name: &str) -> bool {
    let (key, name) = (to_wide_null(key), to_wide_null(name));
    // SAFETY: both texts end in 0.
    unsafe { RegDeleteKeyValueW(hive, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())).is_ok() }
}

/// Removes a key and everything in it.
pub fn reg_delete_key(hive: HKEY, key: &str) -> bool {
    let key = to_wide_null(key);
    // SAFETY: the text ends in 0.
    unsafe { RegDeleteTreeW(hive, PCWSTR(key.as_ptr())).is_ok() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_BINARY};

    #[test]
    fn values_come_back_and_can_be_removed() {
        let key = format!(r"Software\RewarpTest{}", std::process::id());
        assert!(reg_set_string(HKEY_CURRENT_USER, &key, "Name", "Größe 1"));
        assert!(reg_set_number(HKEY_CURRENT_USER, &key, "Number", 7));
        assert_eq!(reg_string(HKEY_CURRENT_USER, &key, "Name").as_deref(), Some("Größe 1"));
        assert_eq!(reg_string(HKEY_CURRENT_USER, &key, "Number"), None, "not a text");
        let bytes = [3_u8, 0, 0, 0, 9, 9, 9, 9, 9, 9, 9, 9];
        assert!(reg_set(HKEY_CURRENT_USER, &key, "Bytes", REG_BINARY.0, bytes.as_ptr().cast(), 12));
        assert_eq!(reg_first_byte(HKEY_CURRENT_USER, &key, "Bytes"), Some(3));
        assert_eq!(reg_first_byte(HKEY_CURRENT_USER, &key, "Name"), None, "not bytes");
        assert!(reg_delete_value(HKEY_CURRENT_USER, &key, "Name"));
        assert_eq!(reg_string(HKEY_CURRENT_USER, &key, "Name"), None);
        assert!(reg_delete_key(HKEY_CURRENT_USER, &key));
        assert!(!reg_delete_key(HKEY_CURRENT_USER, &key));
    }
}
