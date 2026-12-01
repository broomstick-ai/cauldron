//! **V1.6 — Config › Accounts, real and global, toggled per cauldron.**
//!
//! The face is pointed at a FAKE threads chassis on an ephemeral loopback
//! port (`tests/it/fake`), never at one of his daemons (3651, 3653, 3753,
//! 9010), with a scratch HOME and a scratch cauldron root. Every account key
//! here is a made-up `example.com` address, so the masking is exercised on
//! the shape real keys have (R12.2 keys the pool by email) and no real
//! address exists anywhere in this file.
//!
//! - **G1** the roster is the daemon's (and never the seed's `global.json`).
//! - **G2** the global default is on and configurable per account; a cauldron
//!   that set its own keeps it (inherit vs explicit is real).
//! - **G3** *in the pool* is the daemon's: one `disable` goes out, and the
//!   row moves only when the daemon publishes `disabled`.
//! - **G4** the login round trip, run by THIS face (#30): `prepare` → the
//!   face runs the real `add-account` (on fakes) → URL → the code to the
//!   script → `settle` → the account appears only when the shape adds it;
//!   Esc at every step stops the script and sends `cancel`; each failure
//!   (wrong account, dies, bad code, no URL, a blocked keychain read, no
//!   code, an older daemon) is said in the modal.
//! - **G5** the code is never printed (frames, the flight recorder) nor sent
//!   to the daemon — and it did reach the login script.
//! - **G6** a face is never pointed at his ports, and the stand-in daemon's
//!   login is refused and adds nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use env::paths::Source;
use env::Environment;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{json, Value};
use tui::cauldron::accounts::{LoginStage, Roster};
use tui::pool::model::{masked_text, shown_name as masked};
use tui::cauldron::app::{App, CTab, Modal};
use tui::cauldron::live::{self, Live};
use tui::cauldron::manage::Act;
use tui::cauldron::menu::{account_id, Bound, SPage, CLAUDE_CODE};
use tui::cauldron::render_to_text;
use tui::cauldron::settings::{Ctx, Prov, Val};
use tui::cauldron::store::seed_dir;
use tui::cauldron::threads;

use crate::fake::{Conn, Fake};

const AT: &str = "2026-10-31T11:00:00Z";
const ALPHA: &str = "alpha@example.com";
const BETA: &str = "beta@example.com";
const GAMMA: &str = "gamma@example.com";
const SENTINEL: &str = "SENTINEL-CODE-123";
/// The longest period on the path from a frame to the screen: the seam's
/// 100 ms debounce plus one 16 ms frame. A "nothing moved" assertion waits
/// past it, five times over.
const OUTLAST: Duration = Duration::from_millis((100 + 16) * 5);

// ── the harness ───────────────────────────────────────────────────────────

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "accounts-live-{tag}-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn env_in(root: &Path, name: &str) -> Environment {
    Environment { root: root.to_path_buf(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") }
        .for_name(name)
        .unwrap()
}

/// The cauldron face on Config › Accounts, Claude Code's band open, its one
/// connection pointed at `port`. Opened over the FIXTURE seed on purpose: its
/// `global.json` carries three made-up accounts, so a roster that still read
/// the seed would show them.
fn face(port: u16) -> App {
    assert!(!live::PROD_PORTS.contains(&port), "a test face is pointed at a fake, never at {port}");
    let home = scratch("home");
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    let mut a = App::open(env_in(&scratch("root"), "prod"), seed_dir(), false).expect("the face opens");
    a.set_ctab(CTab::Accounts);
    a.snav.set_open(SPage::Pool(CLAUDE_CODE.into()), true);
    let live = Live::start_pointed(port, home.to_string_lossy().into_owned()).expect("pointed at the fake");
    a.attach_live(live);
    a
}

/// Every frame drawn while pumping, so G5 can read them all.
fn pump(a: &mut App, frames: &mut Vec<String>, what: &str, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    loop {
        threads::tick(a);
        frames.push(screen(a));
        if done(a) {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "timed out waiting for {what}:\n{}", screen(a));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn idle(a: &mut App, frames: &mut Vec<String>, d: Duration) {
    let t0 = Instant::now();
    while t0.elapsed() < d {
        threads::tick(a);
        frames.push(screen(a));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn screen(a: &mut App) -> String {
    render_to_text(a, 120, 80).unwrap().join("\n")
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn typed(a: &mut App, s: &str) {
    for c in s.chars() {
        a.handle(key(KeyCode::Char(c)));
    }
}

/// The roster is in, with exactly `n` keys.
fn roster_of(n: usize) -> impl Fn(&App) -> bool {
    move |a: &App| matches!(a.roster(), Roster::Known(k) if k.len() == n && a.live.pool().is_some_and(|p| p.loading.is_empty()))
}

/// The screen line of `key`'s row (its name, the address in full), as words.
fn row_words(s: &str, key: &str) -> Vec<String> {
    let m = key.to_string();
    s.lines().find(|l| l.contains(&m)).map(|l| l.split_whitespace().map(str::to_string).collect()).unwrap_or_else(|| panic!("no row for {m}:\n{s}"))
}

fn login_stage(a: &App) -> Option<LoginStage> {
    match &a.modal {
        Some(Modal::Login { stage, .. }) => Some(stage.clone()),
        _ => None,
    }
}

// ── the producer's frames (`services/threads/src/shapes/accounts.rs`) ─────

fn known() -> Value {
    json!({"state": "known", "complete": true, "folded_at": AT})
}

fn epoch() -> Value {
    json!({"init_at": AT, "reinit": 0, "lost": 0, "state": "known"})
}

/// One `accounts` export; `disabled` is the daemon's machine-wide switch.
fn account(key: &str, disabled: bool) -> Value {
    let cells: serde_json::Map<String, Value> =
        ["registered", "share", "disabled", "gauge", "limit", "health", "credential", "pressure"].iter().map(|c| (c.to_string(), known())).collect();
    json!({
        "type": "shape", "shape": "accounts", "key": key, "op": "read", "as_of": AT, "epoch": epoch(),
        "cells": cells,
        "row": {
            "account": key, "registered": true,
            "share": {"share": 0.5},
            "disabled": {"disabled": disabled},
            "gauge": {}, "limit": {"until": null}, "health": {"dead_since": null},
            "credential": {"slot_state": "live", "is_live_login": false},
            "pressure": {"pressure": 1.2, "share": 0.5},
        },
    })
}

fn members(keys: &[&str]) -> Value {
    json!({"type": "shape", "shape": "accounts", "op": "read", "as_of": AT, "epoch": epoch(),
        "members": {"state": "known", "keys": keys, "complete": true}})
}

/// alpha and beta, both in the pool.
fn two() -> Conn {
    Conn::default().push(members(&[ALPHA, BETA])).push(account(ALPHA, false)).push(account(BETA, false))
}

fn seed_names(a: &App) -> Vec<String> {
    let names: Vec<String> = a.dash.threads.accounts.iter().map(|x| x.label.clone()).collect();
    assert!(names.len() >= 2, "sentinel: the fixture seed carries accounts to look for: {names:?}");
    names
}

// ── the pure parts ────────────────────────────────────────────────────────

/// V1-ACCT: ONE masker. What V1.6 drew as `a…@e….com` is now
/// `pool::model::shown_name`'s `a•••@e•••`, and prose from the daemon passes
/// the same masker (`masked_text`).
#[test]
fn an_address_is_drawn_masked_and_a_slot_name_as_it_is() {
    assert_eq!(masked(ALPHA), "a•••@e•••");
    assert_eq!(masked("work-slot"), "work-slot", "a name with no @ is not an address");
    let said = masked_text("refused: the login landed on gamma@example.com, not (beta@example.com).");
    assert!(!said.contains("gamma@example.com") && !said.contains("beta@example.com"), "{said}");
    assert!(said.contains("g•••@e•••") && said.contains("(b•••@e•••)."), "{said}");
    assert_eq!(masked_text("no address here"), "no address here");
}

/// The seam's in-pool paths ARE the pool board's (`pool::action`): one way to
/// say each act.
#[test]
fn the_in_pool_switch_says_what_the_pool_board_says() {
    use tui::pool::action::{Action, Command};
    use tui::seam::commands::methods;
    for (on, dialed) in [(true, methods::ACCOUNT_ENABLE.at(BETA)), (false, methods::ACCOUNT_DISABLE.at(BETA))] {
        let act = if on { Action::Enable(BETA.into()) } else { Action::Disable(BETA.into()) };
        let Command::Ws { method, .. } = act.command() else { panic!("an in-pool act is a daemon request") };
        assert_eq!(dialed.path(), method);
    }
    assert_ne!(methods::ACCOUNT_ENABLE.at(BETA).path(), methods::ACCOUNT_DISABLE.at(BETA).path(), "sentinel: the two paths differ");
}

// ── G1: the roster is the daemon's ────────────────────────────────────────

/// **G1**: the fake serves alpha and beta; Config › Accounts lists exactly
/// those two, by their addresses in full (#35 round 2), and none of the seed's.
#[test]
fn g1_accounts_lists_exactly_the_daemons_two_and_none_of_the_seeds() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![two()]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    let rows: Vec<String> = a.accounts(CLAUDE_CODE).into_iter().map(|x| x.label).collect();
    assert_eq!(rows, vec![ALPHA.to_string(), BETA.to_string()]);
    let s = screen(&mut a);
    assert!(s.contains(ALPHA) && s.contains(BETA), "{s}");
    for n in seed_names(&a) {
        assert!(!s.contains(&n), "the seed's account `{n}` is on Config › Accounts:\n{s}");
    }
    for f in &frames {
        assert!(!f.contains(&masked(ALPHA)) && !f.contains(&masked(BETA)), "an account's name drawn masked:\n{f}");
    }
}

/// **G1's opposition**: the fake serving NO accounts (a complete, empty
/// membership) lists none — and still none of the seed's.
#[test]
fn g1_zero_accounts_served_lists_none_and_no_seed_account() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![Conn::default().push(members(&[]))]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "an empty pool", |a| a.live.pool().is_some_and(|p| p.known));
    assert!(a.accounts(CLAUDE_CODE).is_empty(), "{:?}", a.accounts(CLAUDE_CODE));
    let s = screen(&mut a);
    for n in seed_names(&a) {
        assert!(!s.contains(&n), "the seed's account `{n}` is listed with an empty pool:\n{s}");
    }
}

/// Before the pool is in, the band says why — never an empty table.
#[test]
fn g1_before_the_export_the_band_says_it_is_waiting() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![Conn::default()]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "the link", |a| a.live.is_up());
    let s = screen(&mut a);
    assert!(s.contains("loading the account pool"), "{s}");
}

// ── G2: the default is on, and configurable ───────────────────────────────

/// A face on environment `name` under `root` whose pool is alpha and beta,
/// folded by hand (no socket: G2 is about settings, not the wire).
fn env_face(root: &Path, name: &str) -> App {
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    let mut a = App::open(env_in(root, name), seed_dir(), true).expect("the face opens");
    let mut live = Live::detached(String::new());
    for f in [members(&[ALPHA, BETA]), account(ALPHA, false), account(BETA, false)] {
        live.fold_by_hand(&f);
    }
    live.store.link = tui_render::LinkState::Connected;
    a.attach_live(live);
    a
}

fn allowed(key: &str) -> Bound {
    Bound::new("cauldron.accounts.{pool}.{account}.allowed", Ctx::account(CLAUDE_CODE, &account_id(key)))
}

fn global_default(key: &str) -> Bound {
    Bound::new("pools.{pool}.accounts.{account}.enabled", Ctx::account(CLAUDE_CODE, &account_id(key)))
}

/// The `use in this cauldron` row of `key`'s modal on the environment's
/// Settings tab, as words.
fn use_here_row(a: &mut App, key: &str) -> String {
    a.set_ctab(CTab::Settings);
    a.open_row(SPage::UseAccount(CLAUDE_CODE.into(), account_id(key)));
    let s = screen(a);
    let row = s.lines().find(|l| l.contains("use in this caul")).unwrap_or_else(|| panic!("no `use in this cauldron` row:\n{s}")).split_whitespace().collect::<Vec<_>>().join(" ");
    a.modal = None;
    row
}

/// **G2**: a new environment reads both accounts ON, inherited. The global
/// default turned OFF for beta → a NEW environment reads beta off
/// (inherited) and alpha still on. **Opposition**: an environment that set
/// beta ON itself keeps it after the global flip.
#[test]
fn g2_the_default_is_on_and_off_for_one_account_flows_to_a_new_env_but_not_an_explicit_one() {
    let root = scratch("g2");
    let mut first = env_face(&root, "first");
    for k in [ALPHA, BETA] {
        let r = first.sget(&allowed(k));
        assert_eq!((r.val.clone(), matches!(r.prov, Prov::Inherited(_) | Prov::Default)), (Val::Bool(true), true), "{k} in a new env: {r:?}");
        let row = use_here_row(&mut first, k);
        assert!(row.contains("inherits on") && !row.contains('↺'), "{k}: {row}");
    }
    // The first cauldron says, itself, that beta is used here.
    first.sset(&allowed(BETA), Val::Bool(true)).expect("set here");
    // Turn beta's global default off — the Accounts tab's `on in new cauldrons`.
    first.sset(&global_default(BETA), Val::Bool(false)).expect("set globally");
    assert_eq!(global_default(BETA).def().label, "on in new cauldrons");

    let mut second = env_face(&root, "second");
    let b = second.sget(&allowed(BETA));
    assert_eq!(b.val, Val::Bool(false), "beta in a NEW env after the flip: {b:?}");
    assert!(matches!(b.prov, Prov::Inherited(_)), "inherited, not set: {b:?}");
    assert!(use_here_row(&mut second, BETA).contains("inherits off"));
    let al = second.sget(&allowed(ALPHA));
    assert_eq!(al.val, Val::Bool(true), "alpha is untouched: {al:?}");

    // Opposition: the explicit ON outlives the flip.
    let mut first = env_face(&root, "first");
    let b = first.sget(&allowed(BETA));
    assert_eq!((b.val, b.prov), (Val::Bool(true), Prov::Here), "an explicit on is kept");
    assert!(use_here_row(&mut first, BETA).contains('↺'), "a value set here can be reverted");
}

// ── G3: in the pool is the daemon's ───────────────────────────────────────

fn in_pool_flip(a: &mut App, key: &str) {
    a.start_act(Act::InPool { key: key.into(), on: false });
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })), "it asks first: {:?}", a.modal);
    a.handle(key_enter());
}

fn key_enter() -> Event {
    key(KeyCode::Enter)
}

fn sent(fake: &Fake, leaf: &str) -> Vec<String> {
    fake.log().into_iter().filter(|r| r.leaf() == leaf).map(|r| r.method).collect()
}

/// **G3**: taking beta out of the pool sends exactly ONE
/// `accounts/beta…/disable` (on the fake's own log), and the row reads `out`
/// once the fake publishes `disabled`.
#[test]
fn g3_out_of_the_pool_sends_one_disable_and_the_row_follows_the_daemon() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![two().then("disable", account(BETA, true))]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    assert!(row_words(&screen(&mut a), BETA).iter().any(|w| w == "in"), "beta starts in the pool");
    in_pool_flip(&mut a, BETA);
    pump(&mut a, &mut frames, "beta out", |a| a.in_pool(BETA) == Some(false));
    assert_eq!(sent(&fake, "disable"), vec![format!("accounts/{BETA}/disable")]);
    assert!(sent(&fake, "enable").is_empty());
    assert!(row_words(&screen(&mut a), BETA).iter().any(|w| w == "out"), "{}", screen(&mut a));
    assert!(row_words(&screen(&mut a), ALPHA).iter().any(|w| w == "in"), "alpha is untouched");
    assert_eq!(a.sget(&global_default(BETA)).val, Val::Bool(true), "the local default was not touched by the pool switch");
}

/// **G3's opposition**: with the fake NOT publishing, the row stays `in`
/// past the 100 ms debounce plus one 16 ms frame (×5) — the ack is not the
/// fact.
#[test]
fn g3_without_the_daemons_frame_the_row_stays_in_past_the_100ms_debounce_and_a_16ms_frame() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![two()]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    in_pool_flip(&mut a, BETA);
    rt.block_on(fake.until("the disable", |f| f.log().iter().any(|r| r.leaf() == "disable")));
    idle(&mut a, &mut frames, OUTLAST);
    assert_eq!(a.in_pool(BETA), Some(true));
    assert!(row_words(&screen(&mut a), BETA).iter().any(|w| w == "in"), "{}", screen(&mut a));
}

// ── G4: the login round trip — run by THIS face (#30) ─────────────────────
//
// The fake daemon answers `prepare` the way the threads daemon does, naming
// the REAL `add-account` (a trusted scratch copy, `login_fixture`) pointed at
// the fakes in `tests/fixtures/login/`. So the face runs the real script,
// which runs the fake `claude`: a URL, a code on stdin, a credential in a
// scratch keychain directory. The daemon's verdict (`settle`) is the fake's.

use crate::login_fixture::{alive, any_process_with, LoginFix};

/// The fake for a login: `prepare` names the script (with `extra` variables
/// for the fakes); `settle` answers `settled`; `then` frames after `settle`
/// (the daemon adding gamma) when `publish`.
fn login_conn_with(fix: &LoginFix, account: &str, extra: &[(&str, &str)], settled: Value, publish: bool) -> Conn {
    let mut c = two().respond("prepare", fix.prepare("s-1", account, extra)).respond("settle", settled);
    if publish {
        c = c.then("settle", members(&[ALPHA, BETA, GAMMA])).then("settle", account_row(GAMMA, false));
    }
    c
}

fn account_row(key: &str, disabled: bool) -> Value {
    account(key, disabled)
}

fn signed_in(key: &str) -> Value {
    json!({"account": key, "ok": true, "exit_code": 0, "identity": key, "refused": null, "landed": true, "recheck": null, "reopened": [], "output": format!("{key} is signed in as {key}")})
}

fn login_conn(fix: &LoginFix, publish: bool) -> Conn {
    login_conn_with(fix, GAMMA, &[], signed_in(GAMMA), publish)
}

/// `+ add account` on Claude Code: named, then Enter.
fn add_account(a: &mut App, name: &str) {
    a.modal = Some(Modal::AddAccount { pool: CLAUDE_CODE.into(), name: String::new(), error: None });
    typed(a, name);
    a.handle(key_enter());
}

fn awaiting(a: &App) -> bool {
    matches!(login_stage(a), Some(LoginStage::AwaitCode { .. }))
}

fn done(ok: bool) -> impl Fn(&App) -> bool {
    move |a: &App| matches!(login_stage(a), Some(LoginStage::Done { ok: o, .. }) if o == ok)
}

/// [`pump`] with a longer bound: the real script starts python and bash.
fn pump_long(a: &mut App, frames: &mut Vec<String>, what: &str, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    loop {
        threads::tick(a);
        frames.push(screen(a));
        if done(a) {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "timed out waiting for {what}:\n{}", screen(a));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The frame's words with the box drawing taken out, so a sentence wrapped
/// across the modal's lines reads whole.
fn flat(s: &str) -> String {
    s.chars().map(|c| if "│┃╭╮╰╯━─┏┓┗┛▀▸▾•".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The script `pid` and anything matching `needle` are gone within 5 s (the
/// face's kill is TERM at once, KILL and reaping on a thread of its own).
fn gone_within(pid: u32, needle: &str) -> bool {
    let t0 = Instant::now();
    while alive(pid) || any_process_with(needle) {
        if t0.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn child_pid(a: &App) -> u32 {
    a.login_run.as_ref().expect("the face runs a login").child.pid()
}

/// **G4 + G5 (#30)**: `+ add account` → `prepare` → the face runs the
/// script, whose address is shown in the modal with the script's own lines;
/// the code is written to the script (never to the daemon) → the fake
/// `claude` lands the credential → `settle` with exit 0 → gamma listed only
/// once the shape adds it. The code is in no frame, no flight-recorder line
/// and no request.
#[test]
fn g4_g5_a_login_the_face_runs_lists_the_account_only_from_the_shape_and_never_sends_the_code() {
    let tap = tui::diag::tap();
    let fix = LoginFix::new("g4");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, true)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the script running", |a| matches!(login_stage(a), Some(LoginStage::Running { .. }) | Some(LoginStage::AwaitCode { .. })));
    assert_eq!(fake.log().iter().find(|r| r.leaf() == "prepare").map(|r| r.params["account"].clone()), Some(json!(GAMMA)));
    pump_long(&mut a, &mut frames, "the login's address", awaiting);
    let s = screen(&mut a);
    assert!(s.contains("https://claude.example.test/oauth/authorize?code=true&state=fake"), "the address to sign in at:\n{s}");
    assert!(s.contains("step 3 of 4") && s.contains("the login script says:"), "every step in words, with the script's own lines:\n{s}");
    let running = frames.iter().find(|f| f.contains("step 2 of 4")).expect("the running step was drawn");
    assert!(flat(running).contains("account --login gamma@example.com --no-browser --email gamma@example.com"), "the running step names what runs:\n{running}");
    assert_eq!(a.roster_keys().len(), 2, "an account listed before the daemon listed it");
    typed(&mut a, SENTINEL);
    typed(&mut a, "#state");
    frames.push(screen(&mut a));
    a.handle(key_enter());
    pump_long(&mut a, &mut frames, "gamma listed", roster_of(3));
    pump(&mut a, &mut frames, "the modal done", done(true));
    let s = screen(&mut a);
    assert!(s.contains("signed in as gamma@example.com"), "{s}");
    assert!(a.accounts(CLAUDE_CODE).iter().any(|x| x.key.as_deref() == Some(GAMMA)));
    // The script really ran, on the fakes only, and the credential landed.
    let log = fix.log();
    assert!(log.contains("claude auth login --claudeai --email gamma@example.com"), "{log}");
    assert!(log.contains("threads accounts adopt gamma@example.com"), "{log}");
    assert!(fix.item(GAMMA).is_some_and(|t| t.starts_with("tok|gamma@example.com|")), "{:?}", fix.item(GAMMA));
    // `settle` carried the exit code, and nothing anywhere carried the code.
    let settle = fake.log().into_iter().find(|r| r.leaf() == "settle").expect("settle was sent");
    assert_eq!(settle.method, "accounts/login/s-1/settle");
    assert_eq!(settle.params["exit_code"], json!(0));
    for r in fake.log() {
        assert!(!r.params.to_string().contains(SENTINEL), "the code reached the daemon in {}: {}", r.method, r.params);
    }
    assert!(!log.contains(SENTINEL), "the code is in the fakes' log");
    assert!(frames.iter().any(|f| f.contains("•••••")), "sentinel: the typed code was drawn, as dots");
    for f in &frames {
        assert!(!f.contains(SENTINEL), "the code was drawn:\n{f}");
    }
    assert!(tap.lines().iter().all(|l| !l.contains(SENTINEL)), "the code is in the flight recorder");
    assert!(a.login_run.is_none(), "nothing is left running");
}

/// **G4's opposition (the ack is not the row)**: `settle` answers ok and
/// the fake does NOT add gamma — gamma is never listed.
#[test]
fn g4_a_signed_in_ack_without_the_shape_lists_nothing_past_the_100ms_debounce_and_a_16ms_frame() {
    let fix = LoginFix::new("g4b");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, false)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the login's address", awaiting);
    typed(&mut a, "some#code");
    a.handle(key_enter());
    pump_long(&mut a, &mut frames, "the modal done", done(true));
    idle(&mut a, &mut frames, OUTLAST);
    assert_eq!(a.roster_keys().len(), 2, "{:?}", a.roster_keys());
}

/// **CANCEL AT EVERY STEP (#30).** Esc while the script runs, while it waits
/// for the code, and while it exchanges: the script and everything under it
/// (the fake `claude`, a `sleep` it runs) is gone, `cancel` goes to the
/// daemon for `s-1`, and no `settle`. Esc while `prepare` is out closes the
/// modal and cancels the session its late answer opens; Esc while the
/// daemon verifies closes the modal and cancels nothing.
#[test]
fn g4_esc_at_every_step_stops_the_script_and_cancels_at_the_daemon() {
    let rt = rt();
    // (1) running: the fake `claude` is slow to print the address.
    for (step, extra, at) in [
        ("running", vec![("FAKE_CLAUDE_MODE", "slow"), ("FAKE_CLAUDE_DELAY", "41.7")], "running"),
        ("awaiting", vec![], "awaiting"),
        ("exchanging", vec![("FAKE_CLAUDE_MODE", "hang-after-code")], "exchanging"),
    ] {
        let fix = LoginFix::new(step);
        let fake = rt.block_on(Fake::start(vec![login_conn_with(&fix, BETA, &extra, signed_in(BETA), false)]));
        let mut a = face(fake.port);
        a.login_env = fix.env_with(&extra);
        let mut frames = Vec::new();
        pump(&mut a, &mut frames, "two accounts", roster_of(2));
        a.start_act(Act::LogIn { key: BETA.into() });
        pump_long(&mut a, &mut frames, "the script started", |a| a.login_run.is_some());
        let pid = child_pid(&a);
        match at {
            "running" => {
                pump_long(&mut a, &mut frames, "the slow claude", |_| any_process_with("sleep 41.7"));
                assert!(matches!(login_stage(&a), Some(LoginStage::Running { .. })), "{step}: {:?}", login_stage(&a));
            }
            "awaiting" => pump_long(&mut a, &mut frames, "the address", awaiting),
            _ => {
                pump_long(&mut a, &mut frames, "the address", awaiting);
                typed(&mut a, "c#s");
                a.handle(key_enter());
                assert!(matches!(login_stage(&a), Some(LoginStage::Exchanging { .. })), "{step}");
                idle(&mut a, &mut frames, Duration::from_millis(300));
            }
        }
        a.handle(key(KeyCode::Esc));
        assert!(a.modal.is_none(), "{step}");
        assert!(a.notice.as_deref().is_some_and(|n| n.contains("login cancelled")), "{step}: {:?}", a.notice);
        assert!(gone_within(pid, "sleep 41.7"), "{step}: the login script {pid} (or the fake claude's sleep) outlived the cancel");
        rt.block_on(fake.until("the cancel", |f| f.log().iter().any(|r| r.leaf() == "cancel")));
        assert_eq!(sent(&fake, "cancel"), vec!["accounts/login/s-1/cancel".to_string()], "{step}");
        idle(&mut a, &mut frames, OUTLAST);
        assert!(sent(&fake, "settle").is_empty(), "{step}: nothing was settled");
        assert!(a.login_run.is_none(), "{step}");
    }
    // (2) prepare still out: the modal closes; the late answer is cancelled.
    // (Each face holds the process's one test-port lock: one at a time.)
    let fix = LoginFix::new("starting");
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, false)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    assert!(matches!(login_stage(&a), Some(LoginStage::Starting)));
    a.handle(key(KeyCode::Esc));
    assert!(a.modal.is_none());
    pump(&mut a, &mut frames, "the late session cancelled", |_| !sent(&fake, "cancel").is_empty());
    assert!(a.login_run.is_none(), "no script was started for a login he left");
    // (3) verifying: Esc closes; the daemon's check is not cancelled.
    drop(a);
    let fix = LoginFix::new("verifying");
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, false).hang("settle")]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the address", awaiting);
    typed(&mut a, "c#s");
    a.handle(key_enter());
    pump_long(&mut a, &mut frames, "verifying", |a| matches!(login_stage(a), Some(LoginStage::Verifying { .. })));
    assert!(screen(&mut a).contains("step 4 of 4"), "{}", screen(&mut a));
    a.handle(key(KeyCode::Esc));
    assert!(a.modal.is_none());
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("still checking")), "{:?}", a.notice);
    idle(&mut a, &mut frames, OUTLAST);
    assert!(sent(&fake, "cancel").is_empty(), "a check in flight is not cancelled");
}

/// **WHAT A FAILED LOGIN SAYS (#30)**, each in the modal in words that can
/// be selected and copied: the daemon's identity refusal (the wrong account
/// signed in), a `claude` that dies before or after its address, a bad code,
/// a script that never prints an address (the bound named), and a keychain
/// read that blocks (a dialog nobody answered).
#[test]
fn g4_each_failure_is_said_in_the_modal_and_settled_with_the_daemon() {
    let rt = rt();
    let refused = |why: &str| json!({"account": GAMMA, "ok": false, "exit_code": 0, "identity": null, "refused": why, "landed": true, "recheck": null, "reopened": [], "output": why});
    let nothing = json!({"account": GAMMA, "ok": false, "exit_code": 1, "identity": null, "refused": null, "landed": false, "recheck": null, "reopened": [], "output": "no new credential landed in gamma@example.com's slot; nothing changed"});
    struct Case {
        name: &'static str,
        extra: Vec<(&'static str, &'static str)>,
        code: Option<&'static str>,
        settled: Value,
        url_secs: u64,
        exit: Value,
        says: Vec<&'static str>,
    }
    let wrong = "REFUSED — the login for gamma@example.com did not authenticate as the account it was for: wanted gamma@example.com, got other@example.org. Reverted.";
    let cases = vec![
        Case { name: "wrong identity", extra: vec![("FAKE_CLAUDE_AS", "other@example.org")], code: Some("c#s"), settled: refused(wrong), url_secs: 60, exit: json!(0), says: vec!["not signed in", "wanted gamma@example.com, got", "Reverted"] },
        Case { name: "dies before the address", extra: vec![("FAKE_CLAUDE_MODE", "dies-early")], code: None, settled: nothing.clone(), url_secs: 60, exit: json!(1), says: vec!["stopped before it printed the sign-in address (exit 1)", "claude auth login exited 7", "nothing changed"] },
        Case { name: "dies after the address", extra: vec![("FAKE_CLAUDE_MODE", "dies")], code: None, settled: nothing.clone(), url_secs: 60, exit: json!(1), says: vec!["the login script exited 1", "claude auth login exited 3"] },
        Case { name: "bad code", extra: vec![], code: Some("not-a-code"), settled: nothing.clone(), url_secs: 60, exit: json!(1), says: vec!["the login script exited 1", "status code 400"] },
        Case { name: "no address", extra: vec![("FAKE_CLAUDE_MODE", "nourl")], code: None, settled: nothing.clone(), url_secs: 4, exit: Value::Null, says: vec!["timed out waiting for the login script to print the sign-in address", "Opening browser to sign in"] },
        Case { name: "keychain dialog", extra: vec![("FAKE_SECURITY_BLOCK", "30")], code: None, settled: nothing.clone(), url_secs: 4, exit: Value::Null, says: vec!["timed out waiting for the login script to print the sign-in address", "keychain dialog"] },
    ];
    for c in cases {
        let fix = LoginFix::new("fail");
        let fake = rt.block_on(Fake::start(vec![login_conn_with(&fix, GAMMA, &c.extra, c.settled.clone(), false)]));
        let mut a = face(fake.port);
        a.login_env = fix.env_with(&c.extra);
        a.login_bounds.url = Duration::from_secs(c.url_secs);
        let mut frames = Vec::new();
        pump(&mut a, &mut frames, "two accounts", roster_of(2));
        add_account(&mut a, GAMMA);
        if let Some(code) = c.code {
            pump_long(&mut a, &mut frames, "the address", awaiting);
            typed(&mut a, code);
            a.handle(key_enter());
        }
        pump_long(&mut a, &mut frames, c.name, done(false));
        let s = screen(&mut a);
        let flat = flat(&s);
        for w in &c.says {
            assert!(flat.contains(w), "{}: `{w}` is not said:\n{s}", c.name);
        }
        let settle = fake.log().into_iter().find(|r| r.leaf() == "settle").unwrap_or_else(|| panic!("{}: no settle", c.name));
        assert_eq!(settle.params["exit_code"], c.exit, "{}", c.name);
        assert!(a.login_run.is_none(), "{}", c.name);
        assert_eq!(a.roster_keys().len(), 2, "{}", c.name);
        assert!(!fix.log().lines().any(|l| l.starts_with("security") && !l.contains("find-generic-password")), "{}: only reads: {}", c.name, fix.log());
    }
}

/// **The code is waited for, but not forever**: with no code within the
/// bound the script is stopped and the login cancelled at the daemon,
/// saying so.
#[test]
fn g4_a_code_never_pasted_ends_the_login_saying_what_was_waited_for() {
    let fix = LoginFix::new("nocode");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, false)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    a.login_bounds.code = Duration::from_secs(2);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the address", awaiting);
    let pid = child_pid(&a);
    pump_long(&mut a, &mut frames, "the code timeout", done(false));
    let s = screen(&mut a);
    assert!(s.contains("timed out waiting for the code") && s.contains("2 seconds"), "{s}");
    assert!(gone_within(pid, "no-such-process-marker"), "the script outlived the code timeout");
    pump(&mut a, &mut frames, "the cancel", |_| !sent(&fake, "cancel").is_empty());
    assert!(sent(&fake, "settle").is_empty());
}

/// **An OLDER threads daemon** (one with no `accounts/login/prepare`) is
/// answered at once, in words naming the upgrade and the terminal way, and
/// no script runs. (The old daemon refuses an unknown method with
/// `unknown_method`; the real 0.1.18 one is checked in the report.)
#[test]
fn g4_an_older_daemon_without_prepare_is_said_plainly_and_runs_nothing() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![two().refuse("prepare", "unknown_method", "no handler answers accounts/login/prepare")]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump(&mut a, &mut frames, "the refusal", done(false));
    let flat = flat(&screen(&mut a));
    assert!(flat.contains("this threads daemon is older than this interface") && flat.contains("--replace-running") && flat.contains("claude-accounts login"), "{flat}");
    assert!(a.login_run.is_none());
}

/// **G4's opposition (a refusal)**: the daemon refusing `prepare` is shown in
/// the modal, and adds nothing; nothing runs.
#[test]
fn g4_a_refused_prepare_is_shown_and_adds_nothing() {
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![two().refuse("prepare", "refused", &format!("no slot for {GAMMA}"))]));
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump(&mut a, &mut frames, "the refusal", done(false));
    let s = screen(&mut a);
    assert!(s.contains("did not prepare the login") && s.contains("no slot for") && s.matches(GAMMA).count() >= 2, "{s}");
    idle(&mut a, &mut frames, OUTLAST);
    assert_eq!(a.roster_keys().len(), 2);
    assert!(sent(&fake, "settle").is_empty() && sent(&fake, "cancel").is_empty());
    assert!(a.login_run.is_none());
}

/// **A command the face will not run**: a program that is not `add-account`,
/// or one in a directory others can write, is refused before anything
/// starts, and the daemon's session is cancelled.
#[test]
fn g4_a_named_program_the_face_does_not_trust_is_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let fix = LoginFix::new("untrusted");
    let rt = rt();
    let other = fix.root.join("bin/not-add-account");
    std::fs::copy(&fix.script, &other).unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut p = fix.prepare("s-1", GAMMA, &[]);
    p["command"]["program"] = json!(other.display().to_string());
    let fake = rt.block_on(Fake::start(vec![two().respond("prepare", p)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump(&mut a, &mut frames, "the refusal", done(false));
    assert!(flat(&screen(&mut a)).contains("this interface runs only `add-account`"), "{}", screen(&mut a));
    pump(&mut a, &mut frames, "the cancel", |_| !sent(&fake, "cancel").is_empty());
    drop(a);
    std::fs::set_permissions(fix.root.join("bin"), std::fs::Permissions::from_mode(0o777)).unwrap();
    let fake = rt.block_on(Fake::start(vec![two().respond("prepare", fix.prepare("s-2", GAMMA, &[]))]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump(&mut a, &mut frames, "the refusal", done(false));
    let f = flat(&screen(&mut a));
    assert!(f.contains("is not run") && f.contains("writable by group or others"), "{f}");
    assert!(fix.log().is_empty(), "nothing ran");
}

/// **V1-ACCT2 B1 (V1-ACCT-I B1)**: the account pool a frame draws moves only
/// at a tick. The fake publishes gamma in answer to `settle`; the test waits
/// on THAT EVENT — gamma in the seam's mirror — never on time, and does not
/// tick. Until it does, every read the face makes sees the two-account pool;
/// the tick brings gamma in.
#[test]
fn b1_a_frame_reads_one_pool_while_the_mirror_moves_under_it() {
    let fix = LoginFix::new("b1");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, true)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the login's address", awaiting);
    let rows = a.dash_rows().len();
    typed(&mut a, "some#code");
    a.handle(key_enter());
    // Ticks without draining the connection: only the child moves the modal.
    let t0 = Instant::now();
    while !matches!(login_stage(&a), Some(LoginStage::Verifying { .. })) {
        assert!(t0.elapsed() < Duration::from_secs(30), "the script never finished");
        a.account_tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let t0 = Instant::now();
    while !a.live.mirror_pool().is_some_and(|p| p.board.cards.iter().any(|c| c.label == GAMMA)) {
        assert!(t0.elapsed() < Duration::from_secs(5), "the fake never published gamma");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(a.roster_keys().len(), 2, "the pool moved between two ticks: {:?}", a.roster_keys());
    assert_eq!(a.dash_rows().len(), rows, "the rows moved between two ticks");
    let _ = screen(&mut a);
    assert_eq!(a.dash_rows().len(), rows);
    threads::tick(&mut a);
    assert_eq!(a.roster_keys().len(), 3, "the tick brings gamma in");
    assert_eq!(a.dash_rows().len(), rows + 1, "and its row");
}

// ── G6: the stand-in daemon's login is inert; his ports are refused ───────

/// **G6**: a face is pointed at a stand-in daemon only — the helper refuses
/// each of his ports — and a stand-in that refuses every login step (as
/// `examples/fake_daemon.rs` does for `cauldron-build`) leaves the login
/// refused, nothing listed, nothing run, and no request anywhere but the
/// stand-in.
#[test]
fn g6_a_face_is_never_pointed_at_his_ports_and_the_stand_ins_login_is_refused() {
    for p in live::PROD_PORTS {
        let r = Live::start_pointed(p, scratch("home").to_string_lossy().into_owned());
        assert!(r.as_ref().err().is_some_and(|e| e.contains("refused")), "port {p} was not refused");
    }
    let rt = rt();
    let inert = "this is a stand-in daemon: logging in is inert here, and no account is reached";
    let fake = rt.block_on(Fake::start(vec![two().refuse("prepare", "refused", inert).refuse("settle", "refused", inert).refuse("cancel", "refused", inert)]));
    assert!(!live::PROD_PORTS.contains(&fake.port), "sentinel: the stand-in is not on one of his ports");
    let mut a = face(fake.port);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    a.start_act(Act::LogIn { key: ALPHA.into() });
    pump(&mut a, &mut frames, "the refusal", done(false));
    assert!(screen(&mut a).contains("logging in is inert"), "{}", screen(&mut a));
    assert_eq!(a.roster_keys().len(), 2);
    assert!(a.login_run.is_none());
    assert_eq!(fake.connections(), 1, "one connection, to the stand-in");
}

/// **One login per account, the face's half**: starting a login again in the same face stops
/// the first one's script and names its session to the daemon as the one
/// this replaces (`supersedes`), so the daemon refuses only ANOTHER
/// interface's login, never this face starting over.
#[test]
fn l30i_f1_a_login_started_again_names_the_one_it_replaces() {
    let fix = LoginFix::new("again");
    let rt = rt();
    let fake = rt.block_on(Fake::start(vec![login_conn(&fix, false)]));
    let mut a = face(fake.port);
    a.login_env = fix.env_with(&[]);
    let mut frames = Vec::new();
    pump(&mut a, &mut frames, "two accounts", roster_of(2));
    add_account(&mut a, GAMMA);
    pump_long(&mut a, &mut frames, "the address", awaiting);
    let pid = child_pid(&a);
    add_account(&mut a, GAMMA);
    let prepares: Vec<Value> = fake.log().iter().filter(|r| r.leaf() == "prepare").map(|r| r.params.clone()).collect();
    pump(&mut a, &mut frames, "the second prepare", |_| fake.log().iter().filter(|r| r.leaf() == "prepare").count() == 2);
    let prepares: Vec<Value> = if prepares.len() == 2 { prepares } else { fake.log().iter().filter(|r| r.leaf() == "prepare").map(|r| r.params.clone()).collect() };
    assert!(prepares[0].get("supersedes").is_none(), "{prepares:?}");
    assert_eq!(prepares[1]["supersedes"], json!("s-1"), "{prepares:?}");
    let t0 = Instant::now();
    while alive(pid) {
        assert!(t0.elapsed() < Duration::from_secs(5), "the first script still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// **Every wait inside the hold, the face's half**: with the daemon's 15-minute hold, the code is
/// waited for 11 minutes, so even a code pasted at the last moment finishes
/// its 180-second exchange inside the hold.
#[test]
fn l30i_f3_every_wait_of_the_face_ends_inside_the_daemons_hold() {
    use tui::cauldron::accounts::{code_wait_within, LoginBounds, DEFAULT_HOLD};
    let b = LoginBounds::from_env();
    let wait = code_wait_within(DEFAULT_HOLD, b.exchange).min(b.code);
    assert_eq!(wait, Duration::from_secs(11 * 60));
    assert!(wait + b.exchange < DEFAULT_HOLD, "{wait:?} + {:?} reaches the hold", b.exchange);
    assert!(b.url < wait, "the address wait is inside the code wait");
    // A shorter hold shortens the face's wait with it: one source.
    assert_eq!(code_wait_within(Duration::from_secs(300), Duration::from_secs(180)), Duration::from_secs(60));
}
