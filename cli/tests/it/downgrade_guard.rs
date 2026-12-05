//! **A `threads` BUILD OLDER THAN LOCAL THREADS AND THE DOOR KEY IS NOT
//! LAUNCHED over a store that has either — whatever put it in `env.toml`.**
//!
//! The refusal on `pin` and `rollback` was bypassed by editing the
//! `version = …` line of `data/<env>/env.toml` (which the file's own header
//! invites) and running `cauldron restart threads`: the older build came up
//! and reopened the threads door with no key. The guard is now on the launch
//! (`local_guard::check` in `launch_for_daemon`), and the restart paths ask
//! it before they stop what is running.
//!
//! Throwaway cauldrons only (own `CAULDRON_HOME` under the temp dir, own
//! environment, kernel-assigned ports), with hosted python fakes named
//! `threads`: the "new" build carries the marker only a build with local
//! support carries (`local-threads-at-stop.json`), the "old" one does not.
//! A door key in `data/<env>/threads/door.secret` is what a daemon with local
//! support leaves behind.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "support/launch_wait.rs"]
mod launch_wait;
use launch_wait::START_TIMEOUT_MS;

const FAKE: &str = r#"#!/usr/bin/env python3
# A fake hosted daemon: binds the port it is told and sits.
import os, socket, sys, time
port = int(os.environ["FAKE_PORT"])
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port)); s.listen(8)
with open(os.environ["FAKE_PIDS"], "a") as f:
    f.write(f"{os.getpid()}\n")
while True:
    c, _ = s.accept()
    c.close()
"#;

const BUDGET: Duration = Duration::from_secs(120);

struct Sandbox {
    root: PathBuf,
    env: String,
    daemon: Option<Child>,
    log: PathBuf,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Some(mut d) = self.daemon.take() {
            let _ = d.kill();
            let _ = d.wait();
        }
        if let Ok(t) = std::fs::read_to_string(self.root.join("fake-pids")) {
            for p in t.lines() {
                let _ = Command::new("/bin/kill").args(["-9", p.trim()]).status();
            }
        }
        if std::env::var_os("KEEP_SANDBOX").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn listening(port: u16) -> bool {
    let sa: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    TcpStream::connect_timeout(&sa, Duration::from_millis(200)).is_ok()
}

fn alive(pid: u32) -> bool {
    Command::new("/bin/kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn wait_for<T>(what: &str, budget: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t0 = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        if t0.elapsed() > budget {
            panic!("timed out after {budget:?} waiting for: {what}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!(
            "cauldron-dg-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        assert!(!root.starts_with(home.join(".cauldron")), "sandbox must not be ~/.cauldron");
        let env = format!("dg{tag}");
        std::fs::create_dir_all(root.join("services")).unwrap();
        std::fs::create_dir_all(root.join("data").join(&env)).unwrap();
        std::fs::write(
            root.join("data").join(&env).join("env.toml"),
            "[supervisor]\nauto_restart = true\nauto_rollback = false\npoll_secs = 1\ndown_after = 1\n\
             max_start_failures = 3\nbackoff_base_secs = 1\nbackoff_max_secs = 2\nstable_after_secs = 2\n",
        )
        .unwrap();
        let log = root.join("daemon.log");
        Sandbox { root, env, daemon: None, log }
    }

    fn data(&self) -> PathBuf {
        self.root.join("data").join(&self.env)
    }

    fn cauldron(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_cauldron"))
            .args(args)
            .env("CAULDRON_HOME", &self.root)
            .env("CAULDRON_ENV", &self.env)
            .env(crate::grants::ALLOW_ENV, crate::grants::owned(&self.root, &self.daemon.iter().map(Child::id).collect::<Vec<_>>()))
            .output()
            .expect("spawn cauldron");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }

    /// A hosted `threads` whose door key lives at `data/<env>/threads/door.secret`.
    fn declare(&self) -> u16 {
        let port = free_port();
        std::fs::write(
            self.root.join("services").join("threads.toml"),
            format!(
                "name = \"threads\"\nkind = \"daemon\"\nregisters = false\nprobe = \"connect\"\n\
                 stop_signal = \"TERM\"\nstart_timeout_ms = {START_TIMEOUT_MS}\n\
                 [launch]\naddr = \"127.0.0.1:{port}\"\n\
                 [env]\nFAKE_PORT = \"{port}\"\nFAKE_PIDS = \"{}\"\n\
                 THREADS_DOOR_SECRET = \"${{CAULDRON_SERVICE_DATA_DIR}}/door.secret\"\n\
                 [build]\nartifact = \"{}\"\nbin = \"fake-daemon\"\n",
                self.root.join("fake-pids").display(),
                self.root.join("fake-daemon").display()
            ),
        )
        .unwrap();
        port
    }

    /// Build `script` as a version of `threads`; the new label.
    fn build(&self, script: &str) -> String {
        let (_, before) = self.cauldron(&["versions", "threads", "--json"]);
        let fake = self.root.join("fake-daemon");
        std::fs::write(&fake, launch_wait::slow_launch_py(script, &self.root.join("f2g-marks"))).unwrap();
        Command::new("/bin/chmod").args(["+x"]).arg(&fake).status().unwrap();
        let (rc, out) = self.cauldron(&["build", "threads"]);
        assert_eq!(rc, 0, "build: {out}");
        let (_, out) = self.cauldron(&["versions", "threads", "--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
        let new: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b["label"].as_str().map(str::to_string))
            .filter(|l| !before.contains(l.as_str()))
            .collect();
        assert_eq!(new.len(), 1, "{new:?}\n{out}");
        new[0].clone()
    }

    /// The two builds: (with local support, without).
    fn builds(&self) -> (String, String) {
        let new = self.build(&format!("{FAKE}# carries local-threads-at-stop.json\n"));
        let old = self.build(&format!("{FAKE}# an older build\n"));
        (new, old)
    }

    /// What a daemon with local support mints at its first start.
    fn write_door_key(&self) {
        let d = self.data().join("threads");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("door.secret"), "a".repeat(64)).unwrap();
    }

    /// THE BYPASS: the `version = …` line of env.toml, edited by hand.
    fn hand_edit_pin(&self, from: &str, to: &str) {
        let p = self.data().join("env.toml");
        let t = std::fs::read_to_string(&p).unwrap();
        let line = format!("version = \"{from}\"");
        assert!(t.contains(&line), "premise: env.toml pins {from}:\n{t}");
        std::fs::write(&p, t.replace(&line, &format!("version = \"{to}\""))).unwrap();
    }

    fn start_daemon(&mut self) {
        let log = std::fs::File::create(&self.log).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_cauldron"))
            .arg("daemon")
            .env("CAULDRON_HOME", &self.root)
            .env("CAULDRON_ENV", &self.env)
            .env(crate::grants::ALLOW_ENV, crate::grants::owned(&self.root, &[]))
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawn daemon");
        self.daemon = Some(child);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn seam(&self) -> Option<(u32, String)> {
        let t = std::fs::read_to_string(self.data().join("seams.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&t).ok()?;
        let s = &v["seams"]["threads"];
        Some((s["pid"].as_u64()? as u32, s["version"].as_str()?.to_string()))
    }

    fn up_on(&self, port: u16, label: &str) -> Option<u32> {
        let (pid, version) = self.seam()?;
        (version == label && alive(pid) && listening(port)).then_some(pid)
    }

    fn launches(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.data().join("supervisions.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|r| r["service"] == "threads" && r["act"] == "launch")
            .collect()
    }

    /// The holder's own count of passes that said `threads` is parked
    /// (`WARNINGS`, never suppressed, unlike the log).
    fn parked_count(&self) -> Option<u64> {
        let t = std::fs::read_to_string(self.data().join("seams.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&t).ok()?;
        let addr: SocketAddr = v["seams"]["cauldron"]["addr"].as_str()?.parse().ok()?;
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut w = s.try_clone().ok()?;
        w.write_all(b"WARNINGS warnings\n").ok()?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).ok()?;
        let e: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        e["kinds"].as_array()?.iter().find(|k| k["message"].as_str().is_some_and(|m| m.starts_with("`threads` is PARKED in")))?["count"]
            .as_u64()
    }
}

/// THE BYPASS, CLOSED, with no daemon holding the environment: a hand-edited
/// pin and `restart` are refused BEFORE the stop (the running build stays
/// up), `start` is refused, and `--allow-downgrade` launches it, logged.
#[test]
fn a_hand_edited_env_toml_and_restart_do_not_launch_an_older_threads() {
    let sb = Sandbox::new("edit");
    let port = sb.declare();
    let (new, old) = sb.builds();
    let (rc, out) = sb.cauldron(&["pin", "threads", &new]);
    assert_eq!(rc, 0, "{out}");
    let (rc, out) = sb.cauldron(&["start", "threads"]);
    assert_eq!(rc, 0, "{out}");
    let pid = wait_for("threads up on the build with local support", BUDGET, || sb.up_on(port, &new));
    sb.write_door_key();

    // The pin refusal, for the record: the door key alone refuses it.
    let (rc, out) = sb.cauldron(&["pin", "threads", &old]);
    assert_ne!(rc, 0, "{out}");
    assert!(out.contains(&format!("REFUSED to pin `threads` to {old}:")), "{out}");

    sb.hand_edit_pin(&new, &old);
    let launches = sb.launches().len();
    let (rc, out) = sb.cauldron(&["restart", "threads"]);
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains(&format!("REFUSED to launch `threads` {old}:")), "{out}");
    assert!(out.contains("UNAUTHENTICATED") && out.contains("restart threads --allow-downgrade"), "{out}");
    assert!(out.contains(&format!("cauldron --env {} local-threads --resource claude_code", sb.env)), "the same commands as the pin refusal: {out}");
    assert_eq!(sb.up_on(port, &new), Some(pid), "the refused restart must not stop the running build");
    assert_eq!(sb.launches().len(), launches, "nothing was launched");

    // `start` over a stopped service: refused too, nothing forked.
    let (rc, out) = sb.cauldron(&["stop", "threads"]);
    assert_eq!(rc, 0, "{out}");
    wait_for("the build with local support stopped", BUDGET, || (!alive(pid)).then_some(()));
    let (rc, out) = sb.cauldron(&["start", "threads"]);
    assert_eq!(rc, 1, "{out}");
    assert!(out.contains(&format!("REFUSED to launch `threads` {old}:")), "{out}");
    assert!(!listening(port), "nothing may be listening after a refused start");
    assert_eq!(sb.launches().len(), launches);

    // THE OVERRIDE: asked for by name, written, and logged on the launch.
    let (rc, out) = sb.cauldron(&["restart", "threads", "--allow-downgrade"]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("DOWNGRADE OVERRIDE written") && out.contains("DOWNGRADE ALLOWED by"), "{out}");
    wait_for("threads up on the older build", BUDGET, || sb.up_on(port, &old));
    wait_for("the launch record", BUDGET, || sb.launches().last().filter(|r| r["version"] == old.as_str()).map(|_| ()));
    let allow = std::fs::read_to_string(sb.data().join("allow-downgrade.threads")).unwrap();
    assert_eq!(allow.lines().next(), Some(old.as_str()), "{allow}");
    let last = sb.launches().pop().expect("a launch record");
    assert_eq!(last["version"], old.as_str(), "{last}");
    assert!(last["detail"].as_str().unwrap_or("").contains("DOWNGRADE ALLOWED by"), "the launch record logs the override: {last}");

    // A build with local support spends the override.
    let (rc, out) = sb.cauldron(&["pin", "threads", &new]);
    assert_eq!(rc, 0, "{out}");
    let (rc, out) = sb.cauldron(&["restart", "threads"]);
    assert_eq!(rc, 0, "{out}");
    wait_for("threads back on the build with local support", BUDGET, || sb.up_on(port, &new));
    assert!(!sb.data().join("allow-downgrade.threads").exists(), "the override must not outlive a launch of a build with local support");
    let _ = sb.cauldron(&["stop", "threads"]);
}

/// THE SAME BYPASS UNDER THE HOLDER: the re-pin restart is refused and the
/// running build stays up; once it dies, the launch is refused and the
/// service PARKS (no launch, no restart loop); the override revives it.
#[test]
fn under_the_holder_a_hand_edited_pin_is_refused_and_parks_without_a_loop() {
    let mut sb = Sandbox::new("held");
    let port = sb.declare();
    let (new, old) = sb.builds();
    let (rc, out) = sb.cauldron(&["pin", "threads", &new]);
    assert_eq!(rc, 0, "{out}");
    sb.start_daemon();
    let pid = wait_for("threads up on the build with local support", BUDGET, || sb.up_on(port, &new));
    sb.write_door_key();

    sb.hand_edit_pin(&new, &old);
    wait_for("the re-pin refused in the log", BUDGET, || sb.log().contains(&format!("now pins {old}; NOT restarting it: REFUSED")).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(sb.up_on(port, &new), Some(pid), "the refused re-pin must leave the running build up:\n{}", sb.log());
    let (_, status) = sb.cauldron(&["status", "threads"]);
    assert!(status.contains(&format!("re-pin to {old} REFUSED")), "status must show the refusal:\n{status}");

    // It dies: the launch of the older build is refused, and it parks.
    let _ = Command::new("/bin/kill").args(["-9", &pid.to_string()]).status();
    wait_for("PARKED on the refusal", BUDGET, || sb.log().contains("PARKED `threads`").then_some(()));
    let passes = wait_for("the holder's parked count", BUDGET, || sb.parked_count());
    wait_for("4 more parked passes", Duration::from_secs(60), || (sb.parked_count()? >= passes + 4).then_some(()));
    assert!(!listening(port), "a refused launch leaves the service down");
    assert!(sb.launches().iter().all(|r| r["version"] != old.as_str()), "the older build was never launched:\n{}", sb.log());
    assert!(!sb.log().contains("failed to start"), "a refusal is not a failed start:\n{}", sb.log());
    let (_, status) = sb.cauldron(&["status", "threads"]);
    assert!(status.contains("REFUSED"), "status must show why it is parked:\n{status}");

    // The override, asked of the holder: it launches the older build.
    let (rc, out) = sb.cauldron(&["restart", "threads", "--allow-downgrade"]);
    assert_eq!(rc, 0, "{out}");
    wait_for("threads up on the older build", BUDGET, || sb.up_on(port, &old));
    let rec = wait_for("the launch record of the older build", BUDGET, || {
        sb.launches().into_iter().find(|r| r["version"] == old.as_str())
    });
    assert!(rec["detail"].as_str().unwrap_or("").contains("DOWNGRADE ALLOWED by"), "{rec}");
    // Launched ONCE: the override revived the park, and no RESTART doubled it.
    std::thread::sleep(Duration::from_secs(3));
    let n = sb.launches().iter().filter(|r| r["version"] == old.as_str()).count();
    assert_eq!(n, 1, "the older build was launched {n} times:\n{}", sb.log());
}
