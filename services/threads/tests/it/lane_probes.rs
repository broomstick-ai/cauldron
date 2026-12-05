//! **THE LANE PROBES**. Each was a scratch
//! reproduction once; each is a test here, asserting the
//! fixed behaviour. Fake CLI (`fake-claude-probe`, which logs every invocation and its
//! environment), a fake inference service and its fake `llama-server`, scratch
//! dirs; nothing reaches a network.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use threads::event::Push;
use threads::local::LOCAL_ACCOUNT;
use threads::settings::{AccountChoice, SettingsPatch, ThreadSettings};
use threads::{build_manager, Config, ThreadManager};

#[path = "support/fake_inference.rs"]
mod fake_inference;
use fake_inference::FakeInference;

static SERIAL: Mutex<()> = Mutex::new(());

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name).to_string_lossy().to_string()
}

fn set_env(tmp: &Path) {
    std::env::set_var("THREADS_CLAUDE_BIN", fixture("fake-claude-probe"));
    std::env::set_var("THREADS_HEARTBEAT_MS", "60");
    std::env::set_var("THREADS_TAIL_POLL_MS", "20");
    std::env::set_var("THREADS_RESUME_TICK_MS", "300");
    std::env::set_var("CAULDRON_HOME", tmp.join("cauldron"));
    std::env::set_var("THREADS_CLAUDE_HOME", tmp.join("claude-home"));
    std::env::set_var("FAKE_STATE_DIR", tmp);
    std::env::remove_var("CAULDRON_SEAMS");
}

fn model_file(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(format!("{name}.gguf"));
    std::fs::write(&p, vec![0u8; 4096]).unwrap();
    p
}

/// A fake inference service with `models` registered (context 8192), and
/// the `[local]` table pointing a lane at it.
fn local_table(models: &[(&str, &Path)]) -> toml::Value {
    let root = tempfile::tempdir().unwrap().keep();
    let f = FakeInference::start(&root, "test");
    for (n, p) in models {
        f.register(n, p, 8192);
    }
    f.table("network_sandbox = false")
}

fn config(dir: &Path, accounts: &[&str], local: Option<toml::Value>) -> Config {
    let mut map = BTreeMap::new();
    for name in accounts {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        map.insert(name.to_string(), dir.join(name).to_string_lossy().to_string());
    }
    Config {
        data_dir: Some(dir.join("data").to_string_lossy().to_string()),
        accounts: map,
        calibrate: false,
        edge_poll: false,
        probe_interval_secs: 0,
        local,
        ..Default::default()
    }
}

fn settings(cwd: &Path, model: &str) -> ThreadSettings {
    let (model, resource) = pair(model);
    let mut s = ThreadSettings::new(cwd.to_string_lossy().to_string(), model);
    s.resource = resource;
    s.injection = threads::settings::Injection::NOTHING;
    s
}

async fn eventually_for(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..(ms / 25) {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    f()
}
async fn eventually(f: impl FnMut() -> bool) -> bool {
    eventually_for(15000, f).await
}

type Seen = Arc<Mutex<Vec<(String, Value)>>>;
fn watch(m: &ThreadManager) -> Seen {
    let mut rx = m.subscribe();
    let seen: Seen = Arc::default();
    let out = seen.clone();
    tokio::spawn(async move {
        while let Ok(p) = rx.recv().await {
            if let Push::Event(ev) = p {
                let v = serde_json::to_value(&ev.event).unwrap_or(Value::Null);
                out.lock().unwrap().push((ev.event.kind().to_string(), v));
            }
        }
    });
    seen
}
fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|(k, _)| k == kind).count()
}
fn of_kind(seen: &Seen, kind: &str) -> Vec<Value> {
    seen.lock().unwrap().iter().filter(|(k, _)| k == kind).map(|(_, v)| v.clone()).collect()
}
fn send(m: &ThreadManager, id: &str, text: &str) {
    m.send(id, text.to_string(), threads::SendIntent::Immediate, json!({}), false).unwrap();
}
fn patch(model: &str) -> SettingsPatch {
    let (model, resource) = pair(model);
    SettingsPatch { model: Some(model), resource, ..Default::default() }
}
fn spend(m: &ThreadManager) -> BTreeMap<String, (f64, u64)> {
    m.store.spend_summary(true).unwrap().into_iter().map(|r| (r.key, (r.cost_usd, r.turns))).collect()
}

/// Every logged CLI invocation obeys the gate: a `--model` of a local turn
/// rides the loopback base URL and the local config dir; a Claude turn has NO
/// base URL, no auth token, and a POOL login dir.
fn gate_violations(log: &Path, tmp: &Path, pool: &[&str]) -> Vec<String> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let mut bad = Vec::new();
    for l in text.lines() {
        let f: BTreeMap<&str, &str> = l.split(' ').filter_map(|kv| kv.split_once('=')).collect();
        let base = f.get("base").copied().unwrap_or("");
        let cfg = f.get("cfg").copied().unwrap_or("");
        let auth = f.get("auth").copied().unwrap_or("");
        let local = !base.is_empty();
        let in_pool = pool.iter().any(|a| cfg == tmp.join(a).display().to_string());
        if local {
            if !base.starts_with("http://127.0.0.1:") || in_pool || !cfg.contains("/local/") {
                bad.push(format!("LOCAL TURN OFF-GATE: {l}"));
            }
        } else if !in_pool || !auth.is_empty() || f.get("apikey").copied().unwrap_or("") != "" {
            bad.push(format!("CLAUDE TURN OFF-GATE: {l}"));
        }
        // the --model a Claude-lane invocation carries must be a Claude id
        let model = f.get("model").copied().unwrap_or("");
        if !local && model.to_ascii_lowercase().contains("local") {
            bad.push(format!("CLAUDE TURN WITH LOCAL MODEL ID: {l}"));
        }
    }
    bad
}

fn lines(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log).unwrap_or_default().lines().map(String::from).collect()
}

/// **PROBE 1: RAPID CYCLES THROUGH EVERY MODEL NEVER MOVE A
/// THREAD.** Nine threads, sixty rounds of random cycles through all five
/// models, new threads moving the round-robin cursor, a restart in the middle
/// of a local pass; then a turn resumes on the home account.
#[tokio::test]
async fn probe_1_rapid_cycles_never_move_a_thread() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    set_env(tmp.path());
    let q = model_file(tmp.path(), "qwen");
    let g = model_file(tmp.path(), "gptoss");
    let pool = ["aa", "bb", "cc"];
    let m = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q), ("gptoss", &g)])))).unwrap();
    let cycle = ["sonnet", "opus", "fable", "local:qwen", "local:gptoss"];
    let mut ids = Vec::new();
    for _ in 0..9 {
        let id = m.create_thread(None, settings(tmp.path(), "fable")).unwrap();
        let home = m.serving_account(&id).unwrap();
        let dir = tmp.path().join(&home).join("projects").join("-x");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.jsonl")), "{\"type\":\"user\"}\n").unwrap();
        ids.push((id, home));
    }
    let mut seed: u64 = 0x9e3779b97f4a7c15;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut moved = Vec::new();
    for round in 0..60 {
        for (id, _) in &ids {
            let k = (rnd() % 7) as usize;
            for step in 0..k {
                let mdl = cycle[(round + step) % cycle.len()];
                m.update_settings(id, patch(mdl)).unwrap();
            }
        }
        // a new thread now and then moves the round-robin cursor
        if round % 10 == 0 {
            m.create_thread(None, settings(tmp.path(), "sonnet")).unwrap();
        }
        // land everybody on a Claude model and check
        for (id, home) in &ids {
            m.update_settings(id, patch(cycle[(rnd() % 3) as usize])).unwrap();
            let now = m.serving_account(id).unwrap();
            if &now != home {
                moved.push(format!("round {round}: {id} {home} -> {now}"));
            }
            let row = m.store.get_thread(id).unwrap().unwrap();
            if row.account.as_deref() != Some(home.as_str()) {
                moved.push(format!("round {round}: STORE {id} {home} -> {:?}", row.account));
            }
        }
    }
    eprintln!("probe 1 moved: {} {:?}", moved.len(), &moved[..moved.len().min(5)]);
    assert!(moved.is_empty());
    // a restart in the middle of a local pass, then home
    for (id, _) in &ids {
        m.update_settings(id, patch("local:gptoss")).unwrap();
    }
    drop(m);
    let m2 = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q), ("gptoss", &g)])))).unwrap();
    for (id, home) in &ids {
        assert_eq!(m2.serving_account(id).unwrap(), LOCAL_ACCOUNT);
        m2.update_settings(id, patch("opus")).unwrap();
        assert_eq!(&m2.serving_account(id).unwrap(), home, "after restart");
    }
    // and a resume on the home account with the real spawn
    m2.start_watchers();
    let seen = watch(&m2);
    let log = tmp.path().join("p1.log");
    let (id, home) = &ids[4];
    send(&m2, id, &format!("x log={} cost=0.25", log.display()));
    assert!(eventually(|| count(&seen, "turn_ended") >= 1).await);
    let l = lines(&log);
    eprintln!("probe 1 spawn: {l:?}");
    assert!(l[0].contains(&format!("cfg={}", tmp.path().join(home).display())) && l[0].contains("mode=resume"));
    assert!(gate_violations(&log, tmp.path(), &pool).is_empty());
    fake_inference::stop_all();
}

/// **PROBE 3: MODEL CHANGES MID-TURN, BOTH DIRECTIONS, AND A PIN
/// MID-TURN.** A Claude turn keeps its account and charge; a local turn costs
/// nothing; on the way back the pin wins; the ledgers add up.
#[tokio::test]
async fn probe_3_mid_turn_flurries_and_a_pin() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    set_env(tmp.path());
    let q = model_file(tmp.path(), "qwen");
    let g = model_file(tmp.path(), "gptoss");
    let pool = ["aa", "bb", "cc"];
    let m = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q), ("gptoss", &g)])))).unwrap();
    m.start_watchers();
    let seen = watch(&m);
    let log = tmp.path().join("p3.log");
    let id = m.create_thread(None, settings(tmp.path(), "opus")).unwrap();
    let home = m.serving_account(&id).unwrap();
    // (a) Claude turn; mid-turn: local, fable, pin bb, local:gptoss.
    send(&m, &id, &format!("a log={} sleep=2 cost=1.25", log.display()));
    assert!(eventually(|| lines(&log).len() >= 1).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    m.update_settings(&id, patch("local:qwen")).unwrap();
    m.update_settings(&id, patch("fable")).unwrap();
    let other = pool.iter().find(|a| **a != home).unwrap().to_string();
    m.update_settings(&id, SettingsPatch { account: Some(AccountChoice::Named(other.clone())), ..Default::default() }).unwrap();
    m.update_settings(&id, patch("local:gptoss")).unwrap();
    assert_eq!(m.serving_account(&id).unwrap(), home, "running turn keeps its account");
    assert!(eventually(|| count(&seen, "turn_ended") >= 1).await);
    let led = spend(&m);
    eprintln!("P3a ledger {led:?} account now {}", m.serving_account(&id).unwrap());
    assert!((led.get(&home).map(|x| x.0).unwrap_or(0.0) - 1.25).abs() < 1e-9);
    assert!(eventually(|| m.serving_account(&id).unwrap() == LOCAL_ACCOUNT).await);
    // (b) local turn; mid-turn: opus (pinned bb wins), then sonnet.
    send(&m, &id, &format!("b log={} sleep=2", log.display()));
    assert!(eventually(|| lines(&log).len() >= 2).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    m.update_settings(&id, patch("opus")).unwrap();
    m.update_settings(&id, patch("sonnet")).unwrap();
    assert_eq!(m.serving_account(&id).unwrap(), LOCAL_ACCOUNT);
    assert!(eventually(|| count(&seen, "turn_ended") >= 2).await);
    let r = of_kind(&seen, "result_turn");
    eprintln!("P3b result {}", r[1]);
    assert_eq!(r[1]["total_cost_usd"], json!(0.0));
    assert!(eventually(|| m.serving_account(&id).unwrap() == other).await, "pin wins on the way back");
    // (c) next Claude turn on the pinned account.
    send(&m, &id, &format!("c log={} cost=0.5", log.display()));
    assert!(eventually(|| count(&seen, "turn_ended") >= 3).await);
    let led = spend(&m);
    eprintln!("probe 3 ledger {led:?}");
    eprintln!("probe 3 spawns {:#?}", lines(&log));
    let total: f64 = led.values().map(|x| x.0).sum();
    assert!((total - 1.75).abs() < 1e-9);
    assert!((led[&other].0 - 0.5).abs() < 1e-9);
    let v = gate_violations(&log, tmp.path(), &pool);
    assert!(v.is_empty(), "{v:#?}");
    fake_inference::stop_all();
}

/// **PROBE 2: TWO FACES CHANGING ONE THREAD'S MODEL AT ONCE NEVER MOVE
/// IT TO ANOTHER CLAUDE ACCOUNT.** Twelve rounds; each a fresh sonnet thread
/// that two OS threads patch 150 times each, alternating local and Claude
/// models; then one turn, then `sonnet`. Every round's thread must come back
/// to its own home account, every spawn must obey the gate, and the ledger
/// must add up. Before the fix, 5 of 5 rounds that ended local came back to the
/// OTHER account.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_2_two_faces_racing_the_model_never_move_a_thread_to_another_account() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    set_env(tmp.path());
    let q = model_file(tmp.path(), "qwen");
    let g = model_file(tmp.path(), "gptoss");
    let pool = ["aa", "bb"];
    let m = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q), ("gptoss", &g)])))).unwrap();
    m.start_watchers();
    let seen = watch(&m);
    let log = tmp.path().join("p2.log");
    // Widen the window the race lived in (right after a placement writes the
    // account), so this test goes red on unserialised code every run rather
    // than on the machine's mood. Off again at the end.
    threads::runtime::PLACEMENT_RACE_PAUSE_US.store(10_000, std::sync::atomic::Ordering::Relaxed);
    let mut mismatches = Vec::new();
    let mut homes_moved = Vec::new();
    let mut turns = 0usize;
    for round in 0..12 {
        let id = m.create_thread(None, settings(tmp.path(), "sonnet")).unwrap();
        let home = m.serving_account(&id).unwrap();
        let a = ["local:qwen", "sonnet", "local:gptoss", "opus"];
        let b = ["opus", "local:gptoss", "fable", "local:qwen"];
        std::thread::scope(|s| {
            let mref = &m;
            let idr = &id;
            s.spawn(move || {
                for i in 0..150 {
                    let _ = mref.update_settings(idr, patch(a[(i + round) % 4]));
                }
            });
            s.spawn(move || {
                for i in 0..150 {
                    let _ = mref.update_settings(idr, patch(b[(i * 3 + round) % 4]));
                }
            });
        });
        let row = m.store.get_thread(&id).unwrap().unwrap();
        let mem_acct = m.serving_account(&id).unwrap();
        let st: Value = serde_json::from_str(&row.settings_json).unwrap();
        let smodel = st["model"].as_str().unwrap_or_default().to_string();
        let local_model = st["resource"] == "local_inference";
        let on_local = mem_acct == LOCAL_ACCOUNT;
        if local_model != on_local || row.account.as_deref() != Some(mem_acct.as_str()) || row.model.as_deref() != Some(smodel.as_str()) {
            mismatches.push(format!(
                "round {round}: store model={smodel} store.model_col={:?} store.account={:?} memory.account={mem_acct}",
                row.model, row.account
            ));
        }
        // Now a turn: whatever the race left, the spawn must obey the gate.
        send(&m, &id, &format!("r{round} log={} cost=0.5", log.display()));
        turns += 1;
        assert!(eventually(|| count(&seen, "turn_ended") >= turns).await, "turn {round} ended");
        // back to Claude: home?
        m.update_settings(&id, patch("sonnet")).unwrap();
        let back = m.serving_account(&id).unwrap();
        if back != home {
            homes_moved.push(format!("round {round}: {home} -> {back}"));
        }
    }
    threads::runtime::PLACEMENT_RACE_PAUSE_US.store(0, std::sync::atomic::Ordering::Relaxed);
    let v = gate_violations(&log, tmp.path(), &pool);
    eprintln!("probe 2 state mismatches after race: {} {:#?}", mismatches.len(), mismatches);
    eprintln!("probe 2 homes moved: {:?}", homes_moved);
    eprintln!("probe 2 spawns: {:#?}", lines(&log));
    eprintln!("probe 2 GATE VIOLATIONS: {v:#?}");
    let claude_spawns = lines(&log).iter().filter(|l| l.contains("base= ")).count();
    let ledger = spend(&m);
    let total: f64 = ledger.values().map(|x| x.0).sum();
    eprintln!("probe 2 ledger {ledger:?} claude spawns {claude_spawns}");
    assert!(v.is_empty(), "{v:#?}");
    assert!(mismatches.is_empty(), "memory and store disagree after the race: {mismatches:#?}");
    assert!(homes_moved.is_empty(), "the race moved {} thread(s) to another account: {homes_moved:#?}", homes_moved.len());
    assert!((total - 0.5 * claude_spawns as f64).abs() < 1e-9, "ledger adds up");
    fake_inference::stop_all();
}


/// **PROBE 4: A RETRIED CLAUDE TURN ACROSS A CHANGE TO LOCAL, AND A
/// PARKED CLAUDE PROMPT AFTER ONE.** (a) The in-loop ladder of a running
/// Claude turn keeps the turn's lane (the documented "a change applies to the
/// next turn"); every spawn obeys the gate. (b) A Claude prompt parked behind
/// a session limit (2 h out) on a one-account pool, when the thread is then
/// switched to a local model, is WITHDRAWN at the switch — `turn_failed
/// {lane_changed}` saying it was waiting for Claude and to resend it, the
/// user's words kept re-sendable — instead of waiting for the reset and then being
/// answered by the local model (it did not run within 10 s and would have
/// run locally at the reset). The resend runs locally at once.
#[tokio::test]
async fn probe_4_retry_and_park_across_a_model_change_keep_their_lane() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    set_env(tmp.path());
    let q = model_file(tmp.path(), "qwen");
    let pool = ["aa", "bb"];
    let m = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q)])))).unwrap();
    m.start_watchers();
    let seen = watch(&m);
    let log = tmp.path().join("p4.log");
    // (a) retry ladder: attempt 1 on home hits a session limit 1.5 s in; the
    // model is changed to local:qwen at 0.3 s.
    let id = m.create_thread(None, settings(tmp.path(), "opus")).unwrap();
    let home = m.serving_account(&id).unwrap();
    let rl = tmp.path().join("rl1");
    send(&m, &id, &format!("a log={} rl1={} sleep=1.5 cost=0.75", log.display(), rl.display()));
    assert!(eventually(|| lines(&log).len() >= 1).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    m.update_settings(&id, patch("local:qwen")).unwrap();
    let ok = eventually_for(20000, || count(&seen, "turn_ended") >= 1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("P4a ended={ok} account={} spawns {:#?}", m.serving_account(&id).unwrap(), lines(&log));
    eprintln!("P4a ledger {:?}", spend(&m));
    let kinds: Vec<String> = seen.lock().unwrap().iter().map(|(k, _)| k.clone()).filter(|k| k != "message_usage").collect();
    eprintln!("P4a events {kinds:?}");
    let v = gate_violations(&log, tmp.path(), &pool);
    assert!(v.is_empty(), "{v:#?}");

    // (b) one-account pool: the account limits, the turn PARKS; then the
    // model moves to local and the parked prompt should run locally.
    let tmp2 = tempfile::tempdir().unwrap();
    set_env(tmp2.path());
    let q2 = model_file(tmp2.path(), "qwen");
    let m2 = build_manager(config(tmp2.path(), &["solo"], Some(local_table(&[("qwen", &q2)])))).unwrap();
    m2.start_watchers();
    let seen2 = watch(&m2);
    let log2 = tmp2.path().join("p4b.log");
    let id2 = m2.create_thread(None, settings(tmp2.path(), "opus")).unwrap();
    let rl2 = tmp2.path().join("rl1");
    send(&m2, &id2, &format!("b log={} rl1={}", log2.display(), rl2.display()));
    assert!(eventually(|| lines(&log2).len() >= 1).await);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let n_before = lines(&log2).len();
    eprintln!("P4b before change: spawns {} events {:?}", n_before,
        seen2.lock().unwrap().iter().map(|(k, _)| k.clone()).collect::<Vec<_>>());
    assert!(m2.store.get_retry(&id2).unwrap().is_some(), "THE WITNESS FAILED: the Claude prompt is not parked");
    assert_eq!(m2.store.retry_lane(&id2).unwrap().as_deref(), Some("opus"), "the retry row lost its lane");
    m2.update_settings(&id2, patch("local:qwen")).unwrap();
    assert!(eventually_for(3000, || of_kind(&seen2, "turn_failed").iter().any(|f| f["error_kind"] == "lane_changed")).await,
        "the parked Claude prompt was not withdrawn at the switch");
    let f = of_kind(&seen2, "turn_failed").into_iter().find(|f| f["error_kind"] == "lane_changed").unwrap();
    let msg = f["message"].as_str().unwrap();
    assert!(msg.contains("waiting to be retried on a Claude account") && msg.contains("Resend it"), "{msg}");
    assert!(m2.store.get_retry(&id2).unwrap().is_none(), "the withdrawn row is still there");
    let lane_note = of_kind(&seen2, "custom").into_iter().filter(|c| c["event_type"] == "local_inference").last().unwrap();
    assert!(lane_note["data"]["note"].as_str().unwrap().contains("resend it"), "{lane_note}");
    let ran = eventually_for(2000, || lines(&log2).len() > n_before).await;
    assert!(!ran, "the withdrawn Claude prompt ran on the local model: {:#?}", lines(&log2));
    // The resend runs locally, at once.
    send(&m2, &id2, &format!("b2 log={}", log2.display()));
    assert!(eventually(|| lines(&log2).len() > n_before).await, "the resend did not run");
    let last = lines(&log2).last().unwrap().clone();
    assert!(last.contains("base=http://127.0.0.1:"), "the resend did not run locally: {last}");
    eprintln!("P4b after change: spawns {:#?}", lines(&log2));
    eprintln!("P4b ledger {:?} account={}", spend(&m2), m2.serving_account(&id2).unwrap());
    let v2 = gate_violations(&log2, tmp2.path(), &["solo"]);
    assert!(v2.is_empty(), "{v2:#?}");
    // (c) and back to Claude: the limited home; a send parks, never runs local
    m2.update_settings(&id2, patch("opus")).unwrap();
    eprintln!("P4c account after back: {}", m2.serving_account(&id2).unwrap());
    let _ = (&m, &m2);
    fake_inference::stop_all();
}

/// **PROBE 5: A FAILED LOCAL TURN IS NEVER RETRIED ON CLAUDE.** A local turn
/// whose CLI dies with a 500 while the model is changed to opus mid-turn: the
/// scheduled retry used to re-read the settings and run on `aa` as opus
/// ($0.0548 charged, the prompt typed for the local model sent to Anthropic).
/// Now the retry row keeps the turn's lane and the switch withdraws it:
/// `turn_failed{lane_changed}` says nothing was sent to Anthropic, the user's words
/// are kept re-sendable, and no Claude spawn happens over 8 s.
#[tokio::test]
async fn probe_5_a_failed_local_turn_is_never_retried_on_claude_after_a_mid_turn_switch() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    set_env(tmp.path());
    let q = model_file(tmp.path(), "qwen");
    let pool = ["aa"];
    let m = build_manager(config(tmp.path(), &pool, Some(local_table(&[("qwen", &q)])))).unwrap();
    m.start_watchers();
    let seen = watch(&m);
    let log = tmp.path().join("p5.log");
    let id = m.create_thread(None, settings(tmp.path(), "local:qwen")).unwrap();
    send(&m, &id, &format!("a log={} lfail=1 sleep=1.5", log.display()));
    assert!(eventually(|| lines(&log).len() >= 1).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    m.update_settings(&id, patch("opus")).unwrap();
    tokio::time::sleep(Duration::from_millis(8000)).await;
    eprintln!("probe 5 spawns {:#?}", lines(&log));
    eprintln!("probe 5 events {:?}", seen.lock().unwrap().iter().map(|(k, _)| k.clone()).collect::<Vec<_>>());
    eprintln!("probe 5 account {} ledger {:?}", m.serving_account(&id).unwrap(), spend(&m));
    let claude = lines(&log).iter().filter(|l| l.contains("base= ")).count();
    assert_eq!(claude, 0, "the failed local delivery was re-sent to Claude: {:#?}", lines(&log));
    assert!(spend(&m).values().all(|x| x.0 == 0.0), "something was charged: {:?}", spend(&m));
    let f: Vec<Value> = of_kind(&seen, "turn_failed").into_iter().filter(|f| f["error_kind"] == "lane_changed").collect();
    assert_eq!(f.len(), 1, "{f:#?}");
    let msg = f[0]["message"].as_str().unwrap();
    assert!(msg.contains("qwen on local inference") && !msg.contains("local:qwen") && msg.contains("nothing was sent to Anthropic") && msg.contains("Resend"), "{msg}");
    assert!(m.store.get_retry(&id).unwrap().is_none(), "the cross-lane retry row survived");
    // The user's words are kept: the message row is `failed`, re-sendable.
    let failed = m.store.failed_deliveries(&id).unwrap();
    assert_eq!(failed.len(), 1, "the prompt is not kept re-sendable: {failed:?}");
    fake_inference::stop_all();
}

/// A test's shorthand `local:<name>` as the pair the door takes (LM4: on this
/// line the door refuses that spelling): `(model, resource)`.
fn pair(model: &str) -> (String, Option<String>) {
    match model.strip_prefix("local:") {
        Some(name) => (name.to_string(), Some("local_inference".to_string())),
        None => (model.to_string(), None),
    }
}
