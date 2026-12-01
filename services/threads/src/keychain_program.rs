//! # The ONE place that decides which keychain-reaching program a process runs (KC2)
//!
//! Two programs on this machine can read the owner's login keychain on this
//! line's behalf: `security` (every keychain call the threads daemon, its CLI
//! and its helper scripts make) and `claude` (the CLI the daemon spawns for a
//! turn, which itself runs `security` for its credentials and reads its config
//! dir). Every process this workspace builds gets both programs from here:
//!
//! * [`security_program`] / [`security_command`] — the `security` it runs;
//! * [`claude_program`] — the `claude` it spawns (`spawn::claude_bin`);
//! * [`child_marker`] — what a helper script it starts is told, so the script
//!   makes the same decision (`scripts/claude-accounts`, `scripts/add-account`).
//!
//! No other Rust file may name `/usr/bin/security` in code, and no other file
//! may spawn a bare `claude`: `tests/it/keychain_program_census.rs` lexes every
//! Rust source of the workspace (and lists every script that calls either
//! program) and fails if a new site appears.
//!
//! ## The decision
//!
//! **Production is unchanged.** Outside a test regime the program is
//! `/usr/bin/security`, and `claude` is `THREADS_CLAUDE_BIN` or `claude` on
//! PATH, exactly as before. No variable below changes that.
//!
//! A process is **under test** ([`under_test`]) when any of:
//! * it is a cargo test harness executable (`<target>/<profile>/deps/<name>-<16 hex>`);
//! * one of its six nearest ancestors is one (a daemon or CLI a test spawned);
//! * [`TEST_SECURITY_VAR`] is in its environment (a scratch daemon started for
//!   a test, or a helper such a daemon started: [`child_marker`]);
//! * [`ISOLATED_VAR`]`=1` is in its environment. That is the workspace's
//!   test-only isolation marker (`testkit/test-isolation`), exported at load
//!   by every test binary that links it, so it reaches a daemon that
//!   re-parented to launchd, which the ancestry walk cannot see.
//!
//! Under test:
//! * `security` is the fake [`TEST_SECURITY_VAR`] names (an absolute path to a
//!   program that is not the real one, e.g. a logging fake), else
//!   `/usr/bin/false`, so a call fails as an absent item or a refused write
//!   does. A marker naming the real program (its path, a link, a hard link or
//!   a byte copy) aborts the process with a `KC2 keychain guard` line.
//! * `claude` is whatever was configured, unless that resolves to a REAL Claude
//!   Code CLI ([`is_a_real_claude`]); then it is [`REFUSED_CLAUDE`], a path that
//!   does not exist, so the spawn fails as a missing CLI does, and a
//!   `KC2 keychain guard` line says so on stderr.
//! * [`ALLOW_REAL_KEYCHAIN_VAR`]`=1` is the one opt-in to the real programs.
//!   Nothing in the suites sets it.
//!
//! This file is `std` only and has no `unsafe`, so another crate's tests can
//! include it with `#[path]` and share this decision rather than copy it
//! (`cli/tests/it/own_launch_path.rs`). It needs one thing from its includer:
//! `super::ancestors_hold_a_test_harness()` — in this crate the parent-chain
//! walk in `keychain_ancestry.rs` (libc); in a test harness that includes it,
//! a function returning `false` suffices (the includer is itself the harness).

#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The real program. The only `/usr/bin/security` literal in the workspace's
/// code.
pub const REAL_SECURITY: &str = "/usr/bin/security";

/// What a process under test runs when it has no usable fake.
pub const REFUSED_SECURITY: &str = "/usr/bin/false";

/// What a process under test spawns instead of a real `claude`: a path that
/// does not exist, so the spawn fails as a missing CLI does.
pub const REFUSED_CLAUDE: &str = "/nonexistent/kc2-keychain-guard-refused-a-real-claude-under-test";

/// The one opt-in: `=1` lets a process under test run the real programs.
pub const ALLOW_REAL_KEYCHAIN_VAR: &str = "CAULDRON_TEST_ALLOW_REAL_KEYCHAIN";

/// The test marker, and the fake `security` it names.
pub const TEST_SECURITY_VAR: &str = "CAULDRON_TEST_SECURITY";

/// The workspace's test-only isolation marker (`testkit/test-isolation`).
pub const ISOLATED_VAR: &str = "CAULDRON_ISOLATED";

/// What [`decide`] chose for `security`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// `/usr/bin/security`: production, or a test that opted in.
    Real,
    /// The fake [`TEST_SECURITY_VAR`] names.
    Fake(PathBuf),
    /// `/usr/bin/false`: under test, no usable fake.
    Refused,
    /// [`TEST_SECURITY_VAR`] names the real program. The process aborts.
    Misconfigured(String),
}

fn opted_in(allow: Option<&OsStr>) -> bool {
    allow.map_or(false, |v| v == "1")
}

/// The `security` decision, pure: `under_test` is [`under_test`]; `allow` and
/// `fake` are the two variables' values.
pub fn decide(under_test: bool, allow: Option<&OsStr>, fake: Option<&OsStr>) -> Choice {
    if !under_test && fake.is_none() {
        return Choice::Real;
    }
    if opted_in(allow) {
        return Choice::Real;
    }
    let Some(fake) = fake else { return Choice::Refused };
    if fake.is_empty() {
        return Choice::Refused;
    }
    let p = Path::new(fake);
    if is_the_real_security(p) {
        return Choice::Misconfigured(format!("{TEST_SECURITY_VAR}={} is the real {REAL_SECURITY}", p.display()));
    }
    if !p.is_absolute() || !p.is_file() {
        return Choice::Refused;
    }
    Choice::Fake(p.to_path_buf())
}

/// Is `p` the real program: the path itself, a link to it, or a copy of its
/// bytes (a copy of the system binary reads the same keychain)?
pub fn is_the_real_security(p: &Path) -> bool {
    let real = Path::new(REAL_SECURITY);
    if p == real {
        return true;
    }
    if let (Ok(a), Ok(b)) = (p.canonicalize(), real.canonicalize()) {
        if a == b {
            return true;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(p), std::fs::metadata(real)) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return true;
            }
            if a.len() == b.len() && a.len() > 0 {
                if let (Ok(x), Ok(y)) = (std::fs::read(p), std::fs::read(real)) {
                    return x == y;
                }
            }
        }
    }
    false
}

/// Whether this process is under test (see the module docs). Read once.
pub fn under_test() -> bool {
    static UNDER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UNDER.get_or_init(|| {
        std::env::var_os(TEST_SECURITY_VAR).is_some()
            || std::env::var_os(ISOLATED_VAR).map_or(false, |v| v == "1")
            || under_test_harness()
    })
}

/// The `security` every keychain call in this process runs. Decided once.
pub fn security_program() -> &'static Path {
    static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PROGRAM.get_or_init(|| {
        let allow = std::env::var_os(ALLOW_REAL_KEYCHAIN_VAR);
        let fake = std::env::var_os(TEST_SECURITY_VAR);
        match decide(under_test(), allow.as_deref(), fake.as_deref()) {
            Choice::Real => PathBuf::from(REAL_SECURITY),
            Choice::Fake(p) => p,
            Choice::Refused => PathBuf::from(REFUSED_SECURITY),
            Choice::Misconfigured(why) => {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr(),
                    "KC2 keychain guard: {why}. A process under test may not run the real \
                     keychain program. Aborting before any keychain call."
                );
                std::process::abort();
            }
        }
    })
}

/// A `Command` for [`security_program`].
pub fn security_command() -> std::process::Command {
    std::process::Command::new(security_program())
}

/// For a TEST that would read the keychain itself (a codesigning-identity
/// lookup): say on stderr that it does not read the real one, and how to opt
/// in. Returns whether the real program is in use.
pub fn announce_if_not_real(what: &str) -> bool {
    let real = security_program() == Path::new(REAL_SECURITY);
    if !real {
        eprintln!(
            "NOT RUN against the real keychain: {what} would use {} (KC2). \
             Set {ALLOW_REAL_KEYCHAIN_VAR}=1 to read the login keychain on purpose.",
            security_program().display()
        );
    }
    real
}

/// **What a child this process starts is told** (a helper script): under
/// test, [`TEST_SECURITY_VAR`] = the `security` this process resolved (empty
/// when that is `/usr/bin/false`), so the child is under test too and runs
/// the same program. `None` in production: the child's environment is
/// untouched.
pub fn child_marker() -> Option<(&'static str, OsString)> {
    if !under_test() || opted_in(std::env::var_os(ALLOW_REAL_KEYCHAIN_VAR).as_deref()) {
        return None;
    }
    let p = security_program();
    let v = if p == Path::new(REFUSED_SECURITY) { OsString::new() } else { p.as_os_str().to_owned() };
    Some((TEST_SECURITY_VAR, v))
}

// ── claude ─────────────────────────────────────────────────────────────────

/// Bigger than any fake a test writes, smaller than any Claude Code build
/// (a native build is a single executable of a few hundred MiB).
const NATIVE_CLAUDE_MIN_BYTES: u64 = 32 * 1024 * 1024;

/// Path fragments that only a Claude Code install has: the native installer's
/// version store, the npm package, the old local install, the Homebrew cask.
const REAL_CLAUDE_PATH_SIGNS: &[&str] =
    &["/share/claude/versions/", "/@anthropic-ai/claude-code", "/.claude/local/", "/Caskroom/claude-code/"];

/// Where a Claude Code install puts its `claude`, relative to a home.
const HOME_INSTALL_POINTS: &[&str] = &[".local/bin/claude", ".claude/local/claude", ".npm-global/bin/claude", ".bun/bin/claude"];
/// And outside any home.
const SYSTEM_INSTALL_POINTS: &[&str] = &["/opt/homebrew/bin/claude", "/usr/local/bin/claude"];

/// The homes whose install points count: `$HOME`, and the account's own
/// home from the passwd database (`super::account_home`; a test's `HOME` is
/// usually a scratch dir). No home path is written into the binary: a
/// release bundle may not carry one (`check-release-bundle`).
fn candidate_homes() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        v.push(PathBuf::from(h));
    }
    if let Some(h) = super::account_home() {
        if !v.contains(&h) {
            v.push(h);
        }
    }
    v
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}
#[cfg(not(unix))]
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// **Is `p` a real Claude Code CLI?** (as opposed to a test's fake). Any of:
/// its resolved path carries an install's mark ([`REAL_CLAUDE_PATH_SIGNS`]);
/// it is the same file as an install point's `claude`; it is a Mach-O
/// executable bigger than any fake (a copy of the native build); or it is a
/// script whose head names the Claude Code package (a wrapper that execs it).
/// A path that does not exist is not one (nothing can run).
pub fn is_a_real_claude(p: &Path) -> bool {
    let Ok(canon) = p.canonicalize() else { return false };
    let s = canon.to_string_lossy();
    if REAL_CLAUDE_PATH_SIGNS.iter().any(|m| s.contains(m)) {
        return true;
    }
    let mut points: Vec<PathBuf> = SYSTEM_INSTALL_POINTS.iter().map(PathBuf::from).collect();
    for h in candidate_homes() {
        points.extend(HOME_INSTALL_POINTS.iter().map(|r| h.join(r)));
    }
    if points.iter().any(|pt| same_file(pt, &canon)) {
        return true;
    }
    let Ok(meta) = std::fs::metadata(&canon) else { return false };
    let mut head = Vec::new();
    {
        use std::io::Read;
        let Ok(f) = std::fs::File::open(&canon) else { return false };
        let _ = f.take(64 * 1024).read_to_end(&mut head);
    }
    let macho = head.len() >= 4
        && matches!(&head[..4], [0xcf, 0xfa, 0xed, 0xfe] | [0xce, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xfe, 0xed, 0xfa, 0xcf]);
    if macho && meta.len() >= NATIVE_CLAUDE_MIN_BYTES {
        return true;
    }
    if head.starts_with(b"#!") {
        let text = String::from_utf8_lossy(&head);
        if ["@anthropic-ai/claude-code", "share/claude/versions", ".claude/local/"].iter().any(|m| text.contains(m)) {
            return true;
        }
    }
    false
}

/// `name` as `exec` would find it: itself when it holds a `/`, else the
/// first executable file of that name on `path`.
pub fn resolve_on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name));
    }
    let path = path?;
    std::env::split_paths(path).map(|d| d.join(name)).find(|c| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(c).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            c.is_file()
        }
    })
}

/// What [`decide_claude`] chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeChoice {
    /// Spawn exactly what was configured (production; or a fake under test;
    /// or a test that opted in).
    Keep(String),
    /// Under test, the configured program is a real Claude Code CLI at this
    /// path: spawn [`REFUSED_CLAUDE`] instead.
    Refused(PathBuf),
}

/// The `claude` decision, pure but for reading the candidate file:
/// `configured` is `THREADS_CLAUDE_BIN` (or `claude`), `path` the PATH a
/// spawn would search.
pub fn decide_claude(under_test: bool, allow: Option<&OsStr>, configured: &str, path: Option<&OsStr>) -> ClaudeChoice {
    if !under_test || opted_in(allow) {
        return ClaudeChoice::Keep(configured.to_string());
    }
    match resolve_on_path(configured, path) {
        Some(p) if is_a_real_claude(&p) => ClaudeChoice::Refused(p),
        _ => ClaudeChoice::Keep(configured.to_string()),
    }
}

/// **The `claude` this process spawns**, given what is configured. In
/// production exactly `configured`. Under test, [`REFUSED_CLAUDE`] when
/// `configured` is a real Claude Code CLI (said once per program on stderr).
pub fn claude_program(configured: &str) -> String {
    if !under_test() {
        return configured.to_string();
    }
    let allow = std::env::var_os(ALLOW_REAL_KEYCHAIN_VAR);
    let path = std::env::var_os("PATH");
    match decide_claude(true, allow.as_deref(), configured, path.as_deref()) {
        ClaudeChoice::Keep(s) => s,
        ClaudeChoice::Refused(p) => {
            static SAID: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if !said.contains(&p) {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr(),
                    "KC2 keychain guard: refused to spawn the real claude ({}) in a process under test: \
                     it reads the login keychain and its config dir. A test uses the suite's fake \
                     (THREADS_CLAUDE_BIN); {ALLOW_REAL_KEYCHAIN_VAR}=1 allows the real one on purpose.",
                    p.display()
                );
                said.push(p);
            }
            REFUSED_CLAUDE.to_string()
        }
    }
}

// ── the harness predicate ──────────────────────────────────────────────────

/// Is this process a cargo test harness — `<target>/<profile>/deps/<name>-<16
/// hex>`? Decided once.
pub fn this_process_is_a_test_harness() -> bool {
    static ARMED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ARMED.get_or_init(|| std::env::current_exe().map(|p| is_cargo_test_harness_exe(&p)).unwrap_or(false))
}

/// The path predicate under [`this_process_is_a_test_harness`].
pub fn is_cargo_test_harness_exe(exe: &Path) -> bool {
    let in_deps = exe.parent().and_then(|d| d.file_name()).map_or(false, |n| n == "deps");
    let hashed = exe
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.rsplit_once('-'))
        .map_or(false, |(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    in_deps && hashed
}

/// Whether this process, or one of its six nearest ancestors, is a cargo test
/// harness executable. Read once.
pub fn under_test_harness() -> bool {
    static UNDER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UNDER.get_or_init(|| this_process_is_a_test_harness() || super::ancestors_hold_a_test_harness())
}
