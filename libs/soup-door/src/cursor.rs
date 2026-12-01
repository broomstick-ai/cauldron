//! **The change cursor**, opaque to callers:
//! `v1.<soup instance>.<counter>.<dumps counter>.<history mark>`.
//!
//! - `<soup instance>` is the first 12 hex characters of SHA-256 over the
//!   cauldron's name, a NUL, and its `cauldron.toml` `created_at`, so a
//!   cauldron removed and created again under the same name has a different
//!   instance and an old cursor is recognisably someone else's.
//! - `<counter>` is the soup spine's committed-commit counter: it moves
//!   exactly when a write lands.
//! - `<dumps counter>` is the same counter of the cauldron's dumps store
//!   (`soup_door::dumps`), 0 while it has none. A cursor written before
//!   dumps existed has no fourth part, and is read as 0 there.
//! - `<history mark>` ([`mark`]) is the first 8 hex characters of SHA-256
//!   over the two WRITES the counters name: the hash of the soup's
//!   transaction row at `<counter>` and of the dumps store's at `<dumps
//!   counter>`. A counter is only a position; the mark says which history
//!   it is a position in. A soup restored from a backup copy (or otherwise
//!   replaced) reuses its counters for other writes: a cursor from before is
//!   then refused as one of another history ([`crate::changes::parse_since`])
//!   instead of being read on from a write its holder never saw. A cursor
//!   answered before marks existed (four parts) is read without the check.
//!
//! `soup_status`, `soup_put`, `soup_link` and the dump tools answer it;
//! `soup_changes` reads what landed since one ([`crate::changes`]).

use std::path::Path;

use sha2::{Digest, Sha256};

/// The instance part for a cauldron.
pub fn instance(c: &env::Cauldron) -> String {
    let created = c.meta().ok().and_then(|m| m.created_at).unwrap_or_default();
    let mut h = Sha256::new();
    h.update(c.name.as_bytes());
    h.update([0u8]);
    h.update(created.as_bytes());
    h.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The cursor for the soup's `counter` and the dumps store's `dumps`, with
/// its history mark when both writes can be read (they can for any counter
/// a store has reached; a cursor is answered without one otherwise, and is
/// then read without the check).
pub fn cursor(c: &env::Cauldron, counter: u64, dumps: u64) -> String {
    if counter == 0 && dumps == 0 {
        return marked(c, 0, 0, None);
    }
    marked(c, counter, dumps, mark(c, counter, dumps).as_deref())
}

/// The cursor for `counter` and `dumps` with the history mark `m` (see
/// [`mark_of`]), when there is one. Before the first write every history is
/// the same one, so `0.0` carries no mark.
pub fn marked(c: &env::Cauldron, counter: u64, dumps: u64, m: Option<&str>) -> String {
    match m {
        Some(m) if counter > 0 || dumps > 0 => format!("v1.{}.{counter}.{dumps}.{m}", instance(c)),
        _ => format!("v1.{}.{counter}.{dumps}", instance(c)),
    }
}

/// The hash of the write a spine's counter names, through `conn` (a
/// connection to that spine): its transaction row whose `committed_at` is
/// `n` ("" for 0, before the first write). `None` when it cannot be read.
pub fn write_at(conn: &rusqlite::Connection, n: u64) -> Option<String> {
    if n == 0 {
        return Some(String::new());
    }
    conn.query_row("SELECT hash FROM transactions WHERE committed_at = ?1", [n as i64], |r| r.get::<_, String>(0)).ok()
}

/// The history mark of the two writes (see the module docs): the first 8
/// hex characters of SHA-256 over the soup's write hash, a NUL, and the
/// dumps store's.
pub fn mark_of(soup_write: &str, dumps_write: &str) -> String {
    let mut h = Sha256::new();
    h.update(soup_write.as_bytes());
    h.update([0u8]);
    h.update(dumps_write.as_bytes());
    h.finalize().iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn open_spine(dir: &Path) -> Option<rusqlite::Connection> {
    spine::offline::read_only_connection(&dir.join(spine::spine_db::SPINE_FILE)).ok()
}

/// **The history mark** for the soup's `counter` and the dumps store's
/// `dumps` (see the module docs). `None` when either write cannot be read.
/// Opens a connection per store it needs: a caller that holds them uses
/// [`write_at`] and [`mark_of`].
pub fn mark(c: &env::Cauldron, counter: u64, dumps: u64) -> Option<String> {
    let soup = if counter == 0 { String::new() } else { write_at(&open_spine(&c.soup())?, counter)? };
    let dumps = if dumps == 0 { String::new() } else { write_at(&open_spine(&crate::dumps::dir(c))?, dumps)? };
    Some(mark_of(&soup, &dumps))
}

/// The cursor as `c` stands now: both counters, and the writes they name,
/// read through connections that cannot write, one per store.
pub fn now(c: &env::Cauldron) -> Result<String, String> {
    let conn = open_spine(&c.soup()).ok_or_else(|| format!("cannot open {} read-only", c.soup().display()))?;
    let soup = counter_in(&conn)?;
    let soup_write = write_at(&conn, soup);
    let (dumps, dumps_write) = if crate::dumps::exists(c) {
        let d = open_spine(&crate::dumps::dir(c)).ok_or_else(|| format!("cannot open {} read-only", crate::dumps::dir(c).display()))?;
        let n = counter_in(&d)?;
        (n, write_at(&d, n))
    } else {
        (0, Some(String::new()))
    };
    let m = match (soup_write, dumps_write) {
        (Some(s), Some(d)) => Some(mark_of(&s, &d)),
        _ => None,
    };
    Ok(marked(c, soup, dumps, m.as_deref()))
}

/// A spine's committed-commit counter, through `conn`.
pub fn counter_in(conn: &rusqlite::Connection) -> Result<u64, String> {
    conn.query_row("SELECT committed_commits FROM counters WHERE singleton = 1", [], |r| r.get::<_, i64>(0))
        .map(|n| n.max(0) as u64)
        .map_err(|e| e.to_string())
}

/// The committed-commit counter of the soup at `soup`, read through a
/// connection that cannot write.
pub fn counter_offline(soup: &Path) -> Result<u64, String> {
    let conn = spine::offline::read_only_connection(&soup.join(spine::spine_db::SPINE_FILE)).map_err(|e| e.to_string())?;
    conn.query_row("SELECT committed_commits FROM counters WHERE singleton = 1", [], |r| r.get::<_, i64>(0))
        .map(|n| n.max(0) as u64)
        .map_err(|e| e.to_string())
}
