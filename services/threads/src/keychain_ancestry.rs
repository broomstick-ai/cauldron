//! The parent-chain half of the keychain guard (KC2): is a cargo test harness
//! executable one of this process's six nearest ancestors? (A daemon or CLI a
//! test spawned.) Moved from `accounts.rs`; split from `keychain_program.rs`
//! only because it needs `unsafe` libc calls and that file is included by
//! crates that forbid `unsafe`.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub(crate) fn ancestors_hold_a_test_harness() -> bool {
    // SAFETY: getppid has no preconditions.
    let mut pid = unsafe { libc::getppid() };
    for _ in 0..6 {
        if pid <= 1 {
            return false;
        }
        let mut buf = vec![0u8; 4096];
        // SAFETY: the buffer is valid for its length; a failure returns <= 0.
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n > 0 {
            let path = PathBuf::from(String::from_utf8_lossy(&buf[..n as usize]).into_owned());
            if crate::keychain_program::is_cargo_test_harness_exe(&path) {
                return true;
            }
        }
        // SAFETY: a zeroed proc_bsdinfo is a valid value of that plain C struct.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if got != size {
            return false;
        }
        pid = info.pbi_ppid as libc::pid_t;
    }
    false
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn ancestors_hold_a_test_harness() -> bool {
    false
}

/// The home directory the passwd database gives this process's real user
/// (not `$HOME`, which a test points at a scratch dir), for the resolver's
/// install points of a real `claude` (`keychain_program::candidate_homes`).
#[cfg(unix)]
pub(crate) fn account_home() -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to a live local of the right size; the result
    // is read only when getpwuid_r reports success and a found entry.
    let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { CStr::from_ptr(pw.pw_dir) };
    (!dir.to_bytes().is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

#[cfg(not(unix))]
pub(crate) fn account_home() -> Option<PathBuf> {
    None
}
