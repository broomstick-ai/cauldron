//! **#30, END TO END: THE BUILT FACE RUNS THE LOGIN; A REAL DAEMON GUARDS IT.**
//!
//! The built `tui` binary, driven headlessly by `--dump --keys` (with the
//! driver's `wait:` and `snap` steps, so one run prints every step of the
//! modal), against a REAL threads daemon's arms: the `threads` crate's own
//! manager and chassis, in this process, on `127.0.0.1:0`, with a scratch
//! data dir. Its login guard reads a file-backed keychain and asks a
//! file-backed identity "server" (`services/threads/tests/it/support/
//! fake_login.rs`), never the real ones. The face runs the REAL
//! `add-account` (the daemon's `<data dir>/scripts/` copy), which runs the
//! fake `claude` from `tests/fixtures/login/` on the PATH the face was given:
//! a URL, a code read from stdin, a credential written as a file into that
//! same keychain directory. Nothing reaches the network, a browser or the
//! real keychain (every `security` the script runs is the file-backed fake,
//! and the daemon's own reads are file reads).
//!
//! - **E1** a re-login of an account that signs in as its own address:
//!   every step on screen, the daemon verifies it, the new credential stays.
//! - **E2** the consent page answered as ANOTHER account: the daemon refuses,
//!   reverts the slot byte for byte, parks the other grant; the modal says so.
//! - **E3** Esc while the code is awaited: the script is gone, the daemon's
//!   hold is settled, the slot is untouched.
//!
//! An older interface against this daemon (`accounts/login/begin`) is
//! `services/threads/tests/it/daemon_login_guard.rs` `r30_…`; this face
//! against an older daemon is `accounts_live::g4_an_older_daemon_…` and the
//! report's check against the published 0.1.18 `threads`.

#[path = "../../../../services/threads/tests/it/support/fake_login.rs"]
mod fake_login;
#[path = "../../../../services/threads/tests/it/support/keychain.rs"]
mod keychain;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::login_fixture::{fakes, repo};

const ANN: &str = "ann@example.com";

struct Daemon {
    _rt: tokio::runtime::Runtime,
    tmp: tempfile::TempDir,
    port: u16,
    m: threads::ThreadManager,
}

impl Daemon {
    fn home(&self) -> &Path {
        self.tmp.path()
    }
    fn slot(&self, a: &str) -> PathBuf {
        self.home().join("accounts").join(a)
    }
    fn item(&self, a: &str) -> Option<String> {
        std::fs::read_to_string(self.home().join(fake_login::KC).join(fake_login::service_of(&self.slot(a)))).ok()
    }
    fn picture(&self, a: &str) -> Vec<Option<Vec<u8>>> {
        let f = |n: &str| std::fs::read(self.slot(a).join(n)).ok();
        vec![self.item(a).map(String::into_bytes), f(".claude.json"), f("login-hint")]
    }
}

/// A real daemon over a scratch home where `ann@example.com` is registered
/// and signed in as itself (an "old" grant).
fn daemon() -> Daemon {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    keychain::install();
    fake_login::install_identity_seam();
    // The daemon's data dir holds the `add-account` the face runs, so it
    // must pass the face's trust check: see `trusted_scratch`.
    let tmp = tempfile::tempdir_in(crate::login_fixture::trusted_scratch()).unwrap();
    let home = tmp.path().to_path_buf();
    let kc = fake_login::keychain_at(&home);
    std::fs::create_dir_all(home.join("scripts")).unwrap();
    let script = home.join("scripts/add-account");
    crate::login_fixture::copy_guarded_add_account(&script);
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The registry step runs the fake `threads`, never this test binary.
    threads::helpers::set_threads_bin_for_test(Some(fakes().join("threads")));
    let slot = home.join("accounts").join(ANN);
    fake_login::land(&home, &slot, ANN, "old-grant");
    let mut accounts = BTreeMap::new();
    accounts.insert(ANN.to_string(), slot.to_string_lossy().to_string());
    let m = threads::build_manager(threads::Config {
        data_dir: Some(home.to_string_lossy().to_string()),
        accounts,
        calibrate: false,
        edge_poll: false,
        probe_interval_secs: 0,
        ..Default::default()
    })
    .unwrap();
    m.logins.set_keychain_for_test(kc);
    let (addr, h) = rt.block_on(threads::chassis::serve(Arc::new(m.clone()), "127.0.0.1:0".parse().unwrap())).unwrap();
    std::mem::forget(h);
    assert!(!tui::cauldron::live::PROD_PORTS.contains(&addr.port()));
    // A scratch listener this process bound: granted to the isolated face
    // it launches, as every fake daemon here is.
    env::egress::grant_addr(addr).expect("grant the scratch daemon's port");
    Daemon { _rt: rt, tmp, port: addr.port(), m }
}

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!("login-in-face-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A cauldron root with a `prod` environment whose threads is the daemon.
fn root_declaring(port: u16) -> PathBuf {
    let root = scratch("root");
    std::fs::create_dir_all(root.join("services")).unwrap();
    std::fs::create_dir_all(root.join("data").join("prod")).unwrap();
    std::fs::write(
        root.join("services").join("threads.toml"),
        format!(
            "name = \"threads\"\nkind = \"daemon\"\nregisters = false\nprobe = \"connect\"\n\
             [launch]\naddr = \"127.0.0.1:{port}\"\n\
             [build]\nartifact = \"/usr/bin/true\"\nbin = \"true\"\n"
        ),
    )
    .unwrap();
    root
}

/// The keys to `+ add account` on Claude Code, then the address and Enter.
pub const TO_ADD_ANN: &str = "down down enter a n n @ e x a m p l e . c o m enter";

/// **THE BUILT FACE, DRIVEN.** `--dump` on Config › Accounts with Claude
/// Code's band open, pointed at the daemon, with the fakes first on its PATH.
/// Returns (exit code, stdout: the `snap` frames then the last, stderr).
fn drive(d: &Daemon, keys: &str, extra: &[(&str, &str)]) -> (Option<i32>, String, String) {
    let root = root_declaring(d.port);
    let home = scratch("home");
    let mut c = crate::face::Face::new(&scratch("face"));
    c.args(["--cauldron", "--dump", "--env", "prod", "--tab", "accounts", "--settings", "accounts/claude_code", "--size", "120x50", "--settle", "8000", "--keys", keys])
        .env("HOME", &home)
        .env("CAULDRON_HOME", &root)
        .env_remove("CAULDRON_ENV")
        .env("TUI_THREADS_CHASSIS_PORT", d.port.to_string())
        .env("TUI_THREADS_PORT", d.port.to_string())
        .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", fakes().display()))
        .env("FAKE_KEYCHAIN_DIR", d.home().join(fake_login::KC))
        .env("FAKE_LOG", d.home().join("fake.log"));
    for (k, v) in extra {
        c.env(k, v);
    }
    let out = c.output().expect("the face runs");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The frame's words with the box drawing taken out. When a modal is open,
/// only its inner column (`┃ │ … │ ┃`), so the page behind it cannot bleed
/// into a sentence the modal wraps; its title line is kept too.
fn flat(s: &str) -> String {
    let words = |t: &str| t.chars().map(|c| if "│┃╭╮╰╯━─┏┓┗┛▀▸▾".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if !s.contains("┃ │") {
        return words(s);
    }
    let mut out = Vec::new();
    for line in s.lines() {
        if let Some(i) = line.find("┏ ") {
            out.push(words(&line[i..]));
        } else if let Some(i) = line.find("┃ │") {
            let inner = &line[i + "┃ │".len()..];
            let inner = inner.find("│ ┃").map_or(inner, |j| &inner[..j]);
            out.push(words(inner));
        }
    }
    out.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The `snap` frames, in order.
fn snaps(out: &str) -> Vec<String> {
    out.split("── snap ").skip(1).map(|s| s.to_string()).collect()
}

fn keep(name: &str, out: &str) {
    if let Some(dir) = std::env::var_os("LOGIN_IN_FACE_KEEP") {
        let _ = std::fs::write(PathBuf::from(dir).join(name), out);
    }
}

/// **E1**: a re-login of `ann@example.com` driven through the built face.
/// Every step is on screen in turn — the snapshot asked, the script running
/// (named), the address and the code field, the exchange — and the daemon
/// verifies the result with the "server", so the modal ends signed in, the
/// new grant is in the slot, and nothing is parked.
#[test]
fn e1_the_built_face_runs_the_login_and_the_daemon_verifies_it() {
    let d = daemon();
    let old = d.item(ANN).expect("ann starts signed in");
    let keys = format!("{TO_ADD_ANN} snap wait:6000 snap paste:abc#def snap enter wait:8000 snap");
    let (code, out, err) = drive(&d, &keys, &[("TUI_LOGIN_URL_SECS", "20")]);
    keep("e1.txt", &out);
    assert_eq!(code, Some(0), "stderr: {err}\n{out}");
    let s: Vec<String> = snaps(&out).iter().map(|f| flat(f)).collect();
    assert_eq!(s.len(), 4, "{out}");
    assert!(s[0].contains("Log in ann@example.com") && s[0].contains("step 1 of 4"), "{}", s[0]);
    assert!(s[1].contains("step 3 of 4: open this address and sign in") && s[1].contains("https://claude.example.test/oauth/authorize"), "{}", s[1]);
    assert!(s[1].contains("the login script says:"), "{}", s[1]);
    assert!(s[2].contains("›") && !s[2].contains("abc#def"), "the pasted code is drawn as dots: {}", s[2]);
    assert!(s[3].contains("signed in as ann@example.com: the threads daemon checked it with the server"), "{}", s[3]);
    let now = d.item(ANN).expect("a credential");
    assert_ne!(now, old, "the new grant is in the slot");
    assert!(now.starts_with("tok|ann@example.com|"), "{now}");
    assert!(fake_login::items_with_prefix(d.home(), "Claude Code-prelogin").is_empty(), "the snapshot was dropped");
    let log = std::fs::read_to_string(d.home().join("fake.log")).unwrap_or_default();
    assert!(log.contains("claude auth login --claudeai --email ann@example.com"), "{log}");
    assert!(log.lines().filter(|l| l.starts_with("security")).all(|l| l.starts_with("security find-generic-password")), "{log}");
    assert!(!log.contains("abc#def"), "{log}");
}

/// **E2**: the consent page answered as `bob@example.com` for ann's slot.
/// The script itself is content (a distinct account, registered), but the
/// daemon asks who the slot now is, refuses, puts ann's old grant back byte
/// for byte and parks bob's; the modal says exactly that.
#[test]
fn e2_a_login_as_another_account_is_refused_and_reverted_by_the_daemon() {
    let d = daemon();
    let before = d.picture(ANN);
    let keys = format!("{TO_ADD_ANN} wait:6000 paste:abc#def enter wait:8000 snap");
    let (code, out, err) = drive(&d, &keys, &[("TUI_LOGIN_URL_SECS", "20"), ("FAKE_CLAUDE_AS", "bob@example.com")]);
    keep("e2.txt", &out);
    assert_eq!(code, Some(0), "stderr: {err}\n{out}");
    let last = flat(snaps(&out).last().expect("a snap"));
    assert!(last.contains("not signed in") && last.contains("wanted ann@example.com, got b•••@e•••") && last.contains("Reverted"), "{last}");
    assert_eq!(d.picture(ANN), before, "ann's slot is back, byte for byte");
    let retired = fake_login::items_with_prefix(d.home(), "Claude Code-retired.");
    assert_eq!(retired.len(), 1, "bob's grant is parked: {retired:?}");
}

/// **E3**: Esc while the code is awaited. The face stops the script and
/// cancels; the daemon settles its hold (nothing landed: the slot is as it
/// was) and holds no login afterwards.
#[test]
fn e3_esc_while_the_code_is_awaited_leaves_the_slot_and_the_daemon_clean() {
    let d = daemon();
    let before = d.picture(ANN);
    let keys = format!("{TO_ADD_ANN} wait:6000 snap esc wait:1500 snap");
    let (code, out, err) = drive(&d, &keys, &[("TUI_LOGIN_URL_SECS", "20")]);
    keep("e3.txt", &out);
    assert_eq!(code, Some(0), "stderr: {err}\n{out}");
    let s: Vec<String> = snaps(&out).iter().map(|f| flat(f)).collect();
    assert!(s[0].contains("step 3 of 4"), "{}", s[0]);
    assert!(!s[1].contains("Log in ann@example.com"), "the modal is closed: {}", s[1]);
    assert!(s[1].contains("login cancelled"), "{}", s[1]);
    let t0 = std::time::Instant::now();
    while !d._rt.block_on(d.m.logins.list()).is_empty() {
        assert!(t0.elapsed() < std::time::Duration::from_secs(10), "the daemon still holds the login");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(d.picture(ANN), before);
    assert!(fake_login::items_with_prefix(d.home(), "Claude Code-prelogin").is_empty());
}

/// What the sandbox the old daemon runs in denies: running the real
/// `security` at all, and any network but loopback. Whatever the published
/// binary would do at boot, it cannot reach the keychain or the outside.
const OLD_DAEMON_SANDBOX: &str = "(version 1)(allow default)(deny process-exec (literal \"/usr/bin/security\"))(deny network-outbound)(allow network-outbound (remote ip \"localhost:*\"))(allow network-outbound (remote unix-socket))";

/// **E4: THIS FACE AGAINST THE PUBLISHED 0.1.18 `threads`** — the daemon
/// that still runs the login itself and has no `accounts/login/prepare`.
/// Run only when `CAULDRON_OLD_THREADS` names that binary (it is not built
/// here; the release's `libexec/threads`). The old daemon runs under
/// `sandbox-exec` (no `security`, no network but loopback) with a scratch
/// HOME and store. Asked `prepare`, it answers `unknown_method` at once; and
/// the built face, pointed at it, says in its modal that the daemon is older
/// and what to do, and runs nothing.
#[test]
fn e4_this_face_against_the_published_0_1_18_daemon_says_it_is_older_at_once() {
    let Some(old) = std::env::var_os("CAULDRON_OLD_THREADS") else {
        eprintln!("e4: CAULDRON_OLD_THREADS names no binary; skipped (the fake's unknown_method stands in: accounts_live::g4_an_older_daemon_…)");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let log = std::fs::File::create(tmp.path().join("old-daemon.log")).unwrap();
    let mut child = std::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(OLD_DAEMON_SANDBOX)
        .arg(&old)
        .env_clear()
        .env("HOME", tmp.path())
        .env("USER", "nobody-test")
        .env("PATH", "/usr/bin:/bin")
        .env("THREADS_HOME", &store)
        .env("THREADS_CONFIG", tmp.path().join("no-config.toml"))
        .env("THREADS_CHASSIS_PORT", port.to_string())
        .env("THREADS_CLAUDE_BIN", "/usr/bin/false")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .expect("the old daemon starts");
    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let pid = child.id();
    let t0 = std::time::Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Ok(Some(st)) = child.try_wait() {
            panic!("the old daemon exited {st}: {}", std::fs::read_to_string(tmp.path().join("old-daemon.log")).unwrap_or_default());
        }
        assert!(t0.elapsed() < std::time::Duration::from_secs(30), "the old daemon never listened");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _guard = Kill(child);

    // The wire: `prepare` is unknown to it, said at once.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (code, took) = rt.block_on(async {
        use futures_util::{SinkExt, StreamExt};
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await.expect("ws");
        let (mut wr, mut rd) = ws.split();
        let t = std::time::Instant::now();
        wr.send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"request","id":"r1","method":"accounts/login/prepare","params":{"account": ANN}}).to_string().into(),
        ))
        .await
        .unwrap();
        loop {
            let m = tokio::time::timeout(std::time::Duration::from_secs(10), rd.next()).await.expect("an answer within 10 s").unwrap().unwrap();
            let tokio_tungstenite::tungstenite::Message::Text(t2) = m else { continue };
            let f: serde_json::Value = serde_json::from_str(&t2).unwrap();
            if f["type"] == "response" && f["correlate"] == "r1" {
                let o = &f["outcome"];
                return (o["code"].as_str().or(o["refusal"]["code"].as_str()).unwrap_or("").to_string() + " " + &o.to_string(), t.elapsed());
            }
        }
    });
    assert!(code.starts_with("unknown_method"), "{code}");
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");

    // The built face, pointed at it.
    let root = root_declaring(port);
    let home = scratch("home-old");
    let mut c = crate::face::Face::new(&scratch("face-old"));
    c.args(["--cauldron", "--dump", "--env", "prod", "--tab", "accounts", "--settings", "accounts/claude_code", "--size", "120x50", "--settle", "8000", "--keys", &format!("{TO_ADD_ANN_EMPTY} wait:3000 snap")])
        .env("HOME", &home)
        .env("CAULDRON_HOME", &root)
        .env_remove("CAULDRON_ENV")
        .env("TUI_THREADS_CHASSIS_PORT", port.to_string())
        .env("TUI_THREADS_PORT", port.to_string())
        .env(env::egress::ALLOW_ENV, format!("127.0.0.1:{port}@{pid}"))
        .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", fakes().display()));
    let out = c.output().expect("the face runs");
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    keep("e4.txt", &s);
    assert_eq!(out.status.code(), Some(0), "stderr: {}\n{s}", String::from_utf8_lossy(&out.stderr));
    let last = flat(snaps(&s).last().expect("a snap"));
    assert!(last.contains("this threads daemon is older than this interface") && last.contains("--replace-running") && last.contains("claude-accounts login"), "{last}");
}

/// The keys to `+ add account` when the daemon lists no account yet.
pub const TO_ADD_ANN_EMPTY: &str = "down enter a n n @ e x a m p l e . c o m enter";
