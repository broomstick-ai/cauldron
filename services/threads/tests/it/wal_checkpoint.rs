//! The WAL keeper's contract: a checkpoint says what it did, and truncation is
//! the only thing that moves the `-wal` file's high-water mark.
//!
//! **A green you have not forced to fail is not evidence.** Every test here
//! first ASSERTS the state it needs into existence — that a WAL was actually
//! grown, that frames were actually present to reclaim — so that a change which
//! makes the checkpoint a no-op fails these rather than passing them vacuously.
//!
//! The defect being pinned (2026-09-11): `Store::checkpoint` ran only on the way
//! out of `run_daemon`, so the `-wal` file's high-water mark was permanent for
//! the daemon's uptime. SQLite's auto-checkpoint keeps the FRAME COUNT near
//! `wal_autocheckpoint` but resets the write cursor in place and never shrinks
//! the file. Three days of that reached 87 MB, a health endpoint at 2.1s against
//! tts's 0.03s, and finally a daemon too wedged to answer the SIGTERM whose
//! checkpoint would have fixed it.

use serde_json::json;
use threads::event::{SendIntent, StoredEvent, ThreadEvent};
use threads::store::{Store, ThreadRow};

fn thread_row(id: &str) -> ThreadRow {
    ThreadRow {
        id: id.into(),
        account: None,
        cwd: Some("/tmp".into()),
        model: Some("sonnet".into()),
        settings_json: "{}".into(),
        last_seq: 0,
        next_message_id: 1,
        last_compaction_message_id: 0,
        needs_restate: false,
        created_at: "2026-09-11T00:00:00Z".into(),
        updated_at: "2026-09-11T00:00:00Z".into(),
    }
}

/// One fat event. The payload is deliberately large so a bounded number of
/// appends moves the `-wal` file by megabytes rather than kilobytes.
fn fat(thread: &str, seq: u64) -> StoredEvent {
    StoredEvent {
        thread_id: thread.into(),
        seq,
        message_id: None,
        ts: "2026-09-11T00:00:00Z".into(),
        event: ThreadEvent::UserMessage {
            text: "x".repeat(16 * 1024),
            intent: SendIntent::Immediate,
            metadata: json!({ "wav_path": "/captures/a.wav" }),
        },
    }
}

fn grow(store: &Store, thread: &str, from: u64, count: u64) {
    for seq in from..from + count {
        store.append_event(&fat(thread, seq)).unwrap();
    }
}

#[test]
fn a_checkpoint_reports_its_frames_and_truncates_the_file() {
    // THE CONSUMER LEDGER IS WIRED BY `run_daemon`, so a test that starts one
    // must be pointed away from the operator's real `~/.cauldron` — otherwise
    // every suite run appends to the file he uses to see who is subscribed, and
    // parallel test binaries interleave into it. See `threads::consumers`.
    std::env::set_var(
        "CAULDRON_HOME",
        std::env::temp_dir().join("threads-tests-cauldron"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("t.db")).unwrap();
    store.upsert_thread(&thread_row("t")).unwrap();

    grow(&store, "t", 1, 400);

    // FORCE THE FAILURE: if the writes above stopped growing a WAL, everything
    // below would pass while proving nothing at all.
    let before = store.wal_bytes();
    assert!(
        before > 0,
        "no WAL was grown — this test proves nothing; check journal_mode=WAL in Store::open"
    );

    let r = store.checkpoint().unwrap();

    assert!(
        r.fully_reclaimed(),
        "a single-connection store had no competing reader, so this must fully \
         reclaim: {r:?}"
    );
    assert_eq!(r.busy, 0, "nothing should have been able to block this: {r:?}");
    assert!(
        r.wal_bytes_after < r.wal_bytes_before,
        "TRUNCATE did not shrink the file: {r:?}"
    );
    assert!(
        store.wal_bytes() < before,
        "the file on disk is still at its pre-checkpoint size"
    );
}

/// **The defect, in one assertion.**
///
/// This is the state the 87 MB WAL was actually in, and it is not the one you
/// would guess. The file is megabytes; the number of frames still waiting to be
/// folded into the main database is ZERO. Auto-checkpoint had done its job
/// perfectly and the file was pure slack — so "is the WAL backed up?" was the
/// wrong question, and any monitor built on frame counts would have reported
/// healthy for all three days.
///
/// Only TRUNCATE reclaims slack. That is the entire reason `spawn_wal_keeper`
/// exists rather than a comment saying "SQLite handles this".
#[test]
fn a_wal_can_hold_megabytes_of_slack_with_zero_live_frames() {
    // THE CONSUMER LEDGER IS WIRED BY `run_daemon`, so a test that starts one
    // must be pointed away from the operator's real `~/.cauldron` — otherwise
    // every suite run appends to the file he uses to see who is subscribed, and
    // parallel test binaries interleave into it. See `threads::consumers`.
    std::env::set_var(
        "CAULDRON_HOME",
        std::env::temp_dir().join("threads-tests-cauldron"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("t.db")).unwrap();
    store.upsert_thread(&thread_row("t")).unwrap();

    grow(&store, "t", 1, 400);

    let r = store.checkpoint().unwrap();

    assert_eq!(
        r.log_frames, 0,
        "expected auto-checkpoint to have already folded everything back, leaving \
         a file that is entirely slack: {r:?}"
    );
    assert!(
        r.wal_bytes_before > 1024 * 1024,
        "expected megabytes of slack behind those zero frames, got {r:?}"
    );
    assert_eq!(
        r.wal_bytes_after, 0,
        "TRUNCATE is the only thing that reclaims slack, and it did not: {r:?}"
    );
}

#[test]
fn the_wal_keeps_its_high_water_mark_until_a_truncate_moves_it() {
    // THE CONSUMER LEDGER IS WIRED BY `run_daemon`, so a test that starts one
    // must be pointed away from the operator's real `~/.cauldron` — otherwise
    // every suite run appends to the file he uses to see who is subscribed, and
    // parallel test binaries interleave into it. See `threads::consumers`.
    std::env::set_var(
        "CAULDRON_HOME",
        std::env::temp_dir().join("threads-tests-cauldron"),
    );
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(tmp.path().join("t.db")).unwrap();
    store.upsert_thread(&thread_row("t")).unwrap();

    grow(&store, "t", 1, 400);
    let peak = store.wal_bytes();
    assert!(peak > 0, "no WAL was grown — this test proves nothing");

    // Keep writing. SQLite's auto-checkpoint reclaims frames throughout, but it
    // resets the write cursor IN PLACE: the file itself must not shrink. This
    // is the defect — the reason 87 MB survived for three days — and if it ever
    // stops being true, this assertion is the thing that should fail and make
    // somebody re-read the keeper.
    grow(&store, "t", 1_000, 400);
    assert!(
        store.wal_bytes() >= peak,
        "the -wal shrank without an explicit truncate; auto-checkpoint behaviour \
         has changed and spawn_wal_keeper's justification needs re-reading"
    );

    // And the fix: an explicit truncate is what moves it.
    let r = store.checkpoint().unwrap();
    assert!(r.fully_reclaimed(), "{r:?}");
    assert!(
        store.wal_bytes() < peak,
        "the explicit checkpoint did not move the high-water mark: {r:?}"
    );
}

#[test]
fn a_store_with_no_wal_on_disk_reports_zero_rather_than_failing() {
    // `wal_bytes` is best-effort by contract: the keeper calls it every tick to
    // decide whether the checkpoint is worth the store mutex, so it must never
    // be the thing that panics or errors a daemon.
    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        store.wal_bytes(),
        0,
        "an in-memory store has no -wal file and must report 0, not a stale or \
         guessed size"
    );
}

// ── WAL-1: PASSIVE often, TRUNCATE only behind a bounded reader drain ───────
//
// Measured on a large store: a 160 MB WAL, growing, and every keeper pass
// `busy=1`. The daemon's own read pool keeps a WAL read mark held at every
// instant, so the writer can never wrap the log and a bare TRUNCATE waits its
// 5 s holding the write mutex and gives up. The tests below make readers HOLD
// read marks through the real pool (`Store::hold_pooled_read`, a test seam)
// rather than hoping a query is slow enough.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use threads::store::{DrainedTruncate, JOURNAL_SIZE_LIMIT_BYTES, WAL_DRAIN_BOUND};
use threads::WalKeeperState;

fn wal_store(tmp: &tempfile::TempDir) -> Store {
    std::env::set_var(
        "CAULDRON_HOME",
        std::env::temp_dir().join("threads-tests-cauldron"),
    );
    let store = Store::open(tmp.path().join("t.db")).unwrap();
    store.upsert_thread(&thread_row("t")).unwrap();
    store
}

#[test]
fn the_writer_carries_a_journal_size_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let store = wal_store(&tmp);
    assert_eq!(
        store.journal_size_limit().unwrap(),
        JOURNAL_SIZE_LIMIT_BYTES,
        "SQLite's default is -1 (no limit): a WAL the writer resets keeps its \
         high-water mark"
    );
}

/// PASSIVE must never wait on a reader. The period it outlasts is the writer's
/// 5 s `busy_timeout`: any mode that used the busy handler (FULL, RESTART,
/// TRUNCATE) would sit behind the held reader for all of it.
#[test]
fn a_passive_checkpoint_returns_inside_the_5s_busy_timeout_past_a_held_reader() {
    let tmp = tempfile::tempdir().unwrap();
    let store = wal_store(&tmp);
    grow(&store, "t", 1, 100);
    let held = store.hold_pooled_read().unwrap();
    grow(&store, "t", 1_000, 100);

    let t0 = Instant::now();
    let r = store.checkpoint_passive().unwrap();
    let took = t0.elapsed();
    assert!(
        took < Duration::from_secs(1),
        "PASSIVE waited {took:?} behind a reader — it must never block: {r:?}"
    );
    // The held read mark pins the frames written after it: PASSIVE folds what
    // it can and leaves those. If this is equal, the reader held nothing and
    // the timing above proved nothing.
    assert!(
        r.checkpointed_frames < r.log_frames,
        "the held reader pinned no frames — this test proves nothing: {r:?}"
    );

    drop(held);
    let r = store.checkpoint_passive().unwrap();
    assert_eq!(
        r.checkpointed_frames, r.log_frames,
        "with the reader gone PASSIVE must fold everything: {r:?}"
    );
}

/// **THE PROD STATE, AND THE FIX.** Four threads borrow pooled readers in an
/// overlapping relay while a writer appends without pause: the writer can
/// never wrap the WAL, so it grows past `journal_size_limit` with nothing
/// reclaiming it. A drained TRUNCATE then shrinks it below the limit within
/// `WAL_DRAIN_BOUND`, and the relay carries on afterwards.
///
/// **What this does NOT guard: that the drain is needed here.** With readers
/// this short, SQLite lets a TRUNCATE that holds the write mutex through even
/// without the drain, because readers that start after a full backfill use
/// read-mark 0, which TRUNCATE does not wait on (forced, WAL-1 report: drain
/// made a no-op, this test stays green). It guards that the drained path
/// reclaims under load and resumes the readers. The drain itself is guarded by
/// `a_reader_held_past_the_2s_drain_bound_is_not_starved_and_the_truncate_is_skipped`.
#[test]
fn relayed_readers_grow_the_wal_and_a_drained_truncate_reclaims_it_within_the_2s_bound() {
    let tmp = tempfile::tempdir().unwrap();
    let store = wal_store(&tmp);
    let stop = Arc::new(AtomicBool::new(false));
    let holds = Arc::new(AtomicUsize::new(0));
    let next_seq = Arc::new(AtomicU64::new(1));

    let mut workers = Vec::new();
    for i in 0..4u64 {
        let (store, stop, holds) = (store.clone(), stop.clone(), holds.clone());
        workers.push(std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40 * i));
            while !stop.load(Ordering::Relaxed) {
                let h = store.hold_pooled_read().unwrap();
                std::thread::sleep(Duration::from_millis(150));
                drop(h);
                holds.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    {
        let (store, stop, next_seq) = (store.clone(), stop.clone(), next_seq.clone());
        workers.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let seq = next_seq.fetch_add(1, Ordering::Relaxed);
                store.append_event(&fat("t", seq)).unwrap();
            }
        }));
    }

    // FORCE THE PRECONDITION: the WAL must actually be running away, past the
    // limit, with no truncate anywhere — or the shrink below proves nothing.
    let limit = JOURNAL_SIZE_LIMIT_BYTES as u64;
    let deadline = Instant::now() + Duration::from_secs(90);
    while store.wal_bytes() <= limit {
        assert!(
            Instant::now() < deadline,
            "the relay did not grow the WAL past {limit} B in 90 s (at {} B) — \
             this test proves nothing",
            store.wal_bytes()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let t0 = Instant::now();
    let out = store.truncate_drained(WAL_DRAIN_BOUND).unwrap();
    let took = t0.elapsed();
    let holds_at_truncate = holds.load(Ordering::Relaxed);

    let DrainedTruncate::Truncated { drained_in, report } = out else {
        panic!("the drain did not make its moment: {out:?}");
    };
    assert!(
        drained_in <= WAL_DRAIN_BOUND,
        "drained in {drained_in:?}, past the bound"
    );
    assert!(report.fully_reclaimed(), "{report:?}");
    assert!(
        report.wal_bytes_before > limit && report.wal_bytes_after < limit,
        "the WAL did not go from above the limit to below it: {report:?}"
    );
    assert!(
        took < WAL_DRAIN_BOUND + Duration::from_secs(5),
        "a drained truncate took {took:?}"
    );

    // The pool lends again: the relay completes further holds.
    let deadline = Instant::now() + Duration::from_secs(10);
    while holds.load(Ordering::Relaxed) < holds_at_truncate + 4 {
        assert!(
            Instant::now() < deadline,
            "readers did not resume after the drain"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, Ordering::Relaxed);
    for w in workers {
        w.join().unwrap();
    }
}

/// **A READER HELD PAST THE BOUND.** The period outlasted is `WAL_DRAIN_BOUND`
/// (2 s): the reader is held 1.5 s beyond it. The drain must give up AT the
/// bound (not before, not after), lend again so a waiting reader is served,
/// and never block a writer meanwhile. Then, with the reader gone, the same
/// call truncates.
#[test]
fn a_reader_held_past_the_2s_drain_bound_is_not_starved_and_the_truncate_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let store = wal_store(&tmp);
    grow(&store, "t", 1, 200);
    let held = store.hold_pooled_read().unwrap();
    grow(&store, "t", 1_000, 100);
    let wal_before = store.wal_bytes();
    assert!(wal_before > 0, "no WAL was grown — this test proves nothing");

    let (go_tx, go_rx) = std::sync::mpsc::channel();
    let drainer = {
        let store = store.clone();
        std::thread::spawn(move || {
            go_tx.send(()).unwrap();
            let t0 = Instant::now();
            let out = store.truncate_drained(WAL_DRAIN_BOUND).unwrap();
            (out, t0.elapsed())
        })
    };
    go_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(200));

    // A WRITER during the drain is not blocked by it.
    let t0 = Instant::now();
    store.append_event(&fat("t", 5_000)).unwrap();
    let write_took = t0.elapsed();
    // A READER during the drain waits for it to end — and no longer.
    let t0 = Instant::now();
    assert!(store.get_thread("t").unwrap().is_some());
    let read_took = t0.elapsed();

    let (out, drain_took) = drainer.join().unwrap();
    let DrainedTruncate::SkippedReaders { still_out, .. } = out else {
        panic!("a reader held past the bound must make the drain skip: {out:?}");
    };
    assert_eq!(still_out, 1, "{out:?}");
    assert!(
        drain_took >= WAL_DRAIN_BOUND && drain_took < WAL_DRAIN_BOUND + Duration::from_secs(2),
        "the drain gave up after {drain_took:?}, not at the bound"
    );
    assert!(
        write_took < Duration::from_secs(1),
        "a write waited {write_took:?} behind the drain"
    );
    assert!(
        read_took >= Duration::from_millis(1_000),
        "a read during the drain returned in {read_took:?} — the pool never stopped lending"
    );
    assert!(
        read_took < WAL_DRAIN_BOUND + Duration::from_secs(2),
        "a read waited {read_took:?} — starved past the bound"
    );
    assert!(
        store.wal_bytes() >= wal_before,
        "nothing should have been truncated"
    );

    std::thread::sleep(Duration::from_millis(1_500));
    drop(held);
    let out = store.truncate_drained(WAL_DRAIN_BOUND).unwrap();
    assert!(out.reclaimed(), "with the reader gone it must truncate: {out:?}");
    assert_eq!(out.report().unwrap().wal_bytes_after, 0, "{out:?}");
}

/// **THE EARLIER KEEPER'S PATH, PINNED.** `Store::checkpoint` is a bare
/// TRUNCATE with the pool lending and the write mutex held. Behind one reader
/// held for longer than the writer's 5 s `busy_timeout` (the period outlasted)
/// it blocks every write for those 5 s and then gives up with the file
/// untouched — which is what a large store logged on every pass. It stays as the
/// contrast the drained truncate is measured against.
#[test]
fn the_undrained_truncate_blocks_writes_for_the_5s_busy_timeout_and_reclaims_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let store = wal_store(&tmp);
    grow(&store, "t", 1, 200);
    let held = store.hold_pooled_read().unwrap();
    grow(&store, "t", 1_000, 100);
    let wal_before = store.wal_bytes();

    let (go_tx, go_rx) = std::sync::mpsc::channel();
    let truncator = {
        let store = store.clone();
        std::thread::spawn(move || {
            go_tx.send(()).unwrap();
            store.checkpoint().unwrap()
        })
    };
    go_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let t0 = Instant::now();
    store.append_event(&fat("t", 5_000)).unwrap();
    let write_took = t0.elapsed();
    let r = truncator.join().unwrap();
    drop(held);

    assert_ne!(r.busy, 0, "the held reader should have made TRUNCATE busy: {r:?}");
    assert!(!r.fully_reclaimed(), "{r:?}");
    assert!(r.wal_bytes_after >= wal_before, "{r:?}");
    assert!(
        write_took >= Duration::from_secs(3),
        "the write took {write_took:?}; the undrained truncate holds the write \
         mutex for its whole busy wait"
    );
}

/// The keeper's schedule, without its 30 s clock: nothing below the floor; a
/// first attempt at once; 300 s between attempts that reclaim, 60 s between
/// ones that do not; a WARN on the third non-reclaim in a row and not before.
#[test]
fn the_keeper_retries_at_60s_after_a_busy_truncate_and_warns_on_the_third_in_a_row() {
    const MIB: u64 = 1024 * 1024;
    let mut k = WalKeeperState::default();
    assert!(!k.truncate_due(30, 4 * MIB), "below the 8 MiB floor");
    assert!(k.truncate_due(30, 9 * MIB), "the first attempt is due at once");
    assert_eq!(k.attempted(false), None, "one busy is weather");
    assert!(!k.truncate_due(30, 9 * MIB), "30 s after a busy is too soon");
    assert!(k.truncate_due(30, 9 * MIB), "60 s after a busy is the retry");
    assert_eq!(k.attempted(false), None, "two busy is still not a warning");
    assert!(!k.truncate_due(30, 9 * MIB));
    assert!(k.truncate_due(30, 9 * MIB));
    assert_eq!(k.attempted(false), Some(3), "the third busy in a row warns");
    assert_eq!(k.attempted(true), None);
    assert_eq!(k.busy_streak(), 0, "a reclaim resets the streak");
    for i in 1..10 {
        assert!(
            !k.truncate_due(30, 9 * MIB),
            "after a reclaim the next attempt waits 300 s, due at tick {i}"
        );
    }
    assert!(k.truncate_due(30, 9 * MIB), "300 s after a reclaim");
}
