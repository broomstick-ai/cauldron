//! **The door key**: the secret every client of this daemon's chassis door
//! PROVES it holds in its `auth` frame, against the welcome's challenge,
//! without sending it (`shapewire::door`; `docs/door-key.md`).
//!
//! A loopback port is reachable from any process on this machine, and a
//! command a model runs is such a process. So the door is closed by default:
//! at its first start the daemon mints 32 random bytes as hex into a key file
//! (mode 0600, in a directory of mode 0700) and keeps it across restarts, so
//! a face that read it once keeps working when the daemon restarts. Only a
//! process that can read this user's private files can read it; a local
//! model's turn is denied that file (read, stat, link) by its sandbox, also
//! when its working directory contains it (`crate::local_sandbox`, tested
//! under `sandbox-exec`).
//!
//! Where it is: `$THREADS_DOOR_SECRET` when set (cauldron's declaration sets it
//! to `<data root>/threads/door.secret`, beside the mcp and inference doors'
//! secrets), else `door.secret` in the daemon's state home.
//!
//! An explicitly configured secret (`$THREADS_SECRET` or `secret` in
//! `config.toml`) still wins, as before; the key file is what closes the door
//! when nobody configured one.
//!
//! **A key this daemon did not mint is not adopted.** Beside the key the
//! daemon writes a marker, `door.secret.minted`, holding the SHA-256 of the key
//! it minted. A key file with no marker, or one whose marker does not match
//! (written before the first boot, or swapped in afterwards), is replaced by a
//! freshly minted key. The marker is the daemon's own record and nothing else
//! writes it: the store's existence would not do, since a key planted beside
//! an existing store, or swapped after the first boot, would still be adopted.
//! The hash reveals nothing usable: the key is 256 random bits.
//!
//! The key is never logged: nothing here formats it.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The file's name.
pub const FILE: &str = "door.secret";

/// The suffix of the marker beside the key (`door.secret.minted`).
pub const MARKER_SUFFIX: &str = ".minted";

/// The variable naming the key file's path.
pub const PATH_ENV: &str = "THREADS_DOOR_SECRET";

/// Where the key file is for a daemon (or a client) whose state home is
/// `state_home`.
pub fn path(state_home: &Path) -> PathBuf {
    match std::env::var_os(PATH_ENV).filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => state_home.join(FILE),
    }
}

/// Is `s` a key this module would mint (64 lowercase hex characters)?
pub fn well_formed(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Read the key at `p`, if there is a well-formed one. What a client does.
pub fn read(p: &Path) -> Option<String> {
    let t = std::fs::read_to_string(p).ok()?;
    let t = t.trim();
    well_formed(t).then(|| t.to_string())
}

/// The marker recording that this module minted the key at `p`.
pub fn marker(p: &Path) -> PathBuf {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(FILE);
    p.with_file_name(format!("{name}{MARKER_SUFFIX}"))
}

fn digest(key: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Did this module mint `key` at `p`? (Its marker holds the key's digest.)
fn minted_here(p: &Path, key: &str) -> bool {
    std::fs::read_to_string(marker(p)).is_ok_and(|m| m.trim() == digest(key))
}

/// **The daemon's half**: the key at `p`, minted when there is none, when the
/// file is not one this module wrote, or when it is a well-formed key this
/// module did NOT mint (no marker, or a marker for another key: a key planted
/// before the first boot is replaced, never adopted). The directory is made
/// 0700 and the file 0600 every time, so a key that someone loosened is
/// private again. A key file owned by another user is refused: a key someone
/// else could have chosen is no key.
pub fn ensure(p: &Path) -> std::io::Result<String> {
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if let Ok(meta) = std::fs::symlink_metadata(p) {
        let me = unsafe_uid();
        if meta.file_type().is_file() && meta.uid() == me {
            if let Some(k) = read(p).filter(|k| minted_here(p, k)) {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
                return Ok(k);
            }
        } else if meta.uid() != me {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("the door key {} is owned by another user; refusing to use it", p.display()),
            ));
        }
    }
    mint(p)
}

/// Mint a new key into `p` by rename, so a reader sees the old file or the
/// new one and never half of either.
pub fn mint(p: &Path) -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(FILE);
    let tmp = p.with_file_name(format!(".{name}.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(key.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, p)?;
    // The marker, after the key: a crash between the two leaves a key with no
    // marker, which the next start replaces — never a marker for a key that
    // is not there.
    let m = marker(p);
    let mtmp = m.with_file_name(format!(".{name}{MARKER_SUFFIX}.{}", std::process::id()));
    let _ = std::fs::remove_file(&mtmp);
    {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&mtmp)?;
        f.write_all(digest(&key).as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&mtmp, &m)?;
    Ok(key)
}

fn unsafe_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("threads-door-key-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_key_is_minted_once_private_and_kept_across_starts() {
        let d = scratch("keep");
        let p = d.join("sub").join(FILE);
        let a = ensure(&p).unwrap();
        assert!(well_formed(&a));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let b = ensure(&p).unwrap();
        assert_eq!(a, b, "a restart keeps the key");
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "loosened modes are tightened");
        assert_eq!(read(&p).as_deref(), Some(a.as_str()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// **L2: A KEY THIS DAEMON DID NOT MINT IS REPLACED, NOT ADOPTED.** A
    /// well-formed key planted before the first boot (mode 0644, no marker)
    /// is replaced by a fresh one; the fresh one is then kept across starts;
    /// a well-formed key swapped in later (a stale marker) is replaced too.
    #[test]
    fn a_planted_key_is_replaced_and_never_adopted() {
        let d = scratch("planted");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(FILE);
        let planted = "a".repeat(64);
        std::fs::write(&p, &planted).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(well_formed(&planted));
        let k = ensure(&p).unwrap();
        assert_ne!(k, planted, "a planted key must not be adopted");
        assert_eq!(read(&p).as_deref(), Some(k.as_str()));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(marker(&p).exists());
        assert_eq!(ensure(&p).unwrap(), k, "the key this daemon minted is kept");
        let swapped = "b".repeat(64);
        std::fs::write(&p, &swapped).unwrap();
        let k2 = ensure(&p).unwrap();
        assert!(k2 != swapped && k2 != k, "a swapped-in key is replaced");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_is_not_a_key_is_replaced() {
        let d = scratch("junk");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(FILE);
        std::fs::write(&p, "not a key").unwrap();
        assert_eq!(read(&p), None);
        let k = ensure(&p).unwrap();
        assert!(well_formed(&k));
        let _ = std::fs::remove_dir_all(&d);
    }
}
