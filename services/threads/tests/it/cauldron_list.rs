//! # `threads/cauldron-list` — one cauldron's root threads, a page per key, proved
//!
//! Every assertion is on a frame a connection received, as in
//! `recent_visits.rs`, whose fixture this copies. The shape's own unit tests
//! (`shapes::cauldron_list::tests`) cover the key, the scope and the order.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use threads::config::Config;
use threads::event::{Push, StoredEvent, ThreadEvent};
use threads::shape::{ConnFrames, Derived, Hub, ShapeFrame};
use threads::{build_manager, ThreadManager, ThreadSettings};

const SHAPE: &str = "threads/cauldron-list";

fn config(tmp: &std::path::Path) -> Config {
    std::env::set_var("THREADS_CLAUDE_HOME", tmp.join("claude-home"));
    std::env::set_var("THREADS_RESUME_TICK_MS", "60000");
    std::env::set_var(
        "THREADS_CLAUDE_BIN",
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(first_exec::warmed("tests/fixtures/fake-claude")),
    );
    let mut accounts = BTreeMap::new();
    accounts.insert("first".to_string(), tmp.join("first").to_string_lossy().to_string());
    Config { data_dir: Some(tmp.to_string_lossy().to_string()), accounts, calibrate: false, edge_poll: false, probe_interval_secs: 0, ..Default::default() }
}

async fn start() -> (ThreadManager, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    threads::clock::testing::ticking();
    let m = build_manager(config(tmp.path())).unwrap();
    let hub: Arc<Hub> = m.hub.clone();
    hub.register(threads::shapes::threads::Threads, m.clone());
    hub.register(threads::shapes::cauldron_list::CauldronList, m.clone());
    (m, tmp)
}

async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
}

fn drain(f: &mut ConnFrames) -> Vec<Arc<ShapeFrame>> {
    let mut all = Vec::new();
    while let Ok(x) = f.try_recv() {
        all.push(x);
    }
    all
}

fn thread_in(m: &ThreadManager, cwd: &std::path::Path, app: &str) -> String {
    std::fs::create_dir_all(cwd).unwrap();
    let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
    s.injection = threads::settings::Injection::NOTHING;
    s.app_id = Some(app.to_string());
    m.create_thread(None, s).unwrap()
}

fn spoke(m: &ThreadManager, id: &str, at: &str) {
    m.store.bump_last_seq(id, 0, Some(at)).unwrap();
}

fn he_spoke(id: &str, seq: u64) -> Push {
    Push::Event(StoredEvent {
        thread_id: id.to_string(),
        seq,
        message_id: Some(seq),
        ts: chrono::Utc::now().to_rfc3339(),
        event: ThreadEvent::UserMessage { text: "hi".to_string(), intent: Default::default(), metadata: Value::Null },
    })
}

fn row_of(f: &ShapeFrame) -> Option<Value> {
    match (&f.wire.row, &f.wire.event) {
        (Some(r), _) => Some(r.clone()),
        (None, Some(Derived::Row { row })) => Some(row.clone()),
        _ => None,
    }
}

fn latest(frames: &[Arc<ShapeFrame>], key: &str) -> Option<Value> {
    frames.iter().filter(|f| f.shape == SHAPE && f.key.as_deref() == Some(key)).filter_map(|f| row_of(f)).next_back()
}

fn ids(row: &Value) -> Vec<String> {
    row["threads"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
}

fn key(under: &std::path::Path, from: usize, count: usize) -> String {
    json!({"v": 1, "under": under, "apps": ["tui"], "from": from, "count": count}).to_string()
}

/// **A PAGE OF A CAULDRON: ITS ROOT THREADS ONLY, NEWEST ACTIVITY FIRST,
/// WITH THE SCOPE'S COUNT.** Five threads in alpha (three spoken in, two
/// never), one in beta, one by another app: page 0..2 is the two newest,
/// page 2..5 the rest in order, `total` is 5 on both.
#[tokio::test]
async fn a_page_lists_the_cauldrons_root_threads_newest_first_with_the_count() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    let beta = tmp.path().join("data/beta/workspace");
    let a1 = thread_in(&m, &alpha, "tui");
    let a2 = thread_in(&m, &alpha.join("sub"), "tui");
    let a3 = thread_in(&m, &alpha, "tui");
    let q1 = thread_in(&m, &alpha, "tui");
    let q2 = thread_in(&m, &alpha, "tui");
    let _b = thread_in(&m, &beta, "tui");
    let _other = thread_in(&m, &alpha, "agents-fixture");
    spoke(&m, &a1, "2026-01-01T00:00:00Z");
    spoke(&m, &a2, "2026-01-03T00:00:00Z");
    spoke(&m, &a3, "2026-01-02T00:00:00Z");
    let mut f = hub.connect(301);
    let (k0, k1) = (key(&alpha, 0, 2), key(&alpha, 2, 3));
    hub.subscribe(SHAPE, Some(&k0), 301, None).unwrap();
    hub.subscribe(SHAPE, Some(&k1), 301, None).unwrap();
    settle().await;
    let frames = drain(&mut f);
    let p0 = latest(&frames, &k0).expect("page 0");
    let p1 = latest(&frames, &k1).expect("page 1");
    assert_eq!(p0["total"], 5);
    assert_eq!(p1["total"], 5);
    assert_eq!(ids(&p0), vec![a2.clone(), a3.clone()]);
    // a1 spoken; then the never-spoken by creation, newest first (q2 after q1).
    assert_eq!(ids(&p1), vec![a1.clone(), q2.clone(), q1.clone()]);
    assert_eq!(p0["threads"][0]["spoken"], true);
    assert_eq!(p1["threads"][2]["spoken"], false);
    drop(tmp);
}

/// **LIVE: ACTIVITY MOVES A THREAD TO THE FRONT, AND ONLY THE PAGES THAT
/// CHANGED ARE SENT; A NEW THREAD JOINS ITS CAULDRON.**
#[tokio::test]
async fn activity_moves_a_thread_to_the_front_and_a_new_thread_joins_live() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    let a1 = thread_in(&m, &alpha, "tui");
    let a2 = thread_in(&m, &alpha, "tui");
    spoke(&m, &a1, "2026-01-02T00:00:00Z");
    spoke(&m, &a2, "2026-01-01T00:00:00Z");
    let mut f = hub.connect(302);
    let k = key(&alpha, 0, 10);
    hub.subscribe(SHAPE, Some(&k), 302, None).unwrap();
    settle().await;
    let p = latest(&drain(&mut f), &k).unwrap();
    assert_eq!(ids(&p), vec![a1.clone(), a2.clone()]);
    m.hub.emit(he_spoke(&a2, 1));
    settle().await;
    let p = latest(&drain(&mut f), &k).expect("the page moved");
    assert_eq!(ids(&p), vec![a2.clone(), a1.clone()], "activity moved a2 to the front");
    let a3 = thread_in(&m, &alpha, "tui");
    settle().await;
    let p = latest(&drain(&mut f), &k).expect("a new thread joined");
    assert_eq!(p["total"], 3);
    assert!(ids(&p).contains(&a3), "{p}");
    drop(tmp);
}

/// **UNASSIGNED: OUTSIDE EVERY CAULDRON, SCRATCH ROOTS LEFT OUT.**
#[tokio::test]
async fn outside_lists_the_threads_of_no_cauldron() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    let repo = tmp.path().join("repo");
    let _a = thread_in(&m, &alpha, "tui");
    let r = thread_in(&m, &repo, "tui");
    let mut f = hub.connect(303);
    let k = json!({"v": 1, "outside": [alpha], "apps": ["tui"], "from": 0, "count": 10}).to_string();
    hub.subscribe(SHAPE, Some(&k), 303, None).unwrap();
    settle().await;
    let p = latest(&drain(&mut f), &k).unwrap();
    assert_eq!(ids(&p), vec![r]);
    assert_eq!(p["total"], 1);
    drop(tmp);
}

/// **A KEY THAT DOES NOT PARSE IS REFUSED**, not answered with an empty page.
#[tokio::test]
async fn a_bad_key_is_refused() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let mut f = hub.connect(304);
    let _ = hub.subscribe(SHAPE, Some("{\"v\":1,\"from\":0,\"count\":5}"), 304, None);
    settle().await;
    assert!(latest(&drain(&mut f), "{\"v\":1,\"from\":0,\"count\":5}").is_none_or(|r| r["threads"].is_null()));
    drop(tmp);
}

/// **A SPAWNED CHILD IS KNOWN FROM ITS OWN ROW, WITHOUT ITS LEDGER.** Every
/// child the daemon creates carries `metadata.agent = "agents_spawn:<parent>"`
/// in the settings it is created with (`managed::materialize`), so the index
/// excludes it from the one statement it reads, and the first page does not
/// wait on a ledger file per child (3.5 s for 13,500 children, measured cold).
#[tokio::test]
async fn a_child_tagged_by_its_spawn_is_never_listed_even_without_its_ledger() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    let root = thread_in(&m, &alpha, "tui");
    std::fs::create_dir_all(&alpha).unwrap();
    let mut s = ThreadSettings::new(alpha.to_string_lossy().to_string(), "fable".to_string());
    s.injection = threads::settings::Injection::NOTHING;
    s.app_id = Some("tui".to_string());
    s.metadata = json!({"agent": format!("agents_spawn:{root}")});
    let child = m.create_thread(None, s).unwrap();
    spoke(&m, &root, "2026-01-01T00:00:00+00:00");
    spoke(&m, &child, "2026-01-02T00:00:00+00:00");
    let k = key(&alpha, 0, 10);
    let mut f = hub.connect(306);
    hub.subscribe(SHAPE, Some(&k), 306, None).unwrap();
    settle().await;
    let row = latest(&drain(&mut f), &k).expect("a page");
    assert_eq!(ids(&row), vec![root.clone()], "the spawned child was listed: {row}");
    assert_eq!(row["total"], json!(1), "{row}");
    drop(tmp);
}

/// **DF3i F1: A RE-INIT RE-EXPORTS EVERY HELD PAGE; IT NEVER UNSAYS ONE.**
/// After a burst overflows this shape's FIFO, the hub throws its root away
/// and builds a new one. This shape hydrates per key, so the new root holds
/// no page until somebody names one, and every page an interface held was
/// announced `gone` and never sent again: open interfaces read "0 threads"
/// until restarted. The subscriptions are still there; the re-init must
/// hydrate them again and re-export them, and say `gone` for none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinit_after_an_overflow_re_exports_every_held_page() {
    let tmp = tempfile::tempdir().unwrap();
    threads::clock::testing::ticking();
    let m = build_manager(config(tmp.path())).unwrap();
    let hub: Arc<Hub> = m.hub.clone();
    hub.register(threads::shapes::threads::Threads, m.clone());
    hub.core().register(threads::shapes::cauldron_list::CauldronList, m.clone(), 2);
    let alpha = tmp.path().join("data/alpha/workspace");
    for i in 0..5 {
        let id = thread_in(&m, &alpha, "tui");
        spoke(&m, &id, &format!("2026-01-0{}T00:00:00+00:00", i + 1));
    }
    let k = key(&alpha, 0, 10);
    let mut f = hub.connect(307);
    hub.subscribe(SHAPE, Some(&k), 307, None).unwrap();
    settle().await;
    let first = latest(&drain(&mut f), &k).expect("the first page");
    assert_eq!(first["total"], json!(5), "{first}");
    let reinits = |hub: &Arc<Hub>| hub.list().into_iter().find(|i| i.name == SHAPE).expect("registered").epoch.reinit;
    let before = reinits(&hub);
    let mut frames = Vec::new();
    for _ in 0..6 {
        for _ in 0..200 {
            m.hub.emit(Push::Info { domain: "test".into(), reason: "flood".into(), account: None, detail: None, at: chrono::Utc::now().to_rfc3339() });
        }
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        frames.extend(drain(&mut f));
        if reinits(&hub) > before {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5200)).await;
    }
    assert!(reinits(&hub) > before, "the scenario needs a real re-init");
    settle().await;
    frames.extend(drain(&mut f));
    let gone = frames.iter().any(|f| f.shape == SHAPE && f.key.as_deref() == Some(k.as_str()) && matches!(f.wire.event, Some(Derived::Gone)));
    assert!(!gone, "the re-init said `gone` for a page an interface still holds");
    let after = latest(&frames, &k).expect("the re-init re-exports the held page");
    assert_eq!(after["total"], json!(5), "after the re-init: {after}");
    assert_eq!(ids(&after), ids(&first), "after the re-init, the same page");
    drop(tmp);
}

/// **DF3i F7: A THREAD WITH NO WORKING DIRECTORY IS UNASSIGNED.** It is in
/// no cauldron; the Unassigned key always carries `except_under` (the
/// scratch roots), and the cwd-less thread was then in no band at all. A
/// scratch root is a directory a thread works under; a thread with none is
/// under no scratch root either.
#[tokio::test]
async fn a_thread_with_no_working_directory_is_unassigned() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    let mut s = ThreadSettings::new(String::new(), "fable".to_string());
    s.injection = threads::settings::Injection::NOTHING;
    s.app_id = Some("tui".to_string());
    let none = m.create_thread(None, s).unwrap();
    let k = json!({"v": 1, "outside": [alpha], "except_under": [tmp.path().join("tmpproof")], "apps": ["tui"], "from": 0, "count": 10}).to_string();
    let mut f = hub.connect(308);
    hub.subscribe(SHAPE, Some(&k), 308, None).unwrap();
    settle().await;
    let row = latest(&drain(&mut f), &k).expect("a page");
    assert_eq!(ids(&row), vec![none], "the cwd-less thread is in no band: {row}");
    drop(tmp);
}

/// **(DF3i, nit) EVERY SHARED VALUE IS A DECLARED CELL.** `order` and
/// `max_page` rode `shared` as constants with no declaration in
/// `LIST_SHARED` and no state in `shared_cells`.
#[tokio::test]
async fn every_shared_value_is_a_declared_cell() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    let alpha = tmp.path().join("data/alpha/workspace");
    thread_in(&m, &alpha, "tui");
    let k = key(&alpha, 0, 10);
    let mut f = hub.connect(309);
    hub.subscribe(SHAPE, Some(&k), 309, None).unwrap();
    settle().await;
    let frames = drain(&mut f);
    let fr = frames.iter().find(|f| f.shape == SHAPE && f.wire.shared.is_some()).expect("a frame with shared values");
    let shared: Vec<String> = fr.wire.shared.as_ref().unwrap().as_object().unwrap().keys().cloned().collect();
    let states: Vec<String> = fr.wire.shared_cells.as_ref().map(|v| v.as_object().unwrap().keys().cloned().collect()).unwrap_or_default();
    assert_eq!(shared, states, "a shared value with no declared cell state");
    let declared: Vec<&str> = threads::shapes::cauldron_list::LIST_SHARED.cells().iter().map(|c| c.name).collect();
    for n in &shared {
        assert!(declared.contains(&n.as_str()), "`{n}` is sent on shared and not declared in LIST_SHARED");
    }
    drop(tmp);
}

/// **BOTH LINES ANSWER THIS INTERFACE'S REQUESTS IDENTICALLY.** A fixed
/// store (fixed ids and stamps) and a fixed sequence of keys — the face's
/// own page keys for one cauldron and for Unassigned, then the same after
/// activity — and the answers compared with `tests/it/golden/cauldron_list.json`,
/// committed byte-identical on the public line and the private one.
#[tokio::test]
async fn the_answers_match_the_shared_golden() {
    let (m, tmp) = start().await;
    let hub: Arc<Hub> = m.hub.clone();
    // Paths in the answers are made relative to the scratch root, so the
    // golden names no machine.
    let root = tmp.path().to_path_buf();
    let alpha = root.join("data/alpha/workspace");
    let beta = root.join("data/beta/workspace");
    let repo = root.join("repo");
    let mk = |id: &str, cwd: &std::path::Path, app: &str, at: &str| {
        std::fs::create_dir_all(cwd).unwrap();
        let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
        s.injection = threads::settings::Injection::NOTHING;
        s.app_id = Some(app.to_string());
        let id = m.create_thread(Some(id.to_string()), s).unwrap();
        m.store.bump_last_seq(&id, 0, Some(at)).unwrap();
        id
    };
    for i in 0..7 {
        mk(&format!("00000000-0000-4000-8000-00000000001{i}"), &alpha, "tui", &format!("2026-01-0{}T00:00:00+00:00", i + 1));
    }
    mk("00000000-0000-4000-8000-000000000020", &beta, "tui", "2026-01-05T00:00:00+00:00");
    mk("00000000-0000-4000-8000-000000000030", &repo, "tui", "2026-01-06T00:00:00+00:00");
    mk("00000000-0000-4000-8000-000000000031", &repo, "agents-fixture", "2026-01-07T00:00:00+00:00");
    mk("00000000-0000-4000-8000-000000000032", &root.join("tmpproof"), "tui", "2026-01-08T00:00:00+00:00");
    let keys = vec![
        json!({"v": 1, "under": alpha, "apps": ["aui", "tui", "harness-tui"], "from": 0, "count": 3}).to_string(),
        json!({"v": 1, "under": alpha, "apps": ["aui", "tui", "harness-tui"], "from": 3, "count": 3}).to_string(),
        json!({"v": 1, "under": alpha, "apps": ["aui", "tui", "harness-tui"], "from": 6, "count": 3}).to_string(),
        json!({"v": 1, "outside": [alpha, beta], "except_under": [root.join("tmpproof")], "apps": ["aui", "tui", "harness-tui"], "from": 0, "count": 10}).to_string(),
    ];
    let mut f = hub.connect(305);
    for k in &keys {
        hub.subscribe(SHAPE, Some(k), 305, None).unwrap();
    }
    settle().await;
    let frames = drain(&mut f);
    let mut answers: Vec<Value> = keys.iter().map(|k| latest(&frames, k).unwrap_or(Value::Null)).collect();
    // Activity on the oldest alpha thread: it moves to the front.
    m.hub.emit(he_spoke("00000000-0000-4000-8000-000000000010", 1));
    settle().await;
    let frames = drain(&mut f);
    for k in &keys[..3] {
        answers.push(latest(&frames, k).unwrap_or(Value::Null));
    }
    // Normalise what is not the read's: the live stamp of the activity.
    let mut text = serde_json::to_string_pretty(&answers).unwrap();
    let live_at = answers[4]["threads"][0]["at"].as_str().map(str::to_string);
    if let Some(at) = live_at {
        text = text.replace(&at, "<the activity's stamp>");
    }
    let canon = root.canonicalize().unwrap_or(root.clone());
    for r in [canon.to_string_lossy().to_string(), root.to_string_lossy().to_string()] {
        text = text.replace(&r, "<root>");
    }
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/golden/cauldron_list.json");
    if std::env::var_os("WRITE_GOLDEN").is_some() {
        std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
        std::fs::write(&golden, &text).unwrap();
    }
    let want = std::fs::read_to_string(&golden).expect("the shared golden");
    assert_eq!(text, want, "this daemon's answers differ from the shared golden");
    drop(tmp);
}

// Fixture scripts are exec'd once, untimed, before any test times them.
#[path = "support/first_exec.rs"]
mod first_exec;
