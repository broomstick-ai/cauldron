//! The boot-fold tests' WAL fixture: a store whose `-wal` a killed daemon left large.
//! Temp-dir only; never the live store. Included with
//! `#[path = "support/wal_fixture.rs"] mod wal_fixture;`.
#![allow(dead_code)]

use std::path::Path;

pub const MIB: u64 = 1024 * 1024;

pub fn wal_len(db: &Path) -> u64 {
    let mut p = db.as_os_str().to_owned();
    p.push("-wal");
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// Leave `db` with a `-wal` of at least `mib` MiB, as a killed daemon does.
///
/// A read transaction is held open on a second connection for the whole
/// write, so SQLite can neither checkpoint past it nor wrap the WAL: every page
/// lands in a new frame. The returned connection stays OPEN (idle, no
/// transaction) so that closing the writer is not the last close — which
/// SQLite would answer by checkpointing and deleting the WAL itself.
pub fn grow_wal(db: &Path, mib: u64) -> rusqlite::Connection {
    // The real schema, written and closed first.
    drop(threads::store::Store::open(db).unwrap());
    let pin = rusqlite::Connection::open(db).unwrap();
    pin.execute_batch("BEGIN; SELECT COUNT(*) FROM sqlite_master;").unwrap();
    let w = rusqlite::Connection::open(db).unwrap();
    w.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
         CREATE TABLE IF NOT EXISTS wal_ballast (b BLOB);",
    )
    .unwrap();
    // 4 MiB per transaction, so no single transaction is enormous.
    let per_tx = 4u64;
    for _ in 0..mib.div_ceil(per_tx) {
        w.execute_batch(&format!(
            "BEGIN; {} COMMIT;",
            "INSERT INTO wal_ballast VALUES (randomblob(1048576));".repeat(per_tx as usize)
        ))
        .unwrap();
    }
    drop(w);
    pin.execute_batch("COMMIT").unwrap();
    assert!(
        wal_len(db) >= mib * MIB,
        "precondition: the fixture WAL is {} bytes, wanted >= {mib} MiB",
        wal_len(db)
    );
    pin
}
