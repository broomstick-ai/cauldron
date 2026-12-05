//! **A downgrade of `threads` never strands a thread on a local model, and
//! never reopens the threads door without its key.**
//!
//! A `threads` build without local support reads `local:<name>` as a Claude
//! model: with a Claude account logged in it re-places such a thread on that
//! account and sends its prompt to Anthropic (measured on an earlier
//! release); with none it parks it, and sends it the moment an account is
//! added. Nothing can be written into the store that such a build would
//! honour. The same builds predate the threads door key
//! (`data/<env>/threads/door.secret`): launched, they open the threads door
//! to every local process with no key at all.
//!
//! So ONE check ([`check`]) stands in front of every way onto such a build:
//!
//! * `cauldron pin threads <older>` and `cauldron rollback threads`;
//! * EVERY LAUNCH: `launch_for_daemon`, which `cauldron start`, `cauldron
//!   restart` and every launch of the daemon holding the environment go
//!   through, whatever put the label in `env.toml` (a pin, a rollback, or a
//!   hand edit of the file);
//! * the daemon's re-pin restart and a requested restart, which check BEFORE
//!   they stop the build that is running, so a refused launch leaves it up.
//!
//! It refuses when the target build has no local support (read off its
//! bytes: the rollback marker's file name, which only a build with local
//! support carries, so no older binary is ever run) and EITHER this
//! environment has a threads door key (its presence alone proves a build
//! with local support has run on this store) OR the census counts a thread
//! on a local model. The census (`threads local-threads --json`, read-only)
//! is asked of a build that HAS local support: the one pinned or running
//! when it has, else the newest such build installed. With no key and no
//! such build, nothing on this store was ever put on a local model, and the
//! launch goes ahead.
//!
//! **The override is named, scoped and logged.** `--allow-downgrade` on
//! `pin`, `start` or `restart` writes [`ALLOW_FILE`] in the environment's
//! data root, holding the one label it allows (it may be written by
//! hand too). The daemon holding the environment reads the same file, so
//! its own launches and crash restarts of that build go ahead too. Every
//! launch it lets through is logged on stderr (the daemon's log) and in the
//! `launch` record of `supervisions.jsonl`. It allows that label only, and
//! it is removed by the first launch of a build with local support, so it
//! never carries over to a later downgrade.
//!
//! The supervisor's automatic rollback, when a Claude account exists, first
//! moves local threads back to their Claude models (`local-threads
//! --to-claude`, through the running daemon); when that cannot be done (no
//! account, the daemon it is rolling back from is not answering, or the door
//! key is present) it does NOT roll back: the service is parked on its
//! failures, which strands nothing, and the log says what to run.
//!
//! `cauldron --env <env> local-threads [--to-claude]` is the command line for
//! the same census and move, with the environment's store, door key and
//! address filled in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use env::decl::{self, Manifest};
use env::Environment;

/// The marker only a build with local support carries.
const LOCAL_SUPPORT_MARKER: &[u8] = b"local-threads-at-stop.json";

/// The override file, in the environment's data root: one line, the label of
/// the `threads` build whose launch is allowed although it predates local
/// threads and the door key.
pub const ALLOW_FILE: &str = "allow-downgrade.threads";

/// What the store holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    pub local_threads: u64,
    pub claude_accounts: u64,
}

/// **A launch or pin the guard refused.** Carried in the error chain so the
/// daemon can tell this refusal (park, do not count, do not retry) from a
/// failed start.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// Is `e` (anywhere in its chain) the guard's refusal?
pub fn is_refusal(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<Refused>())
}

/// What the check is in front of; it changes only the first words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Pin,
    Launch,
}

/// Read once per file version: a `threads` binary is tens of megabytes and
/// the daemon asks on its passes.
static SUPPORT: Mutex<Option<HashMap<(PathBuf, u64, Option<SystemTime>), bool>>> = Mutex::new(None);

/// Does the `threads` binary at `bin` support local models?
pub fn supports_local(bin: &Path) -> bool {
    let Ok(md) = std::fs::metadata(bin) else { return false };
    let key = (bin.to_path_buf(), md.len(), md.modified().ok());
    if let Some(v) = SUPPORT.lock().ok().and_then(|m| m.as_ref().and_then(|m| m.get(&key).copied())) {
        return v;
    }
    let v = match std::fs::read(bin) {
        Ok(bytes) => bytes.windows(LOCAL_SUPPORT_MARKER.len()).any(|w| w == LOCAL_SUPPORT_MARKER),
        Err(_) => return false,
    };
    if let Ok(mut m) = SUPPORT.lock() {
        m.get_or_insert_with(HashMap::new).insert(key, v);
    }
    v
}

/// The environment a `threads` command line needs to find this
/// environment's store, door key and daemon: the declaration's own `[env]`
/// (`THREADS_HOME`, `THREADS_DOOR_SECRET`), expanded, and the hosted port.
pub fn threads_env(env: &Environment) -> Result<Vec<(String, String)>> {
    let d = decl::load(&env.service_dir(), "threads")?;
    let data_dir = env.service_data("threads")?;
    let expand = |v: &str| v.replace("${CAULDRON_SERVICE_DATA_DIR}", &data_dir.display().to_string());
    let mut out = Vec::new();
    for k in ["THREADS_HOME", "THREADS_DOOR_SECRET"] {
        if let Some(v) = d.env.get(k) {
            out.push((k.to_string(), expand(v)));
        }
    }
    let addr = Manifest::load(&env.manifest()).ok().and_then(|m| m.hosted_addr("threads")).or_else(|| d.launch.as_ref().map(|l| l.addr.clone()));
    if let Some(port) = addr.as_deref().and_then(|a| a.rsplit(':').next()) {
        out.push(("THREADS_CHASSIS_PORT".into(), port.to_string()));
    }
    out.push(("THREADS_UPDATE_WATCH".into(), "off".into()));
    Ok(out)
}

/// The binary of `threads` version `label` in `env`.
pub fn binary_of(env: &Environment, label: &str) -> Result<PathBuf> {
    let d = decl::load(&env.service_dir(), "threads")?;
    let bin = d.build()?.bin.clone();
    Ok(env.build_dir("threads", label).join(bin))
}

/// The census, asked of the `threads` build at `bin`. `None` when that build
/// has no local support (it cannot count them, and it never made any).
pub fn census(env: &Environment, bin: &Path) -> Result<Option<Census>> {
    if !supports_local(bin) {
        return Ok(None);
    }
    let out = Command::new(bin)
        .args(["local-threads", "--json"])
        .envs(threads_env(env)?)
        .output()
        .with_context(|| format!("running {} local-threads --json", bin.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("");
    let v: serde_json::Value = serde_json::from_str(line).with_context(|| {
        format!(
            "{} local-threads --json answered no census (exit {:?}): {}{}",
            bin.display(),
            out.status.code(),
            text.trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        )
    })?;
    Ok(Some(Census {
        local_threads: v["local_threads"].as_u64().unwrap_or(0),
        claude_accounts: v["claude_accounts"].as_u64().unwrap_or(0),
    }))
}

/// **The `threads` builds that can answer the census**, best first: the one
/// pinned, then the one running, then every other installed build with local
/// support, newest first.
pub fn local_builds(env: &Environment) -> Vec<PathBuf> {
    let mut named: Vec<String> = Vec::new();
    if let Some(l) = Manifest::load(&env.manifest()).ok().and_then(|m| crate::resolve_launch(env, &m, "threads").ok()) {
        named.push(l.label);
    }
    if let Some(s) = env::seams::Table::load(&env.name, &env.data_root, &env.seams()).ok().and_then(|t| t.seams.get("threads").cloned()) {
        named.push(s.version);
    }
    let mut rest: Vec<(u64, String)> = std::fs::read_dir(env.builds_for("threads"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|l| !l.starts_with('.'))
                .map(|l| {
                    let at = std::fs::read_to_string(env.build_dir("threads", &l).join("build.json"))
                        .ok()
                        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                        .and_then(|v| v["built_at"].as_u64())
                        .unwrap_or(0);
                    (at, l)
                })
                .collect()
        })
        .unwrap_or_default();
    rest.sort_by(|a, b| b.cmp(a));
    named.extend(rest.into_iter().map(|(_, l)| l));
    let mut out: Vec<PathBuf> = Vec::new();
    for l in named {
        if let Ok(b) = binary_of(env, &l) {
            if !out.contains(&b) && supports_local(&b) {
                out.push(b);
            }
        }
    }
    out
}

/// The census from the best build that answers it. `Ok(None)`: no build with
/// local support is installed, so nothing here was put on a local model.
fn census_any(env: &Environment) -> Result<Option<Census>> {
    let mut last: Option<anyhow::Error> = None;
    for b in local_builds(env) {
        match census(env, &b) {
            Ok(Some(c)) => return Ok(Some(c)),
            Ok(None) => {}
            Err(e) => last = Some(e),
        }
    }
    match last {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

/// Where this environment's threads door key is, when it is there.
pub fn door_key(env: &Environment) -> Option<PathBuf> {
    let p = env::door_keys::threads_key_path(env);
    p.exists().then_some(p)
}

/// The override file of `env`.
pub fn allow_path(env: &Environment) -> PathBuf {
    env.data_root.join(ALLOW_FILE)
}

/// The label the override file allows, when there is one.
pub fn allowed_label(env: &Environment) -> Option<String> {
    let t = std::fs::read_to_string(allow_path(env)).ok()?;
    t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string)
}

/// **Write the override** for `label`: `how` says who asked (it is kept in
/// the file and printed).
pub fn allow(env: &Environment, label: &str, how: &str) -> Result<PathBuf> {
    let p = allow_path(env);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(
        &p,
        format!(
            "{label}\n# Written by `{how}` at {}. Allows the launch of `threads` {label} although it predates \
             local threads and the threads door key. Removed by the first launch of a build with local support.\n",
            crate::jobs::utc_iso(crate::secs_since_epoch())
        ),
    )
    .with_context(|| format!("writing {}", p.display()))?;
    eprintln!(
        "cauldron: DOWNGRADE OVERRIDE written: {} allows `threads` {label} to be launched in `{}` (asked for by `{how}`); \
         every launch it allows is logged",
        p.display(),
        env.name
    );
    Ok(p)
}

/// **After a launch of the `threads` binary at `bin`**: a build with local
/// support spends the override, so it never carries over to a later
/// downgrade.
pub fn launched(env: &Environment, bin: &Path) {
    let p = allow_path(env);
    if p.exists() && supports_local(bin) {
        match std::fs::remove_file(&p) {
            Ok(()) => eprintln!(
                "cauldron: removed the downgrade override {} — a `threads` build with local support is running",
                p.display()
            ),
            Err(e) => eprintln!("cauldron: could not remove the downgrade override {}: {e}", p.display()),
        }
    }
}

/// The exact commands that make a downgrade of `threads` in `env` safe. With
/// the door key present the last one needs the override, because moving
/// threads cannot put the key back.
pub fn commands(env: &str, target: &str, door_key: bool) -> String {
    format!(
        "  cauldron --env {env} local-threads               # lists the threads that run on local inference\n  \
         cauldron --env {env} local-threads --resource claude_code   # moves each back to its Claude model and account \
         (the current threads must be running and a Claude account logged in)\n  \
         cauldron --env {env} local-threads               # must now say that no thread runs on local inference\n  \
         cauldron --env {env} pin threads {target}{}",
        if door_key { " --allow-downgrade   # the door key cannot be moved: see below" } else { "" }
    )
}

/// **THE refusal, the one text** for `pin`, `rollback` and every launch.
fn refusal(env: &Environment, act: Act, label: &str, local: Option<u64>, unread: Option<&str>, key: Option<&Path>) -> String {
    let what = match act {
        Act::Pin => format!("pin `threads` to {label}"),
        Act::Launch => format!("launch `threads` {label}"),
    };
    let mut s = format!("REFUSED to {what}: {label} has no local support and no threads door key (it predates both).");
    if let Some(n) = local.filter(|n| *n > 0) {
        s.push_str(&format!(
            " {n} thread(s) run on local inference. Such a build does not know local inference and reads each as a thread on a Claude model: with a Claude \
             account it re-places each one on that account and SENDS ITS PROMPT TO ANTHROPIC; with none it parks \
             them and sends them when an account is added."
        ));
    }
    if let Some(e) = unread {
        s.push_str(&format!(
            " Whether any thread runs on local inference could not be read ({e}), and such a build would send any it \
             finds to Anthropic."
        ));
    }
    if let Some(k) = key {
        s.push_str(&format!(
            " This environment has a threads door key ({}), so a threads build with local support has run on this \
             store; {label} has no door key and would reopen the threads door, UNAUTHENTICATED, to every local \
             process.",
            k.display()
        ));
    }
    s.push_str(&format!("\nMove any thread on local inference first:\n{}\n", commands(&env.name, label, key.is_some())));
    s.push_str(&format!(
        "To run {label} anyway, knowing the above, ask for it by name: `--allow-downgrade` on that `pin`, or \
         `cauldron --env {e} restart threads --allow-downgrade` when env.toml already names {label}. Either writes \
         {allow} (one line: the label it allows), which the daemon holding `{e}` honours too, and every launch it \
         allows is logged. To keep local threads, pin a build with local support instead.",
        e = env.name,
        allow = allow_path(env).display()
    ));
    s
}

/// **THE GUARD.** May `threads` build `label` (binary `target`) be pinned or
/// launched in `env`? `Ok(None)`: yes, nothing to say. `Ok(Some(note))`: yes,
/// BY THE OVERRIDE — the note says so and the caller logs it. `Err`: the
/// refusal ([`Refused`]), with the commands.
pub fn check(env: &Environment, act: Act, label: &str, target: &Path) -> Result<Option<String>> {
    if supports_local(target) {
        return Ok(None);
    }
    let key = door_key(env);
    let (local, unread) = match census_any(env) {
        Ok(c) => (c.map(|c| c.local_threads), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    // The census is a reason only when it says so, or cannot say and there is
    // no key to decide it anyway.
    let unread = unread.filter(|_| key.is_none());
    if key.is_none() && unread.is_none() && local.unwrap_or(0) == 0 {
        return Ok(None);
    }
    if allowed_label(env).as_deref() == Some(label) {
        let mut why = Vec::new();
        if let Some(k) = &key {
            why.push(format!("the threads door key {} is present", k.display()));
        }
        if let Some(n) = local.filter(|n| *n > 0) {
            why.push(format!("{n} thread(s) run on local inference"));
        }
        if let Some(e) = &unread {
            why.push(format!("the local-thread census could not be read ({e})"));
        }
        return Ok(Some(format!(
            "DOWNGRADE ALLOWED by {}: `threads` {label} has no local support and no door key, and {}; it goes ahead \
             because that file names it",
            allow_path(env).display(),
            why.join(" and ")
        )));
    }
    Err(Refused(refusal(env, act, label, local, unread.as_deref(), key.as_deref())).into())
}

/// [`check`] for a label, its binary found through the declaration.
pub fn check_label(env: &Environment, act: Act, label: &str) -> Result<Option<String>> {
    check(env, act, label, &binary_of(env, label)?)
}

/// **`cauldron pin threads <label>`'s and `cauldron rollback threads`'s
/// check**: [`check`], with an override it lets through printed.
pub fn check_pin(env: &Environment, label: &str) -> Result<()> {
    if let Some(note) = check_label(env, Act::Pin, label)? {
        eprintln!("cauldron: {note}");
    }
    Ok(())
}

/// **The automatic rollback's check.** `true` when rolling `threads` back from
/// `pin` to `prev` strands no local thread — after moving them to their Claude
/// models when a Claude account exists. `false` (and the reason logged) when
/// the rollback must not happen; the caller then parks the service.
pub fn auto_rollback_ok(env: &Environment, pin: &str, prev: &str) -> bool {
    let (Ok(cur), Ok(old)) = (binary_of(env, pin), binary_of(env, prev)) else { return true };
    if supports_local(&old) {
        return true;
    }
    // THE DOOR KEY FIRST: nothing a move does puts it back, so with it present
    // the launch of `prev` would be refused anyway. Moving threads for a
    // rollback that cannot happen would only cost them their local model.
    if let Some(k) = door_key(env) {
        if allowed_label(env).as_deref() != Some(prev) {
            eprintln!(
                "cauldron: NOT rolling `threads` back to {prev}: it has no local support and no door key, and this \
                 environment has a threads door key ({}); {prev} would reopen the threads door with no key. Parking \
                 instead.\n{}",
                k.display(),
                commands(&env.name, prev, true)
            );
            return false;
        }
    }
    let c = match census(env, &cur) {
        Ok(Some(c)) => c,
        Ok(None) => return true,
        Err(e) => {
            eprintln!(
                "cauldron: NOT rolling `threads` back to {prev}: whether any thread runs on local inference could not be \
                 read ({e:#}), and {prev} has no local support. Parking instead.\n{}",
                commands(&env.name, prev, false)
            );
            return false;
        }
    };
    if c.local_threads == 0 {
        return true;
    }
    if c.claude_accounts > 0 {
        let moved = Command::new(&cur).args(["local-threads", "--to-claude"]).envs(threads_env(env).unwrap_or_default()).status();
        if let Ok(Some(after)) = census(env, &cur) {
            if after.local_threads == 0 {
                eprintln!(
                    "cauldron: moved {} local thread(s) back to their Claude models before rolling `threads` back to {prev}",
                    c.local_threads
                );
                return true;
            }
        }
        eprintln!(
            "cauldron: NOT rolling `threads` back to {prev}: {} thread(s) run on local inference and moving them to \
             their Claude models did not finish ({moved:?}; the daemon being rolled back from must answer for it). \
             Parking instead, which strands nothing.\n{}",
            c.local_threads,
            commands(&env.name, prev, false)
        );
        return false;
    }
    eprintln!(
        "cauldron: NOT rolling `threads` back to {prev}: {} thread(s) run on local inference and no Claude account is \
         logged in. {prev} has no local support: it would park them now and send their prompts to Anthropic as soon \
         as an account is added, and nothing in the store can stop it. Parking instead, which strands nothing. Fix \
         the current build, or move or delete the local threads, before rolling back by hand:\n{}",
        c.local_threads,
        commands(&env.name, prev, false)
    );
    false
}

/// **`cauldron --env <env> local-threads [--to-claude]`**: the `threads`
/// build's own `local-threads`, with this environment's store, door key and
/// address — the pinned build when it has local support, else the best
/// installed one that has (a pin onto an older build must not hide them).
pub fn verb_local_threads(args: &[String]) -> Result<i32> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--reviewed" {
            if it.next().is_none() {
                bail!("`cauldron local-threads --reviewed <dir>`: name the directory you reviewed");
            }
            continue;
        }
        // `--resource claude_code` (alias `--backend claude_code`) is the
        // same request as `--to-claude` (LM4); passed on as written.
        if matches!(a.as_str(), "--resource" | "--backend") {
            match it.next().map(|w| w.trim().to_ascii_lowercase().replace('-', "_")) {
                Some(w) if matches!(w.as_str(), "claude_code" | "claude") => continue,
                Some(w) => bail!("`cauldron local-threads {a} {w}`: this verb only moves threads off local inference; the one resource it moves them to is claude_code"),
                None => bail!("`cauldron local-threads {a}` needs a resource (claude_code)"),
            }
        }
        if !matches!(a.as_str(), "--to-claude" | "--json") {
            bail!("`cauldron local-threads` takes `--resource claude_code` (alias `--backend`, or `--to-claude`), `--json` or `--reviewed <dir>`, not `{a}`");
        }
    }
    let env = Environment::resolve()?;
    let m = Manifest::load(&env.manifest())?;
    let label = crate::resolve_launch(&env, &m, "threads").context("finding the pinned `threads` build")?.label;
    let Some(bin) = local_builds(&env).into_iter().next() else {
        println!("threads {label} has no local support, and no installed threads build has: no thread was put on local inference here");
        return Ok(0);
    };
    let st = Command::new(&bin).arg("local-threads").args(args).envs(threads_env(&env)?).status()?;
    Ok(st.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A root with the shipped threads declaration and two fake builds:
    /// `new` (local support; its census is `census_json`, and `--to-claude`
    /// leaves a file the next census reads as "none left"), `old` (none).
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn root(tag: &str, census_json: &str) -> (Scratch, Environment) {
        let dir = Scratch(std::env::temp_dir().join(format!("cauldron-local-guard-{tag}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        let root = dir.0.join("root");
        std::fs::create_dir_all(root.join("services")).unwrap();
        std::fs::write(root.join("services").join("threads.toml"), include_str!("../../services/threads.toml")).unwrap();
        let env = Environment {
            root: root.clone(),
            root_source: env::paths::Source::CauldronHome,
            name: "t".into(),
            name_source: env::paths::Source::Flag,
            data_root: root.join("data").join("t"),
        };
        let moved = root.join("moved");
        let new = format!(
            "#!/bin/sh\n# local-threads-at-stop.json\nif [ \"$2\" = \"--to-claude\" ]; then : > {m}; exit 0; fi\n\
             if [ -e {m} ]; then echo '{{\"local_threads\":0,\"claude_accounts\":1}}'; exit 0; fi\necho '{census_json}'; exit 3\n",
            m = moved.display()
        );
        for (label, body) in [("new", new.as_str()), ("old", "#!/bin/sh\necho old\n")] {
            let d = env.build_dir("threads", label);
            std::fs::create_dir_all(&d).unwrap();
            let b = d.join("threads");
            std::fs::write(&b, body).unwrap();
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (dir, env)
    }

    /// What a daemon with local support mints at its first start.
    fn write_key(env: &Environment) {
        let k = env::door_keys::threads_key_path(env);
        std::fs::create_dir_all(k.parent().unwrap()).unwrap();
        std::fs::write(&k, "0".repeat(64)).unwrap();
    }

    #[test]
    fn a_pin_to_a_build_without_local_support_is_refused_while_a_thread_is_local() {
        let (_d, env) = root("pin", r#"{"local_threads":2,"claude_accounts":0}"#);
        let new = binary_of(&env, "new").unwrap();
        assert!(supports_local(&new) && !supports_local(&binary_of(&env, "old").unwrap()));
        let e = check_pin(&env, "old").unwrap_err().to_string();
        assert!(e.contains("REFUSED") && e.contains("2 thread(s)"), "{e}");
        assert!(e.contains("cauldron --env t local-threads --resource claude_code") && e.contains("cauldron --env t pin threads old"), "{e}");
        check_pin(&env, "new").expect("a build with local support may be pinned");
    }

    /// The door key's presence alone refuses a build that predates it: no
    /// census is needed (this one counts no local thread).
    #[test]
    fn a_launch_of_a_pre_local_build_is_refused_when_a_door_key_exists() {
        let (_d, env) = root("key", r#"{"local_threads":0,"claude_accounts":1}"#);
        let old = binary_of(&env, "old").unwrap();
        assert_eq!(check(&env, Act::Launch, "old", &old).unwrap(), None, "no key and no local thread: allowed");
        write_key(&env);
        let e = check(&env, Act::Launch, "old", &old).unwrap_err();
        assert!(is_refusal(&e), "the daemon must be able to tell the refusal from a failed start");
        let t = e.to_string();
        assert!(t.starts_with("REFUSED to launch `threads` old:"), "{t}");
        assert!(t.contains("door key") && t.contains("UNAUTHENTICATED"), "{t}");
        assert!(!t.contains("thread(s) run on local inference"), "no local thread was counted: {t}");
        assert!(t.contains("cauldron --env t pin threads old --allow-downgrade"), "{t}");
        assert!(t.contains("cauldron --env t restart threads --allow-downgrade"), "{t}");
        assert!(t.contains(ALLOW_FILE), "{t}");
    }

    #[test]
    fn a_launch_of_a_pre_local_build_is_refused_when_local_threads_exist() {
        let (_d, env) = root("launchlocal", r#"{"local_threads":3,"claude_accounts":1}"#);
        let old = binary_of(&env, "old").unwrap();
        let launch = check(&env, Act::Launch, "old", &old).unwrap_err().to_string();
        assert!(launch.contains("3 thread(s) run on local inference") && launch.contains("SENDS ITS PROMPT TO ANTHROPIC"), "{launch}");
        assert!(!launch.contains("UNAUTHENTICATED"), "there is no door key here: {launch}");
        // ONE TEXT: the pin refusal and the launch refusal differ only in
        // their first words.
        let pin = check_pin(&env, "old").unwrap_err().to_string();
        let tail = |s: &str| s.split_once(": ").map(|(_, t)| t.to_string()).unwrap();
        assert!(pin.starts_with("REFUSED to pin `threads` to old:"), "{pin}");
        assert_eq!(tail(&pin), tail(&launch));
    }

    /// No key, and the census cannot be read: refused (fail closed).
    #[test]
    fn a_launch_is_refused_when_the_census_cannot_be_read_and_there_is_no_key() {
        let (_d, env) = root("unread", "not a census");
        let e = check(&env, Act::Launch, "old", &binary_of(&env, "old").unwrap()).unwrap_err().to_string();
        assert!(e.contains("could not be read"), "{e}");
    }

    #[test]
    fn the_override_allows_that_label_only_and_a_build_with_local_support_spends_it() {
        let (_d, env) = root("allow", r#"{"local_threads":1,"claude_accounts":0}"#);
        write_key(&env);
        let old = binary_of(&env, "old").unwrap();
        allow(&env, "some-other-build", "test").unwrap();
        assert!(check(&env, Act::Launch, "old", &old).is_err(), "an override for another label allows nothing here");
        allow(&env, "old", "test").unwrap();
        assert_eq!(allowed_label(&env).as_deref(), Some("old"));
        let note = check(&env, Act::Launch, "old", &old).unwrap().expect("allowed BY the override, and said");
        assert!(note.starts_with("DOWNGRADE ALLOWED by") && note.contains("door key") && note.contains("1 thread(s)"), "{note}");
        launched(&env, &old);
        assert!(allow_path(&env).exists(), "launching the allowed build keeps the override (its crash restarts too)");
        launched(&env, &binary_of(&env, "new").unwrap());
        assert!(!allow_path(&env).exists(), "a build with local support spends it");
        assert!(check(&env, Act::Launch, "old", &old).is_err(), "and the next downgrade is refused again");
    }

    #[test]
    fn a_build_with_local_support_is_allowed_with_a_key_and_local_threads() {
        let (_d, env) = root("newok", r#"{"local_threads":4,"claude_accounts":0}"#);
        write_key(&env);
        assert_eq!(check(&env, Act::Launch, "new", &binary_of(&env, "new").unwrap()).unwrap(), None);
    }

    #[test]
    fn with_the_door_key_the_automatic_rollback_parks_without_moving_threads() {
        let (_d, env) = root("keyroll", r#"{"local_threads":1,"claude_accounts":1}"#);
        write_key(&env);
        assert!(!auto_rollback_ok(&env, "new", "old"));
        assert!(!env.root.join("moved").exists(), "no thread was moved for a rollback that cannot happen");
    }

    #[test]
    fn with_no_claude_account_the_automatic_rollback_parks_instead() {
        let (_d, env) = root("zero", r#"{"local_threads":1,"claude_accounts":0}"#);
        assert!(!auto_rollback_ok(&env, "new", "old"));
        assert!(!env.root.join("moved").exists(), "nothing was moved with no account to move to");
        assert!(auto_rollback_ok(&env, "old", "new"), "a rollback onto a build with local support is not checked");
    }

    #[test]
    fn with_a_claude_account_the_automatic_rollback_moves_them_first() {
        let (_d, env) = root("acct", r#"{"local_threads":1,"claude_accounts":1}"#);
        assert!(auto_rollback_ok(&env, "new", "old"));
        assert!(env.root.join("moved").exists(), "`local-threads --to-claude` ran before the rollback");
    }
}
