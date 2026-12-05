//! **BEFORE A ROLLBACK, EVERY LOCAL THREAD GOES BACK TO
//! CLAUDE — BY COMMAND, NOT BY MEMORY.** Against the REAL binary.
//!
//! A daemon without local support does not park a `local:` thread: it
//! re-places it on a Claude account and sends its prompt to Anthropic
//! (measured on an earlier release). Nothing can be done to that binary, so the
//! new one makes the rollback safe from its own side:
//!
//! - `threads local-threads` says exactly that, and exits 3 while any thread
//!   is local;
//! - `threads local-threads --resource claude_code` (old flag `--to-claude`) moves every one back to the Claude
//!   model and account it left (`threads.claude_model`, `claude_account`),
//!   through the running daemon, prints counts, and is idempotent;
//! - `--park-for-rollback` is refused with the reason;
//! - at boot the daemon writes `local-threads-at-stop.json` as `running`, and
//!   at every clean stop as `stopped` with the count, so the rollback step can
//!   read what the stop left.
//!
//! Throwaway everything: a temp data dir, a kernel-chosen port, two fake
//! accounts (empty directories, no login), the stub `claude`. No turn runs.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::{connect_async, tungstenite::Message};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Daemon {
    child: Child,
    port: u16,
    cfg: PathBuf,
    data: PathBuf,
    log: PathBuf,
    scratch: PathBuf,
}

impl Daemon {
    async fn boot(scratch: &Path) -> Daemon {
        let port = free_port();
        let data = scratch.join("threads-home");
        std::fs::create_dir_all(&data).unwrap();
        let mut accounts = String::new();
        for a in ["aa", "bb"] {
            let slot = scratch.join("slots").join(a);
            std::fs::create_dir_all(&slot).unwrap();
            accounts.push_str(&format!("\"{a}\" = \"{}\"\n", slot.display()));
        }
        let cfg = data.join("config.toml");
        std::fs::write(
            &cfg,
            format!(
                "host = \"127.0.0.1\"\nchassis_port = {port}\ndata_dir = \"{}\"\nclaude_bin = \"{}\"\n\
                 calibrate = false\nedge_poll = false\nprobe_interval_secs = 0\nprobe_interval_busy_secs = 0\n\
                 [accounts]\n{accounts}",
                data.display(),
                fixture("fake-claude").display(),
            ),
        )
        .unwrap();
        let model = scratch.join("qwen.gguf");
        std::fs::write(&model, vec![0u8; 4096]).unwrap();
        std::fs::write(
            data.join("local.toml"),
            // A URL endpoint naming `qwen`: no turn is sent on a local model
            // here, so nothing has to answer at it.
            "[local]\nendpoint = 'http://127.0.0.1:1'\nnetwork_sandbox = false\n[local.models.qwen]\ncontext = 8192\n".to_string(),
        )
        .unwrap();
        let log = scratch.join(format!("daemon-{port}.log"));
        let child = Command::new(env!("CARGO_BIN_EXE_threads")).env("THREADS_DOOR_OPEN", "1")
            .arg("--config")
            .arg(&cfg)
            .env_remove("THREADS_CHASSIS_PORT")
            .env_remove("THREADS_CONFIG")
            .env("THREADS_HOME", &data)
            .env("CAULDRON_HOME", scratch.join("cauldron-home"))
            .env("THREADS_CLAUDE_HOME", scratch.join("claude-home"))
            .env("HOME", scratch.join("home"))
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("spawn the threads binary");
        let d = Daemon { child, port, cfg, data, log, scratch: scratch.to_path_buf() };
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let h = d.health();
            if h.as_ref().map(|h| h["recovery"]["state"] == "done").unwrap_or(false) {
                break;
            }
            assert!(Instant::now() < deadline, "the daemon never came up; log: {}", d.log());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        d
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn health(&self) -> Option<Value> {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        s.write_all(b"GET /health HTTP/1.0\r\nHost: x\r\n\r\n").ok()?;
        let mut buf = String::new();
        s.read_to_string(&mut buf).ok()?;
        serde_json::from_str(buf.split_once("\r\n\r\n")?.1).ok()
    }

    async fn request(&self, method: &str, params: Value) -> Value {
        let (ws, _) = connect_async(format!("ws://127.0.0.1:{}/ws", self.port)).await.unwrap();
        let (mut wr, mut rd) = ws.split();
        wr.send(Message::Text(json!({"type": "request", "id": "t5", "method": method, "params": params}).to_string()))
            .await
            .unwrap();
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(20), rd.next()).await.unwrap().unwrap().unwrap();
            if let Message::Text(t) = msg {
                let f: Value = serde_json::from_str(&t).unwrap();
                if f["type"] == "response" && f["correlate"] == json!("t5") {
                    assert_eq!(f["outcome"]["type"], "success", "{method}: {}", f["outcome"]);
                    return f["outcome"]["payload"].clone();
                }
            }
        }
    }

    async fn create(&self, model: &str) -> String {
        let p = self
            .request(
                "threads/create",
                {
                    let (model, resource) = pair(model);
                    json!({"settings": {"cwd": self.scratch.to_string_lossy(), "model": model, "resource": resource}})
                },
            )
            .await;
        p["thread_id"].as_str().unwrap().to_string()
    }

    async fn set_model(&self, id: &str, model: &str) {
        let (model, resource) = pair(model);
        self.request(&format!("threads/{id}/update"), json!({"patch": {"model": model, "resource": resource}})).await;
    }

    /// `(model, account, claude_account, claude_model)` off the store.
    fn row(&self, id: &str) -> (String, String, Option<String>, Option<String>) {
        let c = rusqlite::Connection::open_with_flags(
            self.data.join("threads.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        c.query_row(
            "SELECT model, account, claude_account, claude_model FROM threads WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    }

    /// `threads local-threads <extra>` against this daemon's config.
    fn local_threads(&self, extra: &[&str]) -> (Option<i32>, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_threads")).env("THREADS_DOOR_OPEN", "1")
            .arg("local-threads")
            .args(extra)
            .arg("--config")
            .arg(&self.cfg)
            .env_remove("THREADS_CHASSIS_PORT")
            .env_remove("THREADS_CONFIG")
            .env("HOME", self.scratch.join("home"))
            .output()
            .unwrap();
        (
            out.status.code(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    }

    fn marker(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.data.join("local-threads-at-stop.json")).unwrap())
            .unwrap()
    }

    fn stop(mut self) {
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("the throwaway daemon ignored SIGTERM for 60 s");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The whole rollback precondition, end to end on the real binary.
#[tokio::test(flavor = "multi_thread")]
async fn to_claude_moves_every_local_thread_home_and_the_stop_marker_says_what_is_left() {
    let tmp = tempfile::tempdir().unwrap();
    let d = Daemon::boot(tmp.path()).await;
    assert_eq!(d.marker()["state"], "running", "boot did not mark the store running");
    assert_eq!(d.health().unwrap()["local_inference"]["state"], "on", "{}", d.log());

    // One Claude thread that crosses to local (it has a home and a model to
    // go back to), one created local (it has neither), and one Claude thread
    // that never moves.
    let c1 = d.create("opus").await;
    let (_, home, _, _) = d.row(&c1);
    assert!(home == "aa" || home == "bb", "{home}");
    d.set_model(&c1, "local:qwen").await;
    let (m, a, ca, cm) = d.row(&c1);
    // LM4: the stored model is the model's own name; the placement token
    // `local` stays in the store's account column (never shown).
    assert_eq!((m.as_str(), a.as_str()), ("qwen", "local"));
    assert_eq!(ca.as_deref(), Some(home.as_str()), "the Claude account was not remembered");
    assert_eq!(cm.as_deref(), Some("opus"), "the Claude model was not remembered");
    let l1 = d.create("local:qwen").await;
    let still = d.create("sonnet").await;
    let (_, still_home, _, _) = d.row(&still);

    // The listing: exit 3, both named, and the CORRECTED sentence.
    let (code, out) = d.local_threads(&[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains(&c1) && out.contains(&l1) && !out.contains(&still), "{out}");
    // …and what the sandbox does not stop, as every interface says it.
    assert!(out.contains(threads::local::FIRST_IN_DIRECTORY), "{out}");
    // Local inference is where those threads run, never their model or an account.
    assert!(out.contains("thread(s) run on local inference") && out.contains("resource=local_inference  model=qwen"), "{out}");
    assert!(!out.contains("model=local:") && !out.contains("account=local"), "{out}");
    assert!(out.contains("SENT TO ANTHROPIC") && out.contains("does not park"), "{out}");
    assert!(!out.contains("parks (`cause=login`)"), "the wrong sentence is back: {out}");
    assert!(out.contains("local inference: configured in") && out.contains("local.toml"), "{out}");
    assert!(out.contains("cauldron --env <env> local-threads --resource claude_code"), "the command an installed user types: {out}");
    // `--json`: the census a downgrade reads, with the same exit.
    let (code, out) = d.local_threads(&["--json"]);
    assert_eq!(code, Some(3), "{out}");
    let census: serde_json::Value = serde_json::from_str(out.lines().rev().find(|l| l.starts_with('{')).unwrap_or("")).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(census["local_threads"], 2, "{out}");
    assert_eq!(census["claude_accounts"], 2, "{out}");

    // --park-for-rollback cannot be honoured, and says so.
    let (code, out) = d.local_threads(&["--park-for-rollback"]);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("--resource claude_code"), "{out}");
    // Only claude_code is a resource this verb moves threads to.
    let (code, out) = d.local_threads(&["--resource", "local_inference"]);
    assert_eq!(code, Some(2), "{out}");

    // --resource claude_code (LM4; --to-claude is the same): both go home.
    let (code, out) = d.local_threads(&["--resource", "claude_code"]);
    assert_eq!(code, Some(0), "{out}\nlog: {}", d.log());
    assert!(out.contains("2 thread(s) on local inference found; moved 2 (1 with no remembered Claude model"), "{out}");
    assert!(out.contains("qwen on local inference -> opus on Claude Code") && !out.contains("local:"), "{out}");
    assert!(out.contains("remaining on local inference: 0"), "{out}");
    let (m, a, _, _) = d.row(&c1);
    assert_eq!((m.as_str(), a.as_str()), ("opus", home.as_str()), "c1 did not go back to its model and account");
    let (m, a, _, _) = d.row(&l1);
    assert_eq!(m, "sonnet", "a thread created local takes the default Claude model");
    assert!(a == "aa" || a == "bb", "a thread created local was not placed in the pool: {a}");
    assert_eq!(d.row(&still).1, still_home, "a Claude thread was moved");

    // Idempotent, under both older spellings of the same request.
    let (code, out) = d.local_threads(&["--backend", "claude_code"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = d.local_threads(&["--to-claude"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("nothing to move") && out.contains("moved 0, remaining 0"), "{out}");
    let (code, out) = d.local_threads(&[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("no thread runs on local inference"), "{out}");

    // A clean stop with nothing local: the marker says so.
    let scratch = d.scratch.clone();
    let data = d.data.clone();
    d.stop();
    let marker: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("local-threads-at-stop.json")).unwrap()).unwrap();
    assert_eq!(marker["state"], "stopped", "{marker}");
    assert_eq!(marker["local_threads"], 0, "{marker}");
    assert_eq!(marker["safe_for_rollback"], true, "{marker}");
    drop(scratch);

    // And a clean stop with a thread left local: the marker names it.
    let d = Daemon::boot(tmp.path()).await;
    assert_eq!(d.marker()["state"], "running");
    d.set_model(&c1, "local:qwen").await;
    let (code, out) = d.local_threads(&[]);
    assert_eq!(code, Some(3), "{out}");
    let data = d.data.clone();
    d.stop();
    let marker: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("local-threads-at-stop.json")).unwrap()).unwrap();
    assert_eq!(marker["state"], "stopped", "{marker}");
    assert_eq!(marker["local_threads"], 1, "{marker}");
    assert_eq!(marker["safe_for_rollback"], false, "{marker}");
    assert_eq!(marker["threads"][0]["id"], json!(c1), "{marker}");
    assert_eq!(marker["threads"][0]["returns_to"], json!(home), "{marker}");

    // With the daemon down, --to-claude changes nothing and says why (exit 4).
    let out = Command::new(env!("CARGO_BIN_EXE_threads")).env("THREADS_DOOR_OPEN", "1")
        .args(["local-threads", "--to-claude", "--config"])
        .arg(data.join("config.toml"))
        .env_remove("THREADS_CHASSIS_PORT")
        .env_remove("THREADS_CONFIG")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing was"), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A test's shorthand `local:<name>` as the pair the door takes (LM4: on this
/// line the door refuses that spelling): `(model, resource)`.
fn pair(model: &str) -> (String, Option<String>) {
    match model.strip_prefix("local:") {
        Some(name) => (name.to_string(), Some("local_inference".to_string())),
        None => (model.to_string(), None),
    }
}
