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

/// Only our own programs, and only from our own folder.
pub(super) fn is_trusted_program(program: &Path, own_folder: Option<&Path>) -> bool {
    let Ok(real) = program.canonicalize() else { return false };
    let is_named = |own: &&str| real.file_name().is_some_and(|name| name.eq_ignore_ascii_case(own));
    let is_ours = ["rewarp.exe", RECORDER_EXE].iter().any(is_named);
    is_ours && real.parent().zip(own_folder).is_some_and(|(folder, own)| same_folder(folder, own))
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
    use crate::test_dir::TestDir;

    #[test]
    fn own_programs_count_only_from_the_own_folder() {
        let base = TestDir::new("pipe");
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
        assert!(!trusted(own.join("rewarp-setup.exe")), "does not exist");
        assert!(!is_trusted_program(&own.join("rewarp.exe"), None));
    }
}
