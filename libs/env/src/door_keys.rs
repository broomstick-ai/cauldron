//! **Where the door keys of an environment are**, for the clients that
//! present them.
//!
//! Two doors that take commands are opened by processes that do not mint
//! their secret the way the registering services do (`mcp`, `inference` and
//! `ripples` each keep theirs in `data/<env>/<service>/`):
//!
//! * **the threads daemon's chassis door**: the daemon mints its key at its
//!   first start into the path its declaration names (`THREADS_DOOR_SECRET`,
//!   `data/<env>/threads/door.secret`); [`threads_key_path`] reads the same
//!   declaration so a client finds the file wherever the declaration put it
//!   (an older declaration without the line kept it in `THREADS_HOME`);
//! * **the supervisor's seam** (`STOP`, `RESTART` and the MCP tool words):
//!   the holding daemon mints [`SUPERVISOR_FILE`] in the data root at every
//!   start ([`mint`]); the command line and the threads daemon read it.
//!
//! Every key is 64 lowercase hex characters in a 0600 file. Nothing here
//! prints one.

use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::paths::Environment;

/// The threads key's file name.
pub const THREADS_FILE: &str = "door.secret";

/// The supervisor seam's key, directly in the data root.
pub const SUPERVISOR_FILE: &str = "supervisor.secret";

/// Expand the one substitution a declaration's `[env]` value may hold.
fn expand(v: &str, data_dir: &Path) -> PathBuf {
    PathBuf::from(v.replace("${CAULDRON_SERVICE_DATA_DIR}", &data_dir.display().to_string()))
}

/// Where the threads daemon of `e` keeps its door key.
pub fn threads_key_path(e: &Environment) -> PathBuf {
    let data_dir = e.service_data("threads").unwrap_or_else(|_| e.data_root.join("threads"));
    let decl = crate::decl::load(&e.service_dir(), "threads").ok();
    let var = |k: &str| decl.as_ref().and_then(|d| d.env.get(k)).filter(|v| !v.trim().is_empty()).cloned();
    if let Some(p) = var("THREADS_DOOR_SECRET") {
        return expand(&p, &data_dir);
    }
    if let Some(h) = var("THREADS_HOME") {
        return expand(&h, &data_dir).join(THREADS_FILE);
    }
    data_dir.join(THREADS_FILE)
}

/// Where the supervisor of `e` keeps its seam key.
pub fn supervisor_key_path(e: &Environment) -> PathBuf {
    e.data_root.join(SUPERVISOR_FILE)
}

/// Is `s` a key (64 lowercase hex characters)?
pub fn well_formed(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The key in `p`, when there is a well-formed one.
pub fn read(p: &Path) -> Option<String> {
    let t = std::fs::read_to_string(p).ok()?;
    let t = t.trim();
    well_formed(t).then(|| t.to_string())
}

/// Mint a fresh key into `p` (0600, by rename).
pub fn mint(p: &Path) -> std::io::Result<String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("key");
    let tmp = p.with_file_name(format!(".{name}.{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(key.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, p)?;
    Ok(key)
}

/// The key in `p`, minted there when there is none: a key that is kept
/// across restarts, so a client that read it once keeps working.
pub fn ensure(p: &Path) -> std::io::Result<String> {
    if let Some(k) = read(p) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))?;
        return Ok(k);
    }
    mint(p)
}

/// Constant-time equality of two keys.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minted_key_is_private_and_reads_back() {
        let d = std::env::temp_dir().join(format!("env-door-keys-{}", std::process::id()));
        let p = d.join(SUPERVISOR_FILE);
        let k = mint(&p).unwrap();
        assert!(well_formed(&k));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read(&p).as_deref(), Some(k.as_str()));
        assert!(same(&k, &k) && !same(&k, &mint(&p).unwrap()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
