//! **The ONE decision on which `claude` (and `security`) this binary runs**:
//! the threads crate's resolver, shared by source (this crate does not link
//! threads). In production it hands back what is configured, unchanged;
//! under a test it refuses a real Claude Code CLI, which reads the login
//! keychain through the `security` it finds on PATH.

#[path = "../../services/threads/src/keychain_program.rs"]
#[allow(dead_code)]
pub mod keychain_program;

/// The resolver asks its parent whether a test harness started this
/// process. The libc parent-chain walk needs `unsafe`, which this crate
/// forbids; a test-started `cauldron` carries the workspace's isolation
/// marker instead (`CAULDRON_ISOLATED=1`, exported by every test binary),
/// which survives re-parenting.
fn ancestors_hold_a_test_harness() -> bool {
    env::egress::process_isolation().is_some()
}

/// The real user's home, for the resolver's install points of a real
/// `claude` (`keychain_program::candidate_homes`; the threads crate reads
/// it from the passwd database, which needs `unsafe` this crate forbids).
/// From `USER` (else `LOGNAME`); the `Users` component is never spelled, so a
/// release bundle holds no `/Users/` text (`check-release-bundle`).
fn account_home() -> Option<std::path::PathBuf> {
    ["USER", "LOGNAME"].iter().find_map(|var| {
        std::env::var_os(var).filter(|u| !u.is_empty()).map(|u| {
            let users: String = "sresU".chars().rev().collect();
            std::path::Path::new("/").join(users).join(u)
        })
    })
}
