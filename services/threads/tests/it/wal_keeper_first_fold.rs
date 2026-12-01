//! **The WAL keeper's FIRST fold lands after 30 s, not at once and not at
//! 300 s**, so a daemon that dies young still gets one. Costs ~37 s wall
//! time.
//!
//! Temp-dir only; nothing here opens the live store.

use wal_fixture::{grow_wal, MIB};

#[tokio::test(flavor = "multi_thread")]
async fn keeper_first_fold_after_30s_not_300s() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("threads.db");
    let _held = grow_wal(&db, 16);
    let store = threads::store::Store::open(&db).unwrap();
    let before = store.wal_bytes();
    assert!(before >= 16 * MIB, "precondition: WAL grown, {before}");
    let k = threads::spawn_wal_keeper(store.clone());
    tokio::time::sleep(std::time::Duration::from_secs(25)).await;
    let mid = store.wal_bytes();
    tokio::time::sleep(std::time::Duration::from_secs(12)).await;
    let after = store.wal_bytes();
    k.abort();
    eprintln!("keeper: wal {before} -> t25s {mid} -> t37s {after}");
    assert!(mid >= 16 * MIB, "keeper folded BEFORE 30 s: {mid} at t=25s");
    assert!(after < MIB, "keeper's first fold did not land by 37 s: {after}");
}

#[path = "support/wal_fixture.rs"]
mod wal_fixture;
