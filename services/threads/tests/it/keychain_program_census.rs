//! # KC2: no test of this line reaches the real keychain
//!
//! `src/keychain_program.rs` is the ONE place that decides which `security`
//! and which `claude` a process runs. This file proves four things about it:
//!
//! 1. **Its decision** (the unit arms): production is `/usr/bin/security` and
//!    the configured `claude`; under test `security` is the fake
//!    `CAULDRON_TEST_SECURITY` names, else `/usr/bin/false`, and a real Claude
//!    Code CLI is refused; only `CAULDRON_TEST_ALLOW_REAL_KEYCHAIN=1` reaches
//!    the real programs under test; a "fake" that is the real `security`
//!    (path, link, copy) is refused loudly.
//! 2. **There is no other place** (the census): no Rust source in the
//!    workspace names `/usr/bin/security` in code (comments do not count;
//!    string literals do), none runs a bare `security` or `claude` by
//!    `Command::new`, and a file that looks `claude` up on PATH asks the
//!    resolver. Every script that calls `security` or `claude` is on a named
//!    list, each with the guard it must carry. The lexer is
//!    `keychain_tripwire`'s (comments dropped, strings kept).
//! 3. **A crate binary a test spawns uses the fake** (the subprocess arms):
//!    the real `threads accounts health --json`, which reads the
//!    machine-default login, asks the test's logging fake; told the real
//!    program is the fake, it aborts; and a spawned `threads` refuses a real
//!    claude by ancestry alone.
//! 4. **The helper scripts make the same decision** (the script arm): the
//!    guard block in `claude-accounts` and `add-account` sends `security` to the
//!    marker's fake, `/usr/bin/false` or a PATH fake, never the real one, and
//!    refuses a real claude.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use threads::keychain_program::{
    child_marker, claude_program, decide, decide_claude, is_a_real_claude, is_cargo_test_harness_exe,
    security_command, security_program, this_process_is_a_test_harness, under_test, under_test_harness, Choice,
    ClaudeChoice, ALLOW_REAL_KEYCHAIN_VAR, ISOLATED_VAR, REAL_SECURITY, REFUSED_CLAUDE, TEST_SECURITY_VAR,
};

use crate::keychain_tripwire::{lex, Tok};

fn exe(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

// ── 1. the decision ────────────────────────────────────────────────────────

#[test]
fn production_is_the_real_program_whatever_the_opt_in_says() {
    assert_eq!(decide(false, None, None), Choice::Real);
    assert_eq!(decide(false, Some(OsStr::new("1")), None), Choice::Real);
    assert_eq!(decide(false, Some(OsStr::new("0")), None), Choice::Real);
}

#[test]
fn under_test_without_a_fake_is_refused() {
    assert_eq!(decide(true, None, None), Choice::Refused);
    assert_eq!(decide(true, Some(OsStr::new("0")), None), Choice::Refused);
    assert_eq!(decide(true, Some(OsStr::new("yes")), None), Choice::Refused);
    assert_eq!(decide(true, None, Some(OsStr::new(""))), Choice::Refused);
    assert_eq!(decide(true, None, Some(OsStr::new("relative/fake"))), Choice::Refused);
    assert_eq!(decide(true, None, Some(OsStr::new("/nonexistent/kc2/fake"))), Choice::Refused);
}

#[test]
fn the_marker_alone_puts_a_process_under_test() {
    assert_eq!(decide(false, None, Some(OsStr::new(""))), Choice::Refused);
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("security");
    exe(&f, "#!/bin/sh\nexit 44\n");
    assert_eq!(decide(false, None, Some(f.as_os_str())), Choice::Fake(f.clone()));
    assert_eq!(decide(true, None, Some(f.as_os_str())), Choice::Fake(f));
}

#[test]
fn only_the_opt_in_reaches_the_real_program_under_test() {
    assert_eq!(decide(true, Some(OsStr::new("1")), None), Choice::Real);
}

#[cfg(target_os = "macos")]
#[test]
fn a_fake_that_is_the_real_program_is_refused_loudly() {
    let r = OsStr::new(REAL_SECURITY);
    assert!(matches!(decide(true, None, Some(r)), Choice::Misconfigured(_)));
    assert!(matches!(decide(false, None, Some(r)), Choice::Misconfigured(_)));
    let d = tempfile::tempdir().unwrap();
    let link = d.path().join("security");
    std::os::unix::fs::symlink(REAL_SECURITY, &link).unwrap();
    assert!(matches!(decide(true, None, Some(link.as_os_str())), Choice::Misconfigured(_)));
    // A byte copy (copying reads the file; it does not run it).
    let copy = d.path().join("security-copy");
    std::fs::copy(REAL_SECURITY, &copy).unwrap();
    assert!(matches!(decide(true, None, Some(copy.as_os_str())), Choice::Misconfigured(_)));
}

#[test]
fn this_test_binary_is_under_test_and_never_runs_the_real_program() {
    assert!(this_process_is_a_test_harness(), "{:?}", std::env::current_exe());
    assert!(under_test_harness());
    assert!(under_test());
    assert_ne!(security_program(), Path::new(REAL_SECURITY));
    assert_ne!(security_command().get_program(), OsStr::new(REAL_SECURITY));
    // The accounts re-export is the same resolver.
    assert_eq!(threads::accounts::security_command().get_program(), security_program().as_os_str());
    // A helper this process starts is told it is under test (unless opted in).
    if std::env::var_os(ALLOW_REAL_KEYCHAIN_VAR).map_or(true, |v| v != "1") {
        let (k, v) = child_marker().expect("a child of a test is marked");
        assert_eq!(k, TEST_SECURITY_VAR);
        assert_ne!(v, OsStr::new(REAL_SECURITY));
    }
}

#[test]
fn the_harness_predicate() {
    assert!(is_cargo_test_harness_exe(Path::new("/t/debug/deps/threads-0123456789abcdef")));
    assert!(!is_cargo_test_harness_exe(Path::new("/t/debug/threads")));
    assert!(!is_cargo_test_harness_exe(Path::new("/t/debug/deps/threads-0123")));
    assert!(!is_cargo_test_harness_exe(Path::new("/t/debug/bin/threads-0123456789abcdef")));
}

/// A stand-in for each shape a real Claude Code install has, built in a temp
/// dir from nothing (none of them is the real CLI, and none is ever run).
struct ClaudeShapes {
    _d: tempfile::TempDir,
    native: PathBuf,
    big_copy: PathBuf,
    npm_wrapper: PathBuf,
    link_to_native: PathBuf,
    fake: PathBuf,
    small_macho: PathBuf,
    bin_dir: PathBuf,
}

fn claude_shapes() -> ClaudeShapes {
    let d = tempfile::tempdir().unwrap();
    let t = d.path();
    // The native installer's version store (the path is the mark).
    let native = t.join("home/.local/share/claude/versions/9.9.9");
    exe(&native, "#!/bin/sh\necho REAL-CLAUDE-RAN\n");
    // A copy of a native build elsewhere: a Mach-O bigger than any fake
    // (sparse, so this costs no disk).
    let big_copy = t.join("copies/claude");
    std::fs::create_dir_all(big_copy.parent().unwrap()).unwrap();
    std::fs::write(&big_copy, [0xcfu8, 0xfa, 0xed, 0xfe]).unwrap();
    std::fs::OpenOptions::new().write(true).open(&big_copy).unwrap().set_len(40 * 1024 * 1024).unwrap();
    std::fs::set_permissions(&big_copy, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A wrapper that execs the npm package.
    let npm_wrapper = t.join("wrap/claude");
    exe(&npm_wrapper, "#!/bin/sh\nexec node \"$HOME/.npm/lib/node_modules/@anthropic-ai/claude-code/cli.js\" \"$@\"\n");
    // `claude` on PATH as a link into the version store.
    let bin_dir = t.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let link_to_native = bin_dir.join("claude");
    std::os::unix::fs::symlink(&native, &link_to_native).unwrap();
    // What the suites use: a small script, and a small Mach-O.
    let fake = t.join("fakes/claude");
    exe(&fake, "#!/bin/sh\necho fake\n");
    let small_macho = t.join("fakes/sleep");
    std::fs::copy("/bin/sleep", &small_macho).unwrap();
    ClaudeShapes { _d: d, native, big_copy, npm_wrapper, link_to_native, fake, small_macho, bin_dir }
}

#[test]
fn a_real_claude_is_recognised_in_every_install_shape_and_a_fake_is_not() {
    let s = claude_shapes();
    for real in [&s.native, &s.big_copy, &s.npm_wrapper, &s.link_to_native] {
        assert!(is_a_real_claude(real), "{} is a real claude's shape", real.display());
    }
    for fake in [&s.fake, &s.small_macho] {
        assert!(!is_a_real_claude(fake), "{} is a fake", fake.display());
    }
    assert!(!is_a_real_claude(Path::new("/nonexistent/claude")), "a missing file runs nothing");
    // The suite's own fakes are fakes.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for f in ["fake-claude", "fake-claude-capture", "fake-claude-resend"] {
        assert!(!is_a_real_claude(&fixtures.join(f)), "fixtures/{f}");
    }
}

#[test]
fn the_claude_decision_production_keeps_under_test_refuses_the_real_one() {
    let s = claude_shapes();
    let path = std::env::join_paths([&s.bin_dir]).unwrap();
    let native = s.native.to_string_lossy().to_string();
    // Production: exactly what was configured, real or not.
    assert_eq!(decide_claude(false, None, "claude", Some(&path)), ClaudeChoice::Keep("claude".into()));
    assert_eq!(decide_claude(false, None, &native, None), ClaudeChoice::Keep(native.clone()));
    // Under test: the real one refused, by absolute path or found on PATH.
    assert!(matches!(decide_claude(true, None, &native, None), ClaudeChoice::Refused(_)));
    assert!(matches!(decide_claude(true, None, "claude", Some(&path)), ClaudeChoice::Refused(_)));
    // A fake kept, byte for byte as configured.
    let fake = s.fake.to_string_lossy().to_string();
    assert_eq!(decide_claude(true, None, &fake, None), ClaudeChoice::Keep(fake.clone()));
    assert_eq!(decide_claude(true, None, "claude", Some(OsStr::new("/nonexistent"))), ClaudeChoice::Keep("claude".into()));
    // The one opt-in.
    assert_eq!(decide_claude(true, Some(OsStr::new("1")), &native, None), ClaudeChoice::Keep(native.clone()));
    assert!(matches!(decide_claude(true, Some(OsStr::new("yes")), &native, None), ClaudeChoice::Refused(_)));
    // And this process (a harness) applies it.
    if std::env::var_os(ALLOW_REAL_KEYCHAIN_VAR).map_or(true, |v| v != "1") {
        assert_eq!(claude_program(&native), REFUSED_CLAUDE);
        assert_eq!(claude_program(&fake), fake);
    }
}

// ── 2. the census ──────────────────────────────────────────────────────────

/// The one file allowed to name the real program in code.
const THE_RESOLVER: &str = "services/threads/src/keychain_program.rs";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if name == "target" || name.starts_with('.') || name == "node_modules" || name == "__pycache__" {
                continue;
            }
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn workspace_files() -> Vec<PathBuf> {
    let root = workspace_root();
    let mut files = Vec::new();
    for top in ["services", "apps", "libs", "cli", "testkit", "mcp", "scripts", "claude-code"] {
        walk(&root.join(top), &mut files);
    }
    files
}

fn is_new_of(w: &[Tok], what: &str) -> bool {
    matches!(&w[0], Tok::Ident(n) if n == "new")
        && w[1] == Tok::Punct('(')
        && matches!(&w[2], Tok::Str(s) if s == what)
        && w[3] == Tok::Punct(')')
}

/// What a token stream does that only the resolver may: name the real
/// `security` in a string literal, run a bare `security` or `claude` with
/// `Command::new`, or look a `claude` up on PATH without asking the resolver.
fn violations(toks: &[Tok]) -> Vec<String> {
    let mut v = Vec::new();
    for t in toks {
        if let Tok::Str(s) = t {
            // Built at run time so this file holds no such literal itself.
            let real = format!("/usr/bin/{}", "security");
            // A sandbox profile that DENIES running it (`sandbox-exec`'s
            // `(deny process-exec (literal "<it>"))`, as `login_in_face`'s
            // old-daemon fence writes it) names it only to forbid it.
            let denied = s
                .replace(&format!("(deny process-exec (literal \\\"{real}\\\"))"), "")
                .replace(&format!("(deny process-exec (literal \"{real}\"))"), "");
            if denied.contains(&format!("bin/{}", "security")) {
                v.push(format!("string literal {s:?}"));
            }
        }
    }
    for w in toks.windows(4) {
        for what in ["security", "claude"] {
            if is_new_of(w, what) {
                v.push(format!("Command::new({what:?})"));
            }
        }
    }
    let ident = |n: &str| toks.iter().any(|t| matches!(t, Tok::Ident(i) if i == n));
    // Signing with a keychain identity (codesign reaches the keychain itself)
    // only behind the opt-in.
    let signs_with_identity = toks.windows(3).any(|w| {
        matches!(&w[0], Tok::Str(s) if s == "--sign") && w[1] == Tok::Punct(',') && !matches!(&w[2], Tok::Str(s) if s == "-")
    });
    if signs_with_identity && !ident("announce_if_not_real") {
        v.push("signs with a keychain identity without keychain_program::announce_if_not_real".to_string());
    }
    let names_claude = toks.iter().any(|t| matches!(t, Tok::Str(s) if s == "claude"));
    if names_claude && ident("split_paths") && !ident("claude_program") {
        v.push("looks `claude` up on PATH without keychain_program::claude_program".to_string());
    }
    v
}

#[test]
fn only_the_resolver_names_the_real_program_in_code() {
    let root = workspace_root();
    let files: Vec<PathBuf> = workspace_files().into_iter().filter(|f| f.extension() == Some(OsStr::new("rs"))).collect();
    // Positive sentinel: a census that does not find the crates is dead.
    assert!(files.len() > 200, "the census found only {} Rust files under {}", files.len(), root.display());
    let mut found_resolver = 0;
    let mut bad = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(f).unwrap_or_default();
        let v = violations(&lex(&src));
        if rel == THE_RESOLVER {
            found_resolver += v.len();
            continue;
        }
        for x in v {
            bad.push(format!("{rel}: {x}"));
        }
    }
    assert_eq!(found_resolver, 1, "the resolver must hold exactly one real-program literal");
    assert!(
        bad.is_empty(),
        "only {THE_RESOLVER} may decide the keychain programs (KC2); use \
         threads::keychain_program::{{security_command, claude_program}} or include that file:\n{}",
        bad.join("\n")
    );
    // The daemon's one `claude` spawn path asks the resolver.
    let spawn = std::fs::read_to_string(root.join("services/threads/src/spawn.rs")).unwrap();
    let body = spawn.split("pub fn claude_bin()").nth(1).expect("spawn::claude_bin").split("\n}\n").next().unwrap();
    assert!(body.contains("keychain_program::claude_program("), "spawn::claude_bin asks the resolver: {body}");
}

#[test]
fn the_census_counts_code_not_comments() {
    let real = format!(r#"fn f() {{ let _ = std::process::Command::new("/usr/bin/{}"); }}"#, "security");
    assert_eq!(violations(&lex(&real)).len(), 1);
    let bare = r#"fn f() { let _ = Command::new("security").arg("-h"); }"#;
    assert_eq!(violations(&lex(bare)).len(), 1);
    let claude = r#"fn f() { let _ = Command::new("claude").arg("-p"); }"#;
    assert_eq!(violations(&lex(claude)).len(), 1);
    let lookup = r#"fn f(p: &OsStr) -> Option<PathBuf> { std::env::split_paths(p).map(|d| d.join("claude")).find(|p| p.is_file()) }"#;
    assert_eq!(violations(&lex(lookup)).len(), 1);
    assert!(violations(&lex(&format!("{lookup} fn g() {{ claude_program(\"x\"); }}"))).is_empty());
    let sign = r#"fn f(id: &str) { Command::new("/usr/bin/codesign").args(["--force", "--sign", id]); }"#;
    assert_eq!(violations(&lex(sign)).len(), 1);
    let adhoc = r#"fn f() { Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]); }"#;
    assert!(violations(&lex(adhoc)).is_empty());
    let mentions = r#"
        //! Runs `/usr/bin/SEC` — a doc line.
        // Command::new("/usr/bin/SEC")
        /* Command::new("security") Command::new("claude") */
        fn g() { let _ = "security-shaped"; }
    "#
    .replace("SEC", "security");
    assert!(violations(&lex(&mentions)).is_empty(), "{:?}", lex(&mentions));
}

/// Does a non-comment line of this shell text RUN `security` or `claude` (as
/// a command word, not a mention inside a string)? Quote-aware: inside single
/// quotes nothing is a command; inside double quotes only `$(` and a backtick
/// start one.
fn script_calls(text: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    // A here-document's body: `(tag, quoted)`. A quoted one (`<<'EOF'`) is
    // text; in an unquoted one only `$(` and a backtick run a command.
    let mut heredoc: Option<(String, bool)> = None;
    for line in text.lines() {
        let t = line.trim_start();
        if let Some((tag, quoted)) = &heredoc {
            if t.trim_end() == tag {
                heredoc = None;
                continue;
            }
            if *quoted {
                continue;
            }
        } else if t.starts_with('#') {
            continue;
        }
        let in_body = heredoc.is_some();
        if !in_body {
            heredoc = heredoc_opened(line);
        }
        let c: Vec<char> = line.chars().collect();
        let (mut sq, mut dq, mut at_start, mut word) = (false, in_body, !in_body, String::new());
        let flush = |word: &mut String, at_start: &mut bool, found: &mut Vec<&'static str>| {
            if word.is_empty() {
                return;
            }
            let w = std::mem::take(word);
            if ["then", "do", "else", "!", "if", "while", "until", "exec", "command", "time", "elif"].contains(&w.as_str()) {
                *at_start = true;
                return;
            }
            let is_assign = w.contains('=')
                && w.split('=').next().map_or(false, |k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            if *at_start && is_assign {
                return;
            }
            if *at_start {
                for prog in ["security", "claude"] {
                    if w == prog && !found.contains(&prog) {
                        found.push(prog);
                    }
                }
            }
            *at_start = false;
        };
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            i += 1;
            if sq {
                if ch == '\'' {
                    sq = false;
                } else {
                    word.push(ch);
                }
                continue;
            }
            if ch == '\\' {
                if let Some(n) = c.get(i) {
                    word.push(*n);
                }
                i += 1;
                continue;
            }
            if ch == '$' && c.get(i) == Some(&'(') {
                // A command substitution: a new command starts, quoted or not.
                flush(&mut word, &mut at_start, &mut found);
                at_start = true;
                dq = false;
                i += 1;
                continue;
            }
            if dq {
                match ch {
                    '"' => dq = false,
                    '`' => {
                        flush(&mut word, &mut at_start, &mut found);
                        at_start = true;
                        dq = false;
                    }
                    _ => word.push(ch),
                }
                continue;
            }
            match ch {
                '\'' => sq = true,
                '"' => dq = true,
                ';' | '&' | '|' | '(' | ')' | '{' | '}' | '`' => {
                    flush(&mut word, &mut at_start, &mut found);
                    at_start = true;
                }
                c2 if c2.is_whitespace() => flush(&mut word, &mut at_start, &mut found),
                _ => word.push(ch),
            }
        }
        flush(&mut word, &mut at_start, &mut found);
    }
    found
}

/// The here-document a line opens (`<<EOF`, `<<-'EOF'`, `<< "EOF"`), if any.
fn heredoc_opened(line: &str) -> Option<(String, bool)> {
    let at = line.find("<<")?;
    let rest = &line[at + 2..];
    if rest.starts_with('<') {
        return None; // a here-string
    }
    let rest = rest.trim_start_matches('-').trim_start();
    let quoted = rest.starts_with('\'') || rest.starts_with('"');
    let tag: String = rest.trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (!tag.is_empty()).then_some((tag, quoted))
}

/// A shell script: a `.sh` file, or a file whose first line runs a shell.
fn is_shell(rel: &str, text: &str) -> bool {
    if rel.ends_with(".sh") || rel.ends_with(".bash") {
        return true;
    }
    let first = text.lines().next().unwrap_or("");
    first.starts_with("#!") && ["sh", "bash", "zsh"].iter().any(|s| first.trim_end().ends_with(s))
}

/// A python file that runs either program from an argv list.
fn python_calls(text: &str) -> bool {
    ["[\"security\"", "['security'", "[\"claude\"", "['claude'"].iter().any(|m| text.contains(m))
}

/// Every script that runs `security` or `claude`, and the guard each must
/// carry. A new script that runs either fails the census until it is listed
/// here with a guard.
const SCRIPTS: &[(&str, &str)] = &[
    // Production helpers: the KC2 guard block (refuses the real programs under
    // a test marker; inert in production).
    ("services/threads/scripts/add-account", "kc2-guard"),
    ("services/threads/scripts/claude-accounts", "kc2-guard"),
    // Suites that use the real keychain BY DESIGN: opt-in only, exit 3 first.
    ("services/threads/scripts/add-account-login_conformance_test.sh", "opt-in"),
    ("services/threads/scripts/claude-accounts-prune_conformance_test.sh", "opt-in"),
    ("services/threads/scripts/claude-accounts_conformance_test.sh", "opt-in"),
    ("services/threads/scripts/prove-accounts.sh", "opt-in"),
    // Brings its own `security` and `claude` fakes, first on PATH.
    ("services/threads/scripts/claude-accounts-identity-guard_conformance_test.sh", "own-fakes"),
];

const GUARD_START: &str = "# ── KC2 keychain guard";
const GUARD_END: &str = "# ── end KC2 keychain guard ──";
const OPT_IN_GATE: &str = "if [ \"${CAULDRON_TEST_ALLOW_REAL_KEYCHAIN:-}\" != 1 ]; then";

fn guard_block(text: &str) -> Option<&str> {
    let a = text.find(GUARD_START)?;
    let b = text[a..].find(GUARD_END)? + a + GUARD_END.len();
    Some(&text[a..b])
}

#[test]
fn every_script_that_runs_security_or_claude_is_listed_with_its_guard() {
    assert_eq!(script_calls("security find-generic-password -s x"), ["security"]);
    assert_eq!(script_calls("  x=\"$(CLAUDE_CONFIG_DIR=/d claude auth status)\""), ["claude"]);
    assert_eq!(script_calls("} | security -i >/dev/null"), ["security"]);
    assert!(script_calls("# security find\necho 'run claude-accounts'\nsay \"claude auth login\"").is_empty());
    assert!(script_calls("if grep -qE \"tccutil|add-generic-password|security +import\" f; then :; fi").is_empty());
    assert_eq!(script_calls("out=\"$(claude -p /usage)\""), ["claude"]);
    assert_eq!(script_calls("if ! security find-generic-password -a x; then"), ["security"]);
    assert!(script_calls("cat <<'EOF'\n  it never invokes\n  `claude`. And\nEOF\n").is_empty());
    assert_eq!(script_calls("cat <<EOF\nis $(security find-x)\nEOF\n"), ["security"]);
    assert_eq!(script_calls("cat <<'EOF'\nclaude\nEOF\nsecurity -i\n"), ["security"]);

    let root = workspace_root();
    let mut found = Vec::new();
    for f in workspace_files() {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().to_string();
        if rel.ends_with(".rs") || rel.ends_with(".md") || rel.ends_with(".json") || rel.ends_with(".jsonl") || rel.ends_with(".toml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let runs = if is_shell(&rel, &text) {
            !script_calls(&text).is_empty() || python_calls(&text)
        } else if rel.ends_with(".py") {
            python_calls(&text)
        } else {
            false
        };
        if runs {
            found.push(rel);
        }
    }
    found.sort();
    let mut listed: Vec<String> = SCRIPTS.iter().map(|(p, _)| p.to_string()).collect();
    listed.sort();
    let why: Vec<String> = found
        .iter()
        .filter(|f| !listed.contains(f))
        .flat_map(|f| {
            let text = std::fs::read_to_string(root.join(f)).unwrap_or_default();
            text.lines().enumerate().filter(|(_, l)| !script_calls(l).is_empty()).map(|(n, l)| format!("{f}:{}: {l}", n + 1)).take(3).collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(found, listed, "the scripts that run `security` or `claude` changed: list each with its guard (KC2):\n{}", why.join("\n"));

    let mut guards = Vec::new();
    for (rel, kind) in SCRIPTS {
        let text = std::fs::read_to_string(root.join(rel)).unwrap();
        match *kind {
            "kc2-guard" => {
                let g = guard_block(&text).unwrap_or_else(|| panic!("{rel}: no KC2 guard block"));
                let first_use = text.find("\n  security ").or_else(|| text.find("security find")).unwrap();
                assert!(text.find(GUARD_START).unwrap() < first_use, "{rel}: the guard comes before the first call");
                guards.push(g.to_string());
            }
            "opt-in" => {
                let gate = text.find(OPT_IN_GATE).unwrap_or_else(|| panic!("{rel}: no opt-in gate"));
                let first_call = text.lines().scan(0usize, |off, l| {
                    let at = *off;
                    *off += l.len() + 1;
                    Some((at, l))
                }).find(|(_, l)| !script_calls(l).is_empty()).map(|(at, _)| at).unwrap();
                assert!(gate < first_call, "{rel}: the opt-in gate comes before the first call");
            }
            "own-fakes" => {
                assert!(text.contains("cat > \"$BIN/security\""), "{rel}: writes its own security fake");
                assert!(text.contains("PATH=\"$BIN:$PATH\""), "{rel}: puts its fakes first on PATH");
            }
            other => panic!("unknown guard kind {other}"),
        }
    }
    assert_eq!(guards.len(), 2);
    assert_eq!(guards[0], guards[1], "the KC2 guard block is the same in both helpers");
}

// ── 3. a spawned crate binary asks the fake ─────────────────────────────────

/// The real `threads` binary, run as a test runs it (a child of this harness)
/// with the marker naming a logging fake: `accounts health --json` reads the
/// machine-default login (`Claude Code-credentials`), and that read reaches
/// the fake. The data dir and HOME are temp dirs.
#[test]
fn a_spawned_daemon_binary_asks_the_fake_named_by_the_marker() {
    let d = tempfile::tempdir().unwrap();
    let log = d.path().join("calls");
    let fake = d.path().join("security");
    exe(&fake, &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 44\n", log.display()));
    let home = d.path().join("home");
    let data = d.path().join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    // One slot: with no account at all the inventory reads no keychain item
    // (LM4), so there would be nothing for the fake to catch.
    std::fs::create_dir_all(data.join("accounts").join("aa")).unwrap();
    std::fs::write(data.join("accounts").join("aa").join(".claude.json"), "{}").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_threads"))
        .args(["accounts", "health", "--json"])
        .env_remove(ALLOW_REAL_KEYCHAIN_VAR)
        .env(TEST_SECURITY_VAR, &fake)
        .env("HOME", &home)
        .env("THREADS_HOME", &data)
        .env_remove("THREADS_CONFIG")
        .env_remove("THREADS_HEALTH_ADDR")
        .output()
        .unwrap();
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        calls.lines().any(|l| l.starts_with("find-generic-password") && l.contains("Claude Code-credentials")),
        "the spawned binary did not ask the fake for the machine-default login.\n\
         status {:?}\nstdout {}\nstderr {}\ncalls {calls:?}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The same binary told the real program IS the fake aborts before any call.
#[cfg(target_os = "macos")]
#[test]
fn a_spawned_binary_whose_fake_is_the_real_program_aborts() {
    let d = tempfile::tempdir().unwrap();
    // One slot, so a keychain read is attempted (LM4: none with no account).
    std::fs::create_dir_all(d.path().join("accounts").join("aa")).unwrap();
    std::fs::write(d.path().join("accounts").join("aa").join(".claude.json"), "{}").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_threads"))
        .args(["accounts", "health", "--json"])
        .env_remove(ALLOW_REAL_KEYCHAIN_VAR)
        .env(TEST_SECURITY_VAR, REAL_SECURITY)
        .env("HOME", d.path())
        .env("THREADS_HOME", d.path())
        .env_remove("THREADS_CONFIG")
        .env_remove("THREADS_HEALTH_ADDR")
        .output()
        .unwrap();
    use std::os::unix::process::ExitStatusExt;
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.signal(), Some(6), "{:?}\n{err}", out.status);
    assert!(err.contains("KC2 keychain guard"), "{err}");
}

/// A spawned `threads`, with NO environment marker (ancestry alone), told to
/// use a real claude (by path, and as `claude` on PATH), would spawn the
/// refused sentinel; told a fake, the fake. Read-only: `--claude-guard`
/// prints the program and spawns nothing.
#[test]
fn a_spawned_daemon_refuses_a_real_claude_by_ancestry_alone() {
    let s = claude_shapes();
    let guard = |claude_bin: Option<&Path>, path: &OsStr| -> String {
        let mut c = Command::new(env!("CARGO_BIN_EXE_threads"));
        c.arg("--claude-guard")
            .env_remove(TEST_SECURITY_VAR)
            .env_remove(ISOLATED_VAR)
            .env_remove(ALLOW_REAL_KEYCHAIN_VAR)
            .env("PATH", path);
        match claude_bin {
            Some(b) => c.env("THREADS_CLAUDE_BIN", b),
            None => c.env_remove("THREADS_CLAUDE_BIN"),
        };
        let o = c.output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let path = std::env::join_paths([s.bin_dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let refused = format!("claude: {REFUSED_CLAUDE}");
    assert_eq!(guard(Some(&s.native), &path), refused);
    assert_eq!(guard(Some(&s.big_copy), &path), refused);
    assert_eq!(guard(None, &path), refused, "`claude` found on PATH is the real one");
    assert_eq!(guard(Some(&s.fake), &path), format!("claude: {}", s.fake.display()));
}

// ── 4. the helper scripts' guard ────────────────────────────────────────────

/// The guard block itself, run by bash with each marker state: `security` is
/// the marker's fake, `/usr/bin/false`, or a PATH fake, never the real one;
/// the real program as the marker stops the script; a real claude is refused
/// and a fake one runs.
#[test]
fn the_script_guard_never_runs_the_real_programs() {
    let root = workspace_root();
    let text = std::fs::read_to_string(root.join("services/threads/scripts/claude-accounts")).unwrap();
    let block = guard_block(&text).expect("the guard block").to_string();
    let s = claude_shapes();
    let d = tempfile::tempdir().unwrap();
    let log = d.path().join("security.calls");
    let fake_sec = d.path().join("fake-sec/security");
    exe(&fake_sec, &format!("#!/bin/sh\nprintf 'marker-fake %s\\n' \"$*\" >> '{}'\nexit 0\n", log.display()));
    let path_fakes = d.path().join("path-fakes");
    exe(&path_fakes.join("security"), &format!("#!/bin/sh\nprintf 'path-fake %s\\n' \"$*\" >> '{}'\nexit 0\n", log.display()));
    exe(&path_fakes.join("claude"), "#!/bin/sh\necho FAKE-CLAUDE-RAN\n");
    let body = format!(
        "{block}\nsecurity find-generic-password -s kc2-probe; echo \"src=$?\"\nclaude --version; echo \"crc=$?\"\n"
    );
    let run = |path: &OsStr, vars: &[(&str, &OsStr)]| -> (i32, String) {
        let mut c = Command::new("/bin/bash");
        c.arg("-c").arg(&body).env_clear().env("PATH", path).env("HOME", d.path()).env("USER", "kc2-nobody");
        for (k, v) in vars {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let calls = || {
        let c = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::write(&log, "");
        c
    };
    let real_first = std::env::join_paths([s.bin_dir.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let fakes_first = std::env::join_paths([path_fakes.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();

    // The marker names a fake: it gets the call; the real claude is refused.
    let (rc, out) = run(&real_first, &[(TEST_SECURITY_VAR, fake_sec.as_os_str())]);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("src=0") && out.contains("crc=127") && out.contains("refused the real claude"), "{out}");
    assert!(!out.contains("REAL-CLAUDE-RAN"), "{out}");
    assert_eq!(calls(), "marker-fake find-generic-password -s kc2-probe\n");

    // The marker is empty: `/usr/bin/false`, nothing reached.
    let (_, out) = run(&real_first, &[(TEST_SECURITY_VAR, OsStr::new(""))]);
    assert!(out.contains("src=1"), "{out}");
    assert_eq!(calls(), "");

    // The marker names the real program: the script stops before any call.
    let (rc, out) = run(&real_first, &[(TEST_SECURITY_VAR, OsStr::new(REAL_SECURITY))]);
    assert_eq!(rc, 70, "{out}");
    assert!(out.contains("KC2 keychain guard") && !out.contains("src="), "{out}");

    // Only the isolation marker: the PATH's `security` when it is a fake, and
    // a fake claude runs.
    let (_, out) = run(&fakes_first, &[(ISOLATED_VAR, OsStr::new("1"))]);
    assert!(out.contains("src=0") && out.contains("FAKE-CLAUDE-RAN") && out.contains("crc=0"), "{out}");
    assert_eq!(calls(), "path-fake find-generic-password -s kc2-probe\n");

    // Only the isolation marker, and PATH's `security` is the real one:
    // `/usr/bin/false` instead (src=1), nothing logged.
    let (_, out) = run(&real_first, &[(ISOLATED_VAR, OsStr::new("1"))]);
    assert!(out.contains("src=1") && out.contains("crc=127"), "{out}");
    assert_eq!(calls(), "");

    // No marker: the guard is inert (production). Not run against the real
    // programs: the PATH here holds only fakes, and they are what runs.
    let (_, out) = run(&fakes_first, &[]);
    assert!(out.contains("src=0") && out.contains("FAKE-CLAUDE-RAN"), "{out}");
    assert_eq!(calls(), "path-fake find-generic-password -s kc2-probe\n");
}
