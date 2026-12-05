//! **ISSUE #29, ITEM 1 — A NEW THREAD FROM THE THREADS TAB.** The list's
//! first row is `+ new thread`, and `n` anywhere on the list does the same:
//! a box asks for the thread's name and says, BEFORE Enter, which model it
//! will run on — the daemon's default read off the `accounts` mirror this
//! face's one connection already holds, and the environment's registered
//! local models. Enter asks the daemon (`threads/create`, the chat face's own
//! act); the thread opens when the daemon acks it, never before.
//!
//! Every test drives a REAL socket: `fake::Fake` on an ephemeral loopback
//! port with a scratch HOME and a scratch cauldron root.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use env::paths::Source;
use env::Environment;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{json, Value};
use tui::cauldron::app::{App, CTab, Modal};
use tui::cauldron::live::{self, Live};
use tui::cauldron::render_to_text;
use tui::cauldron::store::seed_dir;
use tui::cauldron::threads::{self, LItem, TFocus, NEW_THREAD_ROW};

use crate::fake::{Conn, Fake, Req};

const AT: &str = "2026-11-20T11:00:00Z";
const ALPHA: &str = "alpha@example.com";

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "new-thread-29-{tag}-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A cauldron root whose `prod` environment has `models` registered with
/// its threads daemon (`data/prod/threads/store/local.toml`).
fn root_with(models: &[&str]) -> PathBuf {
    let root = scratch("root");
    // The local models the environment's threads daemon is configured
    // with: `[local.models.<name>]` of its `local.toml`.
    let store = root.join("data").join("prod").join("threads").join("store");
    std::fs::create_dir_all(&store).unwrap();
    let mut text = String::from("[local]\nendpoint = \"http://127.0.0.1:1/v1\"\n");
    for m in models {
        text.push_str(&format!("\n[local.models.{m}]\npath = \"/models/{}.gguf\"\n", shown(m)));
    }
    std::fs::write(store.join("local.toml"), text).unwrap();
    root
}

fn face(port: u16, root: &Path) -> App {
    assert!(!live::PROD_PORTS.contains(&port), "a test face is pointed at a fake");
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    let env = Environment { root: root.to_path_buf(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") };
    let mut a = App::open(env, seed_dir(), false).expect("the face opens");
    a.set_ctab(CTab::Threads);
    let home = scratch("home");
    let live = Live::start_pointed(port, home.to_string_lossy().into_owned()).expect("pointed at the fake");
    a.attach_live(live);
    a
}

fn pump(a: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    loop {
        threads::tick(a);
        if done(a) {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "timed out waiting for {what}:\n{}", screen(a));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn idle(a: &mut App, d: Duration) {
    let t0 = Instant::now();
    while t0.elapsed() < d {
        threads::tick(a);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn screen(a: &mut App) -> String {
    render_to_text(a, 120, 40).unwrap().join("\n")
}

fn key(a: &mut App, code: KeyCode) {
    a.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn typed(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, KeyCode::Char(c));
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
}

fn known() -> Value {
    json!({"state": "known", "complete": true, "folded_at": AT})
}

fn epoch() -> Value {
    json!({"init_at": AT, "reinit": 0, "lost": 0, "state": "known"})
}

/// `threads/recent-updates` with no threads: the list is up and empty.
fn no_recent() -> Value {
    json!({"type": "shape", "shape": "threads/recent-updates", "key": "fleet", "op": "read", "as_of": AT, "epoch": epoch(),
        "cells": {"threads": known()}, "row": {"pool": "fleet", "threads": []}})
}

/// The `accounts` membership: complete, holding `keys`.
fn members(keys: &[&str]) -> Value {
    json!({"type": "shape", "shape": "accounts", "op": "read", "as_of": AT, "epoch": epoch(),
        "members": {"state": "known", "keys": keys, "complete": true}})
}

/// One `accounts` row (`local` is the daemon's local-inference account).
fn account(key: &str) -> Value {
    let cells: serde_json::Map<String, Value> =
        ["registered", "share", "disabled", "gauge", "limit", "health", "credential", "pressure"].iter().map(|c| (c.to_string(), known())).collect();
    json!({
        "type": "shape", "shape": "accounts", "key": key, "op": "read", "as_of": AT, "epoch": epoch(),
        "cells": cells,
        "row": {
            "account": key, "registered": true, "share": {"share": 0.5}, "disabled": {"disabled": false},
            "gauge": {}, "limit": {"until": null}, "health": {"dead_since": null},
            "credential": {"slot_state": "live", "is_live_login": false}, "pressure": {"pressure": 1.0, "share": 0.5},
        },
    })
}

/// A daemon with NO Claude account: only its `local` account.
fn zero_accounts() -> Conn {
    Conn::default().push(no_recent()).push(members(&["local"])).push(account("local"))
}

/// A daemon with one Claude account beside its `local` one.
fn one_account() -> Conn {
    Conn::default().push(no_recent()).push(members(&[ALPHA, "local"])).push(account(ALPHA)).push(account("local"))
}

fn creates(f: &Fake) -> Vec<Req> {
    f.log().into_iter().filter(|r| r.leaf() == "create").collect()
}

fn pool_known(a: &App) -> bool {
    a.live.is_up() && a.live.pool().is_some_and(|p| p.known && p.loading.is_empty())
}

/// The box's model row as drawn.
fn model_line(s: &str) -> String {
    s.lines().find(|l| l.contains("model    ")).unwrap_or_default().to_string()
}

/// The box's "runs on" row as drawn.
fn where_line(s: &str) -> String {
    s.lines().find(|l| l.contains("runs on  ")).unwrap_or_default().to_string()
}

/// A fixture model's own name: its weights file's.
fn shown(key: &str) -> &'static str {
    match key {
        "qwen" => "Qwen3.6-35B-A3B-Q8_0",
        "gptoss" => "gpt-oss-120b-MXFP4",
        _ => "some-model",
    }
}

/// **THE ROW AND THE KEY.** The list's first selectable row is `+ new
/// thread`, drawn above the bands; Enter on it raises the box, and so does
/// `n` from a row further down. Opposition: Esc closes the box and nothing
/// was asked of the daemon.
#[test]
fn the_list_opens_on_a_new_thread_row_and_n_or_enter_raise_the_box() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    let laid = a.threads.list(118);
    assert_eq!(laid.items.first().map(|(_, it)| it.clone()), Some(LItem::New), "the first row is not `+ new thread`");
    let s = screen(&mut a);
    let row = s.lines().position(|l| l.contains(NEW_THREAD_ROW)).unwrap_or_else(|| panic!("no `{NEW_THREAD_ROW}` row:\n{s}"));
    let pinned = s.lines().position(|l| l.contains(" Pinned ")).expect("a Pinned band");
    assert!(row < pinned, "the row is not above the bands:\n{s}");
    // Enter on the row (it is selected when the list opens).
    key(&mut a, KeyCode::Enter);
    assert!(matches!(a.modal, Some(Modal::NewThread { .. })), "Enter on the row raised no box: {:?}", a.modal);
    key(&mut a, KeyCode::Esc);
    assert!(a.modal.is_none(), "Esc kept the box");
    // `n` from a band row.
    key(&mut a, KeyCode::Down);
    assert_ne!(a.threads.list(118).items.get(a.threads.list_item).map(|(_, it)| it.clone()), Some(LItem::New));
    key(&mut a, KeyCode::Char('n'));
    assert!(matches!(a.modal, Some(Modal::NewThread { .. })), "`n` raised no box: {:?}", a.modal);
    key(&mut a, KeyCode::Esc);
    idle(&mut a, Duration::from_millis(100));
    assert!(creates(&fake).is_empty(), "a closed box asked the daemon: {:?}", creates(&fake));
}

/// **ZERO CLAUDE ACCOUNTS, A MODEL REGISTERED FOR LOCAL INFERENCE.** The
/// box says the thread runs on local inference, on Qwen (by its own name),
/// and why, before Enter; Enter sends ONE `threads/create` carrying the
/// daemon's spelling of that choice and the typed name; the thread
/// opens on the daemon's ack with the message box holding the keys, and a
/// message typed there is sent to THAT thread.
#[test]
fn with_zero_accounts_the_box_says_local_qwen_and_the_create_carries_it() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts().respond("send", json!({"accepted": true, "message_id": 1}))]));
    let mut a = face(fake.port, &root_with(&["gptoss", "qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    typed(&mut a, "hash maps");
    let s = screen(&mut a);
    assert!(where_line(&s).contains("local inference on this Mac"), "the box does not say where it runs:\n{s}");
    assert!(model_line(&s).contains("Qwen3.6-35B-A3B-Q8_0"), "the box does not name the model:\n{s}");
    assert!(!s.contains("local:"), "the daemon's spelling is shown:\n{s}");
    assert!(s.contains("no Claude account is logged in") && s.contains("this Mac"), "the box does not say why:\n{s}");
    assert!(s.contains("› hash maps"), "the name is not in the box:\n{s}");
    key(&mut a, KeyCode::Enter);
    assert!(a.modal.is_none(), "the box stayed after Enter: {:?}", a.modal);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let made = creates(&fake);
    assert_eq!(made.len(), 1, "{made:?}");
    let p = &made[0].params;
    assert_eq!((&p["settings"]["resource"], &p["settings"]["model"]), (&json!("local_inference"), &json!("qwen")), "the pair, never `local:` (LM4): {p}");
    assert_eq!(p["name"], "hash maps", "{p}");
    let id = p["thread_id"].as_str().expect("a minted id").to_string();
    assert!(p["settings"]["cwd"].as_str().is_some_and(|c| c.ends_with("data/prod/workspace")), "no root set: the cauldron's own directory — {p}");
    pump(&mut a, "the thread open", |a| a.threads.open.as_deref() == Some(id.as_str()));
    assert_eq!(a.threads.focus(), TFocus::Input, "the message box does not hold the keys");
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("thread started · Qwen3.6-35B-A3B-Q8_0 · local inference on this Mac")), "{:?}", a.notice);
    typed(&mut a, "what is a hash map?");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the send", |f| f.log().iter().any(|r| r.leaf() == "send")));
    let send = fake.log().into_iter().find(|r| r.leaf() == "send").unwrap();
    assert_eq!(send.subject(), Some(id.as_str()), "the message went to another thread");
    assert_eq!(send.params["text"], "what is a hash map?");
}

/// **LM4 R5 (L18i B5): ON THE DEFAULT ROOT, A LOCAL THREAD FROM THE
/// THREADS TAB RUNS.** The default root is `~/.cauldron`, and a cauldron's
/// directory (`<root>/data/<env>/workspace`) is inside it, which a local turn
/// may never read: every Threads-tab thread on local inference was refused,
/// and the box's way out named another directory of the same kind. A thread
/// on local inference started there works in `~/cauldron-local-threads/<env>`
/// instead, the box warns of nothing, and the thread is still the
/// cauldron's (its list key names that directory too).
#[test]
fn lm4_r5_b5_on_the_default_root_a_local_thread_from_the_threads_tab_runs_outside_the_private_root() {
    let home = live::face_home().expect("a face home");
    for h in live::protected_homes() {
        assert!(!home.starts_with(&h), "the test's face home is a protected home: {}", home.display());
    }
    let root = home.join(".cauldron");
    let store = root.join("data").join("prod").join("threads").join("store");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("local.toml"), "[local]\nendpoint = \"http://127.0.0.1:1/v1\"\n\n[local.models.qwen]\npath = \"/models/Qwen3.6-35B-A3B-Q8_0.gguf\"\n").unwrap();
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    let s = screen(&mut a);
    assert!(where_line(&s).contains("local inference on this Mac"), "{s}");
    assert!(!s.contains("will be refused") && !s.contains("may never read"), "the box warns that the thread will be refused:\n{s}");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let p = creates(&fake)[0].params.clone();
    assert_eq!(p["settings"]["resource"], "local_inference", "{p}");
    let cwd = std::path::PathBuf::from(p["settings"]["cwd"].as_str().expect("a cwd"));
    assert_eq!(cwd, home.join("cauldron-local-threads").join("prod"), "{p}");
    assert!(!cwd.starts_with(home.join(".cauldron")), "a local thread's directory is inside ~/.cauldron: {p}");
    assert!(cwd.is_dir(), "the directory was not made");
    assert_eq!(tui::app::local_cwd_refusal(&cwd, &home, ""), None);
    let sc = a.threads.scope.clone().expect("a scope");
    assert_eq!(sc.owner(&cwd.display().to_string()), threads::Owner::This, "the local thread is not the cauldron's");
    let mine = threads::page_key_for(&sc, threads::ListBand::Mine, 0);
    assert!(mine.contains(&cwd.display().to_string()), "the cauldron's list key does not name the local threads' directory: {mine}");
    let none = threads::page_key_for(&sc, threads::ListBand::Unassigned, 0);
    assert!(none.contains(&cwd.display().to_string()), "the Unassigned key does not leave the local threads' directory out: {none}");
    // A thread on Claude Code still works in the cauldron's own directory.
    assert_eq!(a.new_thread_cwd(), root.join("data").join("prod").join("workspace"));
}

/// **WITH A CLAUDE ACCOUNT** the same box says Sonnet, and the create
/// carries `sonnet` — the daemon's default with an account, now said.
#[test]
fn with_a_claude_account_the_box_says_sonnet_and_the_create_carries_it() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Enter);
    let s = screen(&mut a);
    assert!(model_line(&s).contains("sonnet") && where_line(&s).contains("Claude accounts"), "{s}");
    assert!(s.contains("a Claude account is logged in"), "{s}");
    assert!(!model_line(&s).contains("local:"), "{s}");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    assert_eq!(creates(&fake)[0].params["settings"]["model"], "sonnet");
    assert!(creates(&fake)[0].params.get("name").is_none(), "a blank name was sent as a name");
}

/// **TAB CHANGES WHERE IT RUNS, ↑↓ THE MODEL.** With zero accounts the
/// daemon can run a thread only on local inference: Tab offers nothing
/// else, and ↑↓ steps its registered models by their own names. The
/// create carries what was shown.
#[test]
fn with_no_account_only_local_inference_is_offered_and_arrows_step_its_models() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root_with(&["qwen", "gptoss"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    key(&mut a, KeyCode::Tab);
    let s = screen(&mut a);
    assert!(where_line(&s).contains("local inference on this Mac") && !s.contains("Claude accounts"), "{s}");
    key(&mut a, KeyCode::Down);
    let s = screen(&mut a);
    assert!(model_line(&s).contains("gpt-oss-120b-MXFP4") && s.contains("needs no Claude account"), "{s}");
    for c in ["sonnet", "opus", "fable", "local:"] {
        assert!(!s.contains(c), "`{c}` is offered with no account:\n{s}");
    }
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let p = &creates(&fake)[0].params;
    assert_eq!((&p["settings"]["resource"], &p["settings"]["model"]), (&json!("local_inference"), &json!("gptoss")), "the pair, never `local:` (LM4): {p}");
}

/// **WITH AN ACCOUNT, BOTH RESOURCES.** The Claude accounts first, their
/// models on ↑↓; Tab to local inference, and ↑↓ steps its models.
#[test]
fn with_an_account_tab_moves_between_the_accounts_and_local_inference() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    let mut seen = Vec::new();
    for _ in 0..3 {
        key(&mut a, KeyCode::Down);
        seen.push(model_line(&screen(&mut a)));
    }
    for (l, want) in seen.iter().zip(["opus", "fable", "sonnet"]) {
        assert!(l.contains(want), "{want}: {seen:?}");
    }
    key(&mut a, KeyCode::Tab);
    let s = screen(&mut a);
    assert!(where_line(&s).contains("local inference on this Mac") && model_line(&s).contains("Qwen3.6-35B-A3B-Q8_0"), "{s}");
    key(&mut a, KeyCode::Tab);
    assert!(where_line(&screen(&mut a)).contains("Claude accounts"));
}

/// **L17i F2: WITH NO CLAUDE ACCOUNT THE BOX OFFERS WHAT EXISTS, AND SAYS
/// PLAINLY WHEN NOTHING DOES** (LM4 R3, kept through the 0.1.22 merge). A
/// daemon with zero Claude accounts exports no `accounts` row, and the
/// chassis states no empty membership to a `rows` subscription — so the
/// account list never "arrives", and the box used to wait on it for ever.
/// With a model registered for local inference and no Claude account seen,
/// it runs there by default, says so, and the create carries the pair. With
/// nothing registered either, it says plainly that there is nothing to run
/// on, and how to fix that.
#[test]
fn lm4_r3_f2_with_no_claude_account_the_box_offers_local_inference_and_says_plainly_when_nothing_is_usable() {
    let rt = rt();
    // As this daemon is with zero accounts: nothing for `accounts` at all.
    let fake = rt.block_on(Fake::start(vec![Conn::default().push(no_recent())]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the link", |a| a.live.is_up());
    key(&mut a, KeyCode::Char('n'));
    let s = screen(&mut a);
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!flat.contains("has not arrived yet"), "the box still waits for an account list:\n{s}");
    assert!(where_line(&s).contains("local inference on this Mac") && model_line(&s).contains("Qwen3.6-35B-A3B-Q8_0"), "local inference is not offered:\n{s}");
    assert!(flat.contains("no Claude account"), "it does not say why:\n{s}");
    assert!(!flat.contains("local:"), "{s}");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let p = &creates(&fake)[0].params;
    assert_eq!((&p["settings"]["resource"], &p["settings"]["model"]), (&json!("local_inference"), &json!("qwen")), "{p}");
    drop(a);

    // Nothing registered and no account: said plainly, with what to do.
    let fake = rt.block_on(Fake::start(vec![Conn::default().push(no_recent())]));
    let mut a = face(fake.port, &root_with(&[]));
    pump(&mut a, "the link", |a| a.live.is_up());
    key(&mut a, KeyCode::Char('n'));
    let flat: String = screen(&mut a).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("nothing to run on") && flat.contains("inference models"), "{flat}");
    assert!(!flat.contains("has not arrived yet"), "{flat}");
}

/// **A REFUSED CREATE OPENS NOTHING** and says the daemon's words.
#[test]
fn a_refused_create_opens_no_thread_and_says_why() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts().refuse("create", "malformed", "nothing to run on")]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    key(&mut a, KeyCode::Enter);
    // N3i m3: the box comes back, the daemon's whole answer inside it.
    pump(&mut a, "the refusal", |a| matches!(&a.modal, Some(Modal::NewThread { error: Some(_), .. })));
    match &a.modal {
        Some(Modal::NewThread { error: Some(e), .. }) => assert!(e.starts_with("no thread started") && e.contains("nothing to run on"), "{e}"),
        other => panic!("{other:?}"),
    }
    let s = screen(&mut a);
    assert!(s.contains("no thread started: malformed: nothing to run on"), "the refusal is not in the box, whole:\n{s}");
    assert!(a.threads.open.is_none(), "a refused create opened a thread");
    assert!(a.threads.pending_new.is_none());
}

/// **N3i m3: A REFUSED CREATE KEEPS WHAT WAS TYPED.** The box reopens with
/// the name and the model picked, and the refusal in it.
#[test]
fn a_refused_create_reopens_the_box_with_its_name_and_model() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts().refuse("create", "malformed", "no Claude account is logged in; pick a local model instead — local:qwen — or log in a Claude account (in `cauldron`: Settings → Accounts)")]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    typed(&mut a, "rivers");
    key(&mut a, KeyCode::Down);
    let picked = match &a.modal { Some(Modal::NewThread { pick, .. }) => pick.clone(), _ => Default::default() };
    key(&mut a, KeyCode::Enter);
    pump(&mut a, "the refusal", |a| matches!(&a.modal, Some(Modal::NewThread { error: Some(_), .. })));
    match &a.modal {
        Some(Modal::NewThread { name, pick, .. }) => assert_eq!((name.as_str(), pick), ("rivers", &picked)),
        other => panic!("{other:?}"),
    }
    let s = screen(&mut a);
    assert!(s.contains("Accounts)") && s.contains("no thread started"), "the refusal is cut:\n{s}");
    let said = match &a.modal { Some(Modal::NewThread { error: Some(e), .. }) => e.clone(), other => panic!("{other:?}") };
    assert!(!s.contains("local:qwen") && !said.contains("local:") && !said.contains("local model"), "the daemon's spelling is shown: {said}\n{s}");
    assert!(said.contains("local inference running Qwen3.6-35B-A3B-Q8_0"), "{said}");
}

/// **N3i B1: THE PERMISSIONS PAGE IS APPLIED.** This cauldron's values
/// (over the global ones) ride the `threads/create` settings as the
/// daemon's own fields: `permission_mode`, `tools.allowed_tools`,
/// `tools.disallowed_tools`, `add_dirs`, `plugin_roots`, `plugin_dirs`.
/// `repos` is not sent (nothing reads it). With the page at its default
/// (`bypass`, no lists) nothing is added: the daemon's own default.
#[test]
fn the_permissions_page_rides_the_create_as_the_daemons_thread_settings() {
    use tui::cauldron::menu::Bound;
    use tui::cauldron::settings::{Ctx, Val};
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    // Default: nothing added.
    key(&mut a, KeyCode::Char('n'));
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the first create", |f| !creates(f).is_empty()));
    let p = creates(&fake)[0].params["settings"].clone();
    for k in ["permission_mode", "tools", "add_dirs", "plugin_roots", "plugin_dirs", "repos"] {
        assert!(p.get(k).is_none(), "the default page sent `{k}`: {p}");
    }
    // Global values, and this cauldron's mode over them.
    let set = |a: &mut App, k: &'static str, v: Val| a.sset(&Bound::new(k, Ctx::default()), v).unwrap();
    set(&mut a, "permissions.mode", Val::Str("accept_edits".into()));
    set(&mut a, "cauldron.permissions.mode", Val::Str("plan".into()));
    set(&mut a, "permissions.allowed_tools", Val::List(vec!["Read".into(), "Bash(git *)".into()]));
    set(&mut a, "cauldron.permissions.disallowed_tools", Val::List(vec!["WebFetch".into()]));
    set(&mut a, "permissions.add_dirs", Val::List(vec!["/tmp/extra".into()]));
    set(&mut a, "permissions.plugin_roots", Val::List(vec!["/tmp/roots".into()]));
    set(&mut a, "cauldron.permissions.plugin_dirs", Val::List(vec!["/tmp/plug".into()]));
    set(&mut a, "permissions.repos", Val::List(vec!["somerepo".into()]));
    a.threads.pending_new = None;
    a.modal = None;
    key(&mut a, KeyCode::Char('n'));
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the second create", |f| creates(f).len() == 2));
    let p = creates(&fake)[1].params["settings"].clone();
    assert_eq!(p["permission_mode"], "plan", "this cauldron's mode wins: {p}");
    assert_eq!(p["tools"]["allowed_tools"], json!(["Read", "Bash(git *)"]), "{p}");
    assert_eq!(p["tools"]["disallowed_tools"], json!(["WebFetch"]), "{p}");
    assert_eq!(p["add_dirs"], json!(["/tmp/extra"]), "{p}");
    assert_eq!(p["plugin_roots"], json!(["/tmp/roots"]), "{p}");
    assert_eq!(p["plugin_dirs"], json!(["/tmp/plug"]), "{p}");
    assert!(p.get("repos").is_none() && !p.to_string().contains("somerepo"), "repos was sent: {p}");
    // The daemon's own type takes the blob (no field is misspelled).
    let parsed: ::threads::settings::ThreadSettings = serde_json::from_value(p.clone()).expect("the daemon's ThreadSettings takes it");
    assert_eq!(parsed.permission_mode.as_deref(), Some("plan"));
    assert_eq!(parsed.tools.allowed_tools, vec!["Read".to_string(), "Bash(git *)".to_string()]);
    assert_eq!(parsed.add_dirs, vec!["/tmp/extra".to_string()]);
    // And its command line, as the daemon builds it for a turn.
    let args = ::threads::spawn::SpawnConfig::from_settings("00000000-0000-4000-8000-000000000001", &parsed, parsed.plugin_dirs.clone()).build_args(true);
    let joined = args.join(" ");
    assert!(joined.contains("--permission-mode plan") && !joined.contains("--dangerously-skip-permissions"), "{joined}");
    assert!(joined.contains("--allowedTools Read") && joined.contains("--disallowedTools WebFetch") && joined.contains("--add-dir /tmp/extra") && joined.contains("--plugin-dir /tmp/plug"), "{joined}");
}

/// **N3i M2: A PASTED NAME LOSES ITS ESCAPES.** A bracketed paste holding
/// an OSC title, a clear-screen, a newline and a right-to-left override is
/// taken as one line of plain text: the box shows it, and the create sends
/// it, without a control character.
#[test]
fn a_pasted_thread_name_is_sanitised_before_it_is_shown_or_sent() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    key(&mut a, KeyCode::Char('n'));
    a.handle(Event::Paste("EVIL\u{1b}]0;PWN-TITLE\u{7}name\u{1b}[2J\nsecond line\u{202e}RLO\u{9b}31m".into()));
    // A typed control is not taken either.
    key(&mut a, KeyCode::Char('\u{7}'));
    let name = match &a.modal { Some(Modal::NewThread { name, .. }) => name.clone(), _ => panic!("no box") };
    assert_eq!(name, "EVIL]0;PWN-TITLEname[2J second lineRLO31m");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let sent = creates(&fake)[0].params["name"].as_str().unwrap().to_string();
    assert!(sent.chars().all(|c| !c.is_control() && c != '\u{202e}'), "{sent:?}");
    assert_eq!(sent, name);
}


/// **NO DAEMON, NO SEND.** With the link down the box stays up and says
/// why; nothing is queued.
#[test]
fn with_the_daemon_down_the_box_refuses_and_stays() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![zero_accounts()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    fake.stop();
    pump(&mut a, "the link down", |a| !a.live.is_up());
    key(&mut a, KeyCode::Char('n'));
    key(&mut a, KeyCode::Enter);
    match &a.modal {
        Some(Modal::NewThread { error: Some(e), .. }) => assert!(e.starts_with("not started:"), "{e}"),
        other => panic!("the box closed or said nothing: {other:?}"),
    }
    assert!(creates(&fake).is_empty());
}

// ── a cauldron lists its own threads (owner's report, after #29) ──────────

/// `threads/recent-updates`, newest first.
fn recent(ids: &[&str]) -> Value {
    let rows: Vec<Value> = ids.iter().map(|id| json!({"id": id, "at": AT, "unread": 0, "seen_seq": 0})).collect();
    json!({"type": "shape", "shape": "threads/recent-updates", "key": "fleet", "op": "read", "as_of": AT, "epoch": epoch(),
        "cells": {"threads": known()}, "row": {"pool": "fleet", "threads": rows}})
}

/// One `threads` row, idle, named `name`, working in `cwd`.
fn thread_row(id: &str, name: &str, cwd: &str) -> Value {
    thread_row_in(id, name, cwd, "idle")
}

/// One `threads` row in state `state` (`active` is executing).
fn thread_row_in(id: &str, name: &str, cwd: &str, state: &str) -> Value {
    let cells: serde_json::Map<String, Value> = ["header", "settings", "account", "status", "status_transitions", "queued", "last_message_id", "seen_seq", "unread", "newest", "liveness", "app"]
        .iter()
        .map(|c| (c.to_string(), known()))
        .collect();
    json!({"type": "shape", "shape": "threads", "key": id, "op": "read", "as_of": AT, "epoch": epoch(),
        "cells": Value::Object(cells),
        "row": {
            "thread_id": id,
            "header": {"cwd": cwd, "model": "sonnet", "created_at": AT, "updated_at": AT},
            "settings": {"app_id": "tui"},
            "account": null,
            "status": {"state": state, "executing": state == "active", "detail": null},
            "status_transitions": [],
            "queued": 0, "last_message_id": null, "seen_seq": 0, "unread": 0,
            "newest": {"seq": 2, "message_id": null, "kind": "assistant_text", "ts": AT},
            "body": null, "compaction": null,
            "liveness": {"busy": state == "active", "parent_running": false, "running_subagents": []},
            "app": {"summary_updated": {"summary": name, "by": "tui", "ts": AT}},
        }})
}

/// **A CAULDRON LISTS ITS OWN THREADS, AND THE REST ARE NOT LOST.** Two
/// cauldrons, `prod` and `kb`, on one daemon: a thread working under
/// `prod`'s directory is listed in `prod`; `kb`'s is not; one working in no
/// cauldron's directory is in the Unassigned band, closed until opened, and
/// then listed with what the band is. Switched to `kb`, the list is `kb`'s.
#[test]
fn a_cauldron_lists_its_own_threads_and_the_unassigned_apart() {
    let root = root_with(&["qwen"]);
    std::fs::create_dir_all(root.join("data").join("kb")).unwrap();
    let mine = root.join("data").join("prod").join("workspace");
    let theirs = root.join("data").join("kb").join("workspace");
    let rt = rt();
    let conn = || {
        one_account()
            .push(recent(&["t-mine", "t-theirs", "t-old"]))
            .push(thread_row("t-mine", "prod's own thread", &mine.display().to_string()))
            .push(thread_row("t-theirs", "kb's own thread", &theirs.join("sub").display().to_string()))
            .push(thread_row("t-old", "an old thread of no cauldron", "/Users/fixture/.aui/miscellaneous"))
    };
    let fake = rt.block_on(Fake::start(vec![conn(), conn()]));
    let mut a = face(fake.port, &root);
    idle(&mut a, Duration::from_millis(1500));
    let s = screen(&mut a);
    assert!(s.contains("prod's own thread"), "{s}");
    assert!(!s.contains("kb's own thread"), "another cauldron's thread is listed:\n{s}");
    assert!(!s.contains("an old thread of no cauldron"), "the Unassigned band is open before he opens it:\n{s}");
    let band = s.lines().find(|l| l.contains("Unassigned")).unwrap_or_else(|| panic!("no Unassigned band:\n{s}"));
    assert!(band.contains("▸ Unassigned") && band.contains("1 thread"), "{band}");
    key(&mut a, KeyCode::End);
    key(&mut a, KeyCode::Right);
    let s = screen(&mut a);
    assert!(s.contains("an old thread of no cauldron") && s.contains(threads::UNASSIGNED_NOTE), "{s}");
    assert!(!s.contains("kb's own thread"), "{s}");
    // The scope is the daemon's `cwd` cell, so it needs no word from the
    // face's own files: kb's directory is kb's data root's workspace.
    let scope = a.threads.scope.clone().expect("a scope");
    assert_eq!(scope.dir, mine);
    assert!(scope.others.iter().any(|(n, d)| n == "kb" && *d == theirs), "{scope:?}");
}

/// **AN EMPTY CAULDRON SAYS HOW TO START ONE** — only once the daemon's
/// listing has said it is empty (DF2i (C)); a daemon without the listing
/// never lets the list claim it.
#[test]
fn an_empty_cauldron_says_how_to_start_a_thread() {
    let root = root_with(&[]);
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 0, 0, 0)]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "a count of zero", |a| a.threads.listing.mine.total == Some(0));
    let s = screen(&mut a);
    assert!(s.contains("no threads in prod yet · Enter on + new thread, or n, starts one here"), "{s}");
}

/// **A NEW CAULDRON OFFERS THE DAEMON'S LOCAL MODELS TOO.** Every cauldron
/// of a root talks to the one daemon `prod` hosts, so a cauldron with no
/// `local.toml` of its own reads `prod`'s.
#[test]
fn a_new_cauldron_offers_the_local_models_of_the_daemon_prod_hosts() {
    let root = root_with(&["qwen"]);
    std::fs::create_dir_all(root.join("data").join("kb")).unwrap();
    let kb = Environment { root: root.clone(), root_source: Source::CauldronHome, name: "kb".into(), name_source: Source::Default, data_root: root.join("data").join("kb") };
    std::env::remove_var("TUI_LOCAL_MODELS");
    assert_eq!(threads::local_models_for(&kb), vec![threads::LocalModel { key: "qwen".into(), name: "Qwen3.6-35B-A3B-Q8_0".into() }]);
    assert_eq!(threads::daemon_local_file(&kb), Some(root.join("data/prod/threads/store/local.toml")));
}

// ── Settings › Local inference: the daemon's models (DF1 round 3) ─────────

fn local_page(a: &App) -> Vec<String> {
    use tui::cauldron::menu::{Entry, SPage};
    a.page_entries(&SPage::Local)
        .into_iter()
        .map(|e| match e {
            Entry::Fact(l, v) => format!("{l}: {v}"),
            Entry::Para(p) => p,
            Entry::Set(b) => format!("set {}", b.key),
            _ => String::new(),
        })
        .collect()
}

/// **THE LOCAL INFERENCE PAGE SHOWS WHAT THE DAEMON OFFERS.** Its models
/// are the threads daemon's registered models, by their own names, not a
/// list this interface keeps; with none, it says so and how to register
/// one. No model list (a role's model picker included) holds a `local`
/// entry.
#[test]
fn the_local_inference_page_lists_the_daemons_registered_models() {
    std::env::remove_var("TUI_LOCAL_MODELS");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let a = face(fake.port, &root_with(&["qwen", "gptoss"]));
    let page = local_page(&a);
    assert!(page.iter().any(|l| l == "registered model: Qwen3.6-35B-A3B-Q8_0"), "{page:?}");
    assert!(page.iter().any(|l| l == "registered model: gpt-oss-120b-MXFP4"), "{page:?}");
    assert!(!page.iter().any(|l| l == "set local.models"), "the interface's own list is shown: {page:?}");
    for l in &page {
        assert!(!l.contains("local:"), "{page:?}");
    }
    // The section names stay the owner's.
    assert!(page.iter().any(|l| l == "set local.enabled") && page.iter().any(|l| l == "set local.ram_max_gb") && page.iter().any(|l| l == "set local.disk_max_gb"), "{page:?}");

    // One pointed face at a time: each holds the binary's port lock.
    drop(a);
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let none = face(fake.port, &root_with(&[]));
    let page = local_page(&none);
    assert!(page.iter().any(|l| l == "models: none registered with the threads daemon"), "{page:?}");
    assert!(page.iter().any(|l| l.contains("To register one") && l.contains("[local.models.<name>]") && l.contains("threads/store/local.toml")), "{page:?}");
}

/// **NO MODEL LIST HOLDS A `local` ENTRY**: every model picker of the
/// settings, for every role. (Local inference is greyed as a role's source
/// in this release, so its models are not offered there at all.)
#[test]
fn no_settings_model_list_holds_a_local_entry() {
    use tui::cauldron::menu::Bound;
    use tui::cauldron::settings::{Ctx, ROLES};
    std::env::remove_var("TUI_LOCAL_MODELS");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let a = face(fake.port, &root_with(&["qwen"]));
    for r in ROLES {
        for k in ["roles.{role}.model", "roles.{role}.fallback"] {
            let choices = a.choices(&Bound::new(k, Ctx::role(r.id)));
            for c in &choices {
                assert!(!c.trim().eq_ignore_ascii_case("local") && !c.to_ascii_lowercase().starts_with("local:"), "{} {k} offers {c:?}: {choices:?}", r.id);
            }
        }
    }
}

// ── F3: local inference is never an account (DF1i) ───────────────────────

/// **DF1i F3.** A daemon with local threads names its local lane as an
/// account, `local`. The face must not list it among Claude Code's accounts
/// (Settings › Accounts, Status), count it, or offer to log it in.
/// Reproduced: F9 Accounts listed `local  in  inherit …` and its
/// modal's `log in` sent `accounts/login/begin` for `local`.
#[test]
fn the_local_lane_is_never_an_account_and_offers_no_login() {
    use tui::cauldron::menu::{Entry, SPage, CLAUDE_CODE};
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let mut a = face(fake.port, &root_with(&["qwen"]));
    pump(&mut a, "the account list", pool_known);
    let keys: Vec<String> = a.accounts(CLAUDE_CODE).into_iter().map(|v| v.key.unwrap_or(v.id)).collect();
    assert_eq!(keys, vec![ALPHA.to_string()], "Claude Code's accounts");
    assert!(!a.roster_keys().iter().any(|k| k == "local"), "{:?}", a.roster_keys());
    let pool = a.live.pool().expect("a pool");
    assert!(!pool.board.cards.iter().any(|c| c.label == "local"), "a `local` card");
    assert!(!pool.loading.iter().any(|k| k == "local"), "`local` loading");
    // No page offers to log `local` in, and none lists it.
    for page in [SPage::Pool(CLAUDE_CODE.into()), SPage::Use, SPage::Account(CLAUDE_CODE.into(), "local".into())] {
        for e in a.page_entries(&page) {
            if let Entry::Do { act, label, .. } = &e {
                assert!(!(label == "log in" && format!("{act:?}").contains("\"local\"")), "{page:?} offers to log `local` in: {act:?}");
            }
            if let Entry::Row(SPage::Account(_, id)) | Entry::Row(SPage::UseAccount(_, id)) = &e {
                assert_ne!(id, "local", "{page:?} lists `local`");
            }
        }
    }
    // Status › Ledger, as drawn.
    a.set_ctab(CTab::Status);
    let s = screen(&mut a);
    assert!(!s.contains("• local") && !s.contains(" local "), "Status lists `local` as an account:\n{s}");
}


// ── F2: interrupt and options from inside a thread (DF1i) ────────────────

/// **DF1i F2.** Inside a thread whose turn is running, ^C interrupts THAT
/// turn (`threads/{id}/cancel`) and does not quit; a second ^C within a
/// moment quits. ^O opens the thread's options, which offer the interrupt
/// too. Reproduced: Esc Esc did nothing during a running turn, and
/// ^C quit the face while `claude` kept running.
#[test]
fn inside_a_running_thread_ctrl_c_interrupts_and_ctrl_o_opens_its_options() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .push(recent(&["t-run"]))
        .push(thread_row_in("t-run", "a long turn", &mine.display().to_string(), "active"));
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the running thread", |a| a.threads.rows.iter().any(|t| t.id == "t-run" && t.active));
    a.threads.open_thread("t-run");
    threads::settle(&mut a);
    pump(&mut a, "the thread open", |a| a.threads.thread().is_some_and(|t| t.active));
    let s = screen(&mut a);
    assert!(s.contains("^C interrupts") && s.contains("^O options"), "the thread does not say how to interrupt it:\n{s}");
    // ^O: the options, with the interrupt in them.
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)));
    let s = screen(&mut a);
    assert!(matches!(a.modal, Some(Modal::ThreadOptions { .. })), "^O opened no options: {:?}", a.modal);
    assert!(s.contains("interrupt the turn") && s.contains("rename"), "{s}");
    key(&mut a, KeyCode::Esc);
    assert!(a.modal.is_none());
    // ^C: the turn is interrupted, the face stays.
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "^C quit the face with a turn running");
    rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel")));
    let c = fake.log().into_iter().find(|r| r.leaf() == "cancel").unwrap();
    assert_eq!(c.subject(), Some("t-run"), "another thread was interrupted");
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("interrupt")), "{:?}", a.notice);
    // A second ^C quits.
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(a.quit, "a second ^C did not quit");
}

/// **^C NEVER QUITS SILENTLY WITH A TURN RUNNING**, from the list: the
/// first says which turn runs and that it keeps running; the second quits.
/// With nothing running, one ^C quits, as before.
#[test]
fn ctrl_c_from_the_list_says_a_turn_is_running_before_it_quits() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let conn = one_account().push(recent(&["t-run"])).push(thread_row_in("t-run", "a long turn", &mine.display().to_string(), "active"));
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the running thread", |a| a.threads.rows.iter().any(|t| t.id == "t-run" && t.active));
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "^C quit silently with a turn running");
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("a long turn") && n.contains("^C again")), "{:?}", a.notice);
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(a.quit);
    drop(a);
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let mut b = face(fake.port, &root_with(&[]));
    pump(&mut b, "the account list", pool_known);
    b.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(b.quit, "with nothing running one ^C quits");
}

// ── DF2i F1: the daemon lists a cauldron's root threads, a page at a time ─

use tui::cauldron::threads::{page_key_for, ListBand, Scope, NO_LISTING, PAGE};

/// This test root's scope: `prod`, no other cauldron.
fn scope_of(root: &Path) -> Scope {
    Scope { name: "prod".into(), dir: root.join("data").join("prod").join("workspace"), local_dir: None, others: vec![] }
}

/// Tick and draw until `done`: the face holds what its last frame drew.
fn pump_drawn(a: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    loop {
        let _ = render_to_text(a, 120, 40);
        threads::tick(a);
        threads::settle(a);
        if done(a) {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "timed out waiting for {what}:\n{}", screen(a));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// One `threads/cauldron-list` page frame.
fn page_frame(key: &str, total: u64, from: usize, ids: &[String]) -> Value {
    let threads: Vec<Value> = ids.iter().enumerate().map(|(i, id)| json!({"id": id, "at": format!("2026-01-01T00:{:02}:00Z", (i % 60)), "spoken": true})).collect();
    json!({"type": "shape", "shape": "threads/cauldron-list", "key": key, "op": "read", "as_of": AT, "epoch": epoch(),
        "subscribes": [1], "complete": true,
        "cells": {"total": known(), "from": known(), "threads": known()},
        "row": {"total": total, "from": from, "threads": threads}})
}

/// A daemon that serves the listing: `mine` root threads in prod's
/// directory and `none` of no cauldron, every page answered when held, and
/// the first `named` threads' rows (their names) answered when held.
fn listing_daemon(root: &Path, mine: usize, none: usize, named: usize) -> Conn {
    let sc = scope_of(root);
    let mut c = one_account().lists().push(no_recent());
    for (band, n, tag) in [(ListBand::Mine, mine, "m"), (ListBand::Unassigned, none, "u")] {
        let ids: Vec<String> = (0..n).map(|i| format!("{tag}-{i:06}")).collect();
        for page in 0..n.div_ceil(PAGE).max(1) {
            let key = page_key_for(&sc, band, page);
            let from = page * PAGE;
            let slice = &ids[from.min(n)..(from + PAGE).min(n)];
            c = c.on_subscribe("threads/cauldron-list", Some(&key), page_frame(&key, n as u64, from, slice));
        }
        for id in ids.iter().take(named) {
            let cwd = if band == ListBand::Mine { sc.dir.display().to_string() } else { "/Users/fixture/repo".to_string() };
            c = c.on_subscribe("threads", Some(id), thread_row(id, &format!("named {id}"), &cwd));
        }
    }
    c
}

/// **DF2i F1, REPRO AND FIX.** The daemon's pool lists at most 10,000 ids
/// over every row, so a cauldron's quiet threads past the cut were never
/// listed. With `threads/cauldron-list` the list is the daemon's own count
/// and order for this cauldron: the Recent band says all 250, the first page
/// is drawn and named from the rows the face holds, and scrolling holds the
/// pages it reaches — nothing is read that is not drawn.
#[test]
fn a_cauldron_lists_every_root_thread_through_the_daemons_pages() {
    let root = root_with(&["qwen"]);
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 250, 40, 30)]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the first page", |a| a.threads.listing.mine.total == Some(250));
    pump_drawn(&mut a, "names", |a| a.threads.listing.mine.at.get(&0).is_some_and(|t| t.name == "named m-000000"));
    let s = screen(&mut a);
    let recent = s.lines().find(|l| l.contains("▾ Recent")).unwrap_or_else(|| panic!("{s}"));
    assert!(recent.contains("250 threads"), "{recent}\n{s}");
    assert!(s.contains("named m-000000"), "{s}");
    assert!(!s.contains("no threads in prod yet"), "{s}");
    assert!(!s.contains(NO_LISTING), "{s}");
    assert_eq!(a.threads.listing.unassigned.total, Some(40), "Unassigned's count is the daemon's");
    // Scroll to the end of Recent: the page holding position 240 is held.
    for _ in 0..260 {
        key(&mut a, KeyCode::Down);
        let _ = render_to_text(&mut a, 120, 40);
    }
    let last = page_key_for(&scope_of(&root), ListBand::Mine, 2);
    pump_drawn(&mut a, "page 2", |a| a.threads.listing.mine.at.contains_key(&249));
    let log = fake.log();
    assert!(log.iter().any(|r| r.method == "shapes/threads/cauldron-list/subscribe" && r.params["key"] == last), "page 2 was not held");
    // Only the pages drawn were held: never the whole pool.
    assert!(!log.iter().any(|r| r.method == "shapes/threads/subscribe" && r.params.get("key").is_none()), "the pool was read whole");
    let rows_held = log.iter().filter(|r| r.method == "shapes/threads/subscribe" && r.params.get("key").is_some()).count();
    // The pages the scroll reached (3 of Recent, 1 of Unassigned), no more.
    assert!(rows_held <= 3 * PAGE + 40, "{rows_held} thread rows held: more than the pages drawn");
}

/// **DF2i F1, THE FALLBACK, AND (C).** Against a daemon without the listing
/// (0.1.18), the list shows what that daemon can and says the rest cannot
/// be shown; and it never says a cauldron is empty — its threads may simply
/// be older than the daemon's window.
#[test]
fn a_daemon_without_the_listing_says_so_and_never_claims_empty() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account()]));
    let mut a = face(fake.port, &root_with(&[]));
    pump(&mut a, "the account list", pool_known);
    pump(&mut a, "the daemon's shapes", |a| a.live.lists_threads().is_some());
    let s = screen(&mut a);
    assert!(s.contains(NO_LISTING), "{s}");
    assert!(!s.contains("no threads in prod yet"), "an empty cauldron was claimed:\n{s}");
}

/// **(C) WITH THE LISTING: EMPTY ONLY WHEN THE DAEMON SAID SO.** Before the
/// first page answers, the list says it is reading; a count of zero is the
/// one thing that shows the "no threads yet" hint.
#[test]
fn never_says_empty_before_the_listing_answers_a_count_of_zero() {
    let root = root_with(&[]);
    let rt = rt();
    // Pages that never answer.
    let fake = rt.block_on(Fake::start(vec![one_account().lists().push(no_recent())]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the daemon's shapes", |a| a.live.lists_threads() == Some(true));
    idle(&mut a, Duration::from_millis(300));
    let s = screen(&mut a);
    assert!(!s.contains("no threads in prod yet") && s.contains("reading this cauldron's threads"), "{s}");
    drop(a);
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 0, 0, 0)]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "a count of zero", |a| a.threads.listing.mine.total == Some(0));
    let s = screen(&mut a);
    assert!(s.contains("no threads in prod yet"), "{s}");
}

// ── DF3i F1 / F4: never an empty list the daemon did not say ─────────────

/// The Recent band's line, as drawn.
fn recent_line(s: &str) -> String {
    s.lines().find(|l| l.contains("▾ Recent") || l.contains("▸ Recent")).unwrap_or_else(|| panic!("no Recent band:\n{s}")).to_string()
}

/// **DF3i F1, THE INTERFACE'S HALF.** A daemon whose re-init unsaid the
/// pages an interface held (`gone`, then nothing) left every open interface
/// at "Recent 0 threads" until it was restarted. A page the daemon unsays is
/// not a page that says the cauldron is empty: the list keeps what it last
/// showed, count and rows.
#[test]
fn a_page_the_daemon_unsays_keeps_what_the_list_showed() {
    let root = root_with(&[]);
    let rt = rt();
    let key0 = page_key_for(&scope_of(&root), ListBand::Mine, 0);
    let gone = json!({"type": "shape", "shape": "threads/cauldron-list", "key": key0, "op": "live", "as_of": AT,
        "epoch": epoch(), "event": {"kind": "gone"}});
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 250, 40, 30).stream(vec![gone], Duration::from_millis(400))]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the first page", |a| a.threads.listing.mine.total == Some(250));
    pump_drawn(&mut a, "names", |a| a.threads.listing.mine.at.get(&0).is_some_and(|t| t.name == "named m-000000"));
    idle(&mut a, Duration::from_millis(1500));
    let s = screen(&mut a);
    let recent = recent_line(&s);
    assert!(recent.contains("250 threads"), "the list forgot what it showed after `gone`: {recent}\n{s}");
    assert!(s.contains("named m-000000"), "{s}");
}

/// **DF3i F4.** While the daemon is down the list read "Recent 0 threads"
/// under "showing what it last said". Down is not empty: the list keeps what
/// it had, and says the daemon is offline.
#[test]
fn the_list_keeps_what_it_had_while_the_daemon_is_down() {
    let root = root_with(&[]);
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 250, 40, 30)]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the first page", |a| a.threads.listing.mine.total == Some(250));
    pump_drawn(&mut a, "names", |a| a.threads.listing.mine.at.get(&0).is_some_and(|t| t.name == "named m-000000"));
    fake.stop();
    pump(&mut a, "the link down", |a| !a.live.is_up());
    idle(&mut a, Duration::from_millis(500));
    let s = screen(&mut a);
    assert!(recent_line(&s).contains("250 threads"), "down read as empty: {}\n{s}", recent_line(&s));
    assert!(s.contains("named m-000000"), "{s}");
    assert!(s.contains("threads is down") || s.contains("offline"), "the list does not say the daemon is offline:\n{s}");
}

/// **AND BEFORE THE FIRST COUNT, NO COUNT.** "reading this cauldron's
/// threads…" sat above "Recent 0 threads": a count of zero the daemon had
/// not said.
#[test]
fn a_band_whose_count_is_not_known_yet_shows_no_count() {
    let root = root_with(&[]);
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![one_account().lists().push(no_recent())]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the daemon's shapes", |a| a.live.lists_threads() == Some(true));
    idle(&mut a, Duration::from_millis(300));
    let s = screen(&mut a);
    assert!(s.contains("reading this cauldron's threads"), "{s}");
    assert!(!recent_line(&s).contains("0 threads"), "a count the daemon did not say: {}", recent_line(&s));
}

// ── DF2i F4: never freeze, at 15,000 and 100,000 threads ─────────────────

/// **THE BOUND, MEASURED** (DF2i F1/F4): a cauldron of 15,000 (and 100,000)
/// root threads with the same number Unassigned, listed by the daemon. The
/// first usable list is the first page; a frame draws only its rows; a key
/// that moves rebuilds nothing; opening Unassigned lays out its positions
/// once. Bounds: 300 ms to the first usable list, 16 ms a frame, 50 ms a key.
#[test]
#[ignore]
fn the_listed_cauldron_never_freezes_at_15000_or_100000_threads() {
    let rt = rt();
    for n in [15_000usize, 100_000] {
        let root = root_with(&[]);
        // 100 changes a second: page 0 of this cauldron re-exported with its
        // threads in a new order each time (activity moving them).
        let key0 = page_key_for(&scope_of(&root), ListBand::Mine, 0);
        let changes: Vec<Value> = (0..100)
            .map(|r| {
                let mut ids: Vec<String> = (0..PAGE).map(|i| format!("m-{i:06}")).collect();
                ids.rotate_left(r % PAGE);
                page_frame(&key0, n as u64, 0, &ids)
            })
            .collect();
        let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, n, n, 40).stream(changes, Duration::from_millis(10))]));
        let t0 = Instant::now();
        let mut a = face(fake.port, &root);
        let opened = t0.elapsed();
        pump(&mut a, "the daemon's shapes", |a| a.live.lists_threads() == Some(true));
        let up = t0.elapsed();
        // First usable list: from the link being up (the daemon's shapes
        // learned) to the first page drawn with its count.
        let t1 = Instant::now();
        pump(&mut a, "the first page", |a| a.threads.listing.mine.total == Some(n as u64));
        let first = t1.elapsed();
        eprintln!("DF2-F4 n={n} face_opened={opened:?} link_up={up:?}");
        let mut worst_frame = Duration::ZERO;
        let mut worst_key = Duration::ZERO;
        for _ in 0..5 {
            let t = Instant::now();
            let _ = render_to_text(&mut a, 120, 40).unwrap();
            worst_frame = worst_frame.max(t.elapsed());
            threads::tick(&mut a);
        }
        let mut press = |a: &mut App, code: KeyCode| {
            let t = Instant::now();
            key(a, code);
            let _ = render_to_text(a, 120, 40).unwrap();
            worst_key = worst_key.max(t.elapsed());
        };
        for _ in 0..30 {
            press(&mut a, KeyCode::Down);
        }
        press(&mut a, KeyCode::PageDown);
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Right); // open Unassigned: n positions
        for _ in 0..30 {
            press(&mut a, KeyCode::Down);
        }
        // Two seconds of the stream, a frame each tick.
        let t2 = Instant::now();
        let mut frames = 0usize;
        let (mut worst_tick, mut worst_draw) = (Duration::ZERO, Duration::ZERO);
        while t2.elapsed() < Duration::from_secs(2) {
            let t = Instant::now();
            threads::tick(&mut a);
            let tk = t.elapsed();
            let _ = render_to_text(&mut a, 120, 40).unwrap();
            worst_tick = worst_tick.max(tk);
            worst_draw = worst_draw.max(t.elapsed() - tk);
            worst_frame = worst_frame.max(t.elapsed());
            frames += 1;
            std::thread::sleep(Duration::from_millis(16));
        }
        eprintln!("DF2-F4 n={n} streamed_frames={frames} worst_tick={worst_tick:?} worst_draw={worst_draw:?}");
        eprintln!("DF2-F4 n={n} first_usable={first:?} worst_frame={worst_frame:?} worst_key={worst_key:?} (bounds 300 ms / 16 ms / 50 ms, debug={})", cfg!(debug_assertions));
        assert!(first < Duration::from_millis(300), "n={n}: first usable list after {first:?}");
        assert!(worst_frame < Duration::from_millis(16), "n={n}: a frame took {worst_frame:?}");
        assert!(worst_key < Duration::from_millis(50), "n={n}: a key took {worst_key:?}");
        drop(a);
    }
}

/// **THE RENDER THREAD DRAWS THE SCREEN'S ROWS, NOT THE LIST'S** — the
/// structural half, in the suite: at 100,000 listed positions a 38-row
/// window draws 38 lines and two moves rebuild nothing.
#[test]
fn a_frame_draws_only_its_rows_and_a_move_rebuilds_nothing() {
    let root = root_with(&[]);
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![listing_daemon(&root, 100_000, 0, 0)]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the first page", |a| a.threads.listing.mine.total == Some(100_000));
    let _ = render_to_text(&mut a, 120, 40).unwrap();
    let l1 = a.threads.layout();
    assert!(l1.src.len() > 100_000, "{}", l1.src.len());
    assert_eq!(a.threads.list_window(118, 100, 38).len(), 38);
    key(&mut a, KeyCode::Down);
    key(&mut a, KeyCode::Down);
    let _ = render_to_text(&mut a, 120, 40).unwrap();
    assert!(std::rc::Rc::ptr_eq(&l1, &a.threads.layout()), "a move rebuilt the layout");
}

/// `n` audio-interface index headers (500 a project, 30 % closed), handed
/// to the store the way its own loader hands them over.
fn index_projects(n: usize) -> Vec<tui::index::Project> {
    let per = 500;
    let at = |k: usize| chrono::DateTime::parse_from_rfc3339(&format!("2026-06-07T05:{:02}:00Z", k % 60)).ok().map(|t| t.with_timezone(&chrono::Utc));
    (0..n.div_ceil(per))
        .map(|p| tui::index::Project {
            name: format!("proj{p:03}"),
            root: PathBuf::from(format!("/Users/fixture/minds/proj{p:03}")),
            threads: (0..per.min(n - p * per))
                .map(|i| {
                    let k = p * per + i;
                    tui::index::IndexThread {
                        id: format!("idx-{k:06}"),
                        session_id: format!("idx-{k:06}"),
                        legacy_ids: Vec::new(),
                        summary: format!("indexed thread {k} in proj{p:03}"),
                        summary_locked: false,
                        summary_set_at: None,
                        created_at: at(k),
                        last_user_input_at: at(k),
                        last_turn_at: at(k),
                        turn_count: 3,
                        closed: k % 10 < 3,
                        pinned: false,
                        pin_order: 0,
                        queued_count: 0,
                    }
                })
                .collect(),
            index: tui::index::IndexState::Read,
        })
        .collect()
}

/// **DF1i F4 AT THE MEASURED SIZE**, against a daemon without the listing:
/// 15,000 (and 50,000) audio-interface index headers, every one Unassigned.
#[test]
#[ignore]
fn the_list_never_freezes_with_15000_or_50000_indexed_threads() {
    let rt = rt();
    for n in [15_000usize, 50_000] {
        let fake = rt.block_on(Fake::start(vec![one_account()]));
        let mut a = face(fake.port, &root_with(&[]));
        pump(&mut a, "the account list", pool_known);
        a.live.store.adopt_projects(index_projects(n));
        let t = Instant::now();
        a.threads.projected = false;
        threads::settle(&mut a);
        let project = t.elapsed();
        let mut worst_frame = Duration::ZERO;
        let mut worst_key = Duration::ZERO;
        let mut press = |a: &mut App, code: KeyCode| {
            let t = Instant::now();
            key(a, code);
            let _ = render_to_text(a, 120, 40).unwrap();
            worst_key = worst_key.max(t.elapsed());
        };
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Right);
        for _ in 0..30 {
            press(&mut a, KeyCode::Down);
        }
        for _ in 0..10 {
            let t = Instant::now();
            let _ = render_to_text(&mut a, 120, 40).unwrap();
            worst_frame = worst_frame.max(t.elapsed());
        }
        eprintln!("F4-index n={n} project={project:?} worst_frame={worst_frame:?} worst_key={worst_key:?}");
        assert!(worst_frame < Duration::from_millis(16), "n={n}: a frame took {worst_frame:?}");
        assert!(worst_key < Duration::from_millis(50), "n={n}: a key took {worst_key:?}");
        drop(a);
    }
}

// ── DF2i F2: a thread waiting to retry is work in flight ─────────────────

/// **DF2i F2, REPRO.** A turn waiting to retry (status `retrying`, not
/// executing between attempts) is work in flight: inside the thread one ^C
/// stops it (the daemon's cancel) and does not quit, ^O offers the
/// interrupt, and the message box says what the thread is doing. The same
/// for `parked` and `queued`. Reproduced before: one ^C quit the face at
/// once and ^O said "no turn is running" while the daemon kept retrying.
#[test]
fn a_thread_waiting_to_retry_is_stopped_by_ctrl_c_and_its_options_offer_it() {
    for word in ["retrying", "parked", "queued"] {
        let root = root_with(&["qwen"]);
        let mine = root.join("data").join("prod").join("workspace");
        let rt = rt();
        let conn = one_account()
            .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
            .push(recent(&["t-wait"]))
            .push(thread_row_in("t-wait", "a waiting turn", &mine.display().to_string(), word));
        let fake = rt.block_on(Fake::start(vec![conn]));
        let mut a = face(fake.port, &root);
        pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-wait"));
        a.threads.open_thread("t-wait");
        threads::settle(&mut a);
        pump(&mut a, "the thread open", |a| a.threads.thread().is_some() && a.threads.work().is_some());
        let s = screen(&mut a);
        assert!(s.contains("^C stops it") && s.contains(word), "{word}: the box does not say what the thread is doing:\n{s}");
        a.handle(Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)));
        let s = screen(&mut a);
        assert!(s.contains("interrupt the turn") && !s.contains("no turn is running"), "{word}: ^O greys the interrupt:\n{s}");
        key(&mut a, KeyCode::Esc);
        a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert!(!a.quit, "{word}: one ^C quit the face while the daemon kept working");
        rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel")));
        drop(a);
    }
}

/// **DF3i F2: "QUEUED · ^C STOPS IT" IS TRUE.** After ^C interrupted a
/// turn, the message waiting behind it stayed queued; the label said ^C stops
/// it, but ^C (and the options' "interrupt the turn") sent `cancel`, which
/// leaves a queued message waiting, to go with his next one. ^C on a thread
/// whose work is a queued message takes that message out of the queue
/// (`threads/{id}/queue_cancel`, each waiting message), and ^O offers it.
#[test]
fn ctrl_c_on_a_queued_message_takes_it_out_of_the_queue() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let mut row = thread_row_in("t-q", "a queued message", &mine.display().to_string(), "queued");
    row["row"]["queued"] = json!(1);
    row["cells"]["queue"] = known();
    row["row"]["queue"] = json!([{"message_id": 3, "text": "later", "intent": "immediate", "created_at": AT, "state": "waiting"}]);
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .respond("queue_cancel", json!({"changed": true, "promise_id": 10, "visible": true}))
        .push(recent(&["t-q"]))
        .push(row);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-q"));
    a.threads.open_thread("t-q");
    threads::settle(&mut a);
    pump(&mut a, "the thread open", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    let s = screen(&mut a);
    assert!(s.contains("queued") && s.contains("^C stops it"), "{s}");
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)));
    let s = screen(&mut a);
    assert!(s.contains("take the queued message back"), "^O does not offer to stop the queued message:\n{s}");
    key(&mut a, KeyCode::Esc);
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "one ^C quit the face");
    rt.block_on(fake.until("the queue_cancel", |f| f.log().iter().any(|r| r.leaf() == "queue_cancel" && r.params["message_id"] == json!(3))));
    assert!(!fake.log().iter().any(|r| r.leaf() == "cancel"), "a queued message was answered with `cancel`, which leaves it waiting");
    drop(a);
}

/// **DF3i F3: A PARENT WHOSE CHILDREN RUN IS INTERRUPTED FROM INSIDE IT.**
/// The header read "active (+3)", the label offered no ^C, and ^C only
/// warned "^C again quits and leaves it running". The daemon's `cancel` on
/// a thread cancels its whole managed subtree, whatever the parent's own
/// state: ^C sends it for the parent, and the label says what is running.
#[test]
fn ctrl_c_in_a_parent_whose_children_run_interrupts_them() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let mut row = thread_row_in("t-p", "a parent", &mine.display().to_string(), "idle");
    row["cells"]["rolled"] = known();
    row["row"]["rolled"] = json!({"status": "active", "display": "active (+3)", "active_descendants": 3, "children_summary": "3 active"});
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .push(recent(&["t-p"]))
        .push(row);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-p"));
    a.threads.open_thread("t-p");
    threads::settle(&mut a);
    pump(&mut a, "the thread open", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    let s = screen(&mut a);
    assert!(s.contains("3 children running") && s.contains("^C stops them"), "the label does not say the children run:\n{s}");
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "one ^C quit the face");
    rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel" && r.subject() == Some("t-p"))));
    drop(a);
}

/// **DF4i F3-a: PARKED (AND RETRYING, AND QUEUED) CHILDREN ARE WORK TOO.**
/// A parent whose children were parked by a limited account read `idle`,
/// its label offered no ^C, and one ^C quit the interface while all five
/// children stayed queued to run. Children count as work in flight exactly
/// as the thread itself does: the label says what they are doing, and ^C
/// sends `cancel` for the parent, which the daemon applies to the subtree.
#[test]
fn ctrl_c_in_a_parent_whose_children_are_parked_stops_them() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let cwd = mine.display().to_string();
    let mut parent = thread_row_in("t-par", "a parent", &cwd, "idle");
    parent["cells"]["children"] = known();
    parent["row"]["children"] = json!({"outstanding": ["t-k1", "t-k2"], "runs": [
        {"id": "t-k1", "agent": "fixture-agent", "name": "child one", "started_at": AT},
        {"id": "t-k2", "agent": "fixture-agent", "name": "child two", "started_at": AT}]});
    parent["cells"]["rolled"] = known();
    parent["row"]["rolled"] = json!({"status": "idle", "display": "idle", "active_descendants": 0, "children_summary": "2 idle"});
    let mut conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .push(recent(&["t-par"]))
        .push(parent);
    for k in ["t-k1", "t-k2"] {
        let mut row = thread_row_in(k, k, &cwd, "parked");
        row["row"]["parent_id"] = json!("t-par");
        conn = conn.on_subscribe("threads", Some(k), row.clone()).push(row);
    }
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-par"));
    a.threads.open_thread("t-par");
    threads::settle(&mut a);
    pump(&mut a, "the parent's work", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    let s = screen(&mut a);
    assert!(s.contains("2 children parked") && s.contains("^C stops them"), "the label does not say the children are parked:\n{s}");
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "one ^C quit the interface while its children were parked");
    rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel" && r.subject() == Some("t-par"))));
    drop(a);
}

/// **DF5i F3: A CHILD CANCELLED WHILE RETRYING IS SHOWN AS CANCELLED, AND A
/// SECOND ^C QUITS.** The daemon's cancel on the parent stops a retrying
/// child's turn and leaves its message waiting to ride the child's next
/// turn: the child reads `queued`, 1 waiting. The face counted that as work
/// ("1 child queued · ^C stops it"), and every later ^C sent another cancel
/// that changed nothing while the notice said "^C again quits". Now the
/// stopped child is shown as cancelled with its message waiting, it is not
/// work, and a second ^C quits however long after the first.
#[test]
fn a_child_cancelled_while_retrying_shows_as_cancelled_and_a_second_ctrl_c_quits() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let cwd = mine.display().to_string();
    let mut parent = thread_row_in("t-par", "a parent", &cwd, "idle");
    parent["cells"]["children"] = known();
    parent["row"]["children"] = json!({"outstanding": ["t-k1"], "runs": [
        {"id": "t-k1", "agent": "fixture-agent", "name": "child one", "started_at": AT}]});
    parent["cells"]["rolled"] = known();
    parent["row"]["rolled"] = json!({"status": "idle", "display": "idle", "active_descendants": 0, "children_summary": "1 idle"});
    let mut child = thread_row_in("t-k1", "t-k1", &cwd, "retrying");
    child["row"]["parent_id"] = json!("t-par");
    // After the cancel: its turn stopped, its message riding the next turn.
    let mut after = thread_row_in("t-k1", "t-k1", &cwd, "queued");
    after["row"]["parent_id"] = json!("t-par");
    after["row"]["queued"] = json!(1);
    after["cells"]["queue"] = known();
    after["row"]["queue"] = json!([{"message_id": 4, "text": "go on", "intent": "immediate", "created_at": AT, "state": "waiting"}]);
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .then("cancel", after)
        .push(recent(&["t-par"]))
        .push(parent)
        .on_subscribe("threads", Some("t-k1"), child.clone())
        .push(child);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-par"));
    a.threads.open_thread("t-par");
    threads::settle(&mut a);
    pump(&mut a, "the parent's work", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    let s = screen(&mut a);
    assert!(s.contains("1 child retrying") && s.contains("^C stops it"), "{s}");
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "one ^C quit the face");
    rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel" && r.subject() == Some("t-par"))));
    pump(&mut a, "the child queued after the cancel", |a| a.live.store.fact("t-k1").is_some_and(|f| f.state == "queued"));
    threads::settle(&mut a);
    let s = screen(&mut a);
    assert_eq!(a.threads.work(), None, "a cancelled child whose message waits for its next turn is counted as work:\n{s}");
    assert!(s.contains("1 child cancelled") && !s.contains("1 child queued"), "the cancelled child is not shown as cancelled:\n{s}");
    // Past the old 3 s window: a second ^C still quits.
    idle(&mut a, Duration::from_millis(3_500));
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(a.quit, "a second ^C did not quit");
    let cancels = fake.log().iter().filter(|r| r.leaf() == "cancel").count();
    assert_eq!(cancels, 1, "the second ^C sent another cancel instead of quitting");
    drop(a);
}

/// **DF5i F3: A SECOND ^C ALWAYS QUITS**, also while the work goes on (a
/// cancel the daemon did not apply yet) and however long after the first.
#[test]
fn a_second_ctrl_c_quits_while_children_still_run() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let mut row = thread_row_in("t-p", "a parent", &mine.display().to_string(), "idle");
    row["cells"]["rolled"] = known();
    row["row"]["rolled"] = json!({"status": "active", "display": "active (+3)", "active_descendants": 3, "children_summary": "3 active"});
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .push(recent(&["t-p"]))
        .push(row);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-p"));
    a.threads.open_thread("t-p");
    threads::settle(&mut a);
    pump(&mut a, "the thread open", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(!a.quit, "one ^C quit the face");
    idle(&mut a, Duration::from_millis(3_500));
    assert!(a.threads.work().is_some(), "the fixture's children stopped running");
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    assert!(a.quit, "a second ^C, 3.5 s after the first, did not quit");
    drop(a);
}

/// **DF6i N2: A CHILD THAT HAD ALREADY FINISHED IS NOT CALLED CANCELLED.**
/// The parent runs; its one child finished earlier. One ^C stops the parent,
/// and the bar read "1 child cancelled": every child was marked stopped, not
/// only the ones at work.
#[test]
fn a_finished_child_is_not_called_cancelled_by_a_later_ctrl_c() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let cwd = mine.display().to_string();
    // The parent itself is running; its one child finished earlier (idle).
    let mut parent = thread_row_in("t-par", "a parent", &cwd, "active");
    parent["cells"]["children"] = known();
    parent["row"]["children"] = json!({"outstanding": [], "runs": [
        {"id": "t-k0", "agent": "fixture-agent", "name": "done child", "started_at": AT}]});
    parent["cells"]["rolled"] = known();
    parent["row"]["rolled"] = json!({"status": "active", "display": "active", "active_descendants": 0, "children_summary": "1 idle"});
    let mut done = thread_row_in("t-k0", "t-k0", &cwd, "idle");
    done["row"]["parent_id"] = json!("t-par");
    let mut after = thread_row_in("t-par", "a parent", &cwd, "idle");
    after["cells"]["children"] = known();
    after["row"]["children"] = parent["row"]["children"].clone();
    after["cells"]["rolled"] = known();
    after["row"]["rolled"] = json!({"status": "idle", "display": "idle", "active_descendants": 0, "children_summary": "1 idle"});
    let conn = one_account()
        .respond("cancel", json!({"changed": true, "promise_id": 9, "visible": true}))
        .then("cancel", after)
        .push(recent(&["t-par"]))
        .push(parent)
        .on_subscribe("threads", Some("t-k0"), done.clone())
        .push(done);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-par"));
    a.threads.open_thread("t-par");
    threads::settle(&mut a);
    pump(&mut a, "the parent's work", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    pump(&mut a, "the child row", |a| a.live.store.fact("t-k0").is_some());
    let before = screen(&mut a);
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel" && r.subject() == Some("t-par"))));
    pump(&mut a, "the parent idle", |a| a.live.store.fact("t-par").is_some_and(|f| f.state == "idle"));
    threads::settle(&mut a);
    let s = screen(&mut a);
    assert!(!before.contains("cancelled"), "before: {before}");
    assert!(!s.contains("1 child cancelled"), "a child that had finished before the ^C is shown as cancelled:\n{s}");
    drop(a);
}

/// **DF4i F2-a: A TAKE-BACK THAT LOST THE RACE SAYS SO.** When the queued
/// message is dispatched at the instant of ^C, the daemon answers the
/// take-back `changed: false`: the message went to the model. The notice
/// kept saying "taking its queued message back…". It now says what
/// happened.
#[test]
fn a_take_back_that_lost_the_race_says_the_message_was_already_sent() {
    let root = root_with(&["qwen"]);
    let mine = root.join("data").join("prod").join("workspace");
    let rt = rt();
    let mut row = thread_row_in("t-r", "a raced message", &mine.display().to_string(), "queued");
    row["row"]["queued"] = json!(1);
    row["cells"]["queue"] = known();
    row["row"]["queue"] = json!([{"message_id": 3, "text": "later", "intent": "immediate", "created_at": AT, "state": "waiting"}]);
    let conn = one_account()
        .respond("queue_cancel", json!({"changed": false, "promise_id": 10, "visible": true}))
        .push(recent(&["t-r"]))
        .push(row);
    let fake = rt.block_on(Fake::start(vec![conn]));
    let mut a = face(fake.port, &root);
    pump(&mut a, "the thread", |a| a.threads.rows.iter().any(|t| t.id == "t-r"));
    a.threads.open_thread("t-r");
    threads::settle(&mut a);
    pump(&mut a, "the thread open", |a| a.threads.thread().is_some() && a.threads.work().is_some());
    a.handle(Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
    rt.block_on(fake.until("the queue_cancel", |f| f.log().iter().any(|r| r.leaf() == "queue_cancel")));
    pump(&mut a, "the answer", |a| a.notice.as_deref().is_some_and(|n| !n.starts_with("taking")));
    let n = a.notice.clone().unwrap_or_default();
    assert!(n.contains("already sent"), "a take-back the daemon refused (changed: false) is announced as: {n:?}");
    drop(a);
}

/// **DF2i F1/F4 AGAINST A REAL DAEMON** — opt-in, never in the suite: a
/// scratch daemon over a synthetic store, named by `LIST_PROOF=<file>` (one
/// JSON object: `port`, `root` — the cauldron root the daemon's threads are
/// under, as `data/prod/workspace` — and `expect`, a file of the cauldron's
/// root thread ids in the database's order, one a line). While whatever
/// drives the daemon streams changes, it measures the first usable list and
/// the worst frame; then, once the driver has written the database's order
/// to `expect` (one id a line), it walks the list to its end and compares
/// every id with the database's. `MARK` lines on stderr let an outside
/// sampler (bytes, memory) line up with the phases.
#[test]
#[ignore]
fn against_a_scratch_daemon_the_list_is_whole_and_never_freezes() {
    let Some(file) = std::env::var_os("LIST_PROOF") else {
        eprintln!("NOT RUN: LIST_PROOF names no scratch daemon");
        return;
    };
    let p: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let port = p["port"].as_u64().unwrap() as u16;
    let root = PathBuf::from(p["root"].as_str().unwrap());
    assert!(root.starts_with("/private/tmp/cauldron-work/"), "a proof runs only against a scratch root");
    let stream_secs = p["stream_secs"].as_u64().unwrap_or(5);
    let t0 = Instant::now();
    let mut a = face(port, &root);
    while a.live.lists_threads().is_none() {
        threads::tick(&mut a);
        assert!(t0.elapsed() < Duration::from_secs(30), "no link after 30 s:\n{}", screen(&mut a));
        std::thread::sleep(Duration::from_millis(5));
    }
    let up = t0.elapsed();
    assert_eq!(a.live.lists_threads(), Some(true), "this daemon does not serve the listing");
    let t1 = Instant::now();
    let mut first_frame = Duration::ZERO;
    let mut counted = None;
    loop {
        let t = Instant::now();
        threads::tick(&mut a);
        let _ = render_to_text(&mut a, 120, 40).unwrap();
        first_frame = first_frame.max(t.elapsed());
        if counted.is_none() && a.threads.listing.mine.total.is_some() {
            counted = Some(t1.elapsed());
        }
        if a.threads.listing.mine.total.is_some() && a.threads.listing.mine.at.get(&0).is_some_and(|t| t.name != "untitled" && !t.name.is_empty()) {
            break;
        }
        assert!(t1.elapsed() < Duration::from_secs(10), "no first page:\n{}", screen(&mut a));
        std::thread::sleep(Duration::from_millis(1));
    }
    let first = t1.elapsed();
    eprintln!("MARK first_usable up={up:?} counted={counted:?} first={first:?} worst_frame_till_then={first_frame:?} total={:?}", a.threads.listing.mine.total);
    // The stream: a frame every 16 ms while the driver changes the daemon.
    let t2 = Instant::now();
    let (mut frames, mut worst_frame, mut worst_tick, mut worst_draw) = (0usize, Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let mut over = 0usize;
    while t2.elapsed() < Duration::from_secs(stream_secs) {
        let t = Instant::now();
        threads::tick(&mut a);
        let tk = t.elapsed();
        let _ = render_to_text(&mut a, 120, 40).unwrap();
        let f = t.elapsed();
        worst_tick = worst_tick.max(tk);
        worst_draw = worst_draw.max(f - tk);
        worst_frame = worst_frame.max(f);
        if f >= Duration::from_millis(16) {
            over += 1;
        }
        frames += 1;
        if frames % 60 == 0 {
            key(&mut a, if (frames / 60) % 2 == 0 { KeyCode::Down } else { KeyCode::Up });
        }
        std::thread::sleep(Duration::from_millis(16).saturating_sub(t.elapsed()));
    }
    eprintln!("MARK streamed frames={frames} worst_frame={worst_frame:?} worst_tick={worst_tick:?} worst_draw={worst_draw:?} over_16ms={over}");
    // Quiet: let the driver's last changes land, then walk to the end.
    idle(&mut a, Duration::from_millis(1500));
    // The driver writes the database's answer once its changes have stopped.
    let ef = PathBuf::from(p["expect"].as_str().unwrap());
    let te = Instant::now();
    while !ef.exists() {
        threads::tick(&mut a);
        assert!(te.elapsed() < Duration::from_secs(120), "no {}", ef.display());
        std::thread::sleep(Duration::from_millis(20));
    }
    idle(&mut a, Duration::from_millis(1000));
    let expect: Vec<String> = std::fs::read_to_string(&ef).unwrap().lines().map(str::to_string).collect();
    let total = a.threads.listing.mine.total.unwrap() as usize;
    let mut seen: BTreeMap<usize, String> = BTreeMap::new();
    let t3 = Instant::now();
    let mut stuck = 0;
    while seen.len() < total {
        let before = seen.len();
        let _ = render_to_text(&mut a, 120, 40);
        threads::tick(&mut a);
        threads::settle(&mut a);
        for (i, t) in &a.threads.listing.mine.at {
            seen.insert(*i, t.id.clone());
        }
        // Move on only once the last move's rows have landed (or after a
        // while): a walk faster than the pages would pass pages that were
        // released before they answered.
        if seen.len() > before || stuck % 50 == 49 {
            for _ in 0..30 {
                key(&mut a, KeyCode::Down);
            }
        }
        if seen.len() == before {
            stuck += 1;
            std::thread::sleep(Duration::from_millis(5));
        } else {
            stuck = 0;
        }
        if stuck >= 2000 || t3.elapsed() > Duration::from_secs(300) {
            let held: Vec<usize> = a.threads.listing.mine.at.keys().copied().collect();
            panic!("the walk stopped at {} of {total}; held {}..{:?}:\n{}", seen.len(), held.first().copied().unwrap_or(0), held.last(), screen(&mut a));
        }
    }
    let walked: Vec<String> = seen.into_values().collect();
    eprintln!("MARK walked {} of {total} in {:?}", walked.len(), t3.elapsed());
    let want: std::collections::BTreeSet<&String> = expect.iter().collect();
    let got: std::collections::BTreeSet<&String> = walked.iter().collect();
    let missing: Vec<&&String> = want.difference(&got).take(5).collect();
    let extra: Vec<&&String> = got.difference(&want).take(5).collect();
    eprintln!("MARK compare db={} listed={} missing={} extra={} same_order={}", want.len(), got.len(), want.difference(&got).count(), got.difference(&want).count(), walked == expect);
    assert!(missing.is_empty() && extra.is_empty(), "missing {missing:?} extra {extra:?}");
    assert_eq!(walked, expect, "the list's order is not the database's");
    assert!(first < Duration::from_millis(300), "first usable list after {first:?}");
    assert!(worst_frame < Duration::from_millis(16), "a frame took {worst_frame:?}");
}

/// **LM4: THE MODELS COME FROM THE INFERENCE SERVICE'S REGISTRY TOO.** This
/// branch's daemon leases the models `cauldron inference models add|pull`
/// registered (`<data root>/inference/models.json`), with no `local.toml`
/// at all. The box offers them by their weights file's name, keyed by their
/// registered name, and the create carries the pair.
#[test]
fn lm4_the_box_offers_the_models_of_the_inference_registry() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![Conn::default().push(no_recent())]));
    let root = scratch("registry");
    let inf = root.join("data").join("prod").join("inference");
    std::fs::create_dir_all(&inf).unwrap();
    std::fs::write(inf.join("models.json"), json!({"models": [{"name": "qwen", "path": "/models/Qwen3.6-35B-A3B-Q8_0.gguf"}]}).to_string()).unwrap();
    std::env::remove_var("TUI_LOCAL_MODELS");
    let mut a = face(fake.port, &root);
    pump(&mut a, "the link", |a| a.live.is_up());
    key(&mut a, KeyCode::Char('n'));
    let s = screen(&mut a);
    assert!(where_line(&s).contains("local inference on this Mac") && model_line(&s).contains("Qwen3.6-35B-A3B-Q8_0"), "{s}");
    key(&mut a, KeyCode::Enter);
    rt.block_on(fake.until("the create", |f| !creates(f).is_empty()));
    let p = &creates(&fake)[0].params;
    assert_eq!((&p["settings"]["resource"], &p["settings"]["model"]), (&json!("local_inference"), &json!("qwen")), "{p}");
}
