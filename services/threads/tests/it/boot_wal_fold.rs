//! **THE BOOT FOLD.**
//!
//! A 955 MB `-wal` once survived every killed incarnation,
//! because the supervisor killed each one (~3 min) before the WAL keeper's
//! first tick. Every page read walked that WAL's index. `build_manager` now
//! folds an oversized WAL with a TRUNCATE before anything reads, and the keeper
//! alarms when the file passes 32 MiB.
//!
//! Every fixture is generated in a temp dir. Nothing here opens the live store.

use std::path::Path;

use threads::{build_manager, Config};

use wal_fixture::{grow_wal, wal_len, MIB};

fn config_at(dir: &Path) -> Config {
    Config {
        data_dir: Some(dir.to_string_lossy().to_string()),
        calibrate: false,
        edge_poll: false,
        probe_interval_secs: 0,
        ..Default::default()
    }
}

/// **THE HOTFIX'S GUARD.** A 64 MiB WAL left by a "killed" daemon is folded by
/// the boot. Forced red by deleting the `boot_checkpoint(&store)` call in
/// `build_manager_noticing`: the WAL is still >= 16 MiB after boot.
#[test]
fn boot_folds_an_oversized_wal_before_anything_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("threads.db");
    let _held = grow_wal(&db, 64);
    let before = wal_len(&db);

    let m = build_manager(config_at(tmp.path())).expect("boot");
    let after = m.store.wal_bytes();
    eprintln!("boot fold: wal {before} -> {after} bytes");
    assert!(
        after < MIB,
        "the boot must TRUNCATE an oversized WAL before recovery reads through it: \
         {before} bytes before, {after} after"
    );
}

/// **A BUSY FOLD CANNOT STOP THE BOOT.** A reader outside the daemon pins the
/// WAL for the whole boot, so the TRUNCATE waits out its `busy_timeout` and
/// declines. The boot still succeeds — the fold is an optimisation, never a
/// precondition.
#[test]
fn a_busy_boot_fold_does_not_stop_the_boot() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("threads.db");
    let held = grow_wal(&db, 16);
    // Pin again: an open read transaction the TRUNCATE cannot get past.
    held.execute_batch("BEGIN; SELECT COUNT(*) FROM wal_ballast;").unwrap();

    let t = std::time::Instant::now();
    let m = build_manager(config_at(tmp.path()));
    let took = t.elapsed();
    eprintln!("busy boot fold: boot took {took:?}");
    let m = m.expect("a fold that cannot complete must not fail the boot");
    assert!(
        m.store.wal_bytes() >= 16 * MIB,
        "precondition of this test: the fold really was declined (reader pinned)"
    );
    assert!(
        took < std::time::Duration::from_secs(30),
        "a declined fold is bounded by busy_timeout, not open-ended: {took:?}"
    );
    held.execute_batch("COMMIT").unwrap();
}

#[path = "support/wal_fixture.rs"]
mod wal_fixture;
