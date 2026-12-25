//! Up to 2.5.1 the recorder ran as administrator, so the clips from then belong
//! to the administrators. On some drives the user may not change those files
//! without such rights. Run as administrator, Rewarp puts that right.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    GetExplicitEntriesFromAclW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W,
    GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// What the user is told when Windows says no.
pub const REFUSED: &str = "Windows does not let Rewarp change this clip. Start Rewarp once as administrator, then try again";

/// Whether Windows refused it for want of rights.
pub fn is_refusal(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(5)
}

/// Does it as soon as nobody else has the file open, as a player that is just
/// closing, but does not wait long.
pub fn when_free<T>(mut work: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const IN_USE: [i32; 2] = [32, 33];
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        match work() {
            Err(e) if e.raw_os_error().is_some_and(|code| IN_USE.contains(&code)) && Instant::now() < give_up => {
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Lets this user change everything in the clips folder. Only works as
/// administrator; does nothing where it was done before.
pub fn let_user_change(folder: &Path) {
    // Never a whole drive.
    if folder.parent().is_none() || !folder.is_dir() {
        return;
    }
    match grant(folder) {
        Ok(true) => crate::log::info("library", "the user may change all clips again"),
        Ok(false) => {}
        Err(e) => crate::log::warn("library", &format!("rights of the clips folder not changed: {e}")),
    }
}

/// The user of this process, for as long as the value lives.
struct User(Vec<u64>);

impl User {
    fn current() -> windows::core::Result<Self> {
        let mut token = HANDLE::default();
        let mut size = 0;
        // SAFETY: the first question only gives the size; the buffer of the
        // second has it, and is aligned for the pointer inside.
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
            let mut user = vec![0_u64; (size as usize).max(size_of::<TOKEN_USER>()).div_ceil(8)];
            let told = GetTokenInformation(token, TokenUser, Some(user.as_mut_ptr().cast()), size, &mut size);
            let _ = CloseHandle(token);
            told.map(|()| Self(user))
        }
    }

    fn sid(&self) -> PSID {
        // SAFETY: Windows filled the buffer with this struct.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

/// Memory that Windows made for us.
struct Local(*mut std::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: made with LocalAlloc, and ours.
        unsafe { LocalFree(HLOCAL(self.0)) };
    }
}

/// True if something had to be changed. Windows passes the new rule on to all
/// that is in the folder, also to what comes later.
fn grant(folder: &Path) -> windows::core::Result<bool> {
    let user = User::current()?;
    let name = HSTRING::from(folder);
    let rights = (FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE).0;
    let (mut rules, mut descriptor) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: all out parameters outlive the calls, `rules` points into
    // `descriptor`, and what Windows allocated is freed by `Local`.
    unsafe {
        GetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(&mut rules), None, &mut descriptor).ok()?;
        let _descriptor = Local(descriptor.0);
        let (mut count, mut entries) = (0, std::ptr::null_mut::<EXPLICIT_ACCESS_W>());
        GetExplicitEntriesFromAclW(rules, &mut count, &mut entries).ok()?;
        let _entries = Local(entries.cast());
        let known = if entries.is_null() { &[][..] } else { std::slice::from_raw_parts(entries, count as usize) };
        let done = known.iter().any(|e| {
            e.grfAccessMode == GRANT_ACCESS
                && e.grfAccessPermissions & rights == rights
                && e.grfInheritance == SUB_CONTAINERS_AND_OBJECTS_INHERIT
                && e.Trustee.TrusteeForm == TRUSTEE_IS_SID
                && EqualSid(PSID(e.Trustee.ptstrName.0.cast()), user.sid()).is_ok()
        });
        if done {
            return Ok(false);
        }
        let rule = EXPLICIT_ACCESS_W {
            grfAccessPermissions: rights,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: windows::core::PWSTR(user.sid().0.cast()),
                ..Default::default()
            },
        };
        let mut new = std::ptr::null_mut::<ACL>();
        SetEntriesInAclW(Some(&[rule]), Some(rules), &mut new).ok()?;
        let _new = Local(new.cast());
        SetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, PSID::default(), PSID::default(), Some(new), None).ok()?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::process::Command;

    fn icacls(path: &Path, args: &[&str]) {
        assert!(Command::new("icacls").arg(path).args(args).output().unwrap().status.success());
    }

    #[test]
    fn clips_can_be_changed_again() {
        let dir = TestDir::new("rights");
        let root = dir.join("clips");
        let clip = root.join("Game").join("a.mp4");
        std::fs::create_dir_all(clip.parent().unwrap()).unwrap();
        std::fs::write(&clip, "clip").unwrap();
        // As on a drive where users may only read what others made.
        icacls(&root, &["/inheritance:r", "/grant", "*S-1-1-0:(OI)(CI)(RX,WDAC,AD,WD)"]);
        // Some folders give the user rights of their own, which stay otherwise.
        icacls(&root, &["/remove:g", &std::env::var("USERNAME").unwrap(), "/T"]);
        let to = clip.with_extension("bak");
        // An administrator is not refused, as on the machine that runs the checks.
        if !crate::win_ffi::is_elevated() {
            let e = std::fs::write(&clip, "new").unwrap_err();
            assert!(is_refusal(&e), "{e}");
        }
        assert!(grant(&root).unwrap());
        assert!(!grant(&root).unwrap(), "only once");
        std::fs::rename(&clip, &to).unwrap();
        std::fs::write(&clip, "new").unwrap();
        std::fs::remove_file(&to).unwrap();
    }

    #[test]
    fn a_whole_drive_is_left_alone() {
        // Nothing to see but that it returns: without a parent it ends at once.
        let_user_change(Path::new(r"C:\"));
    }
}
