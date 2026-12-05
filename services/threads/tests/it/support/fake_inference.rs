//! # A fake `inference` service, for the local lane's tests
//!
//! The threads daemon leases a local model from the environment's
//! `inference` service over its seam (`LEASE`, `RENEW`, `RELEASE`, one line
//! each way, with the door key). This is a stand-in for that service, in the
//! test process: a loopback line server, a `seams.json` naming it, a door key
//! and a `models.json` beside it, exactly where the daemon looks. A lease
//! starts the `fake-llama-server` fixture for the model (one model at a time;
//! a model another lease holds is answered `busy`) and hands over its
//! loopback address and key. The real service's lease rules are tested in
//! its own crate; this fake only has to speak the protocol.
//!
//! Nothing here runs a model or reaches a network.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Loaded {
    name: String,
    child: Child,
    port: u16,
    gen: u64,
}

#[derive(Default)]
struct State {
    models: BTreeMap<String, (PathBuf, u32)>,
    loaded: Option<Loaded>,
    gen: u64,
    leases: BTreeMap<String, (String, u64, String)>,
    ended: BTreeMap<String, String>,
    verbs: Vec<Value>,
    refuse: Option<Value>,
    n: u64,
}

pub struct FakeInference {
    pub root: PathBuf,
    pub seams: PathBuf,
    pub addr: SocketAddr,
    key: String,
    state: Arc<Mutex<State>>,
}

static ALL: Mutex<Vec<Arc<FakeInference>>> = Mutex::new(Vec::new());

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

impl FakeInference {
    /// Start one under `root` (the environment's data root, `env` its name).
    pub fn start(root: &Path, env: &str) -> Arc<FakeInference> {
        std::fs::create_dir_all(root.join("inference")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let key = format!("door-{}", std::process::id());
        std::fs::write(root.join("inference").join("door.secret"), &key).unwrap();
        // The lease verbs answer the lease key; this fake answers one key on
        // both files.
        std::fs::write(root.join("inference").join("lease.secret"), &key).unwrap();
        let seams = root.join("seams.json");
        std::fs::write(&seams, json!({"env": env, "seams": {"inference": {"addr": addr.to_string()}}}).to_string()).unwrap();
        let me = Arc::new(FakeInference { root: root.to_path_buf(), seams, addr, key, state: Arc::default() });
        me.write_registry();
        let state = me.state.clone();
        let (key2, root2) = (me.key.clone(), me.root.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (state, key, root) = (state.clone(), key2.clone(), root2.clone());
                std::thread::spawn(move || serve(conn, &state, &key, &root));
            }
        });
        ALL.lock().unwrap().push(me.clone());
        me
    }

    /// Register `name` (its file, its context), as `models add` would.
    pub fn register(&self, name: &str, path: &Path, context: u32) {
        self.state.lock().unwrap().models.insert(name.to_string(), (path.to_path_buf(), context));
        self.write_registry();
    }

    fn write_registry(&self) {
        let st = self.state.lock().unwrap();
        let models: Vec<Value> = st.models.iter().map(|(n, (p, c))| json!({"name": n, "path": p, "context": c})).collect();
        std::fs::write(self.root.join("inference").join("models.json"), json!({"models": models}).to_string()).unwrap();
    }

    /// The `[local]` table pointing a lane at this service.
    pub fn table(&self, extra: &str) -> toml::Value {
        let s = format!("[local]\nendpoint = 'inference'\nseams = '{}'\n{extra}\n", self.seams.display());
        toml::from_str::<toml::Value>(&s).unwrap()["local"].clone()
    }

    /// The same, as `local.toml` text.
    pub fn toml_text(&self, extra: &str) -> String {
        format!("[local]\nendpoint = 'inference'\nseams = '{}'\n{extra}\n", self.seams.display())
    }

    /// Every verb asked, in order: `{verb, args}`.
    pub fn verbs(&self) -> Vec<Value> {
        self.state.lock().unwrap().verbs.clone()
    }

    pub fn count(&self, verb: &str) -> usize {
        self.verbs().iter().filter(|v| v["verb"] == verb).count()
    }

    /// Live leases.
    pub fn leases(&self) -> usize {
        self.state.lock().unwrap().leases.len()
    }

    /// End every live lease, as a forced unload does: the next renewal is
    /// answered `lease_lost` with `why`.
    pub fn end_leases(&self, why: &str) {
        let mut st = self.state.lock().unwrap();
        let ids: Vec<String> = st.leases.keys().cloned().collect();
        for id in ids {
            st.leases.remove(&id);
            st.ended.insert(id, why.to_string());
        }
    }

    /// Answer every `LEASE` with this refusal from now on.
    pub fn refuse_leases(&self, answer: Value) {
        self.state.lock().unwrap().refuse = Some(answer);
    }

    /// The loaded server's pid.
    pub fn server_pid(&self) -> Option<u32> {
        self.state.lock().unwrap().loaded.as_ref().map(|l| l.child.id())
    }

    /// Stop the loaded server.
    pub fn stop(&self) {
        if let Some(mut l) = self.state.lock().unwrap().loaded.take() {
            let _ = l.child.kill();
            let _ = l.child.wait();
        }
    }
}

/// Stop every fake's server (end of a test).
pub fn stop_all() {
    for f in ALL.lock().unwrap().iter() {
        f.stop();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn healthy(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(200)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    if s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).is_ok() && line.contains(" 200")
}

fn serve(conn: TcpStream, state: &Arc<Mutex<State>>, key: &str, root: &Path) {
    let mut line = String::new();
    if BufReader::new(&conn).read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.trim().splitn(3, ' ');
    let (verb, given, body) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or("{}"));
    let args: Value = serde_json::from_str(body).unwrap_or(json!({}));
    state.lock().unwrap().verbs.push(json!({"verb": verb, "args": args}));
    let answer = if given != key {
        json!({"ok": false, "code": "unauthorized", "message": "the door key"})
    } else {
        match verb {
            "LEASE" => lease(state, &args, root),
            "RENEW" => {
                let id = args["lease_id"].as_str().unwrap_or("");
                let st = state.lock().unwrap();
                if st.leases.contains_key(id) {
                    json!({"ok": true, "lease_id": id, "expires_in_s": 120, "release_requested": null})
                } else {
                    let why = st.ended.get(id).cloned().unwrap_or_else(|| "no such lease".into());
                    json!({"ok": false, "code": "lease_lost", "message": format!("lease ended: {why}")})
                }
            }
            "RELEASE" => {
                let id = args["lease_id"].as_str().unwrap_or("");
                let gone = state.lock().unwrap().leases.remove(id).is_some();
                json!({"ok": true, "released": gone})
            }
            "STATUS" => json!({"ok": true}),
            "WITHDRAW" => json!({"ok": true, "withdrawn": true}),
            _ => json!({"ok": false, "code": "usage", "message": "unknown verb"}),
        }
    };
    let _ = (&conn).write_all(format!("{answer}\n").as_bytes());
}

fn lease(state: &Arc<Mutex<State>>, args: &Value, root: &Path) -> Value {
    let name = args["model"].as_str().unwrap_or("").to_string();
    let holder = args["holder"].as_str().unwrap_or("").to_string();
    let mut st = state.lock().unwrap();
    if let Some(r) = st.refuse.clone() {
        return r;
    }
    let Some((path, ctx)) = st.models.get(&name).cloned() else {
        let known: Vec<String> = st.models.keys().cloned().collect();
        return json!({"ok": false, "code": "unknown_model", "message": format!("no model named `{name}` is registered (registered: {})", if known.is_empty() { "none".into() } else { known.join(", ") })});
    };
    let context = args["context"].as_u64().map(|c| c as u32).unwrap_or(ctx);
    let reuse = st.loaded.as_ref().is_some_and(|l| l.name == name);
    if !reuse {
        let held: Vec<String> = st.leases.values().map(|(_, _, h)| h.clone()).collect();
        if st.loaded.is_some() && !held.is_empty() {
            let loaded = st.loaded.as_ref().unwrap().name.clone();
            return json!({"ok": false, "code": "busy", "message": format!("model `{loaded}` is leased by {}", held.join(", ")), "detail": {"retry_after_s": 1}});
        }
        if let Some(mut old) = st.loaded.take() {
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
        let port = free_port();
        let keyfile = root.join("inference").join("llama.key");
        std::fs::write(&keyfile, format!("llama-{}", st.gen + 1)).unwrap();
        let child = Command::new(fixture("fake-llama-server"))
            .args(["--port", &port.to_string(), "--api-key-file", &keyfile.display().to_string(), "-m", &path.display().to_string(), "--alias", &name, "-c", &context.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !healthy(port) {
            if Instant::now() > deadline {
                return json!({"ok": false, "code": "load_failed", "message": "the fake server did not come up"});
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        st.gen += 1;
        let gen = st.gen;
        st.loaded = Some(Loaded { name: name.clone(), child, port, gen });
    }
    let (port, gen) = st.loaded.as_ref().map(|l| (l.port, l.gen)).unwrap();
    st.n += 1;
    let id = format!("lease{:04}aaaaaaaaaaaaaaaaaaaaaaaaaaa", st.n);
    st.leases.insert(id.clone(), (name.clone(), gen, holder));
    let key = std::fs::read_to_string(root.join("inference").join("llama.key")).unwrap();
    json!({"ok": true, "lease_id": id, "addr": format!("127.0.0.1:{port}"), "api_key": key, "alias": name, "context": context, "sha256": "0", "gen": gen, "ttl_s": args["ttl_s"]})
}
