//! # A slow subscriber under a burst: bounded memory, no stall, names converge
//!
//! DF4i's re-init storm, reproduced on demand: a consumer holding many keys
//! reads slowly (a tall interface drawing hundreds of rows) while a burst
//! renames those threads. Its frame channel overflows. Until this was fixed,
//! every frame it read after an overflow re-subscribed EVERY key it held,
//! as control items in the shape's FIFO, which are never dropped: millions
//! of queued subscribes, the shape task drowned in them, its inputs
//! overflowed, re-inits followed, and the daemon grew to tens of GB.
//!
//! The run here is ten times the burst that set it off on that code, and it
//! asserts:
//!
//! * **bounded memory:** the `threads` shape's FIFO high-water mark stays under
//!   its capacity plus the keys held plus one repair batch (each queued
//!   repair is one `(connection, key)`, never twice);
//! * **no stall:** a second connection's request is answered during the burst;
//! * **names converge:** once the consumer drains, every row it holds carries
//!   the last name its thread was given.

#[path = "support/keychain.rs"]
mod keychain;

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use threads::config::Config;
use threads::{build_manager, ThreadManager, ThreadSettings};

/// The burst that set the storm off on the unfixed code, in this test (see
/// `the_trigger` in the report's Round 7): 1,000 renames.
const TRIGGER: usize = 1_000;
/// Threads the slow consumer holds.
const HELD: usize = 400;

fn config_in(tmp: &std::path::Path) -> Config {
    std::env::set_var("THREADS_CLAUDE_HOME", tmp.join("claude-home"));
    std::env::set_var("THREADS_RESUME_TICK_MS", "60000");
    let mut accounts = BTreeMap::new();
    accounts.insert("first".to_string(), tmp.join("first").to_string_lossy().to_string());
    Config { data_dir: Some(tmp.to_string_lossy().to_string()), accounts, calibrate: false, edge_poll: false, probe_interval_secs: 0, ..Default::default() }
}

async fn start_chassis() -> (ThreadManager, SocketAddr, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    keychain::install();
    let manager = build_manager(config_in(tmp.path())).unwrap();
    let chassis = threads::chassis::chassis(Arc::new(manager.clone()));
    let listener = shapewire::server::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let (addr, h) = chassis.serve_on_with_shutdown(listener, std::future::pending::<()>()).unwrap();
    std::mem::forget(h);
    (manager, addr, tmp)
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: SocketAddr) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await; // the welcome
    ws
}

async fn send(ws: &mut Ws, v: Value) {
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

fn fifo_high_water(m: &ThreadManager, shape: &str) -> usize {
    m.hub.list().into_iter().find(|i| i.name == shape).map(|i| i.fifo_high_water).unwrap_or(0)
}

/// The name a `threads` row carries, if it says one.
fn name_of(row: &Value) -> Option<String> {
    row.pointer("/app/summary_updated/summary").and_then(Value::as_str).map(str::to_string)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_subscriber_under_ten_times_the_triggering_burst_stays_bounded_and_converges() {
    let (m, addr, tmp) = start_chassis().await;
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let ids: Vec<String> = (0..HELD)
        .map(|_| {
            let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
            s.injection = threads::settings::Injection::NOTHING;
            s.app_id = Some("tui".to_string());
            m.create_thread(None, s).unwrap()
        })
        .collect();

    // The slow consumer: every key, then one frame every 20 ms (50 a second,
    // slower than either line's producer bursts).
    let mut ws = connect(addr).await;
    for (i, id) in ids.iter().enumerate() {
        send(&mut ws, json!({"type": "request", "id": format!("s{i}"), "method": "shapes/threads/subscribe",
            "params": {"key": id, "consumer": {"name": "storm-test", "shape_version": "1"}}})).await;
    }
    let names: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let frames = Arc::new(AtomicUsize::new(0));
    let fast = Arc::new(AtomicBool::new(false));
    let last_frame = Arc::new(Mutex::new(Instant::now())); // when the consumer last read
    {
        let (names, frames, fast, last_frame) = (names.clone(), frames.clone(), fast.clone(), last_frame.clone());
        tokio::spawn(async move {
            use tokio_tungstenite::tungstenite::Message;
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        if v["type"] == "shape" && v["shape"] == "threads" {
                            let key = v["key"].as_str().unwrap_or("").to_string();
                            let row = v.get("row").cloned().or_else(|| v.pointer("/event/row").cloned());
                            if let Some(n) = row.as_ref().and_then(name_of) {
                                names.lock().unwrap().insert(key, n);
                            }
                        }
                    }
                }
                frames.fetch_add(1, Ordering::Relaxed);
                *last_frame.lock().unwrap() = Instant::now();
                if !fast.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        });
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let base = fifo_high_water(&m, "threads");

    // Ten times the triggering burst, renaming the held threads in turn; the
    // FIFO's high water sampled meanwhile, and a second connection asked.
    let burst = 10 * TRIGGER;
    let mut last: HashMap<String, String> = HashMap::new();
    let mut worst_answer = Duration::ZERO;
    let mut probe = connect(addr).await;
    let t0 = Instant::now();
    for i in 0..burst {
        let id = &ids[i % HELD];
        let name = format!("storm name {i}");
        m.append_custom(id, "summary_updated".into(), json!({"summary": name, "by": "storm-test"}), false).unwrap();
        last.insert(id.clone(), name);
        if i % 1_000 == 999 {
            let t = Instant::now();
            send(&mut probe, json!({"type": "request", "id": format!("p{i}"), "method": format!("threads/{}/seen", ids[0]), "params": {"seq": 0}})).await;
            let answered = tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(Ok(msg)) = probe.next().await {
                    if msg.to_string().contains(&format!("\"p{i}\"")) {
                        return true;
                    }
                }
                false
            })
            .await
            .unwrap_or(false);
            assert!(answered, "the daemon did not answer a request during the burst (after {i} renames)");
            worst_answer = worst_answer.max(t.elapsed());
        }
    }
    let burst_took = t0.elapsed();
    let during = fifo_high_water(&m, "threads");

    // Drain: the consumer reads at full speed until nothing has come for 3 s.
    fast.store(true, Ordering::Relaxed);
    // Converged: every held row carries its thread's last name. A re-init
    // owed inside the floor lands at its end, so this waits for the names,
    // not for a quiet moment.
    let t1 = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let held = names.lock().unwrap().clone();
        if last.iter().all(|(id, n)| held.get(id) == Some(n)) || t1.elapsed() > Duration::from_secs(30) {
            break;
        }
    }
    let drained = t1.elapsed();
    let high = fifo_high_water(&m, "threads").max(during);
    let bound = threads::shape::FIFO_CAPACITY + HELD + shapewire::hub::REPAIR_BATCH;
    let held = names.lock().unwrap().clone();
    let stale: Vec<&String> = last.iter().filter(|(id, n)| held.get(*id) != Some(*n)).map(|(id, _)| id).collect();
    eprintln!(
        "STORM burst={burst} in {burst_took:?}, frames read {}, FIFO high water {base} -> {high} (bound {bound}), worst answer {worst_answer:?}, drained in {drained:?}, stale names {} of {HELD}",
        frames.load(Ordering::Relaxed),
        stale.len()
    );
    assert!(high <= bound, "the threads FIFO grew to {high} items under a slow subscriber (bound {bound}): repairs are queued unboundedly");
    assert!(stale.is_empty(), "{} of {HELD} names never converged, e.g. {:?}", stale.len(), stale.first());
    assert!(drained < Duration::from_secs(30), "the names took {drained:?} after the burst to converge (the unfixed code: 6.5 minutes)");
    drop(tmp);
}

/// **AN OVERFLOW INSIDE THE RE-INIT FLOOR IS REPAIRED WHEN THE FLOOR ENDS.**
/// A shape whose FIFO overflowed re-reads its root (a re-init), at most once
/// per `REINIT_FLOOR_SECS`. An overflow inside that floor used to publish
/// and return: the inputs it dropped were never repaired unless yet another
/// overflow came after the floor. Under DF4i's bursts that left names stale
/// for minutes (measured here first: 403 of 1,943 held names still stale
/// 60 s after the burst). The re-init is owed, and paid when the floor ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overflow_inside_the_reinit_floor_is_repaired_when_the_floor_ends() {
    let tmp = tempfile::tempdir().unwrap();
    keychain::install();
    threads::clock::testing::ticking();
    let m = build_manager(config_in(tmp.path())).unwrap();
    let hub: Arc<threads::shape::Hub> = m.hub.clone();
    hub.core().register(threads::shapes::threads::Threads, m.clone(), 2);
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
    s.injection = threads::settings::Injection::NOTHING;
    s.app_id = Some("tui".to_string());
    let id = m.create_thread(None, s).unwrap();
    let mut f = hub.connect(401);
    hub.subscribe("threads", Some(&id), 401, None).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let reinits = |hub: &Arc<threads::shape::Hub>| hub.list().into_iter().find(|i| i.name == "threads").map(|i| i.epoch.reinit).unwrap_or(0);
    let before = reinits(&hub);
    // A flood that overflows (and re-inits), then, inside the floor, renames
    // interleaved with more flood, so their inputs are among those dropped.
    let flood = |n: usize| {
        for _ in 0..n {
            m.hub.emit(threads::event::Push::Info { domain: "test".into(), reason: "flood".into(), account: None, detail: None, at: chrono::Utc::now().to_rfc3339() });
        }
    };
    flood(400);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut last = String::new();
    for i in 0..40 {
        flood(100);
        last = format!("floor name {i}");
        m.append_custom(&id, "summary_updated".into(), json!({"summary": last, "by": "storm-test"}), false).unwrap();
        flood(100);
    }
    assert!(reinits(&hub) > before, "the scenario needs a re-init");
    // Past the floor (5 s) with nothing new: the owed re-init must run.
    tokio::time::sleep(Duration::from_secs(7)).await;
    let mut latest = None;
    while let Ok(fr) = f.try_recv() {
        if fr.shape == "threads" && fr.key.as_deref() == Some(id.as_str()) {
            let row = match (&fr.wire.row, &fr.wire.event) {
                (Some(r), _) => Some(r.clone()),
                (None, Some(threads::shape::Derived::Row { row })) => Some(row.clone()),
                _ => None,
            };
            if let Some(n) = row.as_ref().and_then(name_of) {
                latest = Some(n);
            }
        }
    }
    assert_eq!(latest.as_deref(), Some(last.as_str()), "the held row never got the last name: inputs dropped inside the re-init floor were not repaired");
    drop(tmp);
}

/// **A RE-INIT DOES NOT BLOCK THE SHAPE FOR AS LONG AS ITS KEYS.** Since the
/// re-init re-hydrates every key a consumer holds (DF3i F1), it did so
/// inline: with 2,000 `threads` rows held it blocked the task for seconds,
/// its FIFO overflowed again meanwhile and the re-init repeated (DF4i's
/// storm, second half: ~15 s per re-init at 2,400 rows in the release
/// daemon). The held keys are queued as repairs instead, hydrated between
/// the task's other work: a new subscriber is answered within 2 s of the
/// re-init, and every held key is still re-exported.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinit_with_many_keys_held_does_not_block_the_shape() {
    let tmp = tempfile::tempdir().unwrap();
    keychain::install();
    threads::clock::testing::ticking();
    let m = build_manager(config_in(tmp.path())).unwrap();
    let hub: Arc<threads::shape::Hub> = m.hub.clone();
    hub.core().register(threads::shapes::threads::Threads, m.clone(), 2);
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let ids: Vec<String> = (0..2_001)
        .map(|_| {
            let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
            s.injection = threads::settings::Injection::NOTHING;
            s.app_id = Some("tui".to_string());
            m.create_thread(None, s).unwrap()
        })
        .collect();
    let (held, fresh) = ids.split_at(2_000);
    let mut f = hub.connect(402);
    for id in held {
        hub.subscribe("threads", Some(id), 402, None).unwrap();
    }
    // Let the subscribes land, reading as an interface would.
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        while f.try_recv().is_ok() {}
        if hub.list().into_iter().find(|i| i.name == "threads").map(|i| i.keys.len()).unwrap_or(0) >= 2_000 {
            break;
        }
    }
    let reinits = |hub: &Arc<threads::shape::Hub>| hub.list().into_iter().find(|i| i.name == "threads").map(|i| i.epoch.reinit).unwrap_or(0);
    let before = reinits(&hub);
    for _ in 0..400 {
        m.hub.emit(threads::event::Push::Info { domain: "test".into(), reason: "flood".into(), account: None, detail: None, at: chrono::Utc::now().to_rfc3339() });
    }
    let t0 = Instant::now();
    while reinits(&hub) == before && t0.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(reinits(&hub) > before, "the scenario needs a re-init");
    // A new subscriber, on another connection, for a key nobody holds.
    let asked = Instant::now();
    let mut g = hub.connect(403);
    hub.subscribe("threads", Some(&fresh[0]), 403, None).unwrap();
    let mut answered = None;
    while asked.elapsed() < Duration::from_secs(60) {
        if let Ok(fr) = g.try_recv() {
            if fr.shape == "threads" && fr.key.as_deref() == Some(fresh[0].as_str()) {
                answered = Some(asked.elapsed());
                break;
            }
        } else {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    eprintln!("STORM-REINIT a subscribe after a re-init with 2,000 keys held was answered in {answered:?}");
    let answered = answered.expect("never answered");
    assert!(answered < Duration::from_secs(2), "a subscribe waited {answered:?} behind a re-init hydrating 2,000 held keys inline");
    drop(tmp);
}

/// **DF5i F1: A CONNECTION THAT FALLS BEHIND IS REPAIRED WITH ITS OWN ROWS,
/// NEVER ANOTHER CONNECTION'S.** A live row frame goes to every connection
/// holding any key of the shape and is filtered per key afterwards, so a full
/// channel also dropped frames that connection would never have been sent.
/// The repair marked those dirty and re-subscribed the connection to them:
/// 113 rows other interfaces held, on DF5i's run. Here B (slow) and A (fast)
/// hold disjoint rows, a burst renames both sets, and B must never receive a
/// `threads` frame for a key it did not ask for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lagging_connection_is_never_given_rows_another_connection_holds() {
    let (m, addr, tmp) = start_chassis().await;
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let mk = |m: &ThreadManager| {
        let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
        s.injection = threads::settings::Injection::NOTHING;
        s.app_id = Some("tui".to_string());
        m.create_thread(None, s).unwrap()
    };
    let mine: Vec<String> = (0..300).map(|_| mk(&m)).collect();
    let theirs: Vec<String> = (0..300).map(|_| mk(&m)).collect();
    // A: fast, holds `theirs`.
    let mut a = connect(addr).await;
    for (i, id) in theirs.iter().enumerate() {
        send(&mut a, json!({"type": "request", "id": format!("a{i}"), "method": "shapes/threads/subscribe",
            "params": {"key": id, "consumer": {"name": "storm-test-a", "shape_version": "1"}}})).await;
    }
    tokio::spawn(async move { while let Some(Ok(_)) = a.next().await {} });
    // B: slow, holds `mine`, and records every threads key it is sent.
    let mut b = connect(addr).await;
    for (i, id) in mine.iter().enumerate() {
        send(&mut b, json!({"type": "request", "id": format!("b{i}"), "method": "shapes/threads/subscribe",
            "params": {"key": id, "consumer": {"name": "storm-test-b", "shape_version": "1"}}})).await;
    }
    let seen: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let paused = Arc::new(AtomicBool::new(false));
    {
        let (seen, paused) = (seen.clone(), paused.clone());
        tokio::spawn(async move {
            use tokio_tungstenite::tungstenite::Message;
            while let Some(Ok(msg)) = b.next().await {
                while paused.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if let Message::Text(t) = msg {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        if v["type"] == "shape" && v["shape"] == "threads" {
                            if let Some(k) = v["key"].as_str() {
                                *seen.lock().unwrap().entry(k.to_string()).or_insert(0) += 1;
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    // B stops reading while the burst lands, so its channel overflows.
    paused.store(true, Ordering::Relaxed);
    for i in 0..6_000 {
        let id = if i % 2 == 0 { &mine[i / 2 % 300] } else { &theirs[i / 2 % 300] };
        m.append_custom(id, "summary_updated".into(), json!({"summary": format!("f1 {i}"), "by": "storm-test"}), false).unwrap();
        if i % 1_000 == 999 {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    paused.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(25)).await;
    let seen = seen.lock().unwrap().clone();
    let mine_set: std::collections::HashSet<&String> = mine.iter().collect();
    let foreign: Vec<&String> = seen.keys().filter(|k| !mine_set.contains(k)).collect();
    eprintln!("F1 B was sent {} keys; foreign {}", seen.len(), foreign.len());
    assert!(foreign.is_empty(), "the lagging connection was sent {} rows it never asked for, e.g. {:?}", foreign.len(), foreign.first());
    drop(tmp);
}

/// One new connection subscribes `keys` of `threads` and answers how long
/// until its first row export, and until every key's, each `None` if not
/// within `most`.
async fn first_rows(addr: SocketAddr, keys: &[String], most: Duration) -> (Option<Duration>, Option<Duration>) {
    use tokio_tungstenite::tungstenite::Message;
    let mut ws = connect(addr).await;
    let t0 = Instant::now();
    for (i, id) in keys.iter().enumerate() {
        send(&mut ws, json!({"type": "request", "id": format!("n{i}"), "method": "shapes/threads/subscribe",
            "params": {"key": id, "consumer": {"name": "storm-new", "shape_version": "1"}}})).await;
    }
    let want: std::collections::HashSet<&String> = keys.iter().collect();
    let mut got: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut first = None;
    let _ = tokio::time::timeout(most, async {
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(t) = msg {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    if v["type"] == "shape" && v["shape"] == "threads" && v.get("row").is_some_and(|r| !r.is_null()) {
                        let k = v["key"].as_str().unwrap_or("").to_string();
                        if want.contains(&k) {
                            first.get_or_insert(t0.elapsed());
                            got.insert(k);
                            if got.len() == want.len() {
                                return;
                            }
                        }
                    }
                }
            }
        }
    })
    .await;
    let all = (got.len() == want.len()).then(|| t0.elapsed());
    (first, all)
}

/// **A NEW SUBSCRIBER GETS ITS FIRST ROWS WITHIN A BOUND, WHATEVER BACKLOG
/// OTHER CONNECTIONS HAVE** (DF5i F4). After long bursts with many slow
/// interfaces the `threads` shape kept re-initing and a fresh subscriber got
/// no row for 7 to 11 minutes (10×), not in 25 (47×). Here six connections
/// hold 400 rows each: three read nothing through the burst and resume after
/// it (stopped faces), three read a frame every 20 ms. A 10× burst renames the rows, then a trickle goes on; a new
/// connection subscribes 50 rows mid-burst, just after it, and later. Its
/// first row must come within 2 s after the burst, and all 50 within 10 s
/// (inside the burst the wait is printed: see the bound below). The unfixed code: 2.5 and 2.6 s after the burst here
/// (cheap in-process hydrates; minutes on a real store, DF5i).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_subscriber_gets_its_first_rows_promptly_whatever_other_connections_owe() {
    let (m, addr, tmp) = start_chassis().await;
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let ids: Vec<String> = (0..HELD)
        .map(|_| {
            let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
            s.injection = threads::settings::Injection::NOTHING;
            s.app_id = Some("tui".to_string());
            m.create_thread(None, s).unwrap()
        })
        .collect();
    let resume = Arc::new(AtomicBool::new(false));
    for c in 0..6 {
        let resume = resume.clone();
        let mut ws = connect(addr).await;
        for (i, id) in ids.iter().enumerate() {
            send(&mut ws, json!({"type": "request", "id": format!("s{c}-{i}"), "method": "shapes/threads/subscribe",
                "params": {"key": id, "consumer": {"name": "storm-slow", "shape_version": "1"}}})).await;
        }
        tokio::spawn(async move {
            if c < 3 {
                // Stopped through the burst (a SIGSTOPped face), resumed after.
                while !resume.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            while let Some(Ok(_)) = ws.next().await {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let reinits = |m: &ThreadManager| m.hub.list().into_iter().find(|i| i.name == "threads").map(|i| i.epoch.reinit).unwrap_or(0);
    let r0 = reinits(&m);
    let burst = 10 * TRIGGER;
    let probe_keys: Vec<String> = ids[..50].to_vec();
    let mut results: Vec<(&str, Option<Duration>, Option<Duration>)> = Vec::new();
    let mid = {
        let (m2, ids2) = (m.clone(), ids.clone());
        let writer = tokio::task::spawn_blocking(move || {
            for i in 0..burst {
                let id = &ids2[i % HELD];
                m2.append_custom(id, "summary_updated".into(), json!({"summary": format!("f4 {i}"), "by": "storm-test"}), false).unwrap();
            }
        });
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let r = first_rows(addr, &probe_keys, Duration::from_secs(60)).await;
        writer.await.unwrap();
        r
    };
    results.push(("mid-burst", mid.0, mid.1));
    // The stopped faces resume: every row they hold is owed to them.
    resume.store(true, Ordering::Relaxed);
    // A trickle after the burst, as a daemon at work goes on writing.
    let trickle = {
        let (m2, ids2) = (m.clone(), ids.clone());
        tokio::spawn(async move {
            for i in 0..600 {
                m2.append_custom(&ids2[i % HELD], "summary_updated".into(), json!({"summary": format!("f4 t{i}"), "by": "storm-test"}), false).unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    };
    let after = first_rows(addr, &probe_keys, Duration::from_secs(60)).await;
    results.push(("after", after.0, after.1));
    tokio::time::sleep(Duration::from_secs(10)).await;
    let later = first_rows(addr, &ids[200..250], Duration::from_secs(60)).await;
    results.push(("+10 s", later.0, later.1));
    trickle.abort();
    eprintln!("F4 re-inits {} ; new subscriber (first row, all 50): {:?}", reinits(&m) - r0, results);
    // **THE BOUND** (DF5i F4): a subscribe waits behind the shape FIFO's main
    // lane only (at most its 1,024 inputs, and other consumers' own
    // subscribes), plus one repair per `LOW_LANE_EVERY` of those; never behind
    // the repairs and rehydrations other connections are owed. After a burst
    // that is 2 s for the first row and 10 s for all 50. INSIDE a burst the
    // wait is printed, not asserted: measured 1.9 to 4.5 s, and once 18 s at
    // load 20 with the burst itself slowed to 32 s; that stall is not the
    // FIFO (the main lane is bounded) and is a separate, known limit.
    for (when, first, all) in results.iter().filter(|(w, ..)| *w != "mid-burst") {
        assert!(first.is_some_and(|d| d <= Duration::from_secs(2)), "{when}: the new subscriber's first row took {first:?} (bound 2 s): {results:?}");
        assert!(all.is_some_and(|d| d <= Duration::from_secs(10)), "{when}: its 50 rows took {all:?} (bound 10 s): {results:?}");
    }
    drop(tmp);
}

/// The schedule (N1): 50 connections hold 300 `threads` rows
/// each and do not read while a burst overflows their channels; then each
/// reads until its first repair export (the first export after its own 300)
/// and either disconnects or unsubscribes every key. Answers `(subscribers of
/// threads left, rows received after the unsubscribes were answered)`.
async fn laggers_leave_mid_repair(unsub: bool) -> (usize, usize, usize) {
    use tokio_tungstenite::tungstenite::Message;
    let (m, addr, tmp) = start_chassis().await;
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let ids: Vec<String> = (0..300)
        .map(|_| {
            let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), "fable".to_string());
            s.injection = threads::settings::Injection::NOTHING;
            s.app_id = Some("tui".to_string());
            m.create_thread(None, s).unwrap()
        })
        .collect();
    let go = Arc::new(AtomicBool::new(false));
    let after = Arc::new(AtomicUsize::new(0));
    let acted = Arc::new(AtomicUsize::new(0));
    let gone = Arc::new(AtomicUsize::new(0));
    let mut laggers = Vec::new();
    for c in 0..50 {
        let mut ws = connect(addr).await;
        for (i, id) in ids.iter().enumerate() {
            send(&mut ws, json!({"type": "request", "id": format!("s{c}-{i}"), "method": "shapes/threads/subscribe",
                "params": {"key": id, "consumer": {"name": "n1-lagger", "shape_version": "1"}}})).await;
        }
        let (go, after, acted, gone, ids) = (go.clone(), after.clone(), acted.clone(), gone.clone(), ids.clone());
        laggers.push(tokio::spawn(async move {
            while !go.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let mut reads = 0usize;
            let mut acks = 0usize;
            let mut left = false;
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                if Instant::now() > deadline {
                    break;
                }
                let msg = match tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
                    Ok(Some(Ok(msg))) => msg,
                    Ok(_) => break,
                    // Drained with no repair seen: it leaves all the same, so
                    // every one of the 50 has left by the end; but only once
                    // its own 300 exports have come (the schedule is about
                    // leaving mid-REPAIR, not before its subscribes were
                    // answered).
                    Err(_) if !left && reads >= ids.len() => {
                        left = true;
                        if !unsub {
                            drop(ws);
                            gone.fetch_add(1, Ordering::Relaxed);
                            return;
                        }
                        for (i, id) in ids.iter().enumerate() {
                            let _ = ws
                                .send(Message::Text(json!({"type": "request", "id": format!("u{i}"), "method": "shapes/threads/unsubscribe", "params": {"key": id}}).to_string().into()))
                                .await;
                        }
                        continue;
                    }
                    Err(_) => continue,
                };
                let Message::Text(t) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                if v["type"] == "response" && v["correlate"].as_str().is_some_and(|c| c.starts_with('u')) {
                    acks += 1;
                    if acks == ids.len() {
                        gone.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                if v["type"] != "shape" || v["shape"] != "threads" {
                    continue;
                }
                if left && acks == ids.len() {
                    after.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if v["op"] == "read" {
                    reads += 1;
                }
                if !left && reads > ids.len() {
                    left = true;
                    acted.fetch_add(1, Ordering::Relaxed);
                    if !unsub {
                        drop(ws);
                        gone.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    for (i, id) in ids.iter().enumerate() {
                        let _ = ws
                            .send(Message::Text(json!({"type": "request", "id": format!("u{i}"), "method": "shapes/threads/unsubscribe", "params": {"key": id}}).to_string().into()))
                            .await;
                    }
                }
            }
        }));
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let writer = {
        let (m2, ids2) = (m.clone(), ids.clone());
        tokio::task::spawn_blocking(move || {
            let t = Instant::now();
            let mut i = 0usize;
            while t.elapsed() < Duration::from_secs(8) {
                m2.append_custom(&ids2[i % ids2.len()], "summary_updated".into(), json!({"summary": format!("n1 {i}"), "by": "storm-test"}), false).unwrap();
                i += 1;
            }
        })
    };
    tokio::time::sleep(Duration::from_secs(3)).await;
    go.store(true, Ordering::Relaxed);
    writer.await.unwrap();
    // Every lagger has left (at its first repair export, or once drained).
    let t = Instant::now();
    while gone.load(Ordering::Relaxed) < 50 && t.elapsed() < Duration::from_secs(90) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(gone.load(Ordering::Relaxed), 50, "not every lagger left within 90 s");
    tokio::time::sleep(Duration::from_secs(3)).await;
    if unsub {
        for (i, id) in ids.iter().enumerate() {
            m.append_custom(id, "summary_updated".into(), json!({"summary": format!("n1 after {i}"), "by": "storm-test"}), false).unwrap();
        }
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    // A phantom is for good; the task's own unsubscribes take a moment to work
    // through (15,000 of them here), so the count is read until it settles.
    let count = || m.hub.list().into_iter().find(|i| i.name == "threads").map(|i| i.subscribers).unwrap_or(0);
    let t = Instant::now();
    while count() != 0 && t.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let subscribers = count();
    for l in laggers {
        l.abort();
    }
    drop(tmp);
    (subscribers, after.load(Ordering::Relaxed), acted.load(Ordering::Relaxed))
}

/// **DF6i N1, DROP: 50 connections that disconnect mid-repair leave no
/// subscriber behind.** Before the fix: about 40 left with nobody connected.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn laggers_that_disconnect_mid_repair_leave_no_subscriber() {
    let (subs, _, acted) = laggers_leave_mid_repair(false).await;
    eprintln!("N1-DROP acted {acted} of 50; threads subscribers left {subs}");
    assert!(acted > 0, "no lagger saw a repair export: the schedule did not run");
    assert_eq!(subs, 0, "{subs} `threads` subscribers left with nobody connected");
}

/// **DF6i N1, UNSUB: 50 connections that unsubscribe every key mid-repair
/// receive no row after it.** Before the fix: thousands of rows after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn laggers_that_unsubscribe_mid_repair_receive_nothing_after() {
    let (subs, after, acted) = laggers_leave_mid_repair(true).await;
    eprintln!("N1-UNSUB acted {acted} of 50; rows after unsubscribing {after}; threads subscribers left {subs}");
    assert!(acted > 0, "no lagger saw a repair export: the schedule did not run");
    assert_eq!(after, 0, "{after} `threads` frames delivered after the unsubscribes were answered");
    assert_eq!(subs, 0, "{subs} `threads` subscribers left after every key was unsubscribed");
}
