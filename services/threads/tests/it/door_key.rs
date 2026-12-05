//! **The chassis door is closed by default.** A daemon started with no
//! secret configured mints its door key (0600, in a 0700 directory, kept
//! across restarts) and answers no command until a client presents it; a web
//! page (an `Origin` header) cannot even open the socket.

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};


fn fake_claude() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(first_exec::warmed("tests/fixtures/fake-claude"))
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn boot(scratch: &Path, port: u16, key_path: &Path) -> Daemon {
    let data_dir = scratch.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let cfg = scratch.join("config.toml");
    std::fs::write(
        &cfg,
        format!(
            "host = \"127.0.0.1\"\nchassis_port = {port}\ndata_dir = \"{}\"\nclaude_bin = \"{}\"\n\
             calibrate = false\nedge_poll = false\nprobe_interval_secs = 0\nprobe_interval_busy_secs = 0\n",
            data_dir.display(),
            fake_claude().display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_threads"))
        .arg("--config")
        .arg(&cfg)
        .env_remove("THREADS_CHASSIS_PORT")
        .env_remove("THREADS_SECRET")
        .env_remove("THREADS_DOOR_OPEN")
        .env("THREADS_DOOR_SECRET", key_path)
        .env("THREADS_UPDATE_WATCH", "off")
        .env("CAULDRON_HOME", scratch.join("cauldron-home"))
        .env("THREADS_CLAUDE_BIN", fake_claude())
        .env("THREADS_CLAUDE_HOME", scratch.join("claude-home"))
        .env("HOME", scratch.join("home"))
        .env("FAKE_STATE_DIR", scratch)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(scratch.join(format!("daemon-{port}.log"))).unwrap())
        .spawn()
        .expect("spawn the threads binary");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(key_path.exists() && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()) {
        assert!(Instant::now() < deadline, "the daemon never came up");
        std::thread::sleep(Duration::from_millis(100));
    }
    Daemon(child)
}

/// The `auth` frame a current client sends for `welcome` under `key`, and the
/// answer that checks the daemon's `server_mac`.
fn proof(welcome: &Value, key: &str) -> (Value, shapewire::door::Answer) {
    let answer = shapewire::door::respond(welcome, Some(key)).expect("a v2 challenge").expect("auth required");
    (answer.auth_frame(json!({})), answer)
}

/// The `threads` command line, pointed at `port` with the key file `key_path`.
fn cli(scratch: &Path, port: u16, key_path: &Path, args: &[&str]) -> std::process::Output {
    let cfg = scratch.join(format!("cli-{port}.toml"));
    std::fs::write(&cfg, format!("host = \"127.0.0.1\"\nchassis_port = {port}\ndata_dir = \"{}\"\n", scratch.join("data").display()))
        .unwrap();
    Command::new(env!("CARGO_BIN_EXE_threads"))
        .arg("--config")
        .arg(&cfg)
        .args(args)
        .env_remove("THREADS_CHASSIS_PORT")
        .env_remove("THREADS_SECRET")
        .env("THREADS_DOOR_SECRET", key_path)
        .env("CAULDRON_HOME", scratch.join("cauldron-home"))
        .env("HOME", scratch.join("home"))
        .output()
        .expect("run the threads command line")
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next(ws: &mut Ws) -> Value {
    loop {
        match tokio::time::timeout(Duration::from_secs(20), ws.next()).await.expect("a frame in time") {
            Some(Ok(Message::Text(t))) => return serde_json::from_str(&t).unwrap(),
            Some(Ok(_)) => continue,
            other => panic!("the socket ended: {other:?}"),
        }
    }
}

async fn list_threads(ws: &mut Ws) -> Value {
    ws.send(Message::Text(json!({"type": "request", "id": "l1", "method": "threads/list", "params": {}}).to_string())).await.unwrap();
    loop {
        let v = next(ws).await;
        if v["type"] == "response" {
            return v;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_with_no_secret_answers_only_a_client_that_presents_its_door_key() {
    let scratch = tempfile::tempdir().unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let key_path = scratch.path().join("svc").join("door.secret");
    let d = boot(scratch.path(), port, &key_path);
    let url = format!("ws://127.0.0.1:{port}/ws");

    // The key: private, and a key.
    let key = std::fs::read_to_string(&key_path).unwrap().trim().to_string();
    assert!(threads::door_key::well_formed(&key));
    assert_eq!(std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(key_path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);

    // No key: the welcome says so and every command is refused.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let welcome = next(&mut ws).await;
    assert_eq!(welcome["auth_required"], true, "{welcome}");
    assert!(welcome["bearer"].is_null(), "no bearer before the key: {welcome}");
    let r = list_threads(&mut ws).await;
    assert_eq!(r["outcome"]["code"], "unauthorized", "{r}");
    let create = json!({"type": "request", "id": "c1", "method": "threads/create", "params": {"settings": {"resource": "local_inference", "model": "qwen"}}});
    ws.send(Message::Text(create.to_string())).await.unwrap();
    let r = loop {
        let v = next(&mut ws).await;
        if v["type"] == "response" {
            break v;
        }
    };
    assert_eq!(r["outcome"]["code"], "unauthorized", "a thread is not created without the key: {r}");

    // A wrong key closes the socket.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let welcome = next(&mut ws).await;
    ws.send(Message::Text(proof(&welcome, "a guess").0.to_string())).await.unwrap();
    assert_eq!(next(&mut ws).await["ok"], false);

    // The key, in plain form (what a client older than this daemon sends):
    // refused, with a sentence that names door.secret and says why.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    next(&mut ws).await;
    ws.send(Message::Text(json!({"type": "auth", "secret": key}).to_string())).await.unwrap();
    let ack = next(&mut ws).await;
    assert_eq!(ack["ok"], false, "{ack}");
    let why = ack["error"]["message"].as_str().unwrap_or_default();
    assert!(why.contains("door.secret") && why.contains("older than the daemon"), "{ack}");

    // The key PROVED: answered, and the daemon proves it holds the key too.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let welcome = next(&mut ws).await;
    assert_eq!(welcome["challenge"]["v"], 2, "{welcome}");
    let (frame, answer) = proof(&welcome, &key);
    assert!(!frame.to_string().contains(&key), "the key never crosses the wire");
    ws.send(Message::Text(frame.to_string())).await.unwrap();
    let ack = next(&mut ws).await;
    assert_eq!(ack["ok"], true, "{ack}");
    answer.check_ack(&ack).expect("the daemon's server_mac");
    let r = list_threads(&mut ws).await;
    assert_ne!(r["outcome"]["type"], "error", "{r}");

    // The threads command line proves the key and is answered (it reads the
    // key file named by THREADS_DOOR_SECRET).
    let out = cli(scratch.path(), port, &key_path, &["accounts", "recheck", "nobody"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() || err.contains("the daemon refused `accounts/nobody/recheck`"), "{err}");
    assert!(!err.contains("door key"), "{err}");

    // A web page cannot open the socket at all.
    let mut page = url.clone().into_client_request().unwrap();
    page.headers_mut().insert("Origin", "http://localhost:8080".parse().unwrap());
    let e = tokio_tungstenite::connect_async(page).await.expect_err("an Origin is refused");
    assert!(e.to_string().contains("403"), "{e}");

    // A restart keeps the key, so a face that read it keeps working.
    drop(ws);
    drop(d);
    let _d = boot(scratch.path(), port, &key_path);
    assert_eq!(std::fs::read_to_string(&key_path).unwrap().trim(), key, "the key survives a restart");
}

/// **L2: A KEY PLANTED BEFORE THE FIRST BOOT IS REPLACED, NOT ADOPTED.** The
/// inspection wrote 64×`a` (mode 0644) where the key goes before the daemon's
/// first start, and the daemon used it. Now the real binary mints its own, and
/// the planted value opens nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_planted_before_the_first_boot_is_replaced() {
    let scratch = tempfile::tempdir().unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let key_path = scratch.path().join("svc").join("door.secret");
    std::fs::create_dir_all(key_path.parent().unwrap()).unwrap();
    let planted = "a".repeat(64);
    std::fs::write(&key_path, &planted).unwrap();
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _d = boot(scratch.path(), port, &key_path);
    let deadline = Instant::now() + Duration::from_secs(30);
    let key = loop {
        let k = std::fs::read_to_string(&key_path).unwrap().trim().to_string();
        if k != planted || Instant::now() > deadline {
            break k;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_ne!(key, planted, "the planted key was adopted");
    assert!(threads::door_key::well_formed(&key));
    assert_eq!(std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await.unwrap();
    let welcome = next(&mut ws).await;
    ws.send(Message::Text(proof(&welcome, &planted).0.to_string())).await.unwrap();
    assert_eq!(next(&mut ws).await["ok"], false, "the planted value opens nothing");
}

/// How a fake listener poses.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Pose {
    /// Asks for the key in plain form: the welcome of the daemon this build
    /// replaces, and of the port squatter that collected the key from it.
    Plain,
    /// Claims to need no key (a 0.1.17 daemon, or a squatter posing as one to
    /// receive requests).
    Keyless,
    /// Offers a v2 challenge, accepts any proof, and cannot prove it holds
    /// the key.
    Unproven,
}

/// A listener that is not the daemon, recording every text frame it hears.
struct Impostor {
    port: u16,
    heard: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Impostor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn impostor(pose: Pose) -> Impostor {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let h = heard.clone();
    let task = tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let h = h.clone();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                let mut welcome = json!({"type": "welcome", "proto": 1, "daemon": "threads",
                    "daemon_version": "0.1.18", "boot_id": "x", "auth_required": pose != Pose::Keyless});
                match pose {
                    Pose::Keyless => welcome["bearer"] = json!("b"),
                    Pose::Unproven => welcome["challenge"] = json!(shapewire::door::Challenge::fresh()),
                    Pose::Plain => {}
                }
                if ws.send(Message::Text(welcome.to_string())).await.is_err() {
                    return;
                }
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(t) = m else { continue };
                    h.lock().unwrap().push(t.clone());
                    let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
                    let reply = if v["type"] == "auth" {
                        json!({"type": "auth_ack", "ok": true, "bearer": "b", "server_mac": "00".repeat(32)})
                    } else {
                        json!({"type": "response", "correlate": v["id"], "outcome": {"type": "success", "payload": {}}})
                    };
                    if ws.send(Message::Text(reply.to_string())).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    Impostor { port, heard, task }
}

/// **A LISTENER THAT IS NOT THE DAEMON LEARNS NOTHING, AND IS REFUSED.** The
/// port squatter of the inspection (it posed as the daemon and logged the key a
/// client sent) ported to a test: for each pose, the threads command line and
/// the daemon link `local-threads --to-claude` opens are pointed at it while
/// holding a real key. Neither sends the key, neither sends a request, and each
/// says why it stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_is_not_the_daemon_learns_nothing_and_is_refused() {
    let scratch = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(scratch.path().join("data")).unwrap();
    let key_path = scratch.path().join("door.secret");
    let key = threads::door_key::mint(&key_path).unwrap();
    for (pose, says) in [
        (Pose::Plain, "offered no v2 challenge"),
        (Pose::Keyless, "says it needs no door key"),
        (Pose::Unproven, "could not prove it holds the door key; nothing was sent"),
    ] {
        let imp = impostor(pose).await;
        let port = imp.port;
        let (dir, kp) = (scratch.path().to_path_buf(), key_path.clone());
        let out = tokio::task::spawn_blocking(move || cli(&dir, port, &kp, &["accounts", "recheck", "nobody"]))
            .await
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{pose:?}: {err}");
        assert!(err.contains(says) && err.contains(&format!("127.0.0.1:{port}")), "{pose:?}: {err}");

        let door = threads::daemon_link::Door { url: format!("ws://127.0.0.1:{port}/ws"), secret: Some(key.clone()) };
        match threads::daemon_link::Link::open(&door).await {
            Ok(_) => panic!("{pose:?}: the link opened to an impostor"),
            Err(e) => assert!(e.contains(says), "{pose:?}: {e}"),
        }

        let heard = imp.heard.lock().unwrap().clone();
        for f in &heard {
            assert!(!f.contains(&key), "{pose:?}: the key crossed the wire: {f}");
            assert!(!f.contains("\"secret\""), "{pose:?}: {f}");
            assert!(!f.contains("\"request\""), "{pose:?}: a request reached an impostor: {f}");
        }
        match pose {
            Pose::Plain | Pose::Keyless => assert!(heard.is_empty(), "{pose:?}: nothing at all is sent: {heard:?}"),
            Pose::Unproven => assert_eq!(heard.len(), 2, "one proof per client, nothing else: {heard:?}"),
        }
    }
}

#[path = "support/first_exec.rs"]
mod first_exec;
