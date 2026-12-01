//! **THE ACCOUNT LOGIN, RUN BY THIS INTERFACE IN THE PERSON'S SESSION** (#30).
//!
//! Issue #30 asks for the login to be shown in the interface and not run as
//! an interactive command line in a headless daemon. So the
//! threads daemon no longer runs `add-account --login` (and through it the
//! interactive `claude auth login`). It prepares (`accounts/login/prepare`:
//! it snapshots the slot so a wrong-account login can be undone, and names
//! the command), this module runs that command HERE — with this terminal's
//! PATH, in this login session, where a macOS keychain dialog is seen — and
//! the daemon settles (`accounts/login/{session_id}/settle`: who did the slot
//! sign in as; refused and reverted when it is not the account it is for).
//!
//! # The pipe protocol, measured against `claude` v2.1.220 (moved here from
//! the daemon's `login.rs`)
//!
//! * On a PIPE the child prints a banner, the URL on a line beginning
//!   `If the browser didn't open, visit:`, then the prompt `Paste code here if
//!   prompted >` with NO trailing newline, in plain UTF-8 with no escapes. A
//!   pty would wrap the URL in OSC-8 and repeat it in colour, so pipes it is.
//! * **The code must be written AFTER the prompt appears**: input pre-fed into
//!   the pipe is consumed at startup and lost.
//! * **EOF on stdin is IGNORED**: closing the pipe does not end the child. So
//!   this side owns every timeout, and a child is always KILLED, never just
//!   dropped — as a process GROUP, because `add-account` is a bash script and
//!   `claude` is its child.
//!
//! The code he pastes goes to the child's stdin and nowhere else: not to the
//! daemon, not to a log, not to a frame.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long the login script may take to print the sign-in address and the
/// paste prompt. Measured time to first output of `claude` is ~1.2 s; this
/// bounds the whole startup `add-account` runs before it (its keychain
/// baseline read, the distinct-account preflight, a `security` call or two).
pub const URL_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the script may take to finish after the code is written: the
/// token exchange, then its distinct-account checks and the registry step.
pub const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(180);

/// The marker `claude` prints immediately before it blocks on stdin. Matched
/// as a SUBSTRING with no newline: there is none until the answer.
pub const PASTE_PROMPT: &str = "Paste code here";

/// The line `claude` prints the URL on when no browser opened, which is
/// always: the daemon names `--no-browser`.
pub const URL_LINE: &str = "If the browser didn't open, visit:";

/// The variables the child never inherits from this terminal: the two
/// `add-account` refuses to run with (`CLAUDE_CODE_OAUTH_TOKEN` makes
/// `claude` delete the machine login on exit, upstream #37512;
/// `CLAUDE_CONFIG_DIR` takes away its baseline) and `ANTHROPIC_API_KEY`,
/// plus every variable that makes a shell source a file or an interpreter
/// load code from a path the caller chose (the daemon's `helpers` list).
const REMOVED: &[&str] = &[
    "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "CLAUDE_CONFIG_DIR",
    "BASH_ENV", "ENV", "IFS", "CDPATH", "GLOBIGNORE", "SHELLOPTS", "BASHOPTS", "PS4", "PROMPT_COMMAND",
    "PERL5LIB", "PERL5OPT", "PERLLIB", "RUBYOPT", "RUBYLIB", "NODE_OPTIONS", "NODE_PATH",
];
const REMOVED_PREFIXES: &[&str] = &["BASH_FUNC_", "PYTHON", "DYLD_", "LD_"];

/// The command the daemon named, as `prepare` sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

impl LoginCommand {
    /// Read `prepare`'s `command`. A daemon that names no command (or a
    /// malformed one) is said so, never guessed at.
    pub fn from_prepare(payload: &Value) -> Result<LoginCommand, String> {
        let c = payload.get("command").ok_or("the threads daemon named no command to run")?;
        let program = c.get("program").and_then(Value::as_str).ok_or("the daemon's login command has no program")?;
        let args = c
            .get("args")
            .and_then(Value::as_array)
            .ok_or("the daemon's login command has no arguments")?
            .iter()
            .map(|a| a.as_str().map(str::to_string).ok_or("an argument of the daemon's login command is not text"))
            .collect::<Result<Vec<_>, _>>()?;
        let env = c
            .get("env")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect())
            .unwrap_or_default();
        let cwd = c.get("cwd").and_then(Value::as_str).ok_or("the daemon's login command has no directory")?;
        Ok(LoginCommand { program: PathBuf::from(program), args, env, cwd: PathBuf::from(cwd) })
    }

    /// How it is shown: the program and its arguments (no variables).
    pub fn shown(&self) -> String {
        let mut s = self.program.display().to_string();
        for a in &self.args {
            s.push(' ');
            s.push_str(a);
        }
        s
    }
}

/// What the child is doing, as [`LoginChild::poll`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// Nothing new.
    Pending,
    /// The URL and the paste prompt are both out: show the URL, take the code.
    Url(String),
    /// It exited by itself, with this status (`None`: by a signal).
    Exited(Option<i32>),
    /// A bound passed: what was waited for, and the last it said. The child
    /// is already killed.
    TimedOut(String),
}

/// One login child, owned by the modal that started it.
pub struct LoginChild {
    /// `None` once it was handed to the reaper ([`Self::kill`]).
    child: Option<Child>,
    pid: u32,
    stdin: Option<ChildStdin>,
    /// Stdout only: where the URL and the prompt are looked for.
    stdout: Arc<Mutex<String>>,
    /// Both streams, in the order they arrived: what the modal shows.
    said: Arc<Mutex<String>>,
    started: Instant,
    code_at: Option<Instant>,
    url_seen: bool,
    done: bool,
    url_timeout: Duration,
    exchange_timeout: Duration,
}

impl std::fmt::Debug for LoginChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LoginChild {{ pid: {} }}", self.pid)
    }
}

/// The only variables the threads daemon may name for the login child:
/// the store it signs into and the `threads` its registry step runs.
/// Anything else the daemon names — a `BASH_ENV`, a `PATH`, a `DYLD_*` —
/// is not applied, and the modal says so.
pub const DAEMON_ENV_ALLOWED: &[&str] = &["THREADS_HOME", "CLAUDE_ACCOUNTS_HOME", "CAULDRON_THREADS_BIN"];

/// The longest code the face hands to the script. A sign-in code is
/// under 1 KiB; anything this long is not one, and would only fill the
/// pipe.
pub const MAX_CODE_BYTES: usize = 4096;

impl LoginChild {
    /// **RUN IT.** The program must pass the same trust check every helper a
    /// cauldron binary runs by path passes (`env::trust`): this face runs
    /// only a file this user owns, in directories nobody else can write.
    pub fn spawn(cmd: &LoginCommand) -> Result<LoginChild, String> {
        Self::spawn_bounded(cmd, URL_TIMEOUT, EXCHANGE_TIMEOUT)
    }

    /// [`Self::spawn`] with other bounds (a test's, or `TUI_LOGIN_*_SECS`).
    pub fn spawn_bounded(cmd: &LoginCommand, url_timeout: Duration, exchange_timeout: Duration) -> Result<LoginChild, String> {
        Self::spawn_with(cmd, url_timeout, exchange_timeout, &[])
    }

    /// [`Self::spawn_bounded`], with variables THIS FACE adds (`local`: a
    /// test's stand-ins; never anything the daemon said).
    pub fn spawn_with(cmd: &LoginCommand, url_timeout: Duration, exchange_timeout: Duration, local: &[(String, String)]) -> Result<LoginChild, String> {
        let program = env::trust::trusted_executable(&cmd.program, false)
            .map_err(|why| format!("the login script the threads daemon named is not run: {why}"))?;
        if cmd.program.file_name().and_then(|n| n.to_str()) != Some("add-account") {
            return Err(format!("the threads daemon named {} to run for the login; this interface runs only `add-account`", cmd.program.display()));
        }
        // Of what the daemon names, only the allowed variables, each
        // checked; the rest is said, not applied.
        let mut applied = Vec::new();
        let mut dropped = Vec::new();
        for (k, v) in &cmd.env {
            if !DAEMON_ENV_ALLOWED.contains(&k.as_str()) {
                dropped.push(k.clone());
                continue;
            }
            if !v.starts_with('/') {
                return Err(format!("the threads daemon named {k}={v:?} for the login, which is not an absolute path; nothing was run"));
            }
            if k == "CAULDRON_THREADS_BIN" {
                env::trust::trusted_executable(std::path::Path::new(v), true)
                    .map_err(|why| format!("the `threads` the daemon named for the login's registry step is not run: {why}"))?;
            }
            applied.push((k.clone(), v.clone()));
        }
        let mut c = std::process::Command::new(&program);
        c.args(&cmd.args).current_dir(&cmd.cwd);
        for (k, _) in std::env::vars_os() {
            let k = k.to_string_lossy().to_string();
            if REMOVED.contains(&k.as_str()) || REMOVED_PREFIXES.iter().any(|p| k.starts_with(p)) {
                c.env_remove(&k);
            }
        }
        for (k, v) in local {
            c.env(k, v);
        }
        for (k, v) in &applied {
            c.env(k, v);
        }
        // Its own process group, so a kill reaches `claude` under the script.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("could not start {}: {e}", program.display()))?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let first = if dropped.is_empty() {
            String::new()
        } else {
            format!("(this interface did not set {} from the threads daemon: not a variable a login needs)\n", dropped.join(", "))
        };
        let (stdout, said) = (Arc::new(Mutex::new(String::new())), Arc::new(Mutex::new(first)));
        if let Some(mut o) = child.stdout.take() {
            let (so, sa) = (stdout.clone(), said.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = o.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let t = String::from_utf8_lossy(&buf[..n]).into_owned();
                    so.lock().unwrap_or_else(|e| e.into_inner()).push_str(&t);
                    sa.lock().unwrap_or_else(|e| e.into_inner()).push_str(&t);
                }
            });
        }
        // Drained CONCURRENTLY: `add-account` is chatty on stderr, and every
        // refusal it makes is written there.
        if let Some(mut e) = child.stderr.take() {
            let sa = said.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = e.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    sa.lock().unwrap_or_else(|e| e.into_inner()).push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            });
        }
        Ok(LoginChild { child: Some(child), pid, stdin, stdout, said, started: Instant::now(), code_at: None, url_seen: false, done: false, url_timeout, exchange_timeout })
    }

    /// The script's pid, which is also its process group's id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it printed the sign-in address (and the paste prompt).
    pub fn printed_url(&self) -> bool {
        let out = strip_controls(&self.stdout.lock().unwrap_or_else(|e| e.into_inner()));
        out.contains(PASTE_PROMPT) && find_url(&out).is_some()
    }

    /// Everything it said so far, both streams, with terminal control
    /// sequences taken out (the child's words are shown, never obeyed).
    pub fn said(&self) -> String {
        strip_controls(&self.said.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The last `n` non-blank lines it said.
    pub fn tail(&self, n: usize) -> Vec<String> {
        tail_lines(&self.said(), n)
    }

    /// **WHERE IT IS NOW.** Call on every tick.
    pub fn poll(&mut self) -> Poll {
        if self.done {
            return Poll::Pending;
        }
        if let Some(Ok(Some(st))) = self.child.as_mut().map(|c| c.try_wait()) {
            self.done = true;
            // Let the readers land the last bytes the child wrote.
            std::thread::sleep(Duration::from_millis(30));
            return Poll::Exited(st.code());
        }
        if !self.url_seen {
            let out = strip_controls(&self.stdout.lock().unwrap_or_else(|e| e.into_inner()));
            if out.contains(PASTE_PROMPT) {
                if let Some(url) = find_url(&out) {
                    self.url_seen = true;
                    return Poll::Url(url);
                }
            }
            if self.started.elapsed() >= self.url_timeout {
                self.kill();
                return Poll::TimedOut(timed_out_saying(
                    &format!("for the login script to print the sign-in address (it was started {}s ago)", self.url_timeout.as_secs()),
                    &self.said(),
                    "It may be waiting on something in this session: if macOS is showing a keychain dialog, answer it, then log in again.",
                ));
            }
        }
        if let Some(at) = self.code_at {
            if at.elapsed() >= self.exchange_timeout {
                self.kill();
                return Poll::TimedOut(timed_out_saying(
                    &format!("for the login script to finish after the code was pasted (the code exchange and its checks, {}s)", self.exchange_timeout.as_secs()),
                    &self.said(),
                    "",
                ));
            }
        }
        Poll::Pending
    }

    /// **HAND IT THE CODE**, verbatim with one newline, once the prompt is
    /// out. Not parsed: only the server can check it. Written OFF the
    /// caller's thread: a child that does not read can never hold the
    /// face; a write that fails is said in the script's lines.
    pub fn send_code(&mut self, code: &str) -> Result<(), String> {
        let code = code.trim();
        if code.is_empty() {
            return Err("the code is empty: paste the whole code the sign-in page gave you".into());
        }
        if code.len() > MAX_CODE_BYTES {
            return Err(format!(
                "that is {} KiB, and a sign-in code is under 1 KiB: it was not handed to the login script. Paste only the code the sign-in page shows.",
                code.len() / 1024
            ));
        }
        let mut w = self.stdin.take().ok_or("the login script is no longer reading")?;
        let line = format!("{code}\n");
        let said = self.said.clone();
        std::thread::spawn(move || {
            // Now, and only now, is EOF safe: the pipe closes when `w` drops.
            if let Err(e) = w.write_all(line.as_bytes()).and_then(|_| w.flush()) {
                said.lock().unwrap_or_else(|e| e.into_inner()).push_str(&format!("\n(could not hand the code to the login script: {e})\n"));
            }
        });
        self.code_at = Some(Instant::now());
        Ok(())
    }

    /// End it and everything under it: TERM to the group now; KILL and the
    /// reaping on a thread of their own, so a child that ignores TERM
    /// never holds the caller.
    pub fn kill(&mut self) {
        self.done = true;
        self.stdin = None;
        let Some(mut child) = self.child.take() else { return };
        if let Ok(Some(_)) = child.try_wait() {
            signal_group("-KILL", self.pid); // a `claude` may outlive the script
            return;
        }
        signal_group("-TERM", self.pid);
        let pid = self.pid;
        std::thread::spawn(move || {
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(500) {
                if let Ok(Some(_)) = child.try_wait() {
                    signal_group("-KILL", pid);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            signal_group("-KILL", pid);
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

fn signal_group(sig: &str, pid: u32) {
    let _ = std::process::Command::new("/bin/kill")
        .args([sig, "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

impl Drop for LoginChild {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.kill();
        }
    }
}

/// `s` with terminal control sequences taken out: CSI (`ESC [ … final`),
/// OSC (`ESC ] … BEL` or `ESC \`), any other `ESC x`, and every C0 control
/// but newline and tab.
pub fn strip_controls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\u{1b}' => match it.next() {
                Some('[') => {
                    while let Some(&n) = it.peek() {
                        it.next();
                        if ('\u{40}'..='\u{7e}').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(n) = it.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            if it.peek() == Some(&'\\') {
                                it.next();
                            }
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{7f}' || ('\u{80}'..='\u{9f}').contains(&c) => {}
            c => out.push(c),
        }
    }
    out
}

/// The URL out of the child's output: on the line that names it, and only
/// once that line has ended (a URL still being written is truncated).
pub fn find_url(s: &str) -> Option<String> {
    let line = s.lines().find(|l| l.contains(URL_LINE))?;
    let idx = line.find("https://")?;
    let url = line[idx..].trim();
    if s.split_once(URL_LINE).map(|(_, rest)| rest.contains('\n')) == Some(true) {
        Some(url.to_string())
    } else {
        None
    }
}

/// The last `n` non-blank lines of `s`, trimmed at the end.
pub fn tail_lines(s: &str, n: usize) -> Vec<String> {
    let lines: Vec<String> = s.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).map(str::to_string).collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

/// A timeout, in words: what was waited for, and the last it said.
pub fn timed_out_saying(waited_for: &str, said: &str, hint: &str) -> String {
    let mut out = format!("timed out waiting {waited_for}. The login script was stopped.");
    let tail = tail_lines(said, 6);
    if tail.is_empty() {
        out.push_str(" It printed nothing at all, so it stalled before its first step (starting bash, or a keychain read).");
    } else {
        out.push_str(" The last it said:\n");
        out.push_str(&tail.join("\n"));
    }
    if !hint.is_empty() {
        out.push('\n');
        out.push_str(hint);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_is_taken_from_the_line_that_names_it() {
        let out = "Opening browser to sign in…\n\
                   If the browser didn't open, visit: https://claude.com/cai/oauth/authorize?code=true&state=X\n\
                   Paste code here if prompted > ";
        assert_eq!(find_url(out).as_deref(), Some("https://claude.com/cai/oauth/authorize?code=true&state=X"));
    }

    #[test]
    fn a_half_written_url_is_not_a_url() {
        assert_eq!(find_url("If the browser didn't open, visit: https://claude.com/cai/oauth/auth"), None);
    }

    #[test]
    fn a_link_somewhere_else_in_the_output_is_not_the_login_url() {
        assert_eq!(find_url("see https://docs.example.com/help for details\nPaste code here > "), None);
    }

    #[test]
    fn a_timeout_says_what_it_waited_for_and_the_scripts_last_words() {
        let msg = timed_out_saying("for X", "a\n\n step 1\n reading the keychain baseline\n", "");
        assert!(msg.starts_with("timed out waiting for X."), "{msg}");
        assert!(msg.ends_with("reading the keychain baseline"), "{msg}");
        let many: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let msg = timed_out_saying("for X", &many, "");
        assert!(msg.contains("line 15") && msg.contains("line 20") && !msg.contains("line 14"), "{msg}");
        assert!(timed_out_saying("for X", "", "").contains("printed nothing at all"));
    }

    #[test]
    fn a_prepare_reply_is_read_and_a_missing_command_is_said() {
        let p = serde_json::json!({"command": {"program": "/x/add-account", "args": ["--login", "a@b.co", "--no-browser"], "env": {"THREADS_HOME": "/h"}, "cwd": "/h"}});
        let c = LoginCommand::from_prepare(&p).unwrap();
        assert_eq!(c.args, vec!["--login", "a@b.co", "--no-browser"]);
        assert_eq!(c.env, vec![("THREADS_HOME".to_string(), "/h".to_string())]);
        assert_eq!(c.shown(), "/x/add-account --login a@b.co --no-browser");
        assert!(LoginCommand::from_prepare(&serde_json::json!({})).unwrap_err().contains("named no command"));
    }
}
