//! # `threads/non-idle` — the roster, keyed by the pool
//!
//! The index that exists so `accounts` does not have to hold six fields of
//! `threads`' rows under an account key. Its module doc carries the argument;
//! this file proves the four properties the argument rests on:
//!
//! 1. **ONE KEYLESS SUBSCRIBE ANSWERS IT.** That is the efficiency bar the
//!    operator set — *"whatever is best for the consumer, such that it's still
//!    the same efficiency"* — and the reason ids-plus-a-count on `accounts` was
//!    rejected.
//! 2. **THE PREDICATE IS CARRIED, not left to a second call** — `state` and
//!    `executing`, which are the two fields `view::running` reads.
//! 3. **ONLY `idle` REMOVES.** Parked, retrying and queued stay.
//! 4. **A MOVE IS A FIELD WRITE.** On `accounts` a placement change meant
//!    scanning every account row for the thread somewhere else; here a thread
//!    appears exactly once.
//! 5. **MEMBERSHIP IS `state` ALONE** (NONIDLE-1, TC-48): a non-idle thread
//!    with no account is on the roster (`account: ""`), and leaves it on idle.
//! 6. **AN IDLE THREAD IN AN OWN ERROR STATE IS ON IT** (option B), under
//!    `failed`/`interrupted`, so absence from a complete roster is plain idle.
//!
//! **Every test was forced red by a named mutation before it was believed**, and
//! the mutation is in the test's own docstring.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use threads::config::Config;
use threads::event::Push;
use threads::shape::{ConnFrames, Derived, Hub, Op, Shape};
use threads::shapes::{nonidle, threads as tshape};
use threads::{build_manager, ThreadManager, ThreadSettings};

// ─────────────────────────────────────────────────────────────────────────────
// fixture
// ─────────────────────────────────────────────────────────────────────────────

/// **PARENTS BEFORE CHILDREN**, which `Hub::register` enforces with a panic:
/// `threads/non-idle` declares `PARENT = Some("threads")`.
async fn start() -> (ThreadManager, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("THREADS_CLAUDE_HOME", tmp.path().join("claude-home"));
    std::env::set_var("THREADS_RESUME_TICK_MS", "60000");
    std::env::set_var(
        "THREADS_CLAUDE_BIN",
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(first_exec::warmed("tests/fixtures/fake-claude")),
    );
    // ONE account, so `create_thread`'s pool choice is deterministic and a
    // placement assertion is about the roster rather than about which login the
    // pool happened to pick. The move test names its target account on the push
    // itself, which is what the fold reads.
    let mut accounts = BTreeMap::new();
    accounts.insert(
        "first".to_string(),
        tmp.path().join("first").to_string_lossy().to_string(),
    );
    threads::clock::testing::ticking();
    let manager = build_manager(Config {
        data_dir: Some(tmp.path().to_string_lossy().to_string()),
        accounts,
        calibrate: false,
        edge_poll: false,
        probe_interval_secs: 0,
        ..Default::default()
    })
    .unwrap();
    let hub: Arc<Hub> = manager.hub.clone();
    hub.register(tshape::Threads, manager.clone());
    hub.register(nonidle::NonIdle, manager.clone());
    (manager, tmp)
}

async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
}

fn thread_on(m: &ThreadManager, tmp: &std::path::Path) -> String {
    let mut s = ThreadSettings::new(tmp.to_string_lossy().to_string(), "fable".to_string());
    s.injection = threads::settings::Injection::NOTHING;
    m.create_thread(None, s).unwrap()
}

fn drain(f: &mut ConnFrames) -> Vec<Arc<threads::shape::ShapeFrame>> {
    let mut all = Vec::new();
    while let Ok(x) = f.try_recv() {
        all.push(x);
    }
    all
}

/// **A KEYLESS SUBSCRIBE.** `None` for the key is the whole efficiency claim —
/// the roster arrives without the consumer naming anything.
async fn watch_roster(m: &ThreadManager, conn: u64) -> ConnFrames {
    let f = m.hub.connect(conn);
    m.hub
        .subscribe(nonidle::NonIdle::NAME, None, conn, None)
        .expect("a keyless subscribe to the roster is the point of the shape");
    settle().await;
    f
}

/// The newest roster this connection holds — the export, or a later live row.
fn roster(frames: &[Arc<threads::shape::ShapeFrame>]) -> Vec<Value> {
    let newest = frames
        .iter()
        .filter(|f| f.wire.key.as_deref() == Some(nonidle::FLEET))
        .filter_map(|f| match (&f.wire.op, &f.wire.event, &f.wire.row) {
            (Op::Live, Some(Derived::Row { row }), _) => Some(row.clone()),
            (Op::Read, _, Some(row)) => Some(row.clone()),
            _ => None,
        })
        .last()
        .unwrap_or_else(|| {
            panic!(
                "no roster frame for `{}` among {} frames",
                nonidle::FLEET,
                frames.len()
            )
        });
    newest["threads"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("the roster cell is a list: {newest}"))
}

fn entry<'a>(roster: &'a [Value], id: &str) -> Option<&'a Value> {
    roster.iter().find(|e| e["id"] == json!(id))
}

/// Make a thread non-idle by parking a message in its queue — `state: queued`,
/// which `thread_rows_non_idle` admits through `waiting_queue_counts`.
fn enqueue(m: &ThreadManager, id: &str, message_id: u64) {
    m.store
        .enqueue(id, message_id, "parked", "turn_end", &Value::Null, &[])
        .unwrap();
}

fn status(id: &str, state: &str, executing: bool, account: Option<&str>) -> Push {
    Push::Status {
        thread_id: id.to_string(),
        state: state.to_string(),
        executing,
        queued: 0,
        unread: 0,
        detail: None,
        account: account.map(str::to_string),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. ONE KEYLESS SUBSCRIBE, AND THE PREDICATE IS IN IT
// ─────────────────────────────────────────────────────────────────────────────

/// **THE ROSTER ARRIVES WHOLE ON ONE KEYLESS SUBSCRIBE, CARRYING THE PREDICATE.**
///
/// This is the test that decides the design. `view::running` answers *"which
/// threads are executing, fleet-wide"* from ONE subscribe today, off
/// `accounts.*.threads`; an ids-plus-count `accounts` would have made it one
/// subscribe plus N keyed subscribes to `threads`, which is `PerKey` and refuses
/// a keyless one. So the bar is: one subscribe, and `state` + `executing` in the
/// answer.
///
/// **THE MUTATION.** `NonIdle::HYDRATE = Hydrate::PerKey`. The keyless subscribe
/// is then refused and `watch_roster`'s `expect` fires — which is the honest red
/// for this property, because the property IS that no key is needed.
#[tokio::test]
async fn one_keyless_subscribe_answers_the_whole_roster_with_the_predicate() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    let b = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    enqueue(&m, &b, 1);

    let mut f = watch_roster(&m, 21).await;
    let r = roster(&drain(&mut f));

    assert_eq!(r.len(), 2, "both non-idle threads, one subscribe: {r:?}");
    for id in [&a, &b] {
        let e = entry(&r, id).unwrap_or_else(|| panic!("`{id}` is missing: {r:?}"));
        assert_eq!(
            e["account"], json!("first"),
            "the PLACEMENT, which the account key used to carry implicitly: {e}"
        );
        assert_eq!(
            e["state"], json!("queued"),
            "half the predicate, and a closed vocabulary: {e}"
        );
        assert_eq!(
            e["executing"], json!(false),
            "the other half, carried rather than left to a second call: {e}"
        );
        assert!(
            e.get("id").is_some(),
            "`id` is a DECLARED `Ref(\"thread\")`, not an implied map key: {e}"
        );
    }
    drop(tmp);
}

/// **IT CARRIES THE PREDICATE AND NOT THE ROW.** The two fields dropped from
/// `accounts.threads` — `unread`, `detail` — are per-thread detail the pool
/// already holds, and `detail` is free text that rode every export of every
/// account key. `queued` is NOT dropped: the account board sums it per card
/// (R2.S8), so it is the one roll-up that rides — see
/// `queued_rides_the_roster_from_the_hydrate_and_from_the_fold`.
///
/// **THE MUTATION.** A `("detail", Sc(Str), Optional)` field added to the
/// manifest and filled in `PlacedRow::to_json`. Red on the key being present.
#[tokio::test]
async fn the_roster_carries_the_predicate_and_not_the_row() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);

    let mut f = watch_roster(&m, 22).await;
    let r = roster(&drain(&mut f));
    let e = entry(&r, &a).expect("the thread is on the roster");

    for dropped in ["unread", "detail"] {
        assert!(
            e.get(dropped).is_none(),
            "`{dropped}` is `crate::shapes::threads`' and must not be re-served \
             here — that re-serving is what made `accounts.threads` a row \
             fragment: {e}"
        );
    }
    let mut keys: Vec<&String> = e.as_object().expect("an entry object").keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec!["account", "ancestors", "executing", "id", "parent_id", "queued", "since", "state"],
        "exactly the eight declared fields (`parent_id`: TUI-SUBAGENTS M6; `ancestors`: R9.UI1): {e}"
    );
    drop(tmp);
}

/// **A QUEUED MESSAGE APPEARS ON THE ROW — off the hydrate AND off the fold.**
///
/// `threads_tui/model.py` sums `queued` per account into the card's
/// `queued_messages`. It read that off `accounts.threads`; when that cell goes,
/// this roster is the only keyless place the number lives, so both of its
/// writers are pinned with DIFFERENT values (2 and 1 off the store, 5 off a
/// live status) — a writer that emitted any one constant cannot satisfy all
/// three.
///
/// **THE MUTATIONS.** (1) the fold's `.emit(.., *queued)` changed to
/// `.emit(.., 0)`: red on the live `5`. (2) the hydrate's `e.queued = t.queued`
/// changed to `e.queued = 0`: red on the hydrated `2`.
#[tokio::test]
async fn queued_rides_the_roster_from_the_hydrate_and_from_the_fold() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    let b = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    enqueue(&m, &a, 2);
    enqueue(&m, &b, 1);

    let mut f = watch_roster(&m, 26).await;
    let r = roster(&drain(&mut f));
    let ea = entry(&r, &a).expect("`a` is on the hydrated roster");
    let eb = entry(&r, &b).expect("`b` is on the hydrated roster");
    assert_eq!(ea["queued"], json!(2), "two messages wait on `a`, off the store: {ea}");
    assert_eq!(eb["queued"], json!(1), "one message waits on `b`, off the store: {eb}");

    let mut live = status(&a, "queued", false, Some("first"));
    if let Push::Status { queued, .. } = &mut live {
        *queued = 5;
    }
    m.hub.emit(live);
    settle().await;
    let r = roster(&drain(&mut f));
    let ea = entry(&r, &a).expect("`a` is still on the roster");
    assert_eq!(ea["queued"], json!(5), "the live status's count is the row's count: {ea}");
    drop(tmp);
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. MEMBERSHIP: ONLY `idle` REMOVES
// ─────────────────────────────────────────────────────────────────────────────

/// **ONLY `idle` REMOVES; PARKED, RETRYING AND QUEUED STAY.**
///
/// `accounts.threads`' rule, carried over, and it is the membership predicate
/// the `shared` block publishes. A roster that dropped a parked thread would
/// answer "nothing is going on" while a thread waited.
///
/// **THE MUTATION.** The fold's `if state == "idle"` changed to
/// `if state != "active"`. The parked assertion then fires, because parked would
/// have been removed too.
#[tokio::test]
async fn only_idle_leaves_the_roster() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);

    let mut f = watch_roster(&m, 23).await;
    assert!(
        entry(&roster(&drain(&mut f)), &a).is_some(),
        "POSITIVE SENTINEL: it must be on the roster before anything is removed"
    );

    // Each of the three non-idle words keeps it, and the state word follows.
    for state in ["parked", "retrying", "active"] {
        m.hub.emit(status(&a, state, state == "active", Some("first")));
        settle().await;
        let r = roster(&drain(&mut f));
        let e = entry(&r, &a)
            .unwrap_or_else(|| panic!("`{state}` must NOT remove the thread: {r:?}"));
        assert_eq!(e["state"], json!(state), "the state word follows: {e}");
    }

    // And `idle` does remove it.
    m.hub.emit(status(&a, "idle", false, Some("first")));
    settle().await;
    let r = roster(&drain(&mut f));
    assert!(
        entry(&r, &a).is_none(),
        "`idle` is the ONE word that removes: {r:?}"
    );
    drop(tmp);
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. A MOVE IS A FIELD WRITE
// ─────────────────────────────────────────────────────────────────────────────

/// **A PLACEMENT MOVE IS ONE FIELD WRITE, AND THE THREAD APPEARS ONCE.**
///
/// This is the structural win over the nested form. Keying the roster by account
/// forced a cross-key invariant — a thread may sit under exactly one account —
/// so `accounts`' fold SCANS every account row on every `Push::Status` looking
/// for the thread elsewhere and removes it, which is why that shape carries
/// `BURST: 8`. Here a thread has one entry and a move writes `account`.
///
/// **THE MUTATION.** `PlacedRow::emit` with the `self.account = …` assignment
/// deleted. The thread stays on the roster under its OLD account and the second
/// assertion fires — the exact defect the `elsewhere` scan exists to prevent, and
/// which cannot arise here.
#[tokio::test]
async fn a_move_rewrites_the_account_and_never_duplicates_the_thread() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);

    let mut f = watch_roster(&m, 24).await;
    let before = roster(&drain(&mut f));
    assert_eq!(
        entry(&before, &a).map(|e| e["account"].clone()),
        Some(json!("first")),
        "POSITIVE SENTINEL: it must start on `first` or the move is unobservable: {before:?}"
    );

    m.hub.emit(status(&a, "active", true, Some("second")));
    settle().await;
    let after = roster(&drain(&mut f));

    assert_eq!(
        after.iter().filter(|e| e["id"] == json!(a)).count(),
        1,
        "ONE entry, always — a move is not an insert: {after:?}"
    );
    assert_eq!(
        entry(&after, &a).map(|e| e["account"].clone()),
        Some(json!("second")),
        "the placement moved: {after:?}"
    );
    drop(tmp);
}

/// **A BUSY THREAD THE DAEMON CANNOT PLACE IS ON THE ROSTER** (NONIDLE-1,
/// TC-48), with `account` spelled `""` (`nonidle::UNPLACED`), for every
/// non-idle word — and `idle` takes it off.
///
/// The roster is a COMPLETE inventory, and a face reads a thread absent from a
/// complete roster as idle. The fold used to return on `account: None` before
/// it read `state`, so a running unplaced thread was drawn idle.
///
/// `account` must still be a STRING: every seam reader (`view::roster`,
/// `view::running`) refuses the whole roster on an entry whose `account` is not
/// one, so `null` would blank the fleet. Asserted as `is_string()`.
///
/// **THE MUTATION (red on the code before this change).** The fold's old
/// `let Some(account) = account else { return };` — the unplaced id never
/// reaches the roster and the first `entry(..).unwrap_or_else` fires.
/// **OPPOSED** by the placed thread, which must keep its own account `first`
/// throughout (a fold that wrote `""` for everyone fails that), and by the
/// final `idle`, which must remove (a fold that admitted every status fails it).
#[tokio::test]
async fn a_busy_unplaced_thread_is_on_the_roster_until_it_goes_idle() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    // A thread id that was never created: the property is about the FOLD's
    // treatment of `account: None` and nothing else.
    let unplaced = "00000000-0000-4000-8000-000000000000";

    let mut f = watch_roster(&m, 25).await;
    let before = roster(&drain(&mut f));
    assert_eq!(
        before.len(), 1,
        "POSITIVE SENTINEL: exactly the one placed thread to begin with: {before:?}"
    );
    assert!(
        entry(&before, unplaced).is_none(),
        "POSITIVE SENTINEL: the unplaced id is not on the roster yet: {before:?}"
    );

    for state in ["active", "parked", "retrying", "queued"] {
        m.hub.emit(status(unplaced, state, state == "active", None));
        settle().await;
        let r = roster(&drain(&mut f));
        let e = entry(&r, unplaced).unwrap_or_else(|| {
            panic!(
                "a `{state}` thread with no account must be ON the roster — off a \
                 complete roster a face draws it idle: {r:?}"
            )
        });
        assert_eq!(e["state"], json!(state), "the state word follows: {e}");
        assert!(e["account"].is_string(), "account stays a string: {e}");
        // `""` spelled literally, not `nonidle::UNPLACED`, so this file
        // compiles against the code before this change for the red run.
        assert_eq!(e["account"], json!(""), "unplaced is `\"\"`: {e}");
        assert_eq!(
            entry(&r, &a).map(|e| e["account"].clone()),
            Some(json!("first")),
            "OPPOSING: the placed thread keeps its own account: {r:?}"
        );
        assert_eq!(r.len(), 2, "one entry each, never a duplicate: {r:?}");
    }

    m.hub.emit(status(unplaced, "idle", false, None));
    settle().await;
    let r = roster(&drain(&mut f));
    assert!(
        entry(&r, unplaced).is_none(),
        "`idle` removes an unplaced thread too: {r:?}"
    );
    assert!(entry(&r, &a).is_some(), "OPPOSING: the placed one stays: {r:?}");
    drop(tmp);
}

/// **A THREAD THAT GOES IDLE WITHOUT AN ACCOUNT LEAVES THE ROSTER** (NONIDLE-1)
/// — the second way the old early return lied: an entry already on the roster
/// whose idle status arrived with `account: None` was never removed, so it
/// stayed busy on every screen.
///
/// **THE MUTATION (red on the code before this change).** The old early return: the idle status is
/// dropped and the final assertion fires. **OPPOSED** by the non-idle unplaced
/// status before it, which must KEEP the thread (a fold that removed on any
/// unplaced status fails there).
#[tokio::test]
async fn a_thread_going_idle_with_no_account_leaves_the_roster() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);

    let mut f = watch_roster(&m, 27).await;
    assert!(
        entry(&roster(&drain(&mut f)), &a).is_some(),
        "POSITIVE SENTINEL: it must be on the roster before it can leave"
    );

    m.hub.emit(status(&a, "parked", false, None));
    settle().await;
    let r = roster(&drain(&mut f));
    let e = entry(&r, &a).unwrap_or_else(|| panic!("parked keeps it: {r:?}"));
    assert_eq!(e["state"], json!("parked"), "the state word follows: {e}");

    m.hub.emit(status(&a, "idle", false, None));
    settle().await;
    let r = roster(&drain(&mut f));
    assert!(
        entry(&r, &a).is_none(),
        "an idle status with no account must still remove the thread: {r:?}"
    );
    drop(tmp);
}

/// **A COLD SUBSCRIBER'S FIRST ROSTER CARRIES A BUSY UNPLACED THREAD, AND IS
/// STILL WHOLE** (NONIDLE-1, TC-48). The fold fix alone held only for live
/// edges: the hydrate's read skipped a non-idle thread with no account and
/// still answered `Complete`, so the first export called itself whole while
/// missing it — the exact roster a face reads "absent means idle" off.
///
/// The unplaced thread is an id with a waiting queue row and no `threads` row:
/// `thread_states` derives `queued` for it and `account_of` is `None`.
///
/// **THE MUTATION (red on the code before this change).** The read's
/// `let Some(account) = self.account_of(id) else { continue };` — the export
/// lacks the unplaced id and the `unwrap_or_else` fires. **OPPOSED** by the
/// placed thread, which must arrive on `first` (a read that wrote `""` for all
/// fails), and by `complete: true` (a fix that merely marked the read partial
/// fails it — that would be honest but would leave every listed thread `…`).
#[tokio::test]
async fn a_busy_unplaced_thread_is_on_the_first_subscribers_roster() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    let unplaced = "00000000-0000-4000-8000-000000000901";
    enqueue(&m, unplaced, 2);

    let mut f = watch_roster(&m, 28).await;
    let frames = drain(&mut f);
    let export = frames
        .iter()
        .find(|f| f.wire.op == Op::Read && f.wire.key.as_deref() == Some(nonidle::FLEET))
        .unwrap_or_else(|| panic!("no export of `{}` among {} frames", nonidle::FLEET, frames.len()));
    let r = export.wire.row.as_ref().expect("the export carries the row")["threads"]
        .as_array()
        .cloned()
        .expect("the roster cell is a list");

    let e = entry(&r, unplaced).unwrap_or_else(|| {
        panic!(
            "a busy thread with no account must be on the FIRST roster — the \
             export says it is whole, so a face draws a missing thread idle: {r:?}"
        )
    });
    assert_eq!(e["state"], json!("queued"), "{e}");
    assert_eq!(e["account"], json!(""), "unplaced is `\"\"`, a string: {e}");
    assert_eq!(
        entry(&r, &a).map(|e| e["account"].clone()),
        Some(json!("first")),
        "OPPOSING: the placed thread keeps its account: {r:?}"
    );
    assert_eq!(r.len(), 2, "exactly the two non-idle threads: {r:?}");
    let cell = &export.wire.cells.as_ref().expect("the export carries cell states")["threads"];
    assert_eq!(cell["complete"], json!(true), "and the roster is whole: {cell}");
    drop(tmp);
}

/// Write a managed parent `p_id` with ONE committed child `child`, whose run
/// finished with `outcome` — the two ledgers `Managed::lineage` and
/// `children_row` read, written where `Managed::load` looks.
fn managed_child_with_outcome(
    m: &ThreadManager,
    p_id: &str,
    child: &str,
    outcome: threads::ledger::spawn::Outcome,
) {
    use threads::ledger::spawn::{self as lspawn, SpawnRequest, Spawned};
    use threads::ledger::{Ledger, ThreadMeta};
    let mut p = Ledger::new(ThreadMeta::root(p_id, threads::ledger::claude_code::RUNTIME, "2026-10-29T00:00:00Z"));
    let req = SpawnRequest::new(&format!("rid-{child}"), child, "task").detail(json!({"wake": "end"}));
    let Spawned::Created { child: c, .. } =
        lspawn::spawn(&mut p, None, |_| None, &req, "2026-10-29T00:00:01Z").unwrap()
    else {
        panic!("a fresh request id creates the child")
    };
    lspawn::report(&mut p, child, outcome, "the run's words", "2026-10-29T00:00:09Z");
    let dir = m.managed().dir().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    p.write_jsonl(&dir.join(format!("{p_id}.jsonl"))).unwrap();
    c.write_jsonl(&dir.join(format!("{child}.jsonl"))).unwrap();
    assert_eq!(
        m.managed().parent_of(child).as_deref(),
        Some(p_id),
        "POSITIVE SENTINEL: the fixture's lineage is readable"
    );
}

/// **THE FIRST ROSTER CARRIES A BUSY NO-ACCOUNT THREAD AND AN IDLE-FAILED ONE,
/// AND IS WHOLE** (NONIDLE-1 option B, TC-48). With both on it, "absent from a
/// complete roster" means plain `idle` and nothing else, for every word a face
/// shows — including `error`, which no longer needs a per-key `threads.rolled`.
///
/// The failed thread is a managed child whose last run reported `failed` and
/// that has no store row, so `thread_states` derives `idle` for it; the
/// cancelled one is its opposite.
///
/// **THE MUTATIONS (each red on the code before this change, and each opposed).** On the base both new
/// ids are missing (the `unwrap_or_else`s fire). With `error_word` returning
/// `Some` for every outcome, the `cancelled` child is admitted and its
/// `is_none` fires — so a constant "admit every finished child" fails. With
/// `idle_error_rows` dropped, the failed child is missing.
#[tokio::test]
async fn the_first_roster_carries_unplaced_and_idle_failed_threads_and_is_whole() {
    use threads::ledger::spawn::Outcome;
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    let unplaced = "00000000-0000-4000-8000-000000000902";
    enqueue(&m, unplaced, 2);
    let failed = "00000000-0000-4000-8000-000000000903";
    let cancelled = "00000000-0000-4000-8000-000000000904";
    managed_child_with_outcome(&m, "p-failed", failed, Outcome::Failed);
    managed_child_with_outcome(&m, "p-cancelled", cancelled, Outcome::Cancelled);

    let mut f = watch_roster(&m, 29).await;
    let frames = drain(&mut f);
    let export = frames
        .iter()
        .find(|f| f.wire.op == Op::Read && f.wire.key.as_deref() == Some(nonidle::FLEET))
        .unwrap_or_else(|| panic!("no export of `{}` among {} frames", nonidle::FLEET, frames.len()));
    let r = export.wire.row.as_ref().expect("the export carries the row")["threads"]
        .as_array()
        .cloned()
        .expect("the roster cell is a list");

    let u = entry(&r, unplaced).unwrap_or_else(|| panic!("busy no-account thread on the first roster: {r:?}"));
    assert_eq!(u["state"], json!("queued"), "{u}");
    assert_eq!(u["account"], json!(""), "{u}");
    let e = entry(&r, failed).unwrap_or_else(|| panic!("idle-failed thread on the first roster: {r:?}"));
    assert_eq!(e["state"], json!("failed"), "an idle thread in error carries its word: {e}");
    assert_eq!(e["executing"], json!(false), "{e}");
    assert_eq!(e["parent_id"], json!("p-failed"), "{e}");
    assert!(
        entry(&r, cancelled).is_none(),
        "OPPOSING: a cancelled run is the user's own act and plain idle: {r:?}"
    );
    assert_eq!(
        entry(&r, &a).map(|e| e["account"].clone()),
        Some(json!("first")),
        "OPPOSING: the placed thread keeps its account: {r:?}"
    );
    assert_eq!(r.len(), 3, "exactly the queued, the unplaced and the failed: {r:?}");
    let cell = &export.wire.cells.as_ref().expect("the export carries cell states")["threads"];
    assert_eq!(cell["complete"], json!(true), "and the roster is whole: {cell}");
    drop(tmp);
}

fn children_fact(parent: &str, child: &str, outcome: Option<&str>) -> threads::event::Fact {
    use threads::shapes::threads::{ChildFinished, ChildRun, ChildrenRow};
    threads::event::Fact::ThreadChildren {
        thread_id: parent.to_string(),
        row: ChildrenRow {
            outstanding: Vec::new(),
            runs: vec![ChildRun {
                id: child.to_string(),
                agent: None,
                name: None,
                wake: "end".to_string(),
                started_at: "2026-10-29T00:00:01Z".to_string(),
                request_id: format!("rid-{child}"),
                finished: outcome.map(|o| ChildFinished {
                    outcome: o.to_string(),
                    at: "2026-10-29T00:00:09Z".to_string(),
                }),
                last_activity_at: None,
            }],
        },
    }
}

/// **LIVE: A CHILD THAT GOES IDLE AFTER A FAILED RUN STAYS, UNDER `failed`;
/// A LATER CLEAN RUN TAKES IT OFF** (NONIDLE-1 option B).
///
/// Running, the failed report leaves it `active` (an error word applies only to
/// an idle thread). Its `idle` status then keeps it as `failed`, placed where
/// its status said. A newer `ok` level clears the word and removes it.
///
/// **THE MUTATIONS.** The fold's idle arm reading `None` instead of
/// `tx.errors` — removed on idle, the `failed` assertion fires. `fold_child_errors`
/// skipping the removal — the final `is_none` fires. **OPPOSED** by the
/// `active` check after the failed report (a fold that wrote the error word
/// over a running thread fails there).
#[tokio::test]
async fn a_child_idle_after_a_failed_run_stays_as_failed_until_a_clean_run() {
    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    let c = "00000000-0000-4000-8000-000000000905";

    let mut f = watch_roster(&m, 30).await;
    let _ = drain(&mut f);

    m.hub.emit(status(c, "active", true, Some("first")));
    settle().await;
    m.hub.emit_fact(children_fact("p-live", c, Some("failed")));
    settle().await;
    let r = roster(&drain(&mut f));
    assert_eq!(
        entry(&r, c).map(|e| e["state"].clone()),
        Some(json!("active")),
        "OPPOSING: a running thread keeps its own word: {r:?}"
    );

    m.hub.emit(status(c, "idle", false, Some("first")));
    settle().await;
    let r = roster(&drain(&mut f));
    let e = entry(&r, c).unwrap_or_else(|| panic!("idle after a failed run stays on the roster: {r:?}"));
    assert_eq!(e["state"], json!("failed"), "{e}");
    assert_eq!(e["account"], json!("first"), "{e}");

    m.hub.emit_fact(children_fact("p-live", c, Some("ok")));
    settle().await;
    let r = roster(&drain(&mut f));
    assert!(entry(&r, c).is_none(), "a clean last run clears the word and the entry: {r:?}");
    assert!(entry(&r, &a).is_some(), "OPPOSING: the queued thread stays: {r:?}");
    drop(tmp);
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. THE PRE-INIT GUARD
// ─────────────────────────────────────────────────────────────────────────────

/// **THE FIRST SUBSCRIBER RECEIVES THE HYDRATE'S WHOLE ROSTER**, not whatever
/// the fold happened to have seen.
///
/// **AND IT DOES NOT PROVE THE FOLD'S PRE-INIT GUARD, WHICH IS WHY IT IS NAMED
/// FOR WHAT IT DOES PROVE.** The guard
/// (`if tx.pools.get(&FLEET).is_none() { return }`) exists so a status folded
/// before the pool is minted cannot publish a roster of exactly one thread. It
/// is UNREACHABLE: under `Tracking::Lazy` the chassis routes no input to this
/// shape until something subscribes, and the subscribe runs `hydrates` — which
/// mints the key — before any fold.
///
/// This was found by forcing it: an earlier version of this test claimed the
/// guard as its mutation, and **deleting the guard left all six tests green**.
/// A test that cannot fail for the reason it states is worse than no test, so
/// the claim is retracted here rather than left standing. The guard stays as
/// defence in depth and says as much at its own site.
///
/// **THE MUTATION this test DOES force.** `hydrates` with the `for t in rows`
/// loop deleted: the pool is still minted and the export still arrives, so the
/// roster comes back EMPTY and the length assertion fires.
#[tokio::test]
async fn the_first_subscriber_receives_the_hydrates_whole_roster() {

    let (m, tmp) = start().await;
    let a = thread_on(&m, tmp.path());
    let b = thread_on(&m, tmp.path());
    enqueue(&m, &a, 1);
    enqueue(&m, &b, 1);

    // Nobody has subscribed, so nothing is initialised. This status must not
    // create the pool.
    m.hub.emit(status(&a, "active", true, Some("first")));
    settle().await;

    let mut f = watch_roster(&m, 26).await;
    let r = roster(&drain(&mut f));

    assert_eq!(
        r.len(), 2,
        "the roster is the HYDRATE's, carrying both non-idle threads — not the \
         one entry a pre-init fold would have minted: {r:?}"
    );
    assert!(entry(&r, &a).is_some() && entry(&r, &b).is_some(), "{r:?}");
    drop(tmp);
}

// R9.F2: fixture scripts are exec'd once, untimed, before any test times them.
#[path = "support/first_exec.rs"]
mod first_exec;
