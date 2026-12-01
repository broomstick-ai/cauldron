//! **R12.5b — THE DAEMON'S OWN LOGIN PATH GETS THE CROSSED-LOGIN GUARD, AND
//! EVERY DAEMON DOOR THAT CLEARS A LOGIN FLAG GOES THROUGH THE RE-CHECK.**
//!
//! The login's `add-account` runs directly — never through `claude-accounts
//! login` — so the script's own identity guard never runs on it; before the
//! daemon had its own guard, it cleared the sign-in set, the login bar and `dead_since` on
//! `add-account`'s exit status alone. So did the
//! `accounts/{account}/login_restored` arm, which any WS client may call.
//!
//! #30 (0.1.22): the INTERFACE runs `add-account` now, and the daemon guards
//! it: `accounts/login/prepare` snapshots and names the command,
//! `accounts/login/{id}/settle` judges. Each login case here plays the
//! interface ([`fake_login::run_as_interface`]): prepare over the WS, run the
//! named command, settle over the WS.
//!
//! Every case here goes through the REAL WS server (`chassis::serve`) and the
//! REAL arms, with `tests/fixtures/fake-add-account` as the script. The
//! keychain is a directory of files and the identity server reads the email out
//! of the slot's item (`tests/support/fake_login.rs`): no real keychain, no
//! real `~/.claude.json`, no network, no real slot.
//!
//! Forcings and their red runs: an internal report §5.

#[path = "support/fake_login.rs"]
mod fake_login;
#[path = "support/keychain.rs"]
mod keychain;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use threads::accounts::SlotHealth;
use threads::{build_manager, Config, ThreadManager};

use fake_login::{hits, items_with_prefix, keychain_at, land, service_of, KC};

const DIED: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2099-01-01T00:00:00Z";

struct World {
    tmp: tempfile::TempDir,
    m: ThreadManager,
    addr: SocketAddr,
    /// Per label, the slot item that is the DEAD credential (R12.5c): while the
    /// slot holds exactly these bytes its probe reads `Expired`, otherwise
    /// `Live`. See [`World::dead_credential`].
    dead: Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl World {
    /// `accounts`: `(label, Some(address it is signed in as now))`.
    async fn new(accounts: &[(&str, Option<&str>)]) -> World {
        keychain::install();
        fake_login::install_identity_seam();
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let kc = keychain_at(home);
        std::fs::create_dir_all(home.join("scripts")).unwrap();
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-add-account"),
            home.join("scripts/add-account"),
        )
        .unwrap();
        let mut map = BTreeMap::new();
        for (label, now) in accounts {
            let slot = home.join("accounts").join(label);
            std::fs::create_dir_all(&slot).unwrap();
            if let Some(email) = now {
                land(home, &slot, email, &format!("old-{label}"));
            }
            map.insert(label.to_string(), slot.to_string_lossy().to_string());
        }
        let m = build_manager(Config {
            data_dir: Some(home.to_string_lossy().to_string()),
            accounts: map,
            calibrate: false,
            edge_poll: false,
            probe_interval_secs: 0,
            ..Default::default()
        })
        .unwrap();
        // R12.5c (de-flake g1/g4): the probe reads the slot's ITEM. It used to
        // read `Live` for every slot, so the dead login `stale_flags` writes sat
        // on a slot the probe called healthy — and any placement pass
        // (`notice_expired_limits` -> `recheck_sign_in_needed`, R9.A3: a DEAD
        // login is read at once, then every 30 s) revived it in the background.
        // Under load that pass landed between the login and the assertion.
        let dead: Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
        let (d, kc_dir) = (dead.clone(), home.join(KC));
        m.set_slot_probe_for_test(Arc::new(move |l: &str, dir: Option<&str>| {
            let item = dir.and_then(|dir| std::fs::read(kc_dir.join(service_of(Path::new(dir)))).ok());
            match (d.lock().unwrap().get(l), item) {
                (Some(dead), Some(now)) if *dead == now => SlotHealth::Expired,
                _ => SlotHealth::Live,
            }
        }));
        m.logins.set_keychain_for_test(kc);
        let (addr, h) = threads::chassis::serve(Arc::new(m.clone()), "127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        std::mem::forget(h);
        World { tmp, m, addr, dead }
    }

    fn home(&self) -> &Path {
        self.tmp.path()
    }
    fn slot(&self, label: &str) -> PathBuf {
        self.home().join("accounts").join(label)
    }
    /// The slot's keychain item, as bytes (the fake's file).
    fn item(&self, label: &str) -> Option<Vec<u8>> {
        std::fs::read(self.home().join(KC).join(service_of(&self.slot(label)))).ok()
    }
    fn file(&self, label: &str, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.slot(label).join(name)).ok()
    }
    /// Everything a revert must put back, byte for byte.
    fn picture(&self, label: &str) -> Vec<Option<Vec<u8>>> {
        vec![
            self.item(label),
            self.file(label, ".claude.json"),
            self.file(label, "login-hint"),
            self.file(label, "manifest.toml"),
        ]
    }
    fn words(&self, label: &str) -> Vec<String> {
        self.m.account_unavailable_reasons(label).unwrap_or_default()
    }
    /// A dead login and a live login bar, both written long ago.
    fn stale_flags(&self, label: &str) {
        self.m.store.set_account_health(label, Some((DIED, "OAuth token has expired"))).unwrap();
        self.m
            .store
            .set_account_limit(label, Some((LATER, Some("401"), Some("login"), None)))
            .unwrap();
        let w = self.words(label);
        assert!(
            w.contains(&"login_dead".to_string()) && w.contains(&"auth_failed".to_string()),
            "fixture: {label} is dead and login-barred: {w:?}"
        );
    }
    /// The credential in `label`'s slot NOW is the one that died: its probe
    /// reads `Expired` for as long as the slot holds it (R12.5c). So the
    /// background recheck can never revive the login on this credential, and a
    /// revert that puts it back keeps it dead — as the real slot would.
    fn dead_credential(&self, label: &str) {
        let item = self.item(label).expect("fixture: the slot holds a credential");
        self.dead.lock().unwrap().insert(label.to_string(), item);
    }
    fn offline(&self) {
        std::fs::write(self.home().join(KC).join("OFFLINE"), "").unwrap();
    }

    /// One WS request through the real server; the success payload.
    async fn call(&self, method: &str, params: Value) -> Value {
        let (ws, _) = connect_async(format!("ws://{}/ws", self.addr)).await.unwrap();
        let (mut wr, mut rd) = ws.split();
        wr.send(Message::Text(
            json!({"type":"request","id":"r1","method":method,"params":params}).to_string(),
        ))
        .await
        .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(60), rd.next())
                .await
                .expect("timed out waiting for the response")
                .expect("socket closed")
                .expect("socket error");
            let Message::Text(t) = msg else { continue };
            let f: Value = serde_json::from_str(&t).unwrap();
            if f["type"] == "response" && f["correlate"] == "r1" {
                assert_eq!(f["outcome"]["type"], "success", "{method}: {f}");
                return f["outcome"]["payload"].clone();
            }
        }
    }

    /// One WS request through the real server; the REFUSAL `(code, message)`.
    async fn call_refused(&self, method: &str, params: Value) -> (String, String) {
        let (ws, _) = connect_async(format!("ws://{}/ws", self.addr)).await.unwrap();
        let (mut wr, mut rd) = ws.split();
        wr.send(Message::Text(
            json!({"type":"request","id":"r1","method":method,"params":params}).to_string(),
        ))
        .await
        .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(10), rd.next())
                .await
                .expect("timed out waiting for the refusal: an old interface would hang here")
                .expect("socket closed")
                .expect("socket error");
            let Message::Text(t) = msg else { continue };
            let f: Value = serde_json::from_str(&t).unwrap();
            if f["type"] == "response" && f["correlate"] == "r1" {
                assert_ne!(f["outcome"]["type"], "success", "{method}: {f}");
                let r = &f["outcome"];
                let code = r["code"].as_str().or(r["refusal"]["code"].as_str()).unwrap_or("").to_string();
                return (code, r.to_string());
            }
        }
    }

    /// `prepare` over the WS: the payload (session id, the command to run).
    async fn prepare(&self, account: &str, email: Option<&str>) -> Value {
        let mut p = json!({ "account": account });
        if let Some(e) = email {
            p["email"] = json!(e);
        }
        self.call("accounts/login/prepare", p).await
    }

    /// The login, all three steps, as the interface drives it (#30):
    /// prepare, run the named command with the code, settle.
    async fn daemon_login(&self, account: &str, email: Option<&str>) -> Value {
        let prepared = self.prepare(account, email).await;
        let sid = prepared["session_id"].as_str().expect("a session id").to_string();
        let cmd = prepared["command"].clone();
        let (exit, _said) = tokio::task::spawn_blocking(move || {
            fake_login::run_as_interface(&cmd, Some("the-code#the-state"))
        })
        .await
        .unwrap();
        self.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": exit })).await
    }
}

fn refused(out: &Value) -> String {
    out["refused"].as_str().unwrap_or("").to_string()
}

// ── G1: a CROSSED daemon login is refused and reverted ──────────────────────

/// The consent page for `cross-a` (signed in as a@x.test, flagged dead and
/// login-barred) is answered as b@x.test. The server — not the file — says b@.
///
/// **Forced red** (report §5 F1): `judge` returning `Verified` without the read
/// (today's path: the script's exit 0 is the verdict) ⇒ `ok: true`, b@'s grant
/// stays in a@'s slot, and the stale flags are cleared unread.
#[tokio::test]
async fn g1_a_crossed_daemon_login_is_refused_and_reverted_byte_for_byte() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    w.stale_flags("cross-a");
    w.dead_credential("cross-a");
    let before = w.picture("cross-a");
    let asked = hits(w.home());

    let out = w.daemon_login("cross-a", Some("a@x.test")).await;

    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("wanted a@x.test, got b@x.test"), "{out}");
    assert!(hits(w.home()) > asked, "the SERVER was asked (hits {asked} -> {})", hits(w.home()));
    assert_eq!(w.picture("cross-a"), before, "the slot's item and files are back, byte for byte");
    let retired = items_with_prefix(w.home(), "Claude Code-retired.");
    assert_eq!(retired.len(), 1, "b@'s grant is PARKED, not destroyed: {retired:?}");
    let parked = std::fs::read_to_string(w.home().join(KC).join(&retired[0])).unwrap();
    assert!(parked.starts_with("tok|b@x.test|"), "the parked item is b@'s grant");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "no scratch left");
    assert!(out["recheck"].is_null(), "a refused login re-checks (and clears) nothing: {out}");
    // R12.5c: the background recheck this assertion used to race, run NOW.
    w.m.notice_expired_limits();
    let words = w.words("cross-a");
    assert!(
        words.contains(&"login_dead".to_string()) && words.contains(&"auth_failed".to_string()),
        "the stale flags stay: {words:?}"
    );
}

// ── G2 (opposition to G1): a MATCHING login passes; its last act re-checks ──

/// **Forced red** (report §5 F2): `judge` refusing everything (constant
/// refuse) ⇒ `ok: false` here. F3: the re-check skipped after a passed login ⇒
/// the stale flags survive.
#[tokio::test]
async fn g2_a_matching_daemon_login_passes_and_its_last_act_clears_the_stale_flags() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.stale_flags("a2");
    let old_item = w.item("a2");

    let out = w.daemon_login("a2", Some("a2@x.test")).await;

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["identity"], "a2@x.test", "{out}");
    assert!(out["refused"].is_null(), "{out}");
    assert_ne!(w.item("a2"), old_item, "the new grant is in the slot");
    assert!(items_with_prefix(w.home(), "Claude Code-retired.").is_empty());
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "scratch dropped");
    assert_eq!(out["recheck"]["identity_state"], "verified", "{out}");
    assert_eq!(w.words("a2"), Vec::<String>::new(), "no stale flag survives a verified login");
    assert_eq!(out["reopened"], json!(["a2"]), "{out}");
}

// ── G3: unreadable ⇒ never a pass, never a revert, always marked ──────────

/// An unreadable identity is never taken as a pass (`ok: false`). Since
/// round 4 it is not reverted either: what cannot be read may be a login
/// verified by another path, and unreadable never destroys (property 1).
/// The credential is left exactly as it is, the previous one stays parked
/// (named), and the account is MARKED not to be used (property 2).
#[tokio::test]
async fn g3_an_unreadable_identity_is_refused_left_in_place_and_marked() {
    let w = World::new(&[("a3", Some("a3@x.test"))]).await;
    w.offline();

    let out = w.daemon_login("a3", Some("a3@x.test")).await;

    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("wanted a3@x.test, got <unreadable") && refused(&out).contains("left as it is"), "{out}");
    assert!(w.item("a3").is_some_and(|b| String::from_utf8_lossy(&b).starts_with("tok|a3@x.test|")), "the landed credential is left in place");
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty(), "nothing was retired");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-prelogin").len(), 1, "the previous credential stays parked, named");
    assert!(w.words("a3").contains(&"login_dead".to_string()), "marked: {:?}", w.words("a3"));
}

// ── G4: exit 0 with nothing landed where it is checked ⇒ refused ────────────

#[tokio::test]
async fn g4_a_login_that_lands_nowhere_checked_is_refused_not_passed() {
    let w = World::new(&[("elsewhere-a", Some("ea@x.test"))]).await;
    w.stale_flags("elsewhere-a");
    w.dead_credential("elsewhere-a");
    let before = w.picture("elsewhere-a");

    let out = w.daemon_login("elsewhere-a", Some("ea@x.test")).await;

    assert_eq!(out["exit_code"], 0, "the script claimed success: {out}");
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("landed where it was not checked"), "{out}");
    assert_eq!(w.picture("elsewhere-a"), before);
    // R12.5c: the background recheck this assertion used to race, run NOW.
    w.m.notice_expired_limits();
    assert!(w.words("elsewhere-a").contains(&"login_dead".to_string()), "{:?}", w.words("elsewhere-a"));
}

// ── G5: a crossed credential written before a FAILED exit is still reverted ─

#[tokio::test]
async fn g5_a_crossed_credential_landed_before_a_non_zero_exit_is_still_reverted() {
    let w = World::new(&[("failafter-a", Some("fa@x.test"))]).await;
    let before = w.picture("failafter-a");

    let out = w.daemon_login("failafter-a", Some("fa@x.test")).await;

    assert_eq!(out["exit_code"], 1, "{out}");
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("wanted fa@x.test, got b@x.test"), "{out}");
    assert_eq!(w.picture("failafter-a"), before, "reverted although the script failed");
}

// ── G6 (N ≥ 2): two logins in flight at once, one crossed, one matching ─────

/// Two snapshots are alive together (two parked copies), so the guard must
/// keep them apart: the crossed login on `cross-a` is reverted to a@'s grant
/// and NOT to bb's, and `bb`'s login passes with its own grant.
#[tokio::test]
async fn g6_two_accounts_in_flight_a_crossing_on_one_never_touches_the_other() {
    let w = World::new(&[("cross-a", Some("a@x.test")), ("bb", Some("bb@x.test"))]).await;
    let a_before = w.picture("cross-a");
    let b_old = w.item("bb");

    let a = w.prepare("cross-a", Some("a@x.test")).await;
    let b = w.prepare("bb", Some("bb@x.test")).await;
    assert_eq!(
        items_with_prefix(w.home(), "Claude Code-prelogin").len(),
        2,
        "both previous grants are parked, under two names"
    );
    let run = |p: &Value| {
        let cmd = p["command"].clone();
        fake_login::run_as_interface(&cmd, Some("c#s")).0
    };
    let a_exit = run(&a);
    let a_out = w
        .call(&format!("accounts/login/{}/settle", a["session_id"].as_str().unwrap()), json!({ "exit_code": a_exit }))
        .await;
    assert_eq!(w.item("bb"), b_old, "the crossing on cross-a left bb's slot alone");
    let b_exit = run(&b);
    let b_out = w
        .call(&format!("accounts/login/{}/settle", b["session_id"].as_str().unwrap()), json!({ "exit_code": b_exit }))
        .await;

    assert_eq!(a_out["ok"], false, "{a_out}");
    assert!(refused(&a_out).contains("wanted a@x.test, got b@x.test"), "{a_out}");
    assert_eq!(w.picture("cross-a"), a_before, "cross-a is back to a@'s own grant");
    assert_eq!(b_out["ok"], true, "{b_out}");
    assert_eq!(b_out["identity"], "bb@x.test");
    assert_ne!(w.item("bb"), b_old, "bb holds its new grant");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "both settled");
}

// ── F: the `login_restored` arm clears only through the re-check ────────────

/// The second door (R12.10 inspect (e)): any WS client could report a login
/// and have every flag cleared on its word.
///
/// **Forced red** (report §5 F5): `note_login_restored_checked` skipping the
/// re-check (the bypass) ⇒ the crossed case below clears `login_dead` and the
/// bar unread.
#[tokio::test]
async fn f1_a_reported_login_on_a_verified_slot_clears_the_stale_flags() {
    let w = World::new(&[("aa", Some("aa@x.test"))]).await;
    w.stale_flags("aa");
    let asked = hits(w.home());

    let out = w.call("accounts/aa/login_restored", json!({})).await;

    assert!(hits(w.home()) > asked, "the re-check asked the server");
    assert_eq!(out["recheck"]["identity_state"], "verified", "{out}");
    assert_eq!(out["reopened"], json!(["aa"]), "{out}");
    assert_eq!(w.words("aa"), Vec::<String>::new());
}

#[tokio::test]
async fn f2_a_reported_login_on_a_crossed_slot_clears_nothing() {
    let w = World::new(&[("aa", Some("aa@x.test")), ("zz", Some("zz@x.test"))]).await;
    w.stale_flags("aa");
    w.stale_flags("zz");
    // aa's slot holds b@'s grant; its recorded address is still aa@.
    std::fs::write(w.home().join(KC).join(service_of(&w.slot("aa"))), "tok|b@x.test|x").unwrap();

    let out = w.call("accounts/aa/login_restored", json!({})).await;

    assert_eq!(out["recheck"]["identity_state"], "mismatch", "{out}");
    assert_eq!(out["reopened"], json!([]), "{out}");
    let words = w.words("aa");
    assert!(
        words.contains(&"login_dead".to_string()) && words.contains(&"auth_failed".to_string()),
        "kept: {words:?}"
    );
    // N ≥ 2: the other account's flags are not this report's to clear either.
    assert!(w.words("zz").contains(&"auth_failed".to_string()), "{:?}", w.words("zz"));
}

#[tokio::test]
async fn f3_a_reported_login_that_cannot_be_read_clears_nothing() {
    let w = World::new(&[("aa", Some("aa@x.test"))]).await;
    w.stale_flags("aa");
    w.offline();

    let out = w.call("accounts/aa/login_restored", json!({})).await;

    assert_eq!(out["recheck"]["identity_state"], "unreadable", "{out}");
    assert_eq!(out["reopened"], json!([]), "{out}");
    assert!(w.words("aa").contains(&"login_dead".to_string()), "{:?}", w.words("aa"));
}

// ── #30: the daemon runs no login; an older interface is told so at once ────

/// `accounts/login/begin` and `…/complete` — the daemon-run login an older
/// interface still asks for — are refused at once with `gone`, naming what
/// to do, and nothing is spawned or snapshotted.
///
/// **Forced red**: route `begin` to the old spawn (or drop the arm, which
/// answers `unknown_method` with no remedy) ⇒ the code and the words fail.
#[tokio::test]
async fn r30_an_older_interface_asking_the_daemon_to_run_the_login_is_refused_at_once() {
    let w = World::new(&[("aa", Some("aa@x.test"))]).await;
    let before = w.picture("aa");
    let t0 = std::time::Instant::now();
    let (code, said) = w.call_refused("accounts/login/begin", json!({"account": "aa"})).await;
    assert_eq!(code, "gone", "{said}");
    assert!(said.contains("no longer runs the account login itself") && said.contains("--replace-running"), "{said}");
    assert!(said.contains("claude-accounts login"), "the CLI way is named: {said}");
    let (code, said) = w.call_refused("accounts/login/s-1/complete", json!({"code": "x#y"})).await;
    assert_eq!(code, "gone", "{said}");
    assert!(t0.elapsed() < Duration::from_secs(5), "answered at once, not after a timeout: {:?}", t0.elapsed());
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "nothing was snapshotted");
    assert_eq!(w.picture("aa"), before);
    assert!(w.m.logins.list().await.is_empty());
}

/// `prepare` names what the interface runs — the login script with
/// `--login <account> --no-browser` (and `--email` for an address), the
/// store it signs into — and takes the snapshot BEFORE anything runs.
/// `settle` on the same id a second time is refused, naming why.
#[tokio::test]
async fn r30_prepare_names_the_command_and_snapshots_first_and_settle_settles_once() {
    let w = World::new(&[("aa", Some("aa@x.test"))]).await;
    let p = w.prepare("aa", Some("aa@x.test")).await;
    let home = w.home().to_string_lossy().to_string();
    assert_eq!(p["command"]["program"], w.home().join("scripts/add-account").to_string_lossy().to_string(), "{p}");
    assert_eq!(p["command"]["args"], json!(["--login", "aa", "--no-browser", "--email", "aa@x.test"]), "{p}");
    assert_eq!(p["command"]["env"]["CLAUDE_ACCOUNTS_HOME"], home, "{p}");
    assert_eq!(p["command"]["env"]["THREADS_HOME"], home, "{p}");
    assert!(p["command"]["env"]["CAULDRON_THREADS_BIN"].is_string(), "{p}");
    assert_eq!(p["command"]["cwd"], home, "{p}");
    assert_eq!(p["email"], "aa@x.test");
    assert_eq!(p["next"], "accounts/login/{session_id}/settle");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-prelogin").len(), 1, "the previous grant is parked before the run");
    let sid = p["session_id"].as_str().unwrap().to_string();
    // The interface ran nothing (it died before the child): nothing landed.
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": null })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert_eq!(out["landed"], false, "{out}");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "the parked copy is dropped");
    let again = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert!(again["output"].as_str().unwrap().contains("had already ended") && again["ok"] == false, "{again}");
    let (_, said) = w.call_refused("accounts/login/never-prepared/settle", json!({ "exit_code": 0 })).await;
    assert!(said.contains("no record of preparing it") && said.contains("Nothing was checked"), "{said}");
}

/// An address-named account prepares with its address as the wanted
/// identity, and a different `email` is refused before any snapshot.
#[tokio::test]
async fn r30_an_address_named_account_logs_in_only_as_its_address() {
    let w = World::new(&[]).await;
    let p = w.prepare("New@Example.com", None).await;
    assert_eq!(p["account"], "new@example.com", "{p}");
    assert_eq!(p["email"], "new@example.com", "{p}");
    assert!(p["command"]["args"].as_array().unwrap().iter().any(|a| a == "--email"), "{p}");
    let (_, said) = w.call_refused("accounts/login/prepare", json!({"account": "c@x.test", "email": "d@x.test"})).await;
    assert!(said.contains("logs in as"), "{said}");
}

/// The interface CANCELS mid-login after a crossed credential already
/// landed (it killed its child during the exchange): the cancel judges and
/// reverts, as a settle would. A cancel of an unknown id says `false`.
#[tokio::test]
async fn r30_a_cancel_after_a_crossed_credential_landed_reverts_it() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    let before = w.picture("cross-a");
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("cross-a"), "b@x.test", "crossed-mid-exchange");
    assert_ne!(w.picture("cross-a"), before);
    let out = w.call(&format!("accounts/login/{sid}/cancel"), json!({})).await;
    assert_eq!(out["cancelled"], true, "{out}");
    assert_eq!(w.picture("cross-a"), before, "the cancel reverted the crossed grant");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-retired.").len(), 1, "b@'s grant parked");
    // A second cancel finds the login ended: nothing new landed since.
    let out = w.call(&format!("accounts/login/{sid}/cancel"), json!({})).await;
    assert!(out["output"].as_str().unwrap_or("").contains("had already ended"), "{out}");
    let out = w.call("accounts/login/no-such-session/cancel", json!({})).await;
    assert_eq!(out["cancelled"], false, "{out}");
}

/// An interface that died (or a person who walked away) leaves no hold:
/// past its TTL the login is settled as abandoned — a crossed grant that
/// landed meanwhile is reverted — and a late settle says it expired.
#[tokio::test]
async fn r30_a_login_nobody_settles_expires_and_is_judged() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(300));
    w.m.logins.set_grace_for_test(Duration::from_millis(300));
    let before = w.picture("cross-a");
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("cross-a"), "b@x.test", "landed-after-the-interface-died");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(w.m.logins.held().await.is_empty(), "the hold ended");
    assert_eq!(w.picture("cross-a"), before, "its end judged and reverted");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty());
    // A settle after that is still answered, checking the slot as it is.
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert!(out["output"].as_str().unwrap().contains("had already ended"), "{out}");
}

// ── Never an unchecked login ──────────────────────────────────────────────

/// **Two interfaces, one account.** Two interfaces log in one account. The
/// second's prepare used to replace the first's hold silently, so the
/// first interface's crossed grant landed with nothing to judge it. Now the
/// second is REFUSED, naming that a login runs in another interface; the
/// first's crossed login is judged and reverted at its settle.
#[tokio::test]
async fn l30i_f1_a_second_interface_is_refused_and_the_first_login_is_still_judged() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    let before = w.picture("cross-a");
    let p1 = w.prepare("cross-a", Some("a@x.test")).await; // interface 1
    let sid1 = p1["session_id"].as_str().unwrap().to_string();
    let (_, said) = w.call_refused("accounts/login/prepare", json!({"account": "cross-a", "email": "a@x.test"})).await; // interface 2
    assert!(said.contains("already running in another interface") && said.contains("Nothing was changed"), "{said}");
    // Interface 1's child finishes as the WRONG account.
    land(w.home(), &w.slot("cross-a"), "b@x.test", "late-from-interface-1");
    let out = w.call(&format!("accounts/login/{sid1}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("wanted a@x.test, got b@x.test"), "{out}");
    assert_eq!(w.picture("cross-a"), before, "b@'s grant is not left in a@'s slot");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-retired.").len(), 1);
}

fn manager_on(home: &Path, accounts: &[&str]) -> ThreadManager {
    let mut map = BTreeMap::new();
    for a in accounts {
        map.insert(a.to_string(), home.join("accounts").join(a).to_string_lossy().to_string());
    }
    build_manager(Config {
        data_dir: Some(home.to_string_lossy().to_string()),
        accounts: map,
        calibrate: false,
        edge_poll: false,
        probe_interval_secs: 0,
        ..Default::default()
    })
    .unwrap()
}

/// **A restart in the middle.** The daemon restarts between prepare
/// and settle (a fresh manager on the same home). The hold is read back
/// from disk: the late settle is judged in full and reverted, and no parked
/// copy is left behind.
#[tokio::test]
async fn l30i_f2_a_daemon_restart_between_prepare_and_settle_still_judges_and_cleans_up() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    let before = w.picture("cross-a");
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    assert_eq!(items_with_prefix(w.home(), "Claude Code-prelogin").len(), 1);
    w.m.logins.release_home_for_test(); // the first daemon is gone (a restart)
    let m2 = manager_on(w.home(), &["cross-a"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(200));
    let (addr2, h) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(h);
    land(w.home(), &w.slot("cross-a"), "b@x.test", "after-restart");
    tokio::time::sleep(Duration::from_millis(400)).await; // past the new daemon's (short) live time
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    let out = w2.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("wanted a@x.test, got b@x.test"), "{out}");
    assert!(out["output"].as_str().unwrap().contains("settled after its hold had ended"), "{out}");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "no parked copy is orphaned");
    assert_eq!(w.picture("cross-a"), before);
}

/// **A restart, never settled**: after the restart nobody settles; the read-back
/// hold ends by itself, puts back what landed and drops the parked copy.
#[tokio::test]
async fn l30i_f2_a_hold_read_back_after_a_restart_ends_by_itself() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    let before = w.picture("cross-a");
    let _p = w.prepare("cross-a", Some("a@x.test")).await;
    w.m.logins.release_home_for_test(); // the first daemon is gone (a restart)
    let m2 = manager_on(w.home(), &["cross-a"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    land(w.home(), &w.slot("cross-a"), "b@x.test", "after-restart");
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(m2.logins.held().await.is_empty());
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty());
    assert_eq!(w.picture("cross-a"), before);
}

/// **A late settle.** The hold's live time passes while the
/// interface is still exchanging; the crossed grant lands after. The late
/// settle is judged in full (within the late grace), says so, and reverts.
#[tokio::test]
async fn l30i_f3_a_credential_landing_after_the_hold_is_still_judged() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(300));
    let before = w.picture("cross-a");
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(w.m.logins.list().await.is_empty(), "the hold is no longer live");
    land(w.home(), &w.slot("cross-a"), "b@x.test", "exchange-finished-late");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert!(out["output"].as_str().unwrap().contains("checked all the same"), "{out}");
    assert!(refused(&out).contains("wanted a@x.test, got b@x.test"), "{out}");
    assert_eq!(w.picture("cross-a"), before);
}

/// **Later than the grace**: the snapshot is gone, but a crossed grant
/// that lands after the login ended is still checked when the interface
/// settles: RETIRED from the slot, and the account marked not to be used.
#[tokio::test]
async fn l30i_f3_a_crossed_grant_after_the_login_ended_is_retired_and_flagged() {
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(100));
    w.m.logins.set_grace_for_test(Duration::from_millis(100));
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(w.m.logins.held().await.is_empty(), "ended");
    land(w.home(), &w.slot("cross-a"), "b@x.test", "much-too-late");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("after its login had ended") && refused(&out).contains("retired"), "{out}");
    assert!(w.item("cross-a").is_none(), "b@'s grant is not left in a@'s slot");
    assert!(w.words("cross-a").contains(&"login_dead".to_string()), "marked: {:?}", w.words("cross-a"));
    // And a RIGHT grant that lands late passes the same check.
    land(w.home(), &w.slot("cross-a"), "a@x.test", "late-but-right");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
}

/// **Esc in the middle of the exchange.** Esc during the exchange of a NEW
/// account, after `claude` wrote the credential but before `add-account`
/// registered the slot. The cancel used to keep it (right account) as an
/// unlisted grant. Now whatever landed is put back: the new slot is gone
/// and its grant is parked, as the modal says.
#[tokio::test]
async fn l30i_f7_esc_mid_exchange_of_a_new_account_puts_back_what_landed() {
    let w = World::new(&[]).await;
    let p = w.prepare("new@x.test", None).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    std::fs::create_dir_all(w.slot("new@x.test")).unwrap();
    land(w.home(), &w.slot("new@x.test"), "new@x.test", "landed-then-killed");
    let out = w.call(&format!("accounts/login/{sid}/cancel"), json!({})).await;
    assert_eq!(out["cancelled"], true, "{out}");
    assert!(out["output"].as_str().unwrap().contains("was put back"), "{out}");
    assert!(!w.slot("new@x.test").exists(), "the slot the login made is removed");
    assert!(w.item("new@x.test").is_none(), "no unlisted grant is left in the slot");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-retired.").len(), 1, "it is parked, not destroyed");
}

/// **A revert that fails.** A revert that itself fails: the
/// account is now marked not to be used while another account's grant sits
/// in its slot.
#[tokio::test]
async fn l30i_f8_an_incomplete_revert_marks_the_account_unusable() {
    struct NoWrite(Arc<fake_login::FileKeychain>);
    impl threads::login::SlotKeychain for NoWrite {
        fn secret_sha8(&self, s: &str) -> Option<String> {
            self.0.secret_sha8(s)
        }
        fn copy(&self, from: &str, to: &str) -> bool {
            to.starts_with("Claude Code-prelogin") && self.0.copy(from, to)
        }
        fn delete(&self, _s: &str) -> bool {
            false
        }
    }
    use threads::login::SlotKeychain;
    let w = World::new(&[("cross-a", Some("a@x.test"))]).await;
    w.m.logins.set_keychain_for_test(Arc::new(NoWrite(keychain_at(w.home()))));
    let p = w.prepare("cross-a", Some("a@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("cross-a"), "b@x.test", "crossed");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false);
    assert!(refused(&out).contains("INCOMPLETE") && refused(&out).contains("marked not to be used"), "{out}");
    assert!(w.words("cross-a").contains(&"login_dead".to_string()), "{:?}", w.words("cross-a"));
}

// ── A hold that comes back, two daemons, the clock ─────────────────────────

fn i22i_hold_file(home: &Path, sid: &str) -> PathBuf {
    home.join("accounts").join(".login-holds").join(format!("{sid}.json"))
}

/// A hold record that comes back after its login was verified (a kill
/// between the verdict and the record's removal, or a restored copy of the
/// threads home) must never undo the verified login.
#[tokio::test]
async fn i22i_a_replayed_hold_never_undoes_a_verified_login() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let saved = std::fs::read(&hf).expect("the hold is on disk");
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let good = w.item("a2");
    std::fs::write(&hf, &saved).unwrap();
    w.m.logins.release_home_for_test(); // the first daemon is gone (a restart)
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I22I-REPLAY item still the verified login: {}", w.item("a2") == good);
    eprintln!("I22I-REPLAY item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I22I-REPLAY retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I22I-REPLAY m2 reasons: {:?}", m2.account_unavailable_reasons("a2"));
    assert_eq!(w.item("a2"), good, "a verified login is never undone by a replayed hold");
}

/// Two daemons on one threads home: the second reads the first's live hold
/// back; the first settles it verified; the second's copy must not then
/// "put back" the verified login when its timer ends.
#[tokio::test]
async fn i22i_two_daemons_on_one_home_never_undo_a_verified_login() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(300));
    m2.logins.set_grace_for_test(Duration::from_millis(300));
    m2.logins.recover().await;
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let good = w.item("a2");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I22I-TWO item still the verified login: {}", w.item("a2") == good);
    eprintln!("I22I-TWO item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I22I-TWO retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    assert_eq!(w.item("a2"), good, "a verified login is never undone by a second daemon");
}

/// The wall clock set back after a prepare (simulated: the hold's start
/// read back two hours ahead). The refusal names when the hold ends; it
/// must end then.
#[tokio::test]
async fn i22i_a_hold_ends_when_its_refusal_says_after_a_clock_change() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    let started = h["started_ms"].as_i64().unwrap();
    h["started_ms"] = json!(started + 2 * 3600 * 1000);
    std::fs::write(&hf, serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test(); // the first daemon is gone (a restart)
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(500));
    m2.logins.set_grace_for_test(Duration::from_millis(500));
    let (addr2, hh) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(hh);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    let first = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I22I-CLOCK first: {first}");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let again = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I22I-CLOCK after the stated end (+2.5 s): {again}");
    eprintln!("I22I-CLOCK held: {:?}", m2.logins.held().await);
    assert!(again["outcome"]["payload"]["session_id"].is_string(), "the hold outlived the end its refusal named: {again}");
}

async fn i22i_raw(w: &World, method: &str, params: Value) -> Value {
    let (ws, _) = connect_async(format!("ws://{}/ws", w.addr)).await.unwrap();
    let (mut wr, mut rd) = ws.split();
    wr.send(Message::Text(json!({"type":"request","id":"r1","method":method,"params":params}).to_string())).await.unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(60), rd.next()).await.unwrap().unwrap().unwrap();
        let Message::Text(t) = msg else { continue };
        let f: Value = serde_json::from_str(&t).unwrap();
        if f["type"] == "response" && f["correlate"] == "r1" {
            return f;
        }
    }
}

/// A whole home restored from a backup taken DURING a login: the hold's
/// record comes back and its tombstone does not. With nobody's word on it,
/// its end keeps a credential that reads as the wanted account (and drops
/// its parked copy), and puts back only another account's.
#[tokio::test]
async fn a_hold_restored_without_its_tombstone_keeps_the_verified_login() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let saved = std::fs::read(&hf).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    let good = w.item("a2");
    // The restore: the hold's record back, its tombstone gone.
    std::fs::write(&hf, &saved).unwrap();
    std::fs::remove_file(hf.with_file_name(format!("{sid}.ended.json"))).unwrap();
    w.m.logins.release_home_for_test(); // the first daemon is gone (a restart)
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    assert_eq!(m2.logins.held().await.len(), 1, "the restored record is held (no tombstone says it ended)");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(m2.logins.held().await.is_empty());
    assert_eq!(w.item("a2"), good, "the verified login is kept");
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty(), "nothing was retired");
    assert!(!hf.exists(), "the restored record is settled once and gone");
    assert_eq!(m2.account_unavailable_reasons("a2").unwrap_or_default(), Vec::<String>::new());
}

/// **Two daemons on one home.** The second does not get the home's logins:
/// it refuses a new login and a settle, naming the daemon that serves them,
/// and never reads back (or ends) the first one's hold. When the first one
/// is gone, the second takes the home over and its holds with it.
#[tokio::test]
async fn a_second_daemon_on_one_home_does_not_act_on_the_first_ones_logins() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    let (addr2, h) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(h);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    let (_, said) = w2.call_refused("accounts/login/prepare", json!({"account": "a2", "email": "a2@x.test"})).await;
    assert!(said.contains("another threads daemon serves the account logins of this home") && said.contains(&format!("pid {}", std::process::id())), "{said}");
    let (_, said) = w2.call_refused(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert!(said.contains("another threads daemon"), "{said}");
    assert!(m2.logins.held().await.is_empty(), "the second daemon holds none of the first one's logins");
    // The first one, its owner, still settles its own login.
    land(w.home(), &w.slot("a2"), "a2@x.test", "good");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    // When the first one is gone, the second takes over.
    let q = w.prepare("a2", Some("a2@x.test")).await;
    w.m.logins.release_home_for_test();
    assert_eq!(m2.logins.held().await.len(), 1, "the home's open login is the second daemon's now");
    let out = w2.call(&format!("accounts/login/{}/cancel", q["session_id"].as_str().unwrap()), json!({})).await;
    assert_eq!(out["cancelled"], true, "{out}");
}

// ── A replayed hold and a new login; every outcome applied ─────────────────

/// Shared: a2 logs in and is VERIFIED; then the hold record comes back with
/// no tombstone (a kill after the verdict and before the tombstone is
/// written, or a home restored from a backup taken during the login), and a
/// fresh daemon reads it back. Returns (world, second manager, its world, good item).
async fn i23i_verified_then_replayed(ttl_ms: u64, grace_ms: u64) -> (World, ThreadManager, World, Option<Vec<u8>>, PathBuf) {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let saved = std::fs::read(&hf).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let good = w.item("a2");
    std::fs::write(&hf, &saved).unwrap();
    std::fs::remove_file(hf.with_file_name(format!("{sid}.ended.json"))).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(ttl_ms));
    m2.logins.set_grace_for_test(Duration::from_millis(grace_ms));
    let (addr2, h) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(h);
    m2.logins.recover().await;
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    (w, m2, w2, good, hf)
}

/// A replayed hold, then a NEW login for the account (another interface,
/// past the hold's live time and inside its late grace). The new prepare
/// settles the replayed hold as abandoned first.
#[tokio::test]
async fn i23i_a_replayed_hold_then_a_new_login_in_the_late_window() {
    let (w, m2, w2, good, _hf) = i23i_verified_then_replayed(300, 60_000).await;
    assert_eq!(m2.logins.held().await.len(), 1, "precondition: the replayed record is held");
    tokio::time::sleep(Duration::from_millis(700)).await; // past the live time, inside the grace
    let r = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I23I-LATE new prepare: {}", r["outcome"]["type"]);
    eprintln!("I23I-LATE item still the verified login: {}", w.item("a2") == good);
    eprintln!("I23I-LATE item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I23I-LATE retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I23I-LATE parked: {:?}", items_with_prefix(w.home(), "Claude Code-prelogin"));
    eprintln!("I23I-LATE m2 reasons: {:?}", m2.account_unavailable_reasons("a2"));
    assert_eq!(w.item("a2"), good, "a verified login is never undone by a replayed hold");
}

/// The same, but the new login comes while the replayed hold is still LIVE:
/// it is refused (saying when the hold ends), and the hold's own end keeps
/// the verified login.
#[tokio::test]
async fn i23i_a_replayed_hold_then_a_new_login_while_it_is_live() {
    let (w, m2, w2, good, _hf) = i23i_verified_then_replayed(1500, 300).await;
    let r = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I23I-LIVE new prepare: {}", r["outcome"].to_string().chars().take(300).collect::<String>());
    tokio::time::sleep(Duration::from_millis(3000)).await;
    eprintln!("I23I-LIVE item still the verified login: {}", w.item("a2") == good);
    eprintln!("I23I-LIVE retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I23I-LIVE m2 reasons: {:?}", m2.account_unavailable_reasons("a2"));
    assert_eq!(w.item("a2"), good);
}

/// A hold file EDITED BY HAND: its start moved a day back. It ends at once,
/// with nobody's word on it: the verified login is kept.
#[tokio::test]
async fn i23i_a_hand_edited_hold_a_day_old() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let good = w.item("a2");
    h["started_ms"] = json!(h["started_ms"].as_i64().unwrap() - 24 * 3600 * 1000);
    h["session_id"] = json!("00000000-0000-4000-8000-000000000101");
    std::fs::write(hf.with_file_name("00000000-0000-4000-8000-000000000101.json"), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I23I-EDIT held: {:?}", m2.logins.held().await);
    eprintln!("I23I-EDIT item still the verified login: {}", w.item("a2") == good);
    eprintln!("I23I-EDIT retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I23I-EDIT m2 reasons: {:?}", m2.account_unavailable_reasons("a2"));
    assert_eq!(w.item("a2"), good);
}

/// A hold for ANOTHER account: a2's replayed record with its `account`
/// edited to b2, read back while the identity server cannot be reached.
/// Whose flag is set, and is a2's slot left with a credential?
#[tokio::test]
async fn i23i_a_hold_naming_another_account() {
    let w = World::new(&[("a2", Some("a2@x.test")), ("b2", Some("b2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let (good_a, good_b) = (w.item("a2"), w.item("b2"));
    h["account"] = json!("b2");
    h["session_id"] = json!("00000000-0000-4000-8000-000000000202");
    std::fs::write(hf.with_file_name("00000000-0000-4000-8000-000000000202.json"), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2", "b2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I23I-OTHER a2 kept: {} b2 kept: {}", w.item("a2") == good_a, w.item("b2") == good_b);
    eprintln!("I23I-OTHER retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I23I-OTHER a2 reasons: {:?} b2 reasons: {:?}", m2.account_unavailable_reasons("a2"), m2.account_unavailable_reasons("b2"));
    assert_eq!(w.item("a2"), good_a);
    assert_eq!(w.item("b2"), good_b);
}

/// The late-window case, then the new login is CANCELLED (Esc): what is left.
#[tokio::test]
async fn i23i_a_replayed_hold_a_new_login_then_esc() {
    let (w, m2, w2, good, _hf) = i23i_verified_then_replayed(300, 60_000).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let r = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    let sid = r["outcome"]["payload"]["session_id"].as_str().unwrap().to_string();
    let c = i22i_raw(&w2, &format!("accounts/login/{sid}/cancel"), json!({})).await;
    eprintln!("I23I-ESC cancel: {}", c["outcome"].to_string().chars().take(300).collect::<String>());
    eprintln!("I23I-ESC item still the verified login: {}", w.item("a2") == good);
    eprintln!("I23I-ESC item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I23I-ESC retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I23I-ESC words on a2: {:?}", m2.account_unavailable_reasons("a2").unwrap_or_default());
    assert!(w.item("a2").is_some() || !m2.account_unavailable_reasons("a2").unwrap_or_default().is_empty(), "the slot is left empty and the account is not marked");
}

/// A login nobody settles, whose slot holds a credential that cannot be
/// read when its time runs out: its own words say the account "is marked
/// not to be used". Is it?
#[tokio::test]
async fn i23i_an_unsettled_hold_that_ends_unreadable_is_marked() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(200));
    w.m.logins.set_grace_for_test(Duration::from_millis(200));
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed-unsettled");
    w.offline();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I23I-UNREAD held: {:?}", w.m.logins.held().await);
    eprintln!("I23I-UNREAD item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I23I-UNREAD words on a2: {:?}", w.words("a2"));
    assert!(!w.words("a2").is_empty(), "the expiry said the account is marked, and it is not");
}

/// A crossed login nobody settles, whose revert at the end of its time
/// cannot be completed (the keychain refuses the delete). CHANGELOG: "An
/// account whose wrong-account login could not be fully put back is marked
/// not to be used". Through the timer, is it?
#[tokio::test]
async fn i23i_an_incomplete_revert_at_expiry_is_marked() {
    struct NoDelete(Arc<fake_login::FileKeychain>);
    impl threads::login::SlotKeychain for NoDelete {
        fn secret_sha8(&self, s: &str) -> Option<String> { self.0.secret_sha8(s) }
        fn copy(&self, from: &str, to: &str) -> bool { to.starts_with("Claude Code-prelogin") && self.0.copy(from, to) }
        fn delete(&self, _s: &str) -> bool { false }
    }
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_keychain_for_test(Arc::new(NoDelete(keychain_at(w.home()))));
    w.m.logins.set_ttl_for_test(Duration::from_millis(200));
    w.m.logins.set_grace_for_test(Duration::from_millis(200));
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed-unsettled");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I23I-INCOMPLETE held: {:?}", w.m.logins.held().await);
    eprintln!("I23I-INCOMPLETE item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I23I-INCOMPLETE words on a2: {:?}", w.words("a2"));
    assert!(!w.words("a2").is_empty(), "another account's credential is left in the slot and the account is not marked");
}

// ── Round 4: one test per cell of the state table not covered above ────────

/// Cell L·P(other): a login past its live time, holding ANOTHER account's
/// grant, when a new login for the account starts: it is judged as Expire
/// (the crossed grant is put back), and the new login starts.
#[tokio::test]
async fn cell_late_hold_with_a_crossed_grant_is_put_back_when_a_new_login_starts() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(200));
    w.m.logins.set_grace_for_test(Duration::from_secs(60));
    let before = w.picture("a2");
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed-late");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let q = w.prepare("a2", Some("a2@x.test")).await;
    assert!(q["session_id"].is_string(), "{q}");
    assert_eq!(w.picture("a2"), before, "b2's grant is not left in a2's slot");
    assert_eq!(items_with_prefix(w.home(), "Claude Code-retired").len(), 1);
}

/// Cell L·T, nothing landed: a login nobody settles, with nothing new in
/// its slot, ends without touching it or marking the account.
#[tokio::test]
async fn cell_an_unsettled_hold_with_nothing_landed_ends_without_a_trace() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(100));
    w.m.logins.set_grace_for_test(Duration::from_millis(100));
    let before = w.picture("a2");
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(w.m.logins.held().await.is_empty());
    assert_eq!(w.picture("a2"), before);
    assert!(items_with_prefix(w.home(), "Claude Code-").iter().all(|n| !n.contains("prelogin") && !n.contains("retired")), "no parked or retired item is left");
    assert!(w.words("a2").is_empty(), "{:?}", w.words("a2"));
}

/// Cell L·T, the right account landed: the interface went away after the
/// exchange and nobody settled. The login is the right account, so its end
/// KEEPS it (property 1); nothing is marked.
#[tokio::test]
async fn cell_an_unsettled_hold_whose_right_grant_landed_keeps_it() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(100));
    w.m.logins.set_grace_for_test(Duration::from_millis(100));
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "a2@x.test", "good-nobody-settled");
    let good = w.item("a2");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(w.item("a2"), good);
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
    assert!(w.words("a2").is_empty(), "{:?}", w.words("a2"));
}

/// Cell S·C, the revert fails: the interface cancels after a crossed grant
/// landed and the keychain refuses the delete. The account is marked.
#[tokio::test]
async fn cell_a_cancel_whose_revert_is_incomplete_marks_the_account() {
    struct NoDelete(Arc<fake_login::FileKeychain>);
    impl threads::login::SlotKeychain for NoDelete {
        fn secret_sha8(&self, s: &str) -> Option<String> {
            self.0.secret_sha8(s)
        }
        fn copy(&self, from: &str, to: &str) -> bool {
            to.starts_with("Claude Code-prelogin") && self.0.copy(from, to)
        }
        fn delete(&self, _s: &str) -> bool {
            false
        }
    }
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_keychain_for_test(Arc::new(NoDelete(keychain_at(w.home()))));
    let p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed");
    let out = w.call(&format!("accounts/login/{}/cancel", p["session_id"].as_str().unwrap()), json!({})).await;
    assert!(out["refused"].as_str().unwrap_or("").contains("INCOMPLETE"), "{out}");
    assert!(w.words("a2").contains(&"login_dead".to_string()), "{:?}", w.words("a2"));
}

/// Cell L·sweep: a sweep's outcome is applied like a timer's — a crossed
/// grant whose identity cannot be read when it ends leaves the account
/// marked.
#[tokio::test]
async fn cell_a_sweep_applies_its_outcome() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(50));
    w.m.logins.set_grace_for_test(Duration::from_millis(50));
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed");
    w.offline();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let _ = w.m.logins.sweep().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(w.m.logins.held().await.is_empty());
    assert!(w.item("a2").is_some(), "unreadable: left in place");
    assert!(w.words("a2").contains(&"login_dead".to_string()), "{:?}", w.words("a2"));
}

/// Cell E·S, unreadable: after a login ended, a credential lands that the
/// server cannot read when the interface settles: left as it is (never
/// retired on a guess), and the account marked.
#[tokio::test]
async fn cell_a_late_unreadable_grant_after_the_end_is_left_and_marked() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_ttl_for_test(Duration::from_millis(100));
    w.m.logins.set_grace_for_test(Duration::from_millis(100));
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(w.m.logins.held().await.is_empty(), "ended");
    land(w.home(), &w.slot("a2"), "a2@x.test", "late");
    let late = w.item("a2");
    w.offline();
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], false, "{out}");
    assert!(refused(&out).contains("could not be checked") && refused(&out).contains("left as it is"), "{out}");
    assert_eq!(w.item("a2"), late, "never retired on a guess");
    assert!(w.words("a2").contains(&"login_dead".to_string()), "{:?}", w.words("a2"));
}


// ── Concurrency and a replaced lock: attacks on the state table ────────────

/// A keychain whose copy is slow (a real keychain under load, or a dialog).
struct SlowCopy(Arc<fake_login::FileKeychain>, u64);
impl threads::login::SlotKeychain for SlowCopy {
    fn secret_sha8(&self, s: &str) -> Option<String> { self.0.secret_sha8(s) }
    fn copy(&self, from: &str, to: &str) -> bool { std::thread::sleep(Duration::from_millis(self.1)); self.0.copy(from, to) }
    fn delete(&self, s: &str) -> bool { self.0.delete(s) }
}

/// Row 2 under concurrency: two interfaces press `log in` for one account at
/// the same time. The table says the second is refused.
#[tokio::test]
async fn i24i_two_prepares_at_once() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), 400)));
    let p = json!({ "account": "a2", "email": "a2@x.test" });
    let (r1, r2) = tokio::join!(i22i_raw(&w, "accounts/login/prepare", p.clone()), i22i_raw(&w, "accounts/login/prepare", p.clone()));
    eprintln!("I24I-RACE first: {}", r1["outcome"]["type"]);
    eprintln!("I24I-RACE second: {} {}", r2["outcome"]["type"], r2["outcome"].to_string().chars().take(200).collect::<String>());
    eprintln!("I24I-RACE held: {:?}", w.m.logins.held().await);
    let (Some(s1), Some(s2)) = (r1["outcome"]["payload"]["session_id"].as_str(), r2["outcome"]["payload"]["session_id"].as_str()) else {
        eprintln!("I24I-RACE one was refused: the cell holds");
        return;
    };
    // Interface 1 finishes its login: the right account, verified.
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-interface-1");
    let out = w.call(&format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
    eprintln!("I24I-RACE interface 1 settle ok: {}", out["ok"]);
    let good = w.item("a2");
    // Interface 2's person presses Esc on their (empty) login.
    let c = w.call(&format!("accounts/login/{s2}/cancel"), json!({})).await;
    eprintln!("I24I-RACE interface 2 cancel: {}", c.to_string().chars().take(400).collect::<String>());
    eprintln!("I24I-RACE item still the verified login: {}", w.item("a2") == good);
    eprintln!("I24I-RACE item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I24I-RACE retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I24I-RACE words on a2: {:?}", w.words("a2"));
    assert_eq!(w.item("a2"), good, "a verified login was undone by another interface's Esc");
}

/// Row 17 when the home's `.lock` file is replaced (a restore of the threads
/// home while the daemon runs, or a hand removal): does a second daemon get
/// the home as well?
#[tokio::test]
async fn i24i_a_replaced_lock_file_and_two_owners() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.recover().await; // the first daemon owns the home
    let lock = w.home().join("accounts").join(".login-holds").join(".lock");
    eprintln!("I24I-LOCK lock exists: {}", lock.exists());
    std::fs::remove_file(&lock).unwrap();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    let (addr2, h) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(h);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    let p = json!({ "account": "a2", "email": "a2@x.test" });
    let r2 = i22i_raw(&w2, "accounts/login/prepare", p.clone()).await;
    eprintln!("I24I-LOCK second daemon prepare: {} {}", r2["outcome"]["type"], r2["outcome"].to_string().chars().take(200).collect::<String>());
    let r1 = i22i_raw(&w, "accounts/login/prepare", p.clone()).await;
    eprintln!("I24I-LOCK first daemon prepare: {} {}", r1["outcome"]["type"], r1["outcome"].to_string().chars().take(200).collect::<String>());
    let (Some(s1), Some(s2)) = (r1["outcome"]["payload"]["session_id"].as_str(), r2["outcome"]["payload"]["session_id"].as_str()) else {
        eprintln!("I24I-LOCK one was refused: the cell holds");
        return;
    };
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-at-daemon-1");
    let out = w.call(&format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
    eprintln!("I24I-LOCK daemon 1 settle ok: {}", out["ok"]);
    let good = w.item("a2");
    let c = w2.call(&format!("accounts/login/{s2}/cancel"), json!({})).await;
    eprintln!("I24I-LOCK daemon 2 cancel: {}", c.to_string().chars().take(400).collect::<String>());
    eprintln!("I24I-LOCK item still the verified login: {}", w.item("a2") == good);
    eprintln!("I24I-LOCK retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I24I-LOCK words on a2: {:?} / {:?}", w.words("a2"), m2.account_unavailable_reasons("a2"));
    assert_eq!(w.item("a2"), good, "a verified login was undone across two owners of one home");
}

/// A hold file edited by hand: its `want` changed. With nobody's word on it.
#[tokio::test]
async fn i24i_a_hold_with_its_want_edited() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "fresh-good-login");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "precondition: {out}");
    let good = w.item("a2");
    eprintln!("I24I-WANT snapshot keys: {:?}", h["snapshot"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
    h["snapshot"]["want"] = json!("z9@x.test");
    h["session_id"] = json!("00000000-0000-4000-8000-000000000303");
    std::fs::write(hf.with_file_name("00000000-0000-4000-8000-000000000303.json"), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I24I-WANT item still the verified login: {}", w.item("a2") == good);
    eprintln!("I24I-WANT item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I24I-WANT retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I24I-WANT words on a2: {:?}", m2.account_unavailable_reasons("a2"));
}

/// A hold file edited by hand: a2's crossed, unsettled login with its
/// `account` changed to b2, ending while the server cannot be read.
#[tokio::test]
async fn i24i_a_crossed_hold_renamed_to_another_account() {
    let w = World::new(&[("a2", Some("a2@x.test")), ("b2", Some("b2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed-unsettled");
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    h["account"] = json!("b2");
    std::fs::write(&hf, serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2", "b2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    w.offline();
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    eprintln!("I24I-RENAME a2 item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I24I-RENAME a2 words: {:?} b2 words: {:?}", m2.account_unavailable_reasons("a2"), m2.account_unavailable_reasons("b2"));
}

async fn i24i_race_with(delay_ms: u64, tries: usize) -> (usize, usize) {
    let mut both = 0;
    let mut undone = 0;
    for _ in 0..tries {
        let w = World::new(&[("a2", Some("a2@x.test"))]).await;
        if delay_ms > 0 {
            w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), delay_ms)));
        }
        w.m.logins.recover().await;
        let p = json!({ "account": "a2", "email": "a2@x.test" });
        let (r1, r2) = tokio::join!(i22i_raw(&w, "accounts/login/prepare", p.clone()), i22i_raw(&w, "accounts/login/prepare", p.clone()));
        let (Some(s1), Some(s2)) = (r1["outcome"]["payload"]["session_id"].as_str(), r2["outcome"]["payload"]["session_id"].as_str()) else { continue };
        both += 1;
        land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-interface-1");
        let out = w.call(&format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
        assert_eq!(out["ok"], true);
        let good = w.item("a2");
        let _ = w.call(&format!("accounts/login/{s2}/cancel"), json!({})).await;
        if w.item("a2") != good { undone += 1; }
    }
    (both, undone)
}

#[tokio::test]
async fn i24i_race_rates() {
    for d in [0u64, 20, 100] {
        let (both, undone) = i24i_race_with(d, 10).await;
        eprintln!("I24I-RATE copy delay {d} ms: both prepared {both}/10, verified login undone {undone}/10");
        assert_eq!((both, undone), (0, 0), "two logins for one account ran at once (delay {d} ms)");
    }
}

/// The second interface does not press Esc: it is left at the code step,
/// and its own code-wait end cancels (what the interface does after 11 min).
/// Here: its hold just runs out instead (no Esc, nobody's word).
#[tokio::test]
async fn i24i_race_then_the_second_hold_runs_out() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), 100)));
    w.m.logins.set_ttl_for_test(Duration::from_millis(1500));
    w.m.logins.set_grace_for_test(Duration::from_millis(300));
    let p = json!({ "account": "a2", "email": "a2@x.test" });
    let (r1, r2) = tokio::join!(i22i_raw(&w, "accounts/login/prepare", p.clone()), i22i_raw(&w, "accounts/login/prepare", p.clone()));
    let (Some(s1), Some(_s2)) = (r1["outcome"]["payload"]["session_id"].as_str(), r2["outcome"]["payload"]["session_id"].as_str()) else { eprintln!("I24I-RUNOUT one refused"); return };
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-interface-1");
    let out = w.call(&format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true);
    let good = w.item("a2");
    tokio::time::sleep(Duration::from_millis(3000)).await;
    eprintln!("I24I-RUNOUT held: {:?}", w.m.logins.held().await);
    eprintln!("I24I-RUNOUT item still the verified login: {}", w.item("a2") == good);
}

// ── Round 5: the check, the snapshot and the record are one step ───────────

/// **Forced interleaving, not timing.** Prepare A is stopped right after its
/// check (before its snapshot and its record). Prepare B for the same
/// account is sent then. B must not pass a check A has passed: it waits on
/// the account's gate (still unanswered while A is stopped), and once A is
/// recorded it is refused as "already running in another interface".
/// Without the gate, B is answered OK while A is stopped.
#[tokio::test]
async fn row21_a_prepare_stopped_after_its_check_holds_off_a_second_one() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.recover().await;
    let (reached, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    w.m.logins.set_pause_for_test("prepare:checked", reached.clone(), go.clone());
    let p = json!({ "account": "a2", "email": "a2@x.test" });
    let (wa, pa) = (w.clone(), p.clone());
    let a = tokio::spawn(async move { i22i_raw(&wa, "accounts/login/prepare", pa).await });
    reached.notified().await; // A is between its check and its snapshot
    let (wb, pb) = (w.clone(), p.clone());
    let b = tokio::spawn(async move { i22i_raw(&wb, "accounts/login/prepare", pb).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!b.is_finished(), "B was answered while A was stopped between its check and its record");
    go.notify_one();
    let (ra, rb) = (a.await.unwrap(), b.await.unwrap());
    assert!(ra["outcome"]["payload"]["session_id"].is_string(), "{ra}");
    assert_ne!(rb["outcome"]["type"], "success", "B: {rb}");
    assert!(rb["outcome"].to_string().contains("already running in another interface"), "{rb}");
    assert_eq!(w.m.logins.held().await.len(), 1);
}

/// **N prepares for one account at once**: exactly one holds the account,
/// every other is refused.
#[tokio::test]
async fn row21_eight_prepares_at_once_give_exactly_one_login() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.recover().await;
    let p = json!({ "account": "a2", "email": "a2@x.test" });
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (w, p) = (w.clone(), p.clone());
        tasks.push(tokio::spawn(async move { i22i_raw(&w, "accounts/login/prepare", p).await }));
    }
    let mut ok = 0;
    for t in tasks {
        let r = t.await.unwrap();
        if r["outcome"]["payload"]["session_id"].is_string() {
            ok += 1;
        } else {
            assert!(r["outcome"].to_string().contains("already running in another interface"), "{r}");
        }
    }
    assert_eq!(ok, 1, "one login, the rest refused");
    assert_eq!(w.m.logins.held().await.len(), 1);
    assert_eq!(items_with_prefix(w.home(), "Claude Code-prelogin").len(), 1, "one snapshot");
}

/// **A prepare during a settle** of the same account: the settle is stopped
/// after taking its hold and before its verdict; a new prepare waits for the
/// verdict, then snapshots the slot as the verdict left it (the verified
/// credential is what it parks), never a half-judged slot.
#[tokio::test]
async fn row22_a_prepare_during_a_settle_waits_for_its_verdict() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-now");
    let good = w.item("a2");
    let (reached, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    w.m.logins.set_pause_for_test("judge:taken", reached.clone(), go.clone());
    let ws = w.clone();
    let settle = tokio::spawn(async move { i22i_raw(&ws, &format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await });
    reached.notified().await;
    let wp = w.clone();
    let prep = tokio::spawn(async move { i22i_raw(&wp, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!prep.is_finished(), "a prepare ran while the account's verdict was pending");
    go.notify_one();
    let s = settle.await.unwrap();
    assert_eq!(s["outcome"]["payload"]["ok"], true, "{s}");
    let r = prep.await.unwrap();
    assert!(r["outcome"]["payload"]["session_id"].is_string(), "{r}");
    let parked = items_with_prefix(w.home(), "Claude Code-prelogin");
    assert_eq!(parked.len(), 1);
    assert_eq!(std::fs::read(w.home().join(KC).join(&parked[0])).ok(), good, "the new login parks the verified credential");
    assert_eq!(w.item("a2"), good);
}

// ── Round 5: a cancel undoes only its own login ────────────────────────────

/// **Bound to its own login.** Login 1 is verified. A second hold for the
/// same slot exists that started before that verdict (here: login 1's
/// record copied under another id and read back after a restart, as a
/// replaced lock or a hand edit could produce). That second hold is then
/// CANCELLED. Its cancel does not own login 1's verified credential: it is
/// left as it is, nothing is retired, and nothing old is put back.
#[tokio::test]
async fn row23_a_cancel_never_undoes_another_logins_verified_credential() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-login-1");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    let good = w.item("a2");
    let other = "00000000-0000-4000-8000-000000000404";
    h["session_id"] = json!(other);
    std::fs::write(hf.with_file_name(format!("{other}.json")), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    let (addr2, hh) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(hh);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    m2.logins.recover().await;
    assert_eq!(m2.logins.held().await.len(), 1, "the copied hold is held");
    let c = w2.call(&format!("accounts/login/{other}/cancel"), json!({})).await;
    assert!(c["output"].as_str().unwrap_or("").contains("another login's verified credential"), "{c}");
    assert_eq!(w.item("a2"), good, "login 1's verified credential is left as it is");
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty(), "nothing was retired");
    assert!(m2.account_unavailable_reasons("a2").unwrap_or_default().is_empty());
}

// ── Round 5: one owner per home, even when the lock file is replaced ───────

/// The lock file is REMOVED while the owner runs, and no other daemon is
/// there: the owner notices on its next login call, locks the file it
/// recreates, and keeps the home; a second daemon is then refused.
#[tokio::test]
async fn row24_a_removed_lock_file_is_taken_again_by_its_owner() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    w.m.logins.recover().await;
    let lock = w.home().join("accounts").join(".login-holds").join(".lock");
    std::fs::remove_file(&lock).unwrap();
    let p = w.prepare("a2", Some("a2@x.test")).await;
    assert!(p["session_id"].is_string(), "{p}");
    assert!(lock.exists(), "the lock file is there again");
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    let (addr2, hh) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(hh);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    let (_, said) = w2.call_refused("accounts/login/prepare", json!({"account": "a2", "email": "a2@x.test"})).await;
    assert!(said.contains("another threads daemon serves the account logins"), "{said}");
}

/// The lock file is REPLACED and a second daemon locks the new one first:
/// from then on only that daemon acts. The first one refuses (naming it),
/// gives up its held login without judging it, and the second reads that
/// login back from disk and judges it: the verified credential it finds is
/// kept, never undone by two owners.
#[tokio::test]
async fn row24_a_replaced_lock_file_leaves_exactly_one_owner() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::rename(dir.join(".lock"), dir.join(".lock.moved")).unwrap();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await; // locks the new file first, reads the hold back
    assert_eq!(m2.logins.held().await.len(), 1, "the second daemon owns the home and its login");
    // The first daemon's interface finishes as the right account...
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-meanwhile");
    let good = w.item("a2");
    // ...but the first daemon no longer owns the home: it refuses, and lets go.
    let (_, said) = w.call_refused(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert!(said.contains("another threads daemon serves the account logins"), "{said}");
    assert!(w.m.logins.held().await.is_empty(), "the first daemon gave its held login up");
    let (_, said) = w.call_refused("accounts/login/prepare", json!({"account": "a2", "email": "a2@x.test"})).await;
    assert!(said.contains("another threads daemon"), "{said}");
    // The second daemon ends the login it read back: the verified credential stays.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(m2.logins.held().await.is_empty());
    assert_eq!(w.item("a2"), good);
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
}

// ── Round 5: killed at each step ───────────────────────────────────────────

/// **Killed mid-snapshot**: the daemon named its parked copy (the pending
/// note is on disk), made the copy, and died before the hold's record. The
/// next owner removes the copy and the note; the slot is not touched.
#[tokio::test]
async fn row25_a_prepare_killed_after_its_copy_leaves_no_orphan() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let before = w.picture("a2");
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::create_dir_all(&dir).unwrap();
    let parked = "Claude Code-prelogin.a2.20261129T000000Z.00000001";
    // What a prepare killed there leaves: the note, and the copy.
    std::fs::write(dir.join("00000000-0000-4000-8000-000000000505.pending.json"), json!({ "account": "a2", "parked": parked }).to_string()).unwrap();
    std::fs::copy(w.home().join(KC).join(service_of(&w.slot("a2"))), w.home().join(KC).join(parked)).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.recover().await;
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "the orphaned copy is removed");
    assert!(!dir.join("00000000-0000-4000-8000-000000000505.pending.json").exists());
    assert!(m2.logins.held().await.is_empty());
    assert_eq!(w.picture("a2"), before, "the slot is not touched");
}

/// **Killed mid-revert**: a crossed grant landed, the revert retired it
/// (the slot's item deleted) and the daemon died before putting the
/// previous one back. The record is still there. The next owner's end of
/// that login puts the previous credential back from the parked copy.
#[tokio::test]
async fn row26_a_revert_killed_half_way_is_finished_by_the_next_owner() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let before_item = w.item("a2");
    let _p = w.prepare("a2", Some("a2@x.test")).await;
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed");
    // The half-done revert: the crossed item is gone, nothing put back.
    std::fs::remove_file(w.home().join(KC).join(service_of(&w.slot("a2")))).unwrap();
    assert!(w.item("a2").is_none());
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(m2.logins.held().await.is_empty());
    assert_eq!(w.item("a2"), before_item, "the previous credential is back");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty());
}

// ── Round 5: the rest of the concurrent rows ───────────────────────────────

/// Row 27: prepares for two DIFFERENT accounts at once both succeed: the
/// gate is per account.
#[tokio::test]
async fn row27_prepares_for_two_accounts_at_once_both_hold() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test")), ("b2", Some("b2@x.test"))]).await);
    w.m.logins.recover().await;
    let (wa, wb) = (w.clone(), w.clone());
    let (ra, rb) = tokio::join!(
        async move { i22i_raw(&wa, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await },
        async move { i22i_raw(&wb, "accounts/login/prepare", json!({ "account": "b2", "email": "b2@x.test" })).await }
    );
    assert!(ra["outcome"]["payload"]["session_id"].is_string(), "{ra}");
    assert!(rb["outcome"]["payload"]["session_id"].is_string(), "{rb}");
    assert_eq!(w.m.logins.held().await.len(), 2);
}

/// Row 28: a settle and a cancel of the same login at once: exactly one of
/// them judges the hold; the other finds the login ended and only checks
/// the slot. The verified credential the settle kept is never undone by
/// the cancel.
#[tokio::test]
async fn row28_a_settle_and_a_cancel_of_one_login_at_once_judge_it_once() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified");
    let good = w.item("a2");
    let (reached, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    w.m.logins.set_pause_for_test("judge:taken", reached.clone(), go.clone());
    let (ws, s1) = (w.clone(), sid.clone());
    let settle = tokio::spawn(async move { i22i_raw(&ws, &format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await });
    reached.notified().await; // the settle holds the login, its verdict pending
    let (wc, s2) = (w.clone(), sid.clone());
    let cancel = tokio::spawn(async move { i22i_raw(&wc, &format!("accounts/login/{s2}/cancel"), json!({})).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!cancel.is_finished(), "the cancel ran while the settle held the login");
    go.notify_one();
    let s = settle.await.unwrap();
    assert_eq!(s["outcome"]["payload"]["ok"], true, "{s}");
    let c = cancel.await.unwrap();
    assert!(c["outcome"]["payload"]["output"].as_str().unwrap_or("").contains("had already ended"), "{c}");
    assert_eq!(w.item("a2"), good);
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
}

/// Row 29: a login's own timer comes due while a settle of it is between
/// taking it and judging it: the timer finds it taken and does nothing; the
/// settle's verdict stands.
#[tokio::test]
async fn row29_a_timer_due_during_a_settle_does_not_judge_it_again() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.set_ttl_for_test(Duration::from_millis(150));
    w.m.logins.set_grace_for_test(Duration::from_millis(150));
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified");
    let good = w.item("a2");
    let (reached, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    w.m.logins.set_pause_for_test("judge:taken", reached.clone(), go.clone());
    let ws = w.clone();
    let settle = tokio::spawn(async move { i22i_raw(&ws, &format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await });
    reached.notified().await;
    tokio::time::sleep(Duration::from_millis(800)).await; // past TTL + grace: the timer is due
    go.notify_one();
    let s = settle.await.unwrap();
    assert_eq!(s["outcome"]["payload"]["ok"], true, "{s}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(w.item("a2"), good);
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
    assert!(w.words("a2").is_empty(), "{:?}", w.words("a2"));
}


/// Row 30 (found attacking round 5): interface B names interface A's LIVE
/// login as the one it replaces (`supersedes` is not authenticated: any
/// process of the user can read a session id). A's login ends; A's child
/// then lands the right account and A settles late (checked: verified).
/// B is then cancelled. B's cancel must not undo A's verified credential,
/// though A's login ENDED before B started: what counts is when it was
/// verified.
#[tokio::test]
async fn row30_a_login_superseded_by_another_interface_then_verified_is_not_undone_by_its_cancel() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let a = w.prepare("a2", Some("a2@x.test")).await;
    let sa = a["session_id"].as_str().unwrap().to_string();
    let b = w.call("accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test", "supersedes": sa })).await;
    let sb = b["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-a-late");
    let good = w.item("a2");
    let out = w.call(&format!("accounts/login/{sa}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "A's late login is checked and verified: {out}");
    let c = w.call(&format!("accounts/login/{sb}/cancel"), json!({})).await;
    assert!(c["output"].as_str().unwrap_or("").contains("another login's verified credential"), "{c}");
    assert_eq!(w.item("a2"), good, "A's verified credential is left as it is");
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
}


/// Row 31 (found attacking round 5): the same as row 23, with the wall clock
/// against it: the copied hold's start reads two hours AFTER login 1's
/// verification (a clock set back). The binding is by this home's order of
/// login events, not by a clock, so the cancel still does not own login 1's
/// verified credential.
#[tokio::test]
async fn row31_a_cancels_binding_holds_whatever_the_wall_clock_did() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-login-1");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    let good = w.item("a2");
    let other = "00000000-0000-4000-8000-000000000606";
    h["session_id"] = json!(other);
    h["started_ms"] = json!(h["started_ms"].as_i64().unwrap() + 2 * 3600 * 1000);
    std::fs::write(hf.with_file_name(format!("{other}.json")), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let m2 = manager_on(w.home(), &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(w.home()));
    let (addr2, hh) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(hh);
    let w2 = World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() };
    m2.logins.recover().await;
    let c = w2.call(&format!("accounts/login/{other}/cancel"), json!({})).await;
    assert!(c["output"].as_str().unwrap_or("").contains("another login's verified credential"), "{c}");
    assert_eq!(w.item("a2"), good);
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty());
}


/// Row 32: the home is handed to a second daemon WHILE a prepare takes its
/// snapshot (a slow keychain copy; `.lock` replaced; daemon 2 starts and
/// reads the home back). Daemon 1 re-checks ownership after the snapshot,
/// before its record: it refuses, saying why, and leaves nothing behind —
/// no hold anywhere, no parked copy, no pending note, the slot unchanged.
#[tokio::test]
async fn row32_a_handover_during_a_prepares_snapshot_refuses_and_leaves_nothing() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.recover().await;
    w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), 1500)));
    let before = w.picture("a2");
    let w1 = w.clone();
    let t = tokio::spawn(async move { i22i_raw(&w1, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::rename(dir.join(".lock"), dir.join(".lock.moved")).unwrap();
    let (m2, _w2) = i25i_second_daemon(w.home()).await;
    m2.logins.recover().await;
    let r1 = t.await.unwrap();
    assert_ne!(r1["outcome"]["type"], "success", "{r1}");
    let said = r1["outcome"].to_string();
    assert!(said.contains("was not started") && said.contains("another threads daemon serves the account logins"), "{said}");
    assert!(w.m.logins.held().await.is_empty() && m2.logins.held().await.is_empty(), "no hold anywhere");
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".json")).collect();
    assert!(left.is_empty(), "no record or pending note left: {left:?}");
    assert!(items_with_prefix(w.home(), "Claude Code-prelogin").is_empty(), "no parked copy left");
    assert_eq!(w.picture("a2"), before);
}


/// Row 33: a cancel waits on the account's gate (a settle of the same login
/// holds it, stopped before its verdict) while the home is handed to a
/// second daemon. When the cancel gets the gate it re-checks ownership and
/// does not act; the settle's verified credential stays, and the second
/// daemon's read-back copy of the hold, when it ends, keeps it too.
#[tokio::test]
async fn row33_a_cancel_that_waited_on_the_gate_through_a_handover_does_not_act() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified");
    let good = w.item("a2");
    let (reached, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    w.m.logins.set_pause_for_test("judge:taken", reached.clone(), go.clone());
    let (ws, s1) = (w.clone(), sid.clone());
    let settle = tokio::spawn(async move { i22i_raw(&ws, &format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await });
    reached.notified().await;
    let (wc, s2) = (w.clone(), sid.clone());
    let cancel = tokio::spawn(async move { i22i_raw(&wc, &format!("accounts/login/{s2}/cancel"), json!({})).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::rename(dir.join(".lock"), dir.join(".lock.moved")).unwrap();
    let (m2, _w2) = i25i_second_daemon(w.home()).await;
    m2.logins.set_ttl_for_test(Duration::from_millis(100));
    m2.logins.set_grace_for_test(Duration::from_millis(100));
    m2.logins.recover().await;
    go.notify_one();
    let _ = settle.await.unwrap();
    let c = cancel.await.unwrap();
    assert_eq!(c["outcome"]["payload"]["cancelled"], false, "the cancel acted after the handover: {c}");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(w.item("a2"), good, "the verified credential stays");
    assert!(items_with_prefix(w.home(), "Claude Code-retired").is_empty(), "nothing was retired");
}

/// Row 34: row 30's path, then the verified credential is refreshed (the CLI
/// rewrites the item when it refreshes its token; the account is unchanged).
/// The binding protects a HASH, so does B's cancel still leave it?
#[tokio::test]
async fn row34_a_refreshed_verified_credential_and_the_other_logins_cancel() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let a = w.prepare("a2", Some("a2@x.test")).await;
    let sa = a["session_id"].as_str().unwrap().to_string();
    let b = w.call("accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test", "supersedes": sa })).await;
    let sb = b["session_id"].as_str().unwrap().to_string();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-a-late");
    let out = w.call(&format!("accounts/login/{sa}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-a-late-then-refreshed");
    let good = w.item("a2");
    let c = w.call(&format!("accounts/login/{sb}/cancel"), json!({})).await;
    eprintln!("I25I-C cancel: {}", c.to_string().chars().take(300).collect::<String>());
    eprintln!("I25I-C item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I25I-C retired: {:?}  words: {:?}", items_with_prefix(w.home(), "Claude Code-retired"), w.words("a2"));
    assert_eq!(w.item("a2"), good, "a refreshed verified credential was undone by the other login's cancel");
}


/// Row 35: row 23's copied hold, with its `seq` hand-edited high.
#[tokio::test]
async fn row35_a_copied_hold_with_a_hand_edited_seq() {
    let w = World::new(&[("a2", Some("a2@x.test"))]).await;
    let p = w.prepare("a2", Some("a2@x.test")).await;
    let sid = p["session_id"].as_str().unwrap().to_string();
    let hf = i22i_hold_file(w.home(), &sid);
    let mut h: Value = serde_json::from_slice(&std::fs::read(&hf).unwrap()).unwrap();
    land(w.home(), &w.slot("a2"), "a2@x.test", "verified-by-login-1");
    let out = w.call(&format!("accounts/login/{sid}/settle"), json!({ "exit_code": 0 })).await;
    assert_eq!(out["ok"], true, "{out}");
    let good = w.item("a2");
    let other = "00000000-0000-4000-8000-000000002525";
    h["session_id"] = json!(other);
    h["seq"] = json!(u64::MAX - 1);
    std::fs::write(hf.with_file_name(format!("{other}.json")), serde_json::to_vec(&h).unwrap()).unwrap();
    w.m.logins.release_home_for_test();
    let (m2, w2) = i25i_second_daemon(w.home()).await;
    m2.logins.recover().await;
    let c = w2.call(&format!("accounts/login/{other}/cancel"), json!({})).await;
    eprintln!("I25I-D cancel: {}", c.to_string().chars().take(300).collect::<String>());
    eprintln!("I25I-D item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I25I-D retired: {:?}  words: {:?}", items_with_prefix(w.home(), "Claude Code-retired"), m2.account_unavailable_reasons("a2").unwrap_or_default());
    assert_eq!(w.item("a2"), good, "a hand-edited seq lets a copied hold's cancel undo a verified login");
    // And the next login after that read-back: does the order still work?
    let r = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I25I-D next prepare: {}", r["outcome"]["type"]);
    assert!(r["outcome"]["payload"]["session_id"].is_string(), "the next login starts: {r}");
    if let Some(s) = r["outcome"]["payload"]["session_id"].as_str() {
        land(w.home(), &w.slot("a2"), "a2@x.test", "next-login");
        let r = i22i_raw(&w2, &format!("accounts/login/{s}/settle"), json!({ "exit_code": 0 })).await;
        eprintln!("I25I-D next settle: {} {}", r["outcome"]["type"], r["outcome"].to_string().chars().take(200).collect::<String>());
        assert_eq!(r["outcome"]["type"], "success", "the next login's settle answers (no panic): {r}");
    }
}


// ── The state table, as data: every row is run ─────────────────────────────

/// **THE STATE TABLE OF A HOLD** (the L30 report, Rounds 4 and 5), row by
/// row, with the tests that run each row. `every_row_of_the_state_table_has_its_tests`
/// fails if a row has no test or a named test does not exist, so the table
/// and the tests cannot drift apart.
const STATE_TABLE: &[(u32, &str, &[&str])] = &[
    (1, "None × prepare", &["r30_prepare_names_the_command_and_snapshots_first_and_settle_settles_once"]),
    (2, "Live × prepare, same account, another interface", &["l30i_f1_a_second_interface_is_refused_and_the_first_login_is_still_judged", "login_flow::a_second_prepare_is_refused_unless_it_replaces_its_own_and_two_accounts_may_run_at_once"]),
    (3, "Live/Late × prepare, supersedes its own", &["login_flow::a_second_prepare_is_refused_unless_it_replaces_its_own_and_two_accounts_may_run_at_once"]),
    (4, "Late × prepare, another interface (Expire)", &["i23i_a_replayed_hold_then_a_new_login_in_the_late_window", "cell_late_hold_with_a_crossed_grant_is_put_back_when_a_new_login_starts"]),
    (5, "any × prepare, another account", &["g6_two_accounts_in_flight_a_crossing_on_one_never_touches_the_other"]),
    (6, "Live/Late × settle", &["g1_a_crossed_daemon_login_is_refused_and_reverted_byte_for_byte", "g2_a_matching_daemon_login_passes_and_its_last_act_clears_the_stale_flags", "g3_an_unreadable_identity_is_refused_left_in_place_and_marked", "g4_a_login_that_lands_nowhere_checked_is_refused_not_passed", "g5_a_crossed_credential_landed_before_a_non_zero_exit_is_still_reverted", "l30i_f3_a_credential_landing_after_the_hold_is_still_judged"]),
    (7, "Live/Late × cancel (Abandon)", &["r30_a_cancel_after_a_crossed_credential_landed_reverts_it", "l30i_f7_esc_mid_exchange_of_a_new_account_puts_back_what_landed", "cell_a_cancel_whose_revert_is_incomplete_marks_the_account"]),
    (8, "Live × TTL", &["l30i_f3_a_credential_landing_after_the_hold_is_still_judged"]),
    (9, "Late × TTL+GRACE / sweep (Expire)", &["cell_an_unsettled_hold_with_nothing_landed_ends_without_a_trace", "cell_an_unsettled_hold_whose_right_grant_landed_keeps_it", "l30i_f2_a_hold_read_back_after_a_restart_ends_by_itself", "i23i_an_unsettled_hold_that_ends_unreadable_is_marked", "cell_a_sweep_applies_its_outcome", "i23i_an_incomplete_revert_at_expiry_is_marked"]),
    (10, "Live/Late × daemon restart", &["l30i_f2_a_daemon_restart_between_prepare_and_settle_still_judges_and_cleans_up"]),
    (11, "Ended × record back with its tombstone", &["i22i_a_replayed_hold_never_undoes_a_verified_login"]),
    (12, "Ended × record back without its tombstone", &["a_hold_restored_without_its_tombstone_keeps_the_verified_login", "i23i_a_replayed_hold_then_a_new_login_while_it_is_live", "i23i_a_replayed_hold_a_new_login_then_esc"]),
    (13, "Ended × settle or cancel again", &["l30i_f3_a_crossed_grant_after_the_login_ended_is_retired_and_flagged", "cell_a_late_unreadable_grant_after_the_end_is_left_and_marked"]),
    (14, "None × settle of an unknown id", &["r30_prepare_names_the_command_and_snapshots_first_and_settle_settles_once", "r30_a_cancel_after_a_crossed_credential_landed_reverts_it"]),
    (15, "Live/Late × clock set back", &["i22i_a_hold_ends_when_its_refusal_says_after_a_clock_change"]),
    (16, "Live/Late × clock forward / old record", &["i23i_a_hand_edited_hold_a_day_old"]),
    (17, "Stray × a second daemon on the home", &["a_second_daemon_on_one_home_does_not_act_on_the_first_ones_logins", "i22i_two_daemons_on_one_home_never_undo_a_verified_login"]),
    (18, "Stray × the owner dies", &["a_second_daemon_on_one_home_does_not_act_on_the_first_ones_logins"]),
    (19, "any × a judgment killed before its tombstone", &["a_hold_restored_without_its_tombstone_keeps_the_verified_login"]),
    (20, "Live/Late × a record edited by hand", &["i23i_a_hold_naming_another_account", "i24i_a_crossed_hold_renamed_to_another_account", "i24i_a_hold_with_its_want_edited"]),
    (21, "None × N prepares for one account at once", &["i24i_two_prepares_at_once", "i24i_race_rates", "row21_a_prepare_stopped_after_its_check_holds_off_a_second_one", "row21_eight_prepares_at_once_give_exactly_one_login"]),
    (22, "Judging × prepare, same account", &["row22_a_prepare_during_a_settle_waits_for_its_verdict"]),
    (23, "Live B × cancel of A (another login of the slot)", &["row23_a_cancel_never_undoes_another_logins_verified_credential", "i24i_race_then_the_second_hold_runs_out"]),
    (24, "Stray × a second daemon after the lock file is replaced or removed", &["i24i_a_replaced_lock_file_and_two_owners", "row24_a_removed_lock_file_is_taken_again_by_its_owner", "row24_a_replaced_lock_file_leaves_exactly_one_owner"]),
    (25, "None × killed after the copy, before the record", &["row25_a_prepare_killed_after_its_copy_leaves_no_orphan"]),
    (26, "Live/Late × killed half-way through a revert", &["row26_a_revert_killed_half_way_is_finished_by_the_next_owner"]),
    (27, "any × prepares for two accounts at once", &["row27_prepares_for_two_accounts_at_once_both_hold"]),
    (28, "Live × settle and cancel of one login at once", &["row28_a_settle_and_a_cancel_of_one_login_at_once_judge_it_once"]),
    (29, "Judging × its own timer comes due", &["row29_a_timer_due_during_a_settle_does_not_judge_it_again"]),
    (30, "Live A × prepare by B naming A (supersedes), then A verified late, then B cancelled", &["row30_a_login_superseded_by_another_interface_then_verified_is_not_undone_by_its_cancel"]),
    (31, "Live B × cancel of B after A was verified, wall clock against it", &["row31_a_cancels_binding_holds_whatever_the_wall_clock_did"]),
    (32, "Preparing × the home handed to a second daemon during the snapshot", &["row32_a_handover_during_a_prepares_snapshot_refuses_and_leaves_nothing", "i25i_a_handover_during_a_prepare_leaves_a_crossed_grant_unjudged", "i25i_b_handover_during_a_prepare_then_a_cancel_undoes_the_right_account"]),
    (33, "a cancel waiting on the gate × the home handed over meanwhile", &["row33_a_cancel_that_waited_on_the_gate_through_a_handover_does_not_act"]),
    (34, "Live B (forged supersedes) × cancel after A was verified and its token refreshed", &["row34_a_refreshed_verified_credential_and_the_other_logins_cancel"]),
    (35, "Stray × a record with a hand-edited order number", &["row35_a_copied_hold_with_a_hand_edited_seq"]),
];

#[test]
fn every_row_of_the_state_table_has_its_tests() {
    let here = include_str!("daemon_login_guard.rs");
    let flow = include_str!("login_flow.rs");
    let mut missing = Vec::new();
    for (n, (row, what, tests)) in STATE_TABLE.iter().enumerate() {
        assert_eq!(*row as usize, n + 1, "the rows are numbered 1..: row {row} is out of place");
        assert!(!tests.is_empty(), "row {row} ({what}) has no test");
        for t in *tests {
            let (src, name) = match t.split_once("::") {
                Some(("login_flow", name)) => (flow, name),
                _ => (here, *t),
            };
            if !src.contains(&format!("async fn {name}(")) && !src.contains(&format!("fn {name}(")) {
                missing.push(format!("row {row} ({what}): {t}"));
            }
        }
    }
    assert!(missing.is_empty(), "the state table names tests that do not exist:\n  {}", missing.join("\n  "));
}

// ── A home handed over during a prepare (the third narrow check's attacks) ──

fn i25i_w2(m2: &ThreadManager, addr2: SocketAddr) -> World {
    World { tmp: tempfile::tempdir().unwrap(), m: m2.clone(), addr: addr2, dead: Arc::default() }
}

async fn i25i_second_daemon(home: &Path) -> (ThreadManager, World) {
    let m2 = manager_on(home, &["a2"]);
    m2.logins.set_keychain_for_test(keychain_at(home));
    let (addr2, hh) = threads::chassis::serve(Arc::new(m2.clone()), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    std::mem::forget(hh);
    let w2 = i25i_w2(&m2, addr2);
    (m2, w2)
}

/// A handover during a prepare (the home's `.lock` is replaced and a second daemon starts WHILE
/// the first daemon's prepare is in its snapshot (a slow keychain copy). The
/// first daemon checked ownership before the snapshot and never again: it
/// records the hold in a home it no longer owns and hands the login out.
/// A crossed grant then lands: who judges it?
#[tokio::test]
async fn i25i_a_handover_during_a_prepare_leaves_a_crossed_grant_unjudged() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.recover().await;
    w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), 1500)));
    let before = w.item("a2");
    let w1 = w.clone();
    let t = tokio::spawn(async move { i22i_raw(&w1, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::rename(dir.join(".lock"), dir.join(".lock.moved-by-i25i")).unwrap();
    let (m2, _w2) = i25i_second_daemon(w.home()).await;
    m2.logins.recover().await; // daemon 2 starts: owns the home and reads it back
    eprintln!("I25I-A daemon 2 held at its start: {:?}", m2.logins.held().await);
    let r1 = t.await.unwrap();
    eprintln!("I25I-A daemon 1 prepare: {} {}", r1["outcome"]["type"], r1["outcome"].to_string().chars().take(160).collect::<String>());
    let Some(s1) = r1["outcome"]["payload"]["session_id"].as_str() else {
        eprintln!("I25I-A daemon 1 refused its prepare: the cell holds");
        return;
    };
    eprintln!("I25I-A hold record on disk: {}", i22i_hold_file(w.home(), s1).exists());
    // The interface runs the login; the consent page is answered as b2.
    land(w.home(), &w.slot("a2"), "b2@x.test", "crossed");
    let crossed = w.item("a2");
    let r = i22i_raw(&w, &format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
    eprintln!("I25I-A daemon 1 settle: {} {}", r["outcome"]["type"], r["outcome"].to_string().chars().take(200).collect::<String>());
    eprintln!("I25I-A daemon 2 held: {:?}", m2.logins.held().await);
    m2.logins.sweep().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let slot_now = w.item("a2");
    eprintln!("I25I-A slot is the crossed grant: {}  is the pre-login one: {}", slot_now == crossed, slot_now == before);
    eprintln!("I25I-A words on a2: daemon1 {:?} daemon2 {:?}", w.words("a2"), m2.account_unavailable_reasons("a2").unwrap_or_default());
    eprintln!("I25I-A parked copies: {:?}", items_with_prefix(w.home(), "Claude Code-prelogin"));
    let marked = !w.words("a2").is_empty() || !m2.account_unavailable_reasons("a2").unwrap_or_default().is_empty();
    assert!(!(slot_now == crossed && !marked), "a crossed grant stays in a2's slot, judged by nobody and unmarked");
}

/// The same handover, then daemon 2 (the owner) prepares a login for
/// the same account (it never read daemon 1's late hold), the right account
/// lands for daemon 1's interface, daemon 1's settle is refused, and daemon
/// 2's login is cancelled (Esc, or the interface's code-wait timeout).
#[tokio::test]
async fn i25i_b_handover_during_a_prepare_then_a_cancel_undoes_the_right_account() {
    let w = Arc::new(World::new(&[("a2", Some("a2@x.test"))]).await);
    w.m.logins.recover().await;
    w.m.logins.set_keychain_for_test(Arc::new(SlowCopy(keychain_at(w.home()), 1500)));
    let w1 = w.clone();
    let t = tokio::spawn(async move { i22i_raw(&w1, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    let dir = w.home().join("accounts").join(".login-holds");
    std::fs::rename(dir.join(".lock"), dir.join(".lock.moved-by-i25i")).unwrap();
    let (m2, w2) = i25i_second_daemon(w.home()).await;
    m2.logins.recover().await;
    let r1 = t.await.unwrap();
    let Some(s1) = r1["outcome"]["payload"]["session_id"].as_str().map(str::to_string) else {
        eprintln!("I25I-B daemon 1 refused its prepare: the cell holds");
        return;
    };
    let r2 = i22i_raw(&w2, "accounts/login/prepare", json!({ "account": "a2", "email": "a2@x.test" })).await;
    eprintln!("I25I-B daemon 2 prepare for a2 while daemon 1's login is out: {}", r2["outcome"]["type"]);
    let Some(s2) = r2["outcome"]["payload"]["session_id"].as_str().map(str::to_string) else {
        eprintln!("I25I-B daemon 2 refused: one login for a2");
        return;
    };
    land(w.home(), &w.slot("a2"), "a2@x.test", "right-account-by-interface-1");
    let good = w.item("a2");
    let r = i22i_raw(&w, &format!("accounts/login/{s1}/settle"), json!({ "exit_code": 0 })).await;
    eprintln!("I25I-B daemon 1 settle: {} {}", r["outcome"]["type"], r["outcome"].to_string().chars().take(160).collect::<String>());
    let c = w2.call(&format!("accounts/login/{s2}/cancel"), json!({})).await;
    eprintln!("I25I-B daemon 2 cancel: {}", c.to_string().chars().take(300).collect::<String>());
    eprintln!("I25I-B item still the right-account login: {}", w.item("a2") == good);
    eprintln!("I25I-B item now: {:?}", w.item("a2").map(|b| String::from_utf8_lossy(&b).to_string()));
    eprintln!("I25I-B retired: {:?}", items_with_prefix(w.home(), "Claude Code-retired"));
    eprintln!("I25I-B words on a2: {:?} / {:?}", w.words("a2"), m2.account_unavailable_reasons("a2").unwrap_or_default());
    assert_eq!(w.item("a2"), good, "the right account's login was undone by the other daemon's cancel");
}

