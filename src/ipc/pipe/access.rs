//! Who may open the pipe, and which programs get an answer.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::Owned;
use crate::ipc::RECORDER_EXE;

pub(super) fn own_folder() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?.canonicalize().ok()?;
    Some(program.parent()?.to_path_buf())
}

/// Our own programs count only from our own folder; the installer from any.
pub(super) fn is_trusted_program(program: &Path, own_folder: Option<&Path>) -> bool {
    // Some RAM and network drives cannot resolve links. An installer is known
    // by its name alone, so the plain path will do.
    let real = program.canonicalize().ok();
    let shown = real.as_deref().unwrap_or(program);
    let Some(name) = shown.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if is_installer_name(name) {
        return true;
    }
    let ours = ["rewarp.exe", RECORDER_EXE, "rewarp-uninstall.exe"];
    if !ours.iter().any(|own| name.eq_ignore_ascii_case(own)) {
        return false;
    }
    match (real.as_deref().and_then(Path::parent), own_folder) {
        (Some(folder), Some(own)) => same_folder(folder, own),
        _ => false,
    }
}

fn is_installer_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("rewarp-setup") && name.ends_with(".exe")
}

fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.to_str(), b.to_str()) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => a == b,
    }
}

/// Lets in this user and Windows itself. The medium label lets the window talk
/// to a recorder that runs as administrator.
pub(super) struct Access(PSECURITY_DESCRIPTOR);

impl Access {
    pub(super) fn this_user_only() -> Option<Self> {
        let sid = user_sid()?;
        let rules = HSTRING::from(format!("D:(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the text and the out-pointer are valid during the call.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &rules,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .ok()?;
        Some(Self(descriptor))
    }

    /// Valid as long as `self`.
    pub(super) fn descriptor(&self) -> *mut c_void {
        self.0 .0
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: Windows allocated it with LocalAlloc, and we own it.
        unsafe { LocalFree(HLOCAL(self.0 .0)) };
    }
}

fn user_sid() -> Option<String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle needs no closing; the token is owned below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    let token = Owned(token);
    let mut needed = 0u32;
    // The first call only tells the size.
    // SAFETY: no buffer is given.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
    if (needed as usize) < size_of::<TOKEN_USER>() {
        return None;
    }
    // u64 elements, since TOKEN_USER holds a pointer and must be aligned.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let mut text = PWSTR::null();
    // SAFETY: the buffer is aligned and has `needed` bytes. The SID points into
    // it, and it outlives the last use.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
        .ok()?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        LocalFree(HLOCAL(text.0.cast()));
        sid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installers_are_known_by_name() {
        for name in [
            "rewarp-setup.exe",
            "rewarp-setup-x64.exe",
            "Rewarp-Setup-x64 (1).exe",
            "rewarp-setup-2.1.0-4711.exe",
        ] {
            assert!(is_installer_name(name), "{name}");
            let elsewhere = Path::new(r"C:\nowhere").join(name);
            assert!(is_trusted_program(&elsewhere, None), "{name}");
        }
        for name in ["rewarp.exe", "other-rewarp-setup.exe", "rewarp-setup.dll"] {
            assert!(!is_installer_name(name), "{name}");
        }
    }

    #[test]
    fn own_programs_count_only_from_the_own_folder() {
        let base = std::env::temp_dir().join(format!("rewarp-pipe-{}", std::process::id()));
        let (own, other) = (base.join("Own"), base.join("other"));
        for folder in [&own, &other] {
            std::fs::create_dir_all(folder).unwrap();
            for name in ["rewarp.exe", "Rewarp-Recorder.exe", "someone.exe"] {
                std::fs::write(folder.join(name), "").unwrap();
            }
        }
        let own_real = own.canonicalize().unwrap();
        let trusted = |path: PathBuf| is_trusted_program(&path, Some(&own_real));
        assert!(trusted(own.join("rewarp.exe")));
        assert!(trusted(base.join("OWN").join("REWARP-recorder.exe")));
        assert!(!trusted(own.join("someone.exe")));
        assert!(!trusted(other.join("rewarp.exe")));
        assert!(!trusted(own.join("rewarp-uninstall.exe")), "does not exist");
        assert!(!is_trusted_program(&own.join("rewarp.exe"), None));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
