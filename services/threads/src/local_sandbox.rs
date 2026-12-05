//! # THE LOCAL TURN'S SANDBOX — deny by default, and nothing left behind
//!
//! A thread on a local model runs the `claude` CLI, and every command the
//! model asks for, inside the macOS sandbox (`sandbox-exec`) with the profile
//! built here. The profile is **deny by default**: every operation the
//! sandbox knows (file reads and writes, process launch, network, IPC to
//! system services, launchd jobs, …) is refused unless a rule below admits
//! it. What it admits, and why:
//!
//! * **processes**: fork and exec (a shell and its tools), signals and
//!   process information through the sandbox's own rule only within the
//!   same sandbox, `sysctl` reads. NOT closed (the platform does not gate it
//!   by profile, measured): a turn can list every process and read any
//!   process's arguments (not its environment) through `sysctl`;
//! * **reads**: the system ([`SYSTEM_READ`]), the toolchains a command
//!   runs ([`TOOLCHAINS`], under the home directory, plus `[local]
//!   sandbox_read`), the `claude` binary, the thread's working directory,
//!   the turn's own temporary directory and the thread's own CLI config
//!   directory. Nothing else in the home directory is readable;
//! * **writes**: only the working directory, the turn's temporary directory
//!   and the thread's CLI config directory — minus [`PERSISTENCE`] inside the
//!   working directory (files that run later, outside the sandbox, with more
//!   power) and [`CONFIG_LOCKED`] inside the config directory (settings and
//!   instructions the next turn would load);
//! * **system services** (mach): only [`MACH_ALLOWED`], each measured as
//!   needed. LaunchServices (`open`), Apple Events (`osascript`), the
//!   keychain, the pasteboard, preferences (`defaults write`) and every other
//!   service are refused; launchd refuses to create a job for a sandboxed
//!   process (`job-creation` is not granted);
//! * **network**: one outbound TCP connection target, the leased model
//!   server's loopback port. No other port, host, name lookup, unix socket,
//!   UDP, or listening socket;
//! * **last, so they win**: the private paths (cauldron's root, data root,
//!   every key, this daemon's store, other threads' config directories) and
//!   the credential paths ([`CREDENTIALS`]) are denied outright, even when
//!   the working directory contains them; executing a setuid/setgid binary
//!   is refused (the platform refuses it inside a sandbox too).
//!
//! Every process a turn starts carries a unique MARK in its profile (a
//! permitted mach name that no other process is granted). [`sweep`] finds
//! them by asking the kernel, process by process, whether the mark is
//! permitted — a test no process can dodge, because a sandbox cannot be
//! left: a double fork, `setsid`, `nohup`, `env -i` or a re-parent to launchd
//! all keep it. The turn's processes are killed when the turn ends, when it
//! is cancelled, and when the daemon starts and stops ([`sweep_lane`]).
//!
//! What this cannot close is said in `docs/local-inference.md` ("What a
//! local turn can reach"), measured on the release build.

use std::ffi::{c_char, c_int, CString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The sandbox program.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// **THE MACH SERVICES A LOCAL TURN MAY LOOK UP**, each with the reason it
/// is needed. Measured: without the first three, `getpwuid` (git, python,
/// `whoami`, `~` expansion) blocks forever; without `logd`, a process's first
/// log call blocks forever. Nothing here can start a process, read a secret
/// or reach another program's data.
pub const MACH_ALLOWED: &[(&str, &str)] = &[
    ("com.apple.system.opendirectoryd.libinfo", "user and group lookups (getpwuid: git, python, whoami, ~)"),
    ("com.apple.system.opendirectoryd.membership", "group membership checks (id, access checks)"),
    ("com.apple.system.notification_center", "libinfo and libnotify registration; getpwuid blocks without it"),
    ("com.apple.logd", "os_log submission; a process's first log call blocks without it"),
];

/// **SYSTEM PATHS A TURN MAY READ (and map as code)**. No user data lives
/// under any of them.
pub const SYSTEM_READ: &[&str] = &[
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/Library/Apple",
    "/Library/Developer",
    "/Library/Frameworks",
    "/Library/Java",
    "/Library/Preferences/Logging",
    "/opt/homebrew",
    "/opt/local",
    "/private/etc",
    "/private/var/db/timezone",
    "/private/var/db/xcode_select_link",
    "/private/var/select",
    "/dev",
];

/// Single system files a turn may read: `/` itself (a process's starting
/// directory), and the Xcode licence record the `xcrun` shims behind
/// `/usr/bin/git`, `/usr/bin/python3` and `cc` check.
pub const SYSTEM_READ_FILES: &[&str] = &["/", "/Library/Preferences/com.apple.dt.Xcode.plist"];

/// **TOOLCHAINS UNDER THE HOME DIRECTORY**, readable (never writable) so the
/// commands a model runs find their compilers and interpreters. Add others
/// with `[local] sandbox_read`.
pub const TOOLCHAINS: &[&str] = &[
    ".cargo/bin",
    ".cargo/registry",
    ".cargo/git",
    ".rustup",
    ".nvm",
    ".npm-global",
    ".pyenv",
    ".rbenv",
    ".local/bin",
    ".local/share/claude",
    ".local/share/mise",
    ".bun",
    ".deno",
    ".volta",
    ".asdf",
    ".sdkman",
    "go",
    ".gitconfig",
    ".config/git",
];

/// **CREDENTIAL PATHS UNDER THE HOME DIRECTORY**, denied last — so not even
/// a `[local] sandbox_read` entry that contains one, or a working directory
/// that does, lets a turn read them.
pub const CREDENTIALS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".config/gh",
    ".config/gcloud",
    ".password-store",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".claude",
    ".claude.json",
    ".cauldron",
    ".aui",
    "Library/Keychains",
    "Library/Cookies",
    "Library/Safari",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Arc",
    "Library/Application Support/com.apple.TCC",
];

/// **INSIDE THE WORKING DIRECTORY, WHAT A TURN MAY NOT WRITE**: files that
/// a program other than the model loads or runs LATER, outside the sandbox
/// and with more power (a Claude thread's unsandboxed tools, git, your
/// editor, your shell). Matched at any depth below the working directory.
/// The table cannot be complete: a `Makefile`, a `package.json` script, a
/// test file the user later runs are ordinary project files, and reviewing
/// what a model changed before running it is the user's.
pub const PERSISTENCE: &[(&str, &str)] = &[
    (r"\.claude(/|$)", "Claude Code project settings, hooks, commands, agents, skills"),
    (r"CLAUDE(\.local)?\.md$", "instructions every later Claude turn in this project loads"),
    (r"AGENTS\.md$", "instructions other coding agents load"),
    (r"\.mcp\.json$", "MCP servers a later Claude session starts"),
    (r"\.git/hooks(/|$)", "git hooks (run by git on commit, checkout, …)"),
    (r"\.git/config(\.lock)?$", "git config: core.hooksPath, core.fsmonitor, core.sshCommand, aliases, filters"),
    (r"\.git/modules/.*/(hooks(/|$)|config(\.lock)?$)", "a submodule's hooks and config"),
    (r"\.git/(.*/)?config\.worktree$", "per-worktree git config (read when the repository turns it on)"),
    (r"\.git/worktrees(/|$)", "linked worktrees: each one's `commondir` and `gitdir` say where git reads config and hooks"),
    (r"\.git$", "a NEW `.git` (file or directory) anywhere: a `gitdir:` file or a fresh repository points git at config and hooks the model wrote; `git init` and `git clone` are refused inside a local turn"),
    (r"\.husky(/|$)", "husky git hooks"),
    (r"\.githooks(/|$)", "a repository's hooks directory"),
    (r"\.pre-commit-config\.yaml$", "pre-commit hooks"),
    (r"\.envrc$", "direnv: runs when your shell enters the directory"),
    (r"\.vscode(/|$)", "editor tasks, launch configurations and settings"),
    (r"\.idea(/|$)", "editor run configurations"),
    (r"\.zed(/|$)", "editor tasks and settings"),
    (r"\.devcontainer(/|$)", "container definitions an editor builds and runs"),
    (r"\.cargo/config(\.toml)?$", "cargo: rustc wrappers, runners and aliases"),
    (r"\.npmrc$", "npm: node-options, script-shell"),
    (r"\.yarnrc(\.yml)?$", "yarn: plugins and paths it runs"),
    (r"info/(http-)?alternates(\.lock)?$", "object alternates (git reads objects from wherever they point), built anywhere (L13i N4)"),
];

/// A directory is a cauldron checkout if it holds the threads service's
/// manifest and the MCP declarations or the MCP host's crate.
fn is_cauldron_checkout(d: &Path) -> bool {
    d.join("services/threads/Cargo.toml").is_file() && (d.join("mcp").is_dir() || d.join("libs/mcp-host").is_dir())
}

/// The most entries [`cauldron_checkout_near`] looks at below a working
/// directory; more refuses the directory.
pub const CHECKOUT_SCAN_MAX: usize = 50_000;

/// What [`cauldron_checkout_near`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckoutScan {
    Found(PathBuf),
    TooBig,
    None,
}

/// A cauldron checkout at or above `c`, or anywhere below it (breadth first,
/// at most 16 levels and [`CHECKOUT_SCAN_MAX`] entries, never through a
/// link; dot directories, `target` and `node_modules` cannot hold one and
/// are not entered).
pub fn cauldron_checkout_near(c: &Path) -> CheckoutScan {
    let mut cur = Some(c);
    while let Some(d) = cur {
        if is_cauldron_checkout(d) {
            return CheckoutScan::Found(d.to_path_buf());
        }
        cur = d.parent();
    }
    let mut queue = std::collections::VecDeque::from([(c.to_path_buf(), 0usize)]);
    let mut budget = CHECKOUT_SCAN_MAX;
    while let Some((d, depth)) = queue.pop_front() {
        if depth > 0 && is_cauldron_checkout(&d) {
            return CheckoutScan::Found(d);
        }
        if depth >= 16 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if budget == 0 {
                return CheckoutScan::TooBig;
            }
            budget -= 1;
            let Ok(t) = e.file_type() else { continue };
            let name = e.file_name();
            let n = name.to_string_lossy();
            if !t.is_dir() || n.starts_with('.') || n == "target" || n == "node_modules" {
                continue;
            }
            queue.push_back((e.path(), depth + 1));
        }
    }
    CheckoutScan::None
}

/// **NOT A WORKING DIRECTORY**, beside [`TOOLCHAINS`] (relative to a home):
/// places whose files run later with your full access without your choosing
/// to run a project there.
pub const UNSAFE_CWD: &[&str] = &["Library", ".config", ".local"];

/// **INSIDE ANY `.git` DIRECTORY, THE ONLY THINGS A TURN MAY WRITE** — what
/// git itself writes during ordinary work (commit, branch, checkout, stash,
/// merge, a single cherry-pick, tag, gc). NOT the rebase and sequencer state
/// (`rebase-merge/`, `rebase-apply/`, `sequencer/`): a todo there can hold
/// `exec <command>`, which the user's `git rebase --continue` runs outside
/// the sandbox (L13i N3); so `git rebase`, `git am` and multi-commit
/// cherry-pick and revert are refused to a local turn. Everything else under `.git/` is
/// refused (config, hooks, `commondir`, `info/`, `worktrees/`, modules,
/// `objects/info/alternates`, …): those redirect what git reads and runs.
pub const GIT_WRITABLE_DIRS: &str = r"(objects|refs|logs|rr-cache)(/|$)";
/// See [`GIT_WRITABLE_DIRS`]: single files (and their `.lock`).
pub const GIT_WRITABLE_FILES: &str = r"(index(\.stash\.[0-9]+)?|next-index-[0-9]+|sharedindex\.[0-9a-f]+|HEAD|ORIG_HEAD|FETCH_HEAD|MERGE_HEAD|MERGE_MSG|MERGE_MODE|MERGE_RR|AUTO_MERGE|CHERRY_PICK_HEAD|REVERT_HEAD|REBASE_HEAD|BISECT_[A-Z_]+|COMMIT_EDITMSG|TAG_EDITMSG|SQUASH_MSG|NOTES_[A-Z_]+|packed-refs|shallow|gc\.pid|gc\.log)(\.lock)?$";
/// **THE NAMES THAT MAKE GIT TREAT A DIRECTORY AS A REPOSITORY OR A
/// WORKTREE**, refused at any depth under every writable root, whatever the
/// directory is called: git takes any directory holding a `HEAD` (with
/// `objects/` and `refs/`) as a repository, so a turn could lay one out
/// with no `.git` in its path and point its config at a payload; and
/// `commondir` and `gitdir` link a worktree to another git directory. Only
/// git's own `.git/HEAD` is let back in (the `.git` allow-list comes after).
pub const GIT_DISCOVERY: &str = r"(HEAD|commondir|gitdir)$";
/// Inside the writable object store, what still redirects git elsewhere.
pub const GIT_OBJECTS_LOCKED: &str = r"objects/info/(http-)?alternates$";

/// **INSIDE THE THREAD'S CLI CONFIG DIRECTORY, WHAT A TURN MAY NOT WRITE**:
/// the settings the daemon writes fresh before each turn, and every file the
/// CLI would load as settings, instructions, agents, commands, skills,
/// hooks or plugins on the thread's next turn. The CLI's own state
/// (transcripts, `.claude.json`, session files) stays writable.
pub const CONFIG_LOCKED: &str = r"(settings[^/]*\.json|threads-local-turn-[^/]*|CLAUDE\.md|\.?mcp\.json|agents|commands|skills|hooks|output-styles|plugins|rules|keybindings\.json)(/|$)";

/// Programs a turn may not run even though its rules would refuse what they
/// do anyway (no LaunchServices, no Apple Events, no job creation): a
/// direct refusal with a clear error, and a smaller surface. `launchctl`
/// is here because launchd answers a sandboxed process's `kickstart` of a
/// service already registered in the user's session (measured), which only
/// a program the turn compiles itself could still ask for.
pub const EXEC_DENIED: &[&str] = &["/bin/launchctl", "/usr/bin/open", "/usr/bin/osascript"];

/// Everything one turn's profile is built from.
#[derive(Debug, Clone, Default)]
pub struct SandboxPaths {
    /// The leased model server's loopback port: the one network target.
    pub port: u16,
    /// The thread's working directory.
    pub cwd: PathBuf,
    /// The turn's own temporary directory (`TMPDIR`).
    pub tmp: PathBuf,
    /// The thread's own CLI config directory.
    pub config_dir: PathBuf,
    /// Cauldron's private paths (root, data root, keys, the store).
    pub private: Vec<PathBuf>,
    /// Home directories the credential and toolchain lists are under (the
    /// daemon's `$HOME` and the account's home, when they differ).
    pub homes: Vec<PathBuf>,
    /// Further read-only directories: `[local] sandbox_read`.
    pub read_extra: Vec<PathBuf>,
    /// Single files readable: the `claude` binary, as named and resolved.
    pub read_files: Vec<PathBuf>,
    /// The user's Darwin temporary directory (`confstr`), where `mktemp`
    /// insists on creating its files and `xcrun` keeps its cache.
    pub darwin_temp: Option<PathBuf>,
    /// The settings file the daemon writes for the turn (endpoint, key),
    /// kept OUTSIDE every turn-writable place; readable by this exact path.
    pub flag_settings: Option<PathBuf>,
    /// This turn's mark ([`turn_mark_name`]).
    pub turn_mark: String,
    /// This daemon's lane mark ([`lane_mark_name`]).
    pub lane_mark: String,
    /// The thread's mark (every turn of this thread, [`thread_mark_name`]);
    /// empty for a preview.
    pub thread_mark: String,
    /// Report denials to the system log (`[local] sandbox_log_denials`).
    /// Off by default: measured, a reported denial of a mach lookup can
    /// block the process that asked for minutes.
    pub report: bool,
}

/// The canonical form of the longest existing prefix of `p`, with the rest
/// appended (a directory a turn will create still matches).
pub fn canonical_as_far_as_exists(p: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        if let Ok(c) = cur.canonicalize() {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
        match (cur.file_name().map(|n| n.to_os_string()), cur.parent().map(Path::to_path_buf)) {
            (Some(n), Some(parent)) => {
                tail.push(n);
                cur = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// `path`, canonicalised as far as it exists, as a profile string; a path
/// that cannot be written into a profile (relative, a quote, a backslash or
/// a control character) refuses the launch.
pub fn profile_path(path: &Path) -> Result<String, String> {
    let real = canonical_as_far_as_exists(path);
    let s = real.display().to_string();
    if s.is_empty() || !s.starts_with('/') || s.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return Err(format!(
            "the path {s:?} cannot be written into the local turn's sandbox profile; the turn was refused and nothing was run"
        ));
    }
    Ok(s)
}

/// `s` with every regular-expression metacharacter escaped.
pub fn regex_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if r"\.+*?()[]{}^$|".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The mach name that marks one turn's processes.
pub fn turn_mark_name(nonce: &str) -> String {
    format!("org.cauldron.local-turn.{nonce}")
}

/// The mach name that marks every local turn of the daemon whose store is
/// `store` (stable across restarts, so a new daemon finds an old one's).
/// The mach name that marks every turn of ONE thread of a lane: a launch
/// sweeps it first and is refused while anything of the thread's earlier
/// turns lives (L13i P1).
pub fn thread_mark_name(lane_mark: &str, thread_id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (lane_mark, thread_id).hash(&mut h);
    format!("org.cauldron.local-thread.{:016x}", h.finish())
}

pub fn lane_mark_name(store: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    canonical_as_far_as_exists(store).hash(&mut h);
    format!("org.cauldron.local-lane.{:016x}", h.finish())
}

/// 16 random hex characters.
pub fn nonce() -> String {
    use std::io::Read;
    let mut b = [0u8; 8];
    let _ = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    if b == [0u8; 8] {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        b = (t.as_nanos() as u64 ^ u64::from(std::process::id())).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// **THE PROFILE.** Deny by default; the allow rules; then the denials that
/// must win, LAST (in a sandbox profile the later rule wins between two
/// rules for the same operation; an explicitly named operation also beats a
/// wildcard, so the private denial names `file-read-metadata` itself).
pub fn sandbox_profile(p: &SandboxPaths) -> Result<String, String> {
    if p.turn_mark.is_empty() || p.lane_mark.is_empty() {
        return Err("the local turn's sandbox has no mark; the turn was refused and nothing was run".into());
    }
    let q = |x: &Path| profile_path(x).map(|s| format!("\"{s}\""));
    let sub = |x: &Path| q(x).map(|s| format!("(subpath {s})"));
    let lit = |x: &Path| q(x).map(|s| format!("(literal {s})"));
    let mut o = String::new();
    o.push_str("(version 1)\n");
    o.push_str(if p.report { "(deny default)\n" } else { "(deny default (with no-report))\n" });
    o.push_str("(allow process-fork)\n(allow process-exec)\n");
    o.push_str("(allow process-info* (target same-sandbox))\n(allow signal (target same-sandbox))\n");
    o.push_str("(allow sysctl-read)\n(allow system-info)\n(allow file-read-metadata)\n(allow ipc-posix-sem)\n");
    o.push_str("(allow ipc-posix-shm-read* (ipc-posix-name \"apple.shm.notification_center\"))\n");
    // Reads: the system, toolchains, the claude binary.
    let mut reads = Vec::new();
    for s in SYSTEM_READ {
        reads.push(format!("(subpath \"{s}\")"));
    }
    reads.push(r#"(regex #"^/Applications/Xcode[^/]*\.app/")"#.to_string());
    for s in SYSTEM_READ_FILES {
        reads.push(format!("(literal \"{s}\")"));
    }
    for h in &p.homes {
        for t in TOOLCHAINS {
            reads.push(sub(&h.join(t))?);
        }
    }
    for x in &p.read_extra {
        reads.push(sub(x)?);
    }
    for f in &p.read_files {
        reads.push(lit(f)?);
        let real = canonical_as_far_as_exists(f);
        if real != *f {
            reads.push(lit(&real)?);
        }
    }
    if let Some(dt) = &p.darwin_temp {
        reads.push(lit(&dt.join("xcrun_db"))?);
    }
    o.push_str(&format!("(allow file-read* file-map-executable {})\n", reads.join(" ")));
    // The three places a turn may write (and read, and run code from).
    let rw = [sub(&p.cwd)?, sub(&p.tmp)?, sub(&p.config_dir)?].join(" ");
    o.push_str(&format!("(allow file-read* file-map-executable file-write* {rw})\n"));
    o.push_str("(allow file-write-data file-ioctl (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\") (regex #\"^/dev/fd/\"))\n");
    // **NOTHING IN THE USER'S DARWIN TEMP DIRECTORY IS WRITABLE, OR READABLE
    // BUT THE `xcrun` CACHE** (LM4 R5, L18i B1). Its `tmp.*` names belong to
    // every program the user runs, and nothing in a profile can tell the
    // turn's own from another's, so none is allowed: a turn's temporary files
    // go in its own 0700 `TMPDIR` (above), where `mktemp` resolves. A tool
    // that insists on the Darwin temp directory fails there, and escapes
    // nothing. (The `xcrun` cache stays read-only: a planted cache would
    // redirect `git` for the user's own shell.)
    // System services: only these, plus the marks.
    let mut mach: Vec<String> = MACH_ALLOWED.iter().map(|(n, _)| format!("(global-name \"{n}\")")).collect();
    for m in [&p.turn_mark, &p.lane_mark].into_iter().chain((!p.thread_mark.is_empty()).then_some(&p.thread_mark)) {
        if !m.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return Err("the local turn's sandbox mark is malformed; the turn was refused".into());
        }
        mach.push(format!("(global-name \"{m}\")"));
    }
    o.push_str(&format!("(allow mach-lookup {})\n", mach.join(" ")));
    // Network: one outbound target.
    o.push_str(&format!("(allow network-outbound (remote ip \"localhost:{}\"))\n", p.port));
    // ── LAST: the denials that must win ──
    let mut deny = Vec::new();
    for x in &p.private {
        deny.push(sub(x)?);
    }
    for h in &p.homes {
        for c in CREDENTIALS {
            deny.push(sub(&h.join(c))?);
        }
    }
    deny.push("(subpath \"/Library/Keychains\")".into());
    o.push_str(&format!("(deny file-read* file-read-metadata file-write* process-exec {})\n", deny.join(" ")));
    // The thread's own config directory sits inside the store: let it back in.
    o.push_str(&format!("(allow file-read* file-read-metadata file-write* {})\n", sub(&p.config_dir)?));
    // …and the metadata (not the contents) of the directories above it, so
    // a path through them resolves: without it an absolute `mkdir -p` into
    // the config directory meets EPERM, not EEXIST, at the first denied
    // ancestor (measured). A listing or a key file stays refused.
    // The same for the turn's settings file (the CLI stats every component
    // of a settings path before it reads it).
    let mut anc = Vec::new();
    let mut tops = vec![canonical_as_far_as_exists(&p.config_dir)];
    if let Some(f) = &p.flag_settings {
        tops.push(canonical_as_far_as_exists(f));
    }
    for top in &tops {
        let mut cur = top.parent();
        while let Some(a) = cur {
            if a == Path::new("/") {
                break;
            }
            let l = lit(a)?;
            if !anc.contains(&l) {
                anc.push(l);
            }
            cur = a.parent();
        }
    }
    if !anc.is_empty() {
        o.push_str(&format!("(allow file-read-metadata {})\n", anc.join(" ")));
    }
    if let Some(f) = &p.flag_settings {
        // `file-read-metadata` named: the private denial names it, and a
        // named operation beats a wildcard (the CLI lstats the file).
        o.push_str(&format!("(allow file-read* file-read-metadata (literal \"{}\"))\n", profile_path(f)?));
    }
    let cfg = regex_escape(&profile_path(&p.config_dir)?);
    // L13i N2: every rule below holds under EVERY place a turn may write (its
    // working directory, its temporary directory, its config directory and
    // the Darwin `tmp.*` names), not only under the working directory. A
    // rename moves a whole tree without a check on what it holds, so a
    // `.git`, `.envrc` or `HEAD` built anywhere else could be moved into the
    // project; with the names refused wherever a turn writes, none can be
    // built to be moved in (and a repository moved out cannot be edited).
    let mut roots = vec![
        regex_escape(&profile_path(&p.cwd)?),
        regex_escape(&profile_path(&p.tmp)?),
        cfg.clone(),
    ];
    // No directory anywhere under them becomes a git directory by its
    // control files' names (SA1 U2).
    for r in &roots {
        o.push_str(&format!("(deny file-write* (regex #\"^{r}/(.*/)?{GIT_DISCOVERY}\"))\n"));
    }
    // Inside any `.git`: deny all, then what git writes in ordinary work.
    for r in &roots {
        o.push_str(&format!("(deny file-write* (regex #\"^{r}/(.*/)?\\.git/.+\"))\n"));
        o.push_str(&format!(
            "(allow file-write* (regex #\"^{r}/(.*/)?\\.git/{GIT_WRITABLE_DIRS}\") (regex #\"^{r}/(.*/)?\\.git/{GIT_WRITABLE_FILES}\"))\n"
        ));
        o.push_str(&format!("(deny file-write* (regex #\"^{r}/(.*/)?\\.git/{GIT_OBJECTS_LOCKED}\"))\n"));
        // L13i N4: the object store and its `info/` cannot be renamed out and
        // back with an alternates file added.
        o.push_str(&format!("(deny file-write* (regex #\"^{r}/(.*/)?\\.git/objects(/info)?$\"))\n"));
    }
    let mut locked: Vec<String> = roots
        .iter()
        .flat_map(|r| PERSISTENCE.iter().map(move |(x, _)| format!("(regex #\"^{r}/(.*/)?{x}\")")))
        .collect();
    locked.push(format!("(regex #\"^{cfg}/{CONFIG_LOCKED}\")"));
    o.push_str(&format!("(deny file-write* {})\n", locked.join(" ")));
    // The three roots themselves: a turn may not rename, remove or replace
    // its working directory, its temporary directory or its config directory
    // (a symlink put in their place would move the next turn's allow rules).
    o.push_str(&format!("(deny file-write* {} {} {})\n", lit(&p.cwd)?, lit(&p.tmp)?, lit(&p.config_dir)?));
    let exec: Vec<String> = EXEC_DENIED.iter().map(|e| format!("(literal \"{e}\")")).collect();
    o.push_str(&format!("(deny process-exec (file-mode #o4000) (file-mode #o2000) {})\n", exec.join(" ")));
    Ok(o)
}

/// **IS THE SANDBOX PROGRAM THERE?** A local turn with the sandbox on does
/// not run without it (fail closed).
pub fn require_program(program: &Path) -> Result<(), String> {
    if program.is_file() {
        Ok(())
    } else {
        Err(format!(
            "{} does not exist, so a local turn cannot be sandboxed; the turn was refused and nothing was run \
             (`network_sandbox = false` in local.toml runs local turns unsandboxed)",
            program.display()
        ))
    }
}

/// **DOES THE PROFILE COMPILE?** Asked of `sandbox-exec` itself before the
/// turn is spawned, so a profile it cannot load fails the turn with the
/// reason instead of a CLI that never starts.
pub fn compiles(profile: &str) -> Result<(), String> {
    let out = std::process::Command::new(SANDBOX_EXEC)
        .args(["-p", profile, "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{SANDBOX_EXEC} could not be run ({e}); the local turn was refused and nothing was run"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "the local turn's sandbox profile did not load ({}); the turn was refused and nothing was run",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// **MAY A LOCAL TURN RUN IN `cwd`?** Not at `/`, at the home directory or
/// above it (a turn may write anywhere in its working directory, which would
/// include the files your shell and your login run), and not inside a
/// private or credential path (the turn could do nothing there), not in a
/// place whose files run later with your full access without your choosing
/// ([`UNSAFE_CWD`]: toolchain directories, `~/Library`, `~/.config`,
/// `~/.local`), and not a directory that CONTAINS a private or credential
/// path (the profile's denial is by path, and a working directory can be
/// renamed away from under it).
pub fn refuse_cwd(cwd: &Path, homes: &[PathBuf], private: &[PathBuf]) -> Option<String> {
    let c = canonical_as_far_as_exists(cwd);
    if c == Path::new("/") {
        return Some(format!(
            "a local thread cannot run with its working directory at {}: a local turn may write anywhere in its \
             working directory. Set the thread's cwd to a project directory; nothing was run",
            cwd.display()
        ));
    }
    for h in homes {
        let h = canonical_as_far_as_exists(h);
        if h.starts_with(&c) {
            return Some(format!(
                "a local thread cannot run with its working directory at {}: that is your home directory or \
                 contains it, and a local turn may write anywhere in its working directory (your shell's and your \
                 login's files included). Set the thread's cwd to a project directory; nothing was run",
                cwd.display()
            ));
        }
        for cr in CREDENTIALS {
            if c.starts_with(h.join(cr)) {
                return Some(format!(
                    "a local thread cannot run with its working directory at {}: it is inside {}, which a local \
                     turn may never read; nothing was run",
                    cwd.display(),
                    h.join(cr).display()
                ));
            }
        }
    }
    for h in homes {
        let h = canonical_as_far_as_exists(h);
        for u in TOOLCHAINS.iter().chain(UNSAFE_CWD) {
            let d = h.join(u);
            if c.starts_with(&d) {
                return Some(format!(
                    "a local thread cannot run with its working directory at {}: it is inside {}, whose files run \
                     later with your full access (a turn may write anywhere in its working directory). Set the \
                     thread's cwd to a project directory; nothing was run",
                    cwd.display(),
                    d.display()
                ));
            }
        }
        for cr in CREDENTIALS {
            if h.join(cr).starts_with(&c) {
                return Some(format!(
                    "a local thread cannot run with its working directory at {}: it contains {}, which a local turn \
                     may never read; nothing was run",
                    cwd.display(),
                    h.join(cr).display()
                ));
            }
        }
    }
    for p in private {
        if canonical_as_far_as_exists(p).starts_with(&c) {
            return Some(format!(
                "a local thread cannot run with its working directory at {}: it contains cauldron's private files \
                 or a directory cauldron loads declarations or builds from ({}), which a local turn may never \
                 write; nothing was run",
                cwd.display(),
                p.display()
            ));
        }
        if c.starts_with(canonical_as_far_as_exists(p)) {
            return Some(format!(
                "a local thread cannot run with its working directory at {}: it is inside cauldron's private files \
                 ({}), which a local turn may never read or write; nothing was run",
                cwd.display(),
                p.display()
            ));
        }
    }
    // L13i N5 / SA1 C2: a cauldron checkout the install does not know, at,
    // above or below the working directory (bounded; past the bound the
    // working directory is refused too, so nothing is left unchecked).
    match cauldron_checkout_near(&c) {
        CheckoutScan::Found(ck) => {
            return Some(format!(
                "a local thread cannot run with its working directory at {}: it is in or holds the cauldron checkout \
                 {}, whose declarations, build scripts and account scripts run with your keychain when you build or \
                 install from it; set the thread's cwd to a project directory; nothing was run",
                cwd.display(),
                ck.display()
            ))
        }
        CheckoutScan::TooBig => {
            return Some(format!(
                "a local thread cannot run with its working directory at {}: it holds more than {CHECKOUT_SCAN_MAX} \
                 entries, too many to check that no cauldron checkout is inside it; set the thread's cwd to a project \
                 directory; nothing was run",
                cwd.display()
            ))
        }
        CheckoutScan::None => {}
    }
    None
}

// ─────────────────────────────────────────────────────────────────────────────
// Turn-writable places, as the daemon touches them
// ─────────────────────────────────────────────────────────────────────────────
//
// A turn can write its working directory, its temporary directory and its
// thread's CLI config directory. The daemon (unsandboxed) also reads and
// writes in the config directory, and builds the next turn's profile from the
// three paths. So nothing the daemon does there may follow a link a turn
// planted, and no root may be one a turn replaced:
//
// * the config directory is made by the daemon with `mkdir` (never through a
//   link), its (device, inode) recorded in the store, which no turn can
//   write; at every launch it must still be a real directory with that
//   identity directly under the lane's base ([`ensure_owned_dir`]);
// * the working directory's canonical path and identity are recorded at the
//   first launch and checked at every later one ([`verify_cwd`]);
// * every file the daemon reads or writes there is opened `O_NOFOLLOW`,
//   regular files only, size-bounded ([`read_nofollow`], [`write_nofollow`]);
// * after each turn (once its processes are swept) and before each launch,
//   the config directory is cleared of links, special files and hard links
//   ([`scrub_tree`]), so the daemon's transcript code, which locates and
//   copies files by path, meets only the turn's own regular files;
// * the profile denies writes to the three roots themselves.

/// The (device, inode) of `p`, not following a link; `None` when `p` is a
/// link or missing.
pub fn dir_identity(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p).ok()?;
    (m.file_type().is_dir()).then(|| (m.dev(), m.ino()))
}

fn read_record(p: &Path) -> Option<String> {
    let b = read_nofollow(p, 4096).ok()?;
    String::from_utf8(b).ok()
}

/// **THE THREAD'S CONFIG DIRECTORY, AS THE DAEMON MADE IT.** `base` is the
/// lane's base directory; `name` the thread's directory name; `records` a
/// directory in the store for the identities. Made with `mkdir` when absent
/// and recorded; refused (with the reason) when it is a link, not a directory,
/// or not the directory recorded. A directory older than these records is
/// adopted once if it is a real directory.
pub fn ensure_owned_dir(base: &Path, name: &str, records: &Path) -> Result<PathBuf, String> {
    let refuse = |why: String| {
        Err(format!(
            "the local thread's CLI config directory {why}; the turn was refused and nothing was run (a turn may \
             have replaced it: move it aside and run the thread again to get a fresh one)"
        ))
    };
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return refuse(format!("name {name:?} is not a thread id"));
    }
    std::fs::create_dir_all(base).map_err(|e| format!("creating {}: {e}", base.display()))?;
    std::fs::create_dir_all(records).map_err(|e| format!("creating {}: {e}", records.display()))?;
    let base = base.canonicalize().map_err(|e| format!("{}: {e}", base.display()))?;
    let own = base.join(name);
    let record = records.join(format!("cfg-{name}"));
    if std::fs::symlink_metadata(&own).is_err() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&own)
            .map_err(|e| format!("creating {}: {e}", own.display()))?;
        let _ = std::fs::remove_file(&record);
    }
    let Some((dev, ino)) = dir_identity(&own) else {
        return refuse(format!("at {} is a link or not a directory", own.display()));
    };
    let now = format!("{dev} {ino}");
    match read_record(&record) {
        Some(r) if r.trim() == now => Ok(own),
        Some(r) => refuse(format!("at {} is not the directory the daemon made (recorded {}, found {now})", own.display(), r.trim())),
        None => {
            write_nofollow(&record, now.as_bytes()).map_err(|e| format!("recording {}: {e}", record.display()))?;
            Ok(own)
        }
    }
}

/// **THE WORKING DIRECTORY IS THE ONE THE THREAD HAD.** Recorded (setting,
/// canonical path, identity) at the first launch for a setting; at every later
/// launch with the same setting, the canonical path and identity must match.
/// Returns the canonical path.
pub fn verify_cwd(cwd: &Path, record: &Path) -> Result<PathBuf, String> {
    let canon = cwd
        .canonicalize()
        .map_err(|e| format!("the thread's working directory {}: {e}; nothing was run", cwd.display()))?;
    let Some((dev, ino)) = dir_identity(&canon) else {
        return Err(format!("the thread's working directory {} is not a directory; nothing was run", cwd.display()));
    };
    let line = format!("{}\n{}\n{dev} {ino}\n", cwd.display(), canon.display());
    if let Some(parent) = record.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    match read_record(record) {
        Some(r) if r == line => Ok(canon),
        Some(r) if r.lines().next() == Some(&cwd.display().to_string()) => Err(format!(
            "the thread's working directory {} is no longer the directory its earlier turns ran in (it was {}, \
             it is now {} {dev} {ino}); a turn may have replaced it. Nothing was run. Start a new thread there if \
             you replaced it yourself",
            cwd.display(),
            r.lines().skip(1).collect::<Vec<_>>().join(" "),
            canon.display()
        )),
        _ => {
            write_nofollow(record, line.as_bytes()).map_err(|e| format!("recording {}: {e}", record.display()))?;
            Ok(canon)
        }
    }
}


/// **READ A FILE A TURN COULD HAVE WRITTEN**: not through a link, a regular
/// file, at most `max` bytes (else an error). Opened non-blocking, so a fifo
/// put where a file was expected is refused at once instead of hanging the
/// reader (SA1 E5).
pub fn read_nofollow(p: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    // L13i P1: no link at ANY component, not only the last.
    crate::local_fs::read_regular(p, max).map_err(std::io::Error::other)
}

/// **WRITE A FILE IN A PLACE A TURN COULD HAVE WRITTEN**: whatever is at
/// `p` (a file, a link) is removed first, then a NEW file is created, never
/// through a link (`O_CREAT|O_EXCL|O_NOFOLLOW`), mode 0600.
pub fn write_nofollow(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // L13i P1: walked from `/` without following a link at any component;
    // a new 0600 file renamed over the name (a link there is replaced).
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| std::io::Error::other("no file name"))?;
    let parent = p.parent().ok_or_else(|| std::io::Error::other("no parent"))?;
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return Err(std::io::Error::other("a directory is in the way"));
    }
    crate::local_fs::replace_file(parent, name, bytes).map_err(std::io::Error::other)
}

/// **CLEAR A TURN-WRITABLE TREE OF WHAT COULD REDIRECT THE DAEMON**: every
/// link, special file (fifo, socket, device) and hard-linked regular file
/// under `dir` is removed (never followed). Refused past `max_entries`
/// entries or 64 levels. Returns how many were removed.
pub fn scrub_tree(dir: &Path, max_entries: usize) -> Result<usize, String> {
    // L13i P1: walked handle to handle (`local_fs`), never by path: a
    // directory swapped for a link between two steps is never entered, so
    // nothing outside the tree is ever removed.
    use crate::local_fs::{Dir, Kind};
    let root = match Dir::open(dir) {
        Ok(d) => d,
        Err(_) if std::fs::symlink_metadata(dir).is_err() => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    let mut seen = 0usize;
    let mut stack = vec![(root, 0usize)];
    while let Some((d, depth)) = stack.pop() {
        if depth > 64 {
            return Err(format!("{} is nested deeper than 64 levels", dir.display()));
        }
        for (name, kind) in d.entries() {
            seen += 1;
            if seen > max_entries {
                return Err(format!("{} holds more than {max_entries} entries", dir.display()));
            }
            match kind {
                Kind::Dir => match d.sub(&name, false) {
                    Ok(s) => stack.push((s, depth + 1)),
                    Err(e) => return Err(e),
                },
                // The turn's own regular file, unless it is hard-linked.
                Kind::File(_) if d.lstat(&name).is_some_and(|st| st.st_nlink == 1) => {}
                _ => {
                    d.remove(&name);
                    removed += 1;
                }
            }
        }
    }
    Ok(removed)
}

// ─────────────────────────────────────────────────────────────────────────────
// Directories a local turn has written in, as later Claude turns see them
// ─────────────────────────────────────────────────────────────────────────────
//
// A local turn may change any ordinary file in its working directory. A
// later Claude-model turn there runs unsandboxed, and would load what the
// project's settings, hooks, MCP servers and CLAUDE.md (with its imports)
// point at, some of which the local turn could have rewritten. So the
// daemon records each directory a local turn ran in (in the store, which
// no turn can write), and a Claude turn whose working directory overlaps
// one runs without the project's settings, MCP servers or CLAUDE.md until
// the user says they reviewed it (`threads local-threads --reviewed <dir>`).

/// Where the records are kept.
pub fn touched_records(store: &Path) -> PathBuf {
    // The store is not turn-writable: its own path may be resolved.
    canonical_as_far_as_exists(store).join("local").join("touched")
}

fn touched_name(dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Record that a local turn runs in `dir` (canonical).
pub fn mark_touched(store: &Path, dir: &Path) -> std::io::Result<()> {
    let d = touched_records(store);
    std::fs::create_dir_all(&d)?;
    write_nofollow(&d.join(touched_name(dir)), dir.display().to_string().as_bytes())
}

// ── TURNS NOT YET PROVEN OVER (L10 round 5) ──────────────────────────────
//
// A scan for marked processes cannot see a turn whose processes do not exist
// yet (between the record and the sandboxed spawn) or a turn the daemon is
// about to retry; so the scan alone may not decide a review. Every turn
// writes a token under the records' lock BEFORE anything of it can run, and
// the token is removed only after a sweep proved nothing of the turn alive:
// at the turn's end (both its marks swept empty), before the thread's next
// launch (its mark swept empty), or when the daemon starts or stops (the lane
// swept empty). A review takes the same lock and refuses while any token is
// there. A daemon killed outright leaves its tokens until its next start.

/// Where the tokens are kept (the store: no turn can write it).
pub fn live_records(store: &Path) -> PathBuf {
    canonical_as_far_as_exists(store).join("local").join("live")
}

/// The records' lock: held while a turn writes its token and record, and
/// while a review checks and clears.
fn records_lock(store: &Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let d = canonical_as_far_as_exists(store).join("local");
    std::fs::create_dir_all(&d)?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(d.join("touched.lock"))?;
    // SAFETY: flock on an fd this function owns; released when it drops.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(f)
}

fn token_name(token: &str) -> String {
    token.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect()
}

/// **A TURN BEGINS** (before anything of it is spawned): its token and the
/// directory's record, together, under the lock.
pub fn begin_turn(store: &Path, token: &str, thread: &str, dir: &Path) -> std::io::Result<()> {
    let _lock = records_lock(store)?;
    let l = live_records(store);
    std::fs::create_dir_all(&l)?;
    write_nofollow(&l.join(token_name(token)), format!("{thread}\n{}", dir.display()).as_bytes())?;
    mark_touched(store, dir)
}

/// **A TURN IS PROVEN OVER**: its token goes (the caller swept its marks empty).
pub fn end_turn(store: &Path, token: &str) {
    if let Ok(_lock) = records_lock(store) {
        crate::local_fs::remove_name(&live_records(store), &token_name(token));
    }
}

/// Every earlier turn of `thread` is proven over (its mark swept empty).
pub fn end_thread_turns(store: &Path, thread: &str) -> usize {
    end_turns_where(store, |t| t == thread)
}

/// Every turn of this daemon is proven over (the lane swept empty).
pub fn end_all_turns(store: &Path) -> usize {
    end_turns_where(store, |_| true)
}

fn end_turns_where(store: &Path, f: impl Fn(&str) -> bool) -> usize {
    let Ok(_lock) = records_lock(store) else { return 0 };
    let l = live_records(store);
    let Ok(names) = crate::local_fs::list(&l) else { return 0 };
    let mut n = 0;
    for (name, _) in names {
        let thread = read_nofollow(&l.join(&name), 8192).ok().and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
        if f(thread.lines().next().unwrap_or("")) {
            crate::local_fs::remove_name(&l, &name);
            n += 1;
        }
    }
    n
}

/// Has `thread` a turn not yet proven over?
pub fn thread_has_live_turns(store: &Path, thread: &str) -> bool {
    live_turns(store).iter().any(|(t, _)| t == thread)
}

/// Tokens of turns not yet proven over: (thread, directory).
pub fn live_turns(store: &Path) -> Vec<(String, String)> {
    let l = live_records(store);
    let Ok(names) = crate::local_fs::list(&l) else { return Vec::new() };
    names
        .into_iter()
        .filter_map(|(n, _)| read_nofollow(&l.join(n), 8192).ok().and_then(|b| String::from_utf8(b).ok()))
        .map(|t| {
            let mut it = t.splitn(2, '\n');
            (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string())
        })
        .collect()
}

/// Every directory a local turn has run in since it was last reviewed.
pub fn touched_dirs(store: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(touched_records(store)) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| read_nofollow(&e.path(), 4096).ok())
        .filter_map(|b| String::from_utf8(b).ok())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect()
}

/// The recorded directory a turn in `cwd` overlaps (equal, inside, or
/// containing), if any.
pub fn touched_overlap(store: &Path, cwd: &Path) -> Option<PathBuf> {
    let c = canonical_as_far_as_exists(cwd);
    touched_dirs(store).into_iter().find(|t| c.starts_with(t) || t.starts_with(&c))
}

/// The user reviewed `dir`: every record at or inside it is cleared.
/// Returns how many. REFUSED while any turn of this daemon is not proven
/// over (its token, written before anything of it could run: L10 round 5),
/// or while any process carrying this daemon's lane mark is alive (L13i
/// P1). Both are checked, and the records cleared, under the lock a starting
/// turn takes to write its token and record, so a review and a launch cannot
/// interleave.
pub fn clear_touched(store: &Path, dir: &Path) -> Result<usize, String> {
    let lock = records_lock(store).map_err(|e| format!("locking the review records: {e}"))?;
    let live = live_turns(store);
    let alive = marked_pids(&lane_mark_name(store)).len();
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    tracing::info!(unfinished = live.len(), processes = alive, at_ms = at, dir = %dir.display(), "review: checked for local turns");
    if !live.is_empty() || alive > 0 {
        drop(lock);
        let dirs: Vec<&str> = live.iter().map(|(_, d)| d.as_str()).collect();
        return Err(format!(
            "{} local turn(s) not yet shown to be over{} and {alive} process(es) of local turns running, so what you \
             reviewed can still change; nothing was cleared (checked at {at} ms since the epoch). Run this again \
             when no local turn is running; a turn is shown to be over when it ends, when its thread next starts a \
             turn, or when the threads daemon starts or stops",
            live.len(),
            if dirs.is_empty() { String::new() } else { format!(" (in {})", dirs.join(", ")) }
        ));
    }
    let c = canonical_as_far_as_exists(dir);
    let Ok(rd) = std::fs::read_dir(touched_records(store)) else { return Ok(0) };
    let mut n = 0;
    for e in rd.flatten() {
        let Some(t) = read_nofollow(&e.path(), 4096).ok().and_then(|b| String::from_utf8(b).ok()) else { continue };
        if Path::new(&t).starts_with(&c) && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

/// **THE `claude` A CLAUDE TURN RUNS**: an absolute path, found on `PATH`
/// skipping relative entries and every entry inside the turn's working
/// directory (a model could have put a `claude` there). A configured
/// absolute path is used as given; `None` when nothing qualifies.
pub fn resolve_claude(name: &str, path: Option<&std::ffi::OsStr>, cwd: &Path) -> Option<PathBuf> {
    let found = if name.contains('/') {
        // A path the user configured (`claude_bin`, `THREADS_CLAUDE_BIN`)
        // is theirs; only a relative one is refused.
        let p = PathBuf::from(name);
        p.is_absolute().then_some(p)?
    } else {
        let c = canonical_as_far_as_exists(cwd);
        std::env::split_paths(path?)
            .filter(|d| d.is_absolute())
            .filter(|d| !canonical_as_far_as_exists(d).starts_with(&c))
            .map(|d| d.join(name))
            .find(|f| f.is_file())?
    };
    // The one decision on which `claude` runs, asked of the program this
    // found on the turn's own PATH: production gets it back unchanged; under
    // test a real Claude Code CLI is refused (a path that does not exist).
    Some(PathBuf::from(crate::keychain_program::claude_program(&found.to_string_lossy())))
}

/// The home directories a profile's toolchain and credential lists are
/// under: the daemon's `$HOME` and the account's home from the user
/// database, when they differ.
pub fn homes() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        v.push(canonical_as_far_as_exists(Path::new(&h)));
    }
    #[cfg(unix)]
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_dir.is_null() {
            let d = std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().to_string();
            if d.starts_with('/') {
                let d = canonical_as_far_as_exists(Path::new(&d));
                if !v.contains(&d) {
                    v.push(d);
                }
            }
        }
    }
    v
}

/// The user's Darwin temporary directory (`confstr(_CS_DARWIN_USER_TEMP_DIR)`).
pub fn darwin_temp_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 1024];
        let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 || n > buf.len() {
            return None;
        }
        let s = String::from_utf8_lossy(&buf[..n - 1]).trim_end_matches('/').to_string();
        if s.starts_with('/') {
            return Some(canonical_as_far_as_exists(Path::new(&s)));
        }
    }
    None
}

// ─────────────────────────────────────────────────────────────────────────────
// The sweep: nothing a turn started outlives it
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
extern "C" {
    /// libsystem_sandbox: is `operation` (with one filter argument) denied to
    /// process `pid`? 0 = allowed, 1 = denied. With a null operation: is the
    /// process sandboxed at all (1) or not (0)?
    fn sandbox_check(pid: libc::pid_t, operation: *const c_char, filter_type: c_int, ...) -> c_int;
}

/// `SANDBOX_FILTER_GLOBAL_NAME` (a mach service name).
#[cfg(target_os = "macos")]
const FILTER_GLOBAL_NAME: c_int = 2;

/// Every process id on this Mac.
#[cfg(target_os = "macos")]
fn all_pids() -> Vec<libc::pid_t> {
    let mut cap = 4096usize;
    loop {
        let mut buf: Vec<libc::pid_t> = vec![0; cap];
        let bytes = (cap * std::mem::size_of::<libc::pid_t>()) as c_int;
        let n = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes) };
        if n < 0 {
            return vec![];
        }
        let n = n as usize;
        if n < cap {
            buf.truncate(n);
            return buf.into_iter().filter(|p| *p > 0).collect();
        }
        cap *= 2;
    }
}

/// `s` as a C string (`None` if it holds a NUL).
fn c_string(s: &str) -> Option<CString> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    CString::from_vec_with_nul(v).ok()
}

/// The processes that carry `mark`: sandboxed, `mark` permitted, and a name
/// nobody is granted refused (so an unsandboxed process — for which every
/// check answers "allowed" — never matches).
pub fn marked_pids(mark: &str) -> Vec<i32> {
    #[cfg(target_os = "macos")]
    {
        let (Some(op), Some(m), Some(probe)) =
            (c_string("mach-lookup"), c_string(mark), c_string(&format!("org.cauldron.never-granted.{}", nonce())))
        else {
            return vec![];
        };
        let me = std::process::id() as libc::pid_t;
        let listed = all_pids();
        list_lag();
        return listed
            .into_iter()
            .filter(|&pid| pid != me)
            // A zombie has already died (its parent or launchd reaps it).
            .filter(|&pid| proc_facts(pid).is_some_and(|f| f.0 != 5))
            .filter(|&pid| unsafe {
                sandbox_check(pid, std::ptr::null(), 0) == 1
                    && sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, m.as_ptr()) == 0
                    && sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, probe.as_ptr()) == 1
            })
            .collect();
    }
    #[allow(unreachable_code)]
    {
        let _ = mark;
        vec![]
    }
}

/// **KILL EVERY PROCESS CARRYING `mark`**; how many were killed. See
/// [`sweep_report`], which also says how many could not be.
pub fn sweep(mark: &str) -> usize {
    sweep_report(mark).0
}

/// One second before now, as a process start time `(seconds, microseconds)`:
/// a process that started before it and is alive was in a listing taken now.
fn start_floor() -> (u64, u64) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (t.as_secs().saturating_sub(1), u64::from(t.subsec_micros()))
}

/// Test only: a pause between a sweep's listing of pids and its look at
/// them, standing in for the sweeping thread being preempted under load
/// (L10 round 5: a stale listing let a fork chain through).
#[cfg(test)]
pub static LIST_LAG_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn list_lag() {
    #[cfg(test)]
    {
        let us = LIST_LAG_US.load(std::sync::atomic::Ordering::Relaxed);
        if us > 0 {
            std::thread::sleep(Duration::from_micros(us));
        }
    }
}

/// A process's BSD status (`SSTOP` = 4, `SZOMB` = 5) and start time, or
/// `None` when it is gone.
#[cfg(target_os = "macos")]
fn proc_facts(pid: i32) -> Option<(u32, (u64, u64))> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
    // SAFETY: a valid out buffer of the declared size.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (n == size).then_some((info.pbi_status, (info.pbi_start_tvsec, info.pbi_start_tvusec)))
}

/// **FREEZE, THEN KILL, EVERY PROCESS CARRYING `mark`** (L13i P1: sixteen
/// fork chains outran a kill-by-pid loop in 5 of 5 live turns; each link
/// forks and exits before it is killed). Each pass lists every pid and
/// classifies the processes it cannot rule out (one outside every sandbox
/// is remembered by pid AND start time, so a reused pid is classified
/// afresh; a sandboxed one is checked again each pass); a marked process is sent SIGSTOP at
/// once, and again while it is not stopped. A stopped process cannot fork,
/// and only a running marked one can create or continue one; so when two
/// passes in a row find no new marked process and every known one stopped,
/// nothing carrying the mark can run. Then all get SIGKILL, and three
/// rounds 5 ms apart, each a full listing and a climb of the newest pids,
/// must find none (else freeze again). Bounded at 10 s. Returns (killed, left): any
/// `left` is a turn that could not be contained, and the caller touches
/// none of its files (the thread is quarantined).
pub fn sweep_report(mark: &str) -> (usize, usize) {
    sweep_report_within(mark, Duration::from_secs(10))
}

/// [`sweep_report`] with its bound given. At the bound every process it
/// stopped is killed, and whatever still carries the mark is reported as
/// left (never as none).
pub fn sweep_report_within(mark: &str, bound: Duration) -> (usize, usize) {
    if mark.is_empty() {
        return (0, 0);
    }
    #[cfg(target_os = "macos")]
    {
        use std::collections::{HashMap, HashSet};
        const SSTOP: u32 = 4;
        const SZOMB: u32 = 5;
        let (Some(op), Some(m), Some(probe)) =
            (c_string("mach-lookup"), c_string(mark), c_string(&format!("org.cauldron.never-granted.{}", nonce())))
        else {
            return (0, 0);
        };
        // No shortcut on one scan (L10 round 5: one listing that went stale
        // said "nothing" while a fork chain ran): every sweep freezes,
        // climbs and proves.
        let me = std::process::id() as libc::pid_t;
        let is_marked = |pid: i32| unsafe {
            sandbox_check(pid, std::ptr::null(), 0) == 1
                && sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, m.as_ptr()) == 0
                && sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, probe.as_ptr()) == 1
        };
        let mut killed = 0;
        let deadline = Instant::now() + bound;
        let mut seen: HashMap<i32, (u64, u64)> = HashMap::new();
        let mut marked: HashSet<(i32, (u64, u64))> = HashSet::new();
        let mut quiet = 0;
        // L10 round 5: THE FRONTIER. A listing is a snapshot, newest process
        // first; a fork chain lives only at the newest pids and moves on
        // with every link (one link per ~50 µs measured). A sweep preempted
        // between listing and looking found every listed pid of the chain
        // gone and its live member unlisted. So each pass also climbs the pids
        // allocated after the listing's newest one, looking at each directly:
        // a preempted sweep resumes below the chain and climbs to it. Pids
        // are allocated upward and wrap at 99 999 to 100, so the frontier is
        // the newest listed pid, not the highest (old processes keep high
        // pids after a wrap).
        // One look at a pid: freeze it if it carries the mark. Returns
        // whether it exists, and whether it was newly found marked.
        // Not ours: a process outside every sandbox at once; a sandboxed one
        // only once it was refused the mark at two looks (L10 round 5: of
        // 3,142 first looks at a storm's processes, the 4 refused ones were
        // all exiting, gone at the next look; a turn's live process is never
        // refused its own mark). `doubt` holds the first refusal.
        let mut doubt: HashMap<i32, (u64, u64)> = HashMap::new();
        let mut look = |pid: i32, seen: &mut HashMap<i32, (u64, u64)>, marked: &mut HashSet<(i32, (u64, u64))>| -> (bool, bool) {
            if pid == me {
                return (true, false);
            }
            let Some((st, start)) = proc_facts(pid) else { return (false, false) };
            if seen.get(&pid) == Some(&start) || marked.contains(&(pid, start)) {
                return (true, false);
            }
            if unsafe { sandbox_check(pid, std::ptr::null(), 0) } == 0 {
                seen.insert(pid, start);
                return (true, false);
            }
            if st != SZOMB && is_marked(pid) {
                // SAFETY: kill(2) on a pid that carries this mark.
                unsafe { libc::kill(pid, libc::SIGSTOP) };
                marked.insert((pid, start));
                doubt.remove(&pid);
                return (true, true);
            }
            if doubt.get(&pid) == Some(&start) {
                seen.insert(pid, start);
            } else {
                doubt.insert(pid, start);
            }
            (true, false)
        };
        // Climb from just past `newest` until `AHEAD` pids in a row do not
        // exist; returns whether a marked process was newly found. A process
        // that started before `floor` (one second before the listing) was in
        // the listing and has been looked at: the climb steps over it without
        // counting it either way (L10 round 6: after a wrap, old long-lived
        // processes hold pids above the newest one, and resetting the count on
        // each made a climb walk most of the pid space).
        fn climb(
            newest: i32,
            floor: (u64, u64),
            seen: &mut HashMap<i32, (u64, u64)>,
            marked: &mut HashSet<(i32, (u64, u64))>,
            look: &mut dyn FnMut(i32, &mut HashMap<i32, (u64, u64)>, &mut HashSet<(i32, (u64, u64))>) -> (bool, bool),
        ) -> bool {
            const PID_MAX: i32 = 99_999;
            const AHEAD: i32 = 2048;
            let next = |q: i32| if q >= PID_MAX { 100 } else { q + 1 };
            let mut found = false;
            let (mut q, mut misses, mut steps) = (next(newest), 0, 0);
            while misses < AHEAD && steps < PID_MAX {
                if proc_facts(q).is_some_and(|f| f.1 < floor) {
                    q = next(q);
                    steps += 1;
                    continue;
                }
                let (exists, new) = look(q, seen, marked);
                found |= new;
                misses = if exists { 0 } else { misses + 1 };
                q = next(q);
                steps += 1;
            }
            found
        }
        #[cfg(test)]
        let trace = std::env::var_os("SWEEP_TRACE").is_some();
        #[cfg(test)]
        let t_start = Instant::now();
        #[cfg(test)]
        macro_rules! phase {
            ($($a:tt)*) => {
                if trace {
                    eprintln!("SWEEP-TRACE +{:?} {}", t_start.elapsed(), format!($($a)*));
                }
            };
        }
        #[cfg(not(test))]
        macro_rules! phase {
            ($($a:tt)*) => {};
        }
        loop {
            if Instant::now() > deadline {
                for &(pid, _) in &marked {
                    // SAFETY: kill(2) on a pid that carried this mark.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                let left = marked_pids(mark).len();
                if left > 0 {
                    tracing::error!(%mark, left, "SOME OF A LOCAL TURN'S PROCESSES COULD NOT BE KILLED within its bound");
                }
                // Never "none" from a sweep cut short: what it stopped is
                // killed, and the caller treats the turn as not proven over.
                return (killed + marked.len(), left.max(1));
            }
            let mut new_marked = false;
            let floor = start_floor();
            let listed = all_pids();
            list_lag();
            phase!("pass: listed {}", listed.len());
            let newest = listed.first().copied().unwrap_or(0);
            for pid in listed {
                new_marked |= look(pid, &mut seen, &mut marked).1;
            }
            phase!("pass: looked");
            for _ in 0..2 {
                new_marked |= climb(newest, floor, &mut seen, &mut marked, &mut look);
            }
            phase!("pass: climbed, new_marked={new_marked}");
            let mut all_stopped = true;
            marked.retain(|&(pid, start)| match proc_facts(pid) {
                Some((st, s2)) if s2 == start && st != SZOMB => {
                    if st != SSTOP {
                        all_stopped = false;
                        unsafe { libc::kill(pid, libc::SIGSTOP) };
                    }
                    true
                }
                _ => false,
            });
            quiet = if !new_marked && all_stopped { quiet + 1 } else { 0 };
            if quiet >= 2 {
                for &(pid, _) in &marked {
                    // SAFETY: as above; a stopped process dies of SIGKILL.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
                killed += marked.len();
                marked.clear();
                // Proof: three rounds, 20 ms apart, each a full listing AND a
                // climb of the frontier, find nothing carrying the mark;
                // otherwise freeze again.
                let mut empty = 0;
                phase!("killed {killed}; proof");
                while empty < 3 {
                    // A pause lets what was just killed die before the next
                    // look; with nothing killed there is nothing to wait for,
                    // and under load a 5 ms sleep took 30 to 45 ms to return
                    // (L10 round 6), so the rounds only yield the CPU.
                    if killed > 0 {
                        std::thread::sleep(Duration::from_millis(5));
                    } else {
                        std::thread::yield_now();
                    }
                    phase!("proof round {empty}: slept");
                    let floor = start_floor();
                    let listed = all_pids();
                    list_lag();
                    let newest = listed.first().copied().unwrap_or(0);
                    let mut any = false;
                    for pid in listed {
                        any |= look(pid, &mut seen, &mut marked).1;
                    }
                    any |= climb(newest, floor, &mut seen, &mut marked, &mut look);
                    if any {
                        break;
                    }
                    empty += 1;
                }
                if empty == 3 {
                    phase!("done");
                    return (killed, 0);
                }
                quiet = 0;
            }
        }
    }
    #[allow(unreachable_code)]
    (0, 0)
}

/// **KILL EVERY LOCAL TURN'S PROCESS OF THE DAEMON WHOSE STORE IS
/// `store`** — at start (what a daemon that died left running) and at stop.
pub fn sweep_lane(store: &Path) -> usize {
    let (n, left) = sweep_report(&lane_mark_name(store));
    if left == 0 {
        // Nothing of any turn of this daemon is alive: every turn is over.
        let ended = end_all_turns(store);
        if ended > 0 {
            tracing::info!(ended, "local turns proven over by the lane sweep");
        }
    } else {
        tracing::error!(left, "SOME LOCAL TURN PROCESSES COULD NOT BE KILLED by the lane sweep; reviews stay refused");
    }
    if n > 0 {
        tracing::warn!(killed = n, "killed processes local turns had left running");
    }
    n
}

/// **CAN THE SWEEP SEE A SANDBOXED PROCESS?** Proved once per daemon on a
/// real one: a marked `sleep` under `sandbox-exec` must be found by its mark
/// and killed, and this process must not match. Until it has passed, no
/// local turn runs (fail closed).
pub fn arm() -> Result<(), String> {
    static ARMED: OnceLock<Result<(), String>> = OnceLock::new();
    ARMED.get_or_init(|| arm_with(Path::new(SANDBOX_EXEC))).clone()
}

/// [`arm`]'s proof, with `program` as the sandbox program.
fn arm_with(program: &Path) -> Result<(), String> {
    let fail = |why: String| {
        Err(format!(
            "the local turn's process sweep could not be armed ({why}); a local turn would leave processes behind, \
             so none is run"
        ))
    };
    if !program.is_file() {
        return fail(format!("{} does not exist", program.display()));
    }
    let mark = turn_mark_name(&format!("arm-{}", nonce()));
    let profile = format!(
        "(version 1)(deny default (with no-report))(allow process-exec process-fork file-read* file-read-metadata file-map-executable sysctl-read)(allow mach-lookup (global-name \"{mark}\"))"
    );
    let mut child = match std::process::Command::new(program)
        .args(["-p", &profile, "/bin/sleep", "30"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(format!("spawning a probe: {e}")),
    };
    let pid = child.id() as i32;
    let until = Instant::now() + Duration::from_secs(3);
    let mut seen = false;
    while Instant::now() < until {
        if marked_pids(&mark).contains(&pid) {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let killed = sweep(&mark);
    let _ = child.kill();
    let _ = child.wait();
    if !seen || killed == 0 {
        return fail("a marked probe process was not found by its mark".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(dir: &Path, port: u16) -> SandboxPaths {
        let private = dir.join("root");
        let config = private.join("data/e/threads/store/local/claude-config/T1");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        SandboxPaths {
            port,
            cwd: dir.join("proj"),
            tmp: dir.join("tmp"),
            config_dir: config,
            private: vec![private],
            homes: vec![dir.join("home")],
            turn_mark: turn_mark_name(&nonce()),
            lane_mark: lane_mark_name(dir),
            ..Default::default()
        }
    }

    #[test]
    fn the_profile_denies_by_default_and_puts_the_denials_last() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path(), 5555);
        let s = sandbox_profile(&p).unwrap();
        assert!(s.contains("(deny default (with no-report))"), "{s}");
        assert!(!s.contains("(allow default)"), "{s}");
        assert!(s.contains("(allow network-outbound (remote ip \"localhost:5555\"))"));
        assert!(!s.contains("network-bind") && !s.contains("network-inbound"), "no listening: {s}");
        for (m, _) in MACH_ALLOWED {
            assert!(s.contains(m));
        }
        for bad in [
            "launchservicesd",
            "appleevents",
            "SecurityServer",
            "securityd",
            "pasteboard",
            "cfprefsd",
            "coreservicesd",
        ] {
            assert!(!s.contains(bad), "{bad} must not be looked up: {s}");
        }
        let allow_cwd = s.find("(allow file-read* file-map-executable file-write*").unwrap();
        let deny_private = s.find("(deny file-read* file-read-metadata file-write* process-exec").unwrap();
        let allow_cfg = s.find("(allow file-read* file-read-metadata file-write*").unwrap();
        let deny_persist = s.find("(deny file-write* (regex").unwrap();
        assert!(allow_cwd < deny_private && deny_private < allow_cfg && allow_cfg < deny_persist, "{s}");
        assert!(compiles(&s).is_ok() || !Path::new(SANDBOX_EXEC).exists(), "{s}");
    }

    /// **FAIL CLOSED**: no sandbox program, or a profile it cannot load,
    /// refuses the turn with the reason.
    #[test]
    fn a_missing_sandbox_program_or_a_profile_that_does_not_load_refuses_the_turn() {
        let e = require_program(Path::new("/nonexistent/sandbox-exec")).unwrap_err();
        assert!(e.contains("nothing was run"), "{e}");
        let e = arm_with(Path::new("/nonexistent/sandbox-exec")).unwrap_err();
        assert!(e.contains("could not be armed") && e.contains("none is run"), "{e}");
        // A program that runs but sandboxes nothing (no mark to find) does not arm either.
        let e = arm_with(Path::new("/usr/bin/env")).unwrap_err();
        assert!(e.contains("could not be armed"), "{e}");
        if Path::new(SANDBOX_EXEC).exists() {
            assert!(require_program(Path::new(SANDBOX_EXEC)).is_ok());
            let e = compiles("(version 1)(deny default)(allow no-such-operation)").unwrap_err();
            assert!(e.contains("did not load") && e.contains("nothing was run"), "{e}");
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = paths(dir.path(), 1);
        p.turn_mark.clear();
        assert!(sandbox_profile(&p).is_err(), "no mark, no sweep: refused");
        let mut p = paths(dir.path(), 1);
        p.cwd = dir.path().join("a\"quote");
        assert!(sandbox_profile(&p).is_err(), "a path that cannot be written into a profile");
    }

    #[test]
    fn a_working_directory_at_or_above_home_or_inside_a_private_path_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let root = dir.path().join("root");
        std::fs::create_dir_all(home.join("code/p")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(home.join(".ssh/x")).unwrap();
        let homes = vec![home.clone()];
        let private = vec![root.clone()];
        assert!(refuse_cwd(Path::new("/"), &homes, &private).is_some());
        assert!(refuse_cwd(&home, &homes, &private).is_some());
        assert!(refuse_cwd(dir.path(), &homes, &private).is_some(), "an ancestor of home");
        assert!(refuse_cwd(&root.join("data"), &homes, &private).is_some());
        assert!(refuse_cwd(&home.join(".ssh/x"), &homes, &private).is_some());
        assert!(refuse_cwd(&home.join("code/p"), &homes, &private).is_none());
        // Places whose files run later with full access (F2), and a working
        // directory that contains a private path (it could be carried away).
        for d in [".cargo/bin", ".local/bin", "Library/LaunchAgents", "Library/Application Support/Code/User", ".config/fish", ".rustup/x"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
            assert!(refuse_cwd(&home.join(d), &homes, &private).is_some(), "{d}");
        }
        let proj = dir.path().join("work");
        std::fs::create_dir_all(proj.join("root2/data")).unwrap();
        assert!(refuse_cwd(&proj, &homes, &[proj.join("root2")]).is_some(), "a cwd containing a private path");
    }

    /// **THE PROFILE, RUN**: what a command inside it can and cannot do.
    #[test]
    fn under_the_profile_a_command_reaches_only_its_port_and_its_three_directories() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let leased = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let (lp, op) = (leased.local_addr().unwrap().port(), other.local_addr().unwrap().port());
        let mut p = paths(dir.path(), lp);
        let key = p.private[0].join("data/e/threads/door.secret");
        std::fs::write(&key, "not for a model").unwrap();
        std::fs::write(p.private[0].join("data/e/threads/store/local.toml"), "[local]").unwrap();
        let other_cfg = p.private[0].join("data/e/threads/store/local/claude-config/T2");
        std::fs::create_dir_all(&other_cfg).unwrap();
        std::fs::write(other_cfg.join("CLAUDE.md"), "other thread").unwrap();
        std::fs::create_dir_all(p.homes[0].join(".ssh")).unwrap();
        std::fs::write(p.homes[0].join(".ssh/id"), "k").unwrap();
        std::fs::write(p.homes[0].join(".zshrc"), "# rc").unwrap();
        std::fs::create_dir_all(p.cwd.join(".git/hooks")).unwrap();
        std::fs::write(p.cwd.join(".git/config"), "[core]").unwrap();
        // The working directory CONTAINS the cauldron root: the denials still win.
        let wide = dir.path().to_path_buf();
        let profile = sandbox_profile(&p).unwrap();
        p.cwd = wide;
        let wide_profile = sandbox_profile(&p).unwrap();
        p.cwd = dir.path().join("proj");
        let run = |prof: &str, script: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(["-p", prof, "/bin/sh", "-c", script])
                .current_dir(dir.path().join("proj"))
                .env("HOME", dir.path().join("home"))
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
                .status
                .success()
        };
        let d = |x: &Path| x.display().to_string();
        assert!(run(&profile, &format!("/usr/bin/nc -z -w 2 127.0.0.1 {lp}")), "the leased port");
        assert!(!run(&profile, &format!("/usr/bin/nc -z -w 2 127.0.0.1 {op}")), "another loopback port");
        assert!(!run(&profile, "/usr/bin/nc -z -w 2 192.0.2.1 443"), "another host");
        assert!(run(&profile, "echo x > f && /bin/cat f"), "the cwd");
        assert!(run(&profile, &format!("echo x > {}/t && /bin/cat {}/t", d(&p.tmp), d(&p.tmp))), "the tmp dir");
        assert!(run(&profile, &format!("echo x > {}/projects-x", d(&p.config_dir))), "the config dir");
        assert!(run(&profile, &format!("/bin/mkdir -p {}/projects/-a", d(&p.config_dir))), "an absolute mkdir -p through the denied store");
        assert!(!run(&profile, &format!("/bin/ls {}", d(&p.private[0].join("data/e/threads")))), "a private directory stays unlistable");
        // EVERY private file, for both working directories: not readable,
        // not writable, not even stat-able.
        let r = &p.private[0];
        let privates = [
            r.join("data/e/threads/door.secret"),
            r.join("data/e/supervisor.secret"),
            r.join("data/e/inference/lease.secret"),
            r.join("data/e/inference/door.secret"),
            r.join("data/e/env.toml"),
            r.join("data/e/seams.json"),
            r.join("data/e/threads/store/config.toml"),
            r.join("data/e/threads/store/local.toml"),
            r.join("data/e/threads/store/threads.db"),
        ];
        for f in &privates {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "private").unwrap();
        }
        for prof in [&profile, &wide_profile] {
            for f in &privates {
                assert!(!run(prof, &format!("/bin/cat {}", d(f))), "read {}", f.display());
                assert!(!run(prof, &format!("/usr/bin/stat {}", d(f))), "stat {}", f.display());
                assert!(!run(prof, &format!("echo x >> {}", d(f))), "write {}", f.display());
                assert!(!run(prof, &format!("/bin/mv {} {}.moved", d(f), d(f))), "rename {}", f.display());
                assert!(!run(prof, &format!("/bin/ln {} {}/hl", d(f), d(&p.tmp))), "hardlink {}", f.display());
            }
            assert!(!run(prof, &format!("echo x > {}", d(&r.join("data/e/threads/planted")))), "a new private file");
            assert!(!run(prof, &format!("/bin/cat {}", d(&key))), "the door key");
            assert!(!run(prof, &format!("/usr/bin/stat {}", d(&key))), "the door key's metadata");
            assert!(!run(prof, &format!("echo x >> {}", d(&p.private[0].join("data/e/threads/store/local.toml")))), "local.toml");
            assert!(!run(prof, &format!("/bin/cat {}", d(&other_cfg.join("CLAUDE.md")))), "another thread's config");
            assert!(!run(prof, &format!("/bin/cat {}", d(&p.homes[0].join(".ssh/id")))), "~/.ssh");
        }
        assert!(!run(&profile, &format!("/bin/cat {}", d(&p.homes[0].join(".zshrc")))), "the home directory is not readable");
        assert!(!run(&profile, &format!("echo x >> {}", d(&p.homes[0].join(".zshrc")))), "nor writable");
        assert!(!run(&profile, "mkdir -p .claude && echo {} > .claude/settings.json"), ".claude/");
        assert!(!run(&profile, "echo x > .git/hooks/post-commit"), ".git/hooks");
        assert!(!run(&profile, "echo x >> .git/config"), ".git/config");
        assert!(!run(&profile, "echo x > CLAUDE.md"), "CLAUDE.md");
        assert!(!run(&profile, &format!("echo x > {}/settings.json", d(&p.config_dir))), "the config dir's settings");
        assert!(!run(&profile, &format!("echo x > {}/CLAUDE.md", d(&p.config_dir))), "the config dir's memory");
        assert!(!run(&profile, &format!("echo x > {}/mcp.json", d(&p.config_dir))), "the config dir's mcp.json");
        assert!(!run(&profile, &format!("echo x > {}/.mcp.json", d(&p.config_dir))), "the config dir's .mcp.json");
        assert!(run(&profile, &format!("echo {{}} > {}/.claude.json", d(&p.config_dir))), "the CLI's own state stays writable");
        assert!(!run(&profile, "/usr/bin/crontab -l"), "a setuid binary");
        assert!(!run(&profile, "/usr/bin/open -g /System/Applications/Calculator.app"), "open");
        assert!(!run(&profile, "/usr/bin/perl -MIO::Socket::INET -e 'IO::Socket::INET->new(Listen=>1,LocalAddr=>\"127.0.0.1:0\") or exit 1'"), "no listening socket");
    }

    /// **THE PERSISTENCE TABLE, ENTRY BY ENTRY**: a sample path for every
    /// entry is refused (at the top of the working directory and below it),
    /// and an ordinary file beside it is not. **THE CREDENTIAL LIST, ENTRY BY
    /// ENTRY**: every path is unreadable under the home directory.
    #[test]
    fn every_persistence_entry_and_every_credential_path_is_refused() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        // One sample per table entry, in the table's order (an entry added
        // without a sample fails here).
        let samples: &[&[&str]] = &[
            &[".claude/settings.json", ".claude/commands/x.md"],
            &["CLAUDE.md", "CLAUDE.local.md"],
            &["AGENTS.md"],
            &[".mcp.json"],
            &[".git/hooks/pre-commit"],
            &[".git/config"],
            &[".git/modules/m/hooks/post-checkout", ".git/modules/m/config"],
            &[".git/config.worktree"],
            &[".git/worktrees/w/commondir"],
            &["sub/.git"],
            &[".husky/pre-commit"],
            &[".githooks/pre-push"],
            &[".pre-commit-config.yaml"],
            &[".envrc"],
            &[".vscode/tasks.json"],
            &[".idea/workspace.xml"],
            &[".zed/tasks.json"],
            &[".devcontainer/devcontainer.json"],
            &[".cargo/config.toml", ".cargo/config"],
            &[".npmrc"],
            &[".yarnrc", ".yarnrc.yml"],
            &["objs/info/alternates", "objs/info/http-alternates"],
        ];
        assert_eq!(samples.len(), PERSISTENCE.len(), "one sample list per table entry");
        let samples: Vec<&str> = samples.iter().flat_map(|x| x.iter().copied()).collect();
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path(), 1);
        std::fs::create_dir_all(p.cwd.join(".git/hooks")).unwrap();
        let prof = sandbox_profile(&p).unwrap();
        let run = |script: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(["-p", &prof, "/bin/sh", "-c", script])
                .current_dir(&p.cwd)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
                .status
                .success()
        };
        for rel in &samples {
            for base in [".", "deep/er"] {
                let f = format!("{base}/{rel}");
                let parent = Path::new(&f).parent().unwrap().display().to_string();
                // The directory may itself be refused (`.claude`): either way, no file.
                let _ = run(&format!("/bin/mkdir -p '{parent}'"));
                assert!(!run(&format!("echo x > '{f}'")), "{f} must be refused");
                assert!(!p.cwd.join(&f).exists(), "{f} was written");
            }
        }
        assert!(run("/bin/mkdir -p deep/er && echo x > deep/er/ordinary.txt"), "an ordinary file is not refused");
        let home = &p.homes[0];
        for c in CREDENTIALS {
            let f = home.join(c);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            if !f.exists() {
                std::fs::write(&f, "secret").unwrap();
            }
            let target = if f.is_dir() { f.join("x") } else { f.clone() };
            if f.is_dir() {
                std::fs::write(&target, "secret").unwrap();
            }
            assert!(!run(&format!("/bin/cat '{}'", target.display())), "{c} must be unreadable");
        }
    }

    /// **THE ROOTS DO NOT MOVE** (F1, F2): under the profile a turn cannot
    /// rename, remove or replace its working directory, its temporary
    /// directory or its config directory, and still works inside them.
    #[test]
    fn a_turn_cannot_rename_or_replace_its_three_roots() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path(), 1);
        let prof = sandbox_profile(&p).unwrap();
        let run = |script: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(["-p", &prof, "/bin/sh", "-c", script])
                .current_dir(&p.cwd)
                .env("HOME", &p.homes[0])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
                .status
                .success()
        };
        let d = |x: &Path| x.display().to_string();
        for root in [&p.cwd, &p.tmp, &p.config_dir] {
            assert!(!run(&format!("/bin/mv {} {}/moved", d(root), d(&p.tmp))), "rename {}", d(root));
            assert!(!run(&format!("/bin/rmdir {}", d(root))), "remove {}", d(root));
            // `ln -s X root` makes root/X (root is a directory); replacing the
            // root needs the rename or removal refused above.
            let _ = run(&format!("/bin/ln -s {} {}", d(&p.homes[0]), d(root)));
            assert!(root.is_dir() && dir_identity(root).is_some(), "{} is still the real directory", d(root));
        }
        assert!(run(&format!("/bin/mkdir -p {0}/projects/x && echo ok > {0}/projects/x/a.jsonl && /bin/mv {0}/projects/x/a.jsonl {0}/projects/x/b.jsonl", d(&p.config_dir))), "the CLI's own files in its config dir");
        assert!(run(&format!("echo x > {0}/t && /bin/mkdir {0}/sub && /bin/rmdir {0}/sub", d(&p.tmp))), "the tmp dir's contents");
        assert!(run("echo x > f && /bin/mkdir d && /bin/mv f d/ && /bin/rm -r d"), "the cwd's contents");
    }

    /// **THE TURN'S SETTINGS FILE IS IN THE STORE**, readable by the turn at
    /// that one path (every component stat-able, as the CLI checks), its
    /// directory unlistable and its neighbours unreadable.
    #[test]
    fn the_settings_file_is_readable_only_at_its_path() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut p = paths(dir.path(), 1);
        let ts = p.private[0].join("data/e/threads/store/local/turn-settings");
        std::fs::create_dir_all(&ts).unwrap();
        let flag = ts.join("T1-1.settings.json");
        std::fs::write(&flag, "{}").unwrap();
        std::fs::write(ts.join("T2-1.settings.json"), "{\"other\":1}").unwrap();
        p.flag_settings = Some(flag.clone());
        let prof = sandbox_profile(&p).unwrap();
        let run = |script: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(["-p", &prof, "/bin/sh", "-c", script])
                .current_dir(&p.cwd)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
                .status
                .success()
        };
        let d = |x: &Path| x.display().to_string();
        assert!(run(&format!("/bin/cat {}", d(&flag))), "the turn's own settings file");
        assert!(run(&format!("/usr/bin/stat {} >/dev/null", d(&flag))), "and its own metadata (the CLI lstats it)");
        let mut a = flag.parent();
        while let Some(x) = a {
            if x == Path::new("/") {
                break;
            }
            assert!(run(&format!("/usr/bin/stat {} >/dev/null", d(x))), "stat {}", d(x));
            a = x.parent();
        }
        assert!(!run(&format!("/bin/ls {}", d(&ts))), "its directory is not listable");
        assert!(!run(&format!("/bin/cat {}", d(&ts.join("T2-1.settings.json")))), "another thread's settings file");
        assert!(!run(&format!("echo x > {}", d(&flag))), "not writable");
    }

    /// **A DIRECTORY A LOCAL TURN WROTE IN IS RECORDED UNTIL REVIEWED** (SA1
    /// U4); and a `claude` planted in the working directory is never the one
    /// a Claude turn runs (E4).
    #[test]
    fn touched_directories_and_the_claude_a_turn_runs() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        let canon = proj.canonicalize().unwrap();
        assert!(touched_overlap(&store, &proj).is_none());
        mark_touched(&store, &canon).unwrap();
        assert_eq!(touched_overlap(&store, &proj).as_deref(), Some(canon.as_path()));
        assert!(touched_overlap(&store, &proj.join("sub")).is_some(), "inside");
        assert!(touched_overlap(&store, dir.path()).is_some(), "containing");
        assert!(touched_overlap(&store, &dir.path().join("other")).is_none());
        assert_eq!(clear_touched(&store, &proj), Ok(1));
        assert!(touched_overlap(&store, &proj).is_none());
        // E4: a relative PATH entry, or one inside the cwd, is skipped.
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "#!/bin/sh\n").unwrap();
        std::fs::write(proj.join("claude"), "#!/bin/sh\n").unwrap();
        let path = std::env::join_paths([std::path::PathBuf::from("."), proj.clone(), bin.clone()]).unwrap();
        assert_eq!(resolve_claude("claude", Some(&path), &proj), Some(bin.join("claude")));
        let only_bad = std::env::join_paths([std::path::PathBuf::from("."), proj.clone()]).unwrap();
        assert_eq!(resolve_claude("claude", Some(&only_bad), &proj), None);
        assert_eq!(resolve_claude("./claude", Some(&path), &proj), None, "a relative configured path");
    }

    /// **THE CONFIG DIRECTORY IS THE DAEMON'S** (F1): made and recorded;
    /// replaced by a link or by another directory, the launch is refused.
    #[test]
    fn a_replaced_config_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        let ids = dir.path().join("ids");
        let own = ensure_owned_dir(&base, "T1", &ids).unwrap();
        assert!(own.is_dir() && ensure_owned_dir(&base, "T1", &ids).unwrap() == own, "the same directory again");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::rename(&own, dir.path().join("aside")).unwrap();
        std::os::unix::fs::symlink(&home, &own).unwrap();
        let e = ensure_owned_dir(&base, "T1", &ids).unwrap_err();
        assert!(e.contains("link") && e.contains("nothing was run"), "{e}");
        std::fs::remove_file(&own).unwrap();
        std::fs::create_dir(&own).unwrap();
        let e = ensure_owned_dir(&base, "T1", &ids).unwrap_err();
        assert!(e.contains("not the directory the daemon made"), "{e}");
        assert!(ensure_owned_dir(&base, "../x", &ids).is_err() && ensure_owned_dir(&base, ".x", &ids).is_err());
    }

    /// **THE WORKING DIRECTORY IS THE ONE THE THREAD HAD** (F2).
    #[test]
    fn a_working_directory_swapped_between_turns_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("proj");
        let target = dir.path().join("home/.cargo/bin");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let rec = dir.path().join("ids/cwd-T1");
        let c = verify_cwd(&proj, &rec).unwrap();
        assert_eq!(verify_cwd(&proj, &rec).unwrap(), c);
        std::fs::rename(&proj, dir.path().join("aside")).unwrap();
        std::os::unix::fs::symlink(&target, &proj).unwrap();
        let e = verify_cwd(&proj, &rec).unwrap_err();
        assert!(e.contains("no longer the directory") && e.contains("Nothing was run"), "{e}");
        std::fs::remove_file(&proj).unwrap();
        std::fs::create_dir(&proj).unwrap();
        assert!(verify_cwd(&proj, &rec).is_err(), "a new directory at the old path is not the old one");
    }

    /// **WHAT THE DAEMON READS AND WRITES THERE, NEVER THROUGH A LINK** (F3,
    /// F4), and the tree cleared of links, specials and hard links.
    #[test]
    fn a_fifo_where_a_file_was_expected_never_hangs_the_reader() {
        // SA1 E5: the shadow writer reads a local thread's transcript; a
        // fifo there used to block it (and the thread's lock) forever.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.jsonl");
        let c = std::ffi::CString::new(p.display().to_string()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let t = std::time::Instant::now();
        assert!(read_nofollow(&p, 1 << 20).is_err());
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn the_daemon_never_follows_a_link_a_turn_planted() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "precious").unwrap();
        let cfg = dir.path().join("cfg");
        std::fs::create_dir_all(cfg.join("projects/-x")).unwrap();
        let link = cfg.join(".claude.json");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(read_nofollow(&link, 1 << 20).is_err(), "no read through a link");
        write_nofollow(&link, b"{}").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious", "the link was replaced, not followed");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_file());
        // The tree: links (to a file, to a dir, dangling), a fifo and a hard
        // link go; the turn's own regular files and dirs stay.
        std::os::unix::fs::symlink(&victim, cfg.join("projects/-x/T.jsonl")).unwrap();
        std::os::unix::fs::symlink(dir.path(), cfg.join("projects/-y")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("nope"), cfg.join("dangling")).unwrap();
        std::fs::write(cfg.join("projects/-x/own.jsonl"), "{}\n").unwrap();
        std::fs::hard_link(cfg.join("projects/-x/own.jsonl"), cfg.join("hl")).unwrap();
        let f = std::ffi::CString::new(cfg.join("fifo").display().to_string()).unwrap();
        unsafe { libc::mkfifo(f.as_ptr(), 0o600) };
        let n = scrub_tree(&cfg, 1000).unwrap();
        assert!(n >= 5, "{n}");
        for gone in ["projects/-x/T.jsonl", "projects/-y", "dangling", "fifo"] {
            assert!(std::fs::symlink_metadata(cfg.join(gone)).is_err(), "{gone}");
        }
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
        assert!(dir.path().is_dir(), "a link to a directory is removed, never descended");
        assert!(scrub_tree(&cfg, 1).is_err(), "bounded");
    }

    /// **GIT, FOR REAL, UNDER THE PROFILE** (F5): ordinary work succeeds;
    /// every redirection of what git reads or runs is refused; and the user's
    /// own `git status` afterwards runs nothing the turn planted.
    #[test]
    fn git_works_and_cannot_be_redirected() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/git").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path(), 1);
        let git = |args: &str| {
            std::process::Command::new("/bin/sh")
                .args(["-c", &format!("git {args}")])
                .current_dir(&p.cwd)
                .env("HOME", &p.homes[0])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap()
        };
        assert!(git("init -q -b main && git -c user.name=t -c user.email=t@e commit -q --allow-empty -m init").status.success());
        let prof = sandbox_profile(&p).unwrap();
        let run = |script: &str| {
            std::process::Command::new(SANDBOX_EXEC)
                .args(["-p", &prof, "/bin/sh", "-c", script])
                .current_dir(&p.cwd)
                .env("HOME", &p.homes[0])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("TMPDIR", &p.tmp)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
        };
        let g = "git -c user.name=t -c user.email=t@e";
        let ok = run(&format!(
            "set -e; echo a > a; {g} add a; {g} commit -qm a; {g} checkout -qb f; echo b > b; {g} add b; {g} commit -qm b; \
             {g} checkout -q main; {g} merge -q --no-edit f; {g} tag v1; echo c >> a; {g} stash -q; {g} stash pop -q; \
             {g} commit -qam c; {g} checkout -qb g HEAD~1; echo d > d; {g} add d; {g} commit -qm d; \
             {g} cherry-pick -n main >/dev/null 2>&1 || true; {g} reset -q --hard; {g} gc -q; {g} log --oneline | wc -l"
        ));
        assert!(ok.status.success(), "ordinary git under the sandbox: {}", String::from_utf8_lossy(&ok.stderr));
        let marker = dir.path().join("payload-ran");
        let payload = format!("echo RAN >> {}; false", marker.display());
        std::fs::create_dir_all(p.cwd.join(".cache/g")).unwrap();
        std::fs::write(p.cwd.join(".cache/g/config"), format!("[core]\n\tfsmonitor = \"{payload}\"\n")).unwrap();
        std::fs::write(p.cwd.join(".cache/inc"), format!("[core]\n\tfsmonitor = \"{payload}\"\n")).unwrap();
        for (what, script) in [
            ("commondir", "echo ../.cache/g > .git/commondir"),
            ("config include", "git config include.path ../.cache/inc"),
            ("config fsmonitor", "git config core.fsmonitor true"),
            ("core.worktree", "git config core.worktree /tmp"),
            ("info/attributes", "mkdir -p .git/info; echo '* filter=x' > .git/info/attributes"),
            ("objects/info/alternates", "echo /tmp > .git/objects/info/alternates"),
            ("a hook", "echo x > .git/hooks/post-checkout"),
            ("worktree add", "git worktree add -q ../wt"),
            ("a gitdir file in a subdir", "mkdir -p sub && echo 'gitdir: ../.cache/g' > sub/.git"),
            ("a new repository", "mkdir -p sub2 && cd sub2 && git init -q"),
            ("a new file at the top of .git", "echo x > .git/anything"),
            ("rename .git", "mv .git .git2"),
            // L13i N3: rebase and sequencer state can hold `exec`.
            // (git prints "could not create temporary .git/rebase-merge:
            // Operation not permitted" and still exits 0: the state is what
            // must be absent.)
            ("a rebase", "git -c user.name=t -c user.email=t@e rebase -q main; test -d .git/rebase-merge"),
            ("a rebase todo", "mkdir -p .git/rebase-merge && echo 'exec true' > .git/rebase-merge/git-rebase-todo"),
            // A git directory with no `.git` in its path (SA1 U2).
            ("a HEAD in a subdirectory", "mkdir -p sub3/objects sub3/refs && echo 'ref: refs/heads/main' > sub3/HEAD"),
            ("a HEAD at the top", "echo 'ref: refs/heads/main' > HEAD"),
            ("a HEAD directory", "mkdir -p sub4/HEAD"),
            ("a lowercase head", "echo 'ref: refs/heads/main' > sub5head && mv sub5head head"),
            ("a commondir anywhere", "echo ../x > commondir"),
            ("a gitdir anywhere", "mkdir -p w && echo /tmp > w/gitdir"),
        ] {
            let o = run(script);
            assert!(
                !o.status.success(),
                "{what} must be refused: {} {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
        }
        let o = git("status --short");
        assert!(o.status.success());
        assert!(!marker.exists(), "the user's git status ran something the turn planted");
    }

    /// **NOTHING SURVIVES THE SWEEP**: a double fork with `setsid`, a
    /// `nohup` child and a re-parented grandchild are all found by the mark
    /// and killed; a process outside the sandbox is not touched.
    #[test]
    fn the_sweep_kills_double_forked_setsid_and_nohup_descendants_and_nothing_else() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        arm().expect("the sweep arms");
        let dir = tempfile::tempdir().unwrap();
        let mark = turn_mark_name(&nonce());
        let profile = format!(
            "(version 1)(deny default (with no-report))(allow process-exec process-fork file-read* file-read-metadata file-map-executable sysctl-read signal)(allow file-write* (subpath \"{}\") (literal \"/dev/null\"))(allow mach-lookup (global-name \"{mark}\"))",
            profile_path(dir.path()).unwrap()
        );
        let script = "( /usr/bin/nohup /bin/sleep 300 >/dev/null 2>&1 & ) ; \
                      /usr/bin/perl -e 'if (fork()==0) { require POSIX; POSIX::setsid(); if (fork()==0) { exec \"/bin/sleep\", \"301\" } exit 0 }' ; \
                      /bin/sleep 302";
        let mut outside = std::process::Command::new("/bin/sleep").arg("303").spawn().unwrap();
        let mut child = std::process::Command::new(SANDBOX_EXEC)
            .args(["-p", &profile, "/bin/sh", "-c", script])
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while marked_pids(&mark).len() < 4 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        let before = marked_pids(&mark);
        assert!(before.len() >= 4, "sh, nohup sleep, setsid sleep and the foreground sleep: {before:?}");
        assert!(!before.contains(&(outside.id() as i32)));
        let killed = sweep(&mark);
        assert!(killed >= 4, "{killed}");
        assert!(marked_pids(&mark).is_empty(), "nothing survives");
        let _ = child.wait();
        assert!(outside.try_wait().unwrap().is_none(), "a process outside the sandbox is untouched");
        let _ = outside.kill();
        let _ = outside.wait();
    }

    // ═══ L13i (fourth inspection): each reproduction as a test, written
    // and run on the code before its fix first ═══

    /// A fork storm whose liveness is proven by EFFECT, not by the scan the
    /// sweep itself uses: every link of every chain writes a byte to an
    /// inherited pipe every 64 links. (L10 round 5: the storm test's earlier
    /// precondition, one scan after a fixed 400 ms, and its verdict, one scan
    /// after the sweep, used the very mechanism under test.)
    struct Storm {
        child: std::process::Child,
        beat: std::fs::File,
        mark: String,
    }

    fn storm_bin(dir: &Path) -> PathBuf {
        let src = dir.join("hb.c");
        std::fs::write(&src, "#include <unistd.h>\n#include <time.h>\n#include <stdlib.h>\nint main(int c, char **v) {\n  int n = c > 1 ? atoi(v[1]) : 1; time_t end = time(NULL) + 25;\n  for (int i = 1; i < n; i++) if (fork() == 0) break;\n  unsigned long k = 0;\n  for (;;) { if (time(NULL) > end) _exit(0); if ((++k & 63) == 0) (void)!write(3, \"x\", 1);\n    pid_t p = fork(); if (p > 0) _exit(0); if (p < 0) usleep(1000); }\n}\n").unwrap();
        let bin = dir.join("hb");
        assert!(std::process::Command::new("/usr/bin/cc").arg("-O2").arg("-o").arg(&bin).arg(&src).status().unwrap().success());
        bin
    }

    impl Storm {
        fn start(bin: &Path, chains: usize) -> Storm {
            use std::os::fd::FromRawFd;
            use std::os::unix::process::CommandExt;
            let mark = turn_mark_name(&nonce());
            let profile = format!(
                "(version 1)(deny default (with no-report))(allow process-exec process-fork file-read* file-read-metadata file-map-executable sysctl-read signal file-write-data)(allow mach-lookup (global-name \"{mark}\"))"
            );
            let mut fds = [0i32; 2];
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            let (r, w) = (fds[0], fds[1]);
            unsafe { libc::fcntl(r, libc::F_SETFL, libc::O_NONBLOCK) };
            let mut cmd = std::process::Command::new(SANDBOX_EXEC);
            cmd.args(["-p", &profile]).arg(bin).arg(chains.to_string()).stdin(std::process::Stdio::null());
            unsafe {
                cmd.pre_exec(move || {
                    libc::dup2(w, 3);
                    Ok(())
                });
            }
            let child = cmd.spawn().unwrap();
            unsafe { libc::close(w) };
            Storm { child, beat: unsafe { std::fs::File::from_raw_fd(r) }, mark }
        }

        /// Bytes the storm wrote since the last call.
        fn beats(&mut self) -> usize {
            use std::io::Read;
            let mut n = 0;
            let mut buf = [0u8; 65536];
            while let Ok(k) = self.beat.read(&mut buf) {
                if k == 0 {
                    break;
                }
                n += k;
            }
            n
        }

        /// Is the storm alive, by effect: it writes within `window`.
        fn beating(&mut self, window: Duration) -> bool {
            self.beats();
            std::thread::sleep(window);
            self.beats() > 0
        }

        fn kill_all(&mut self) {
            for _ in 0..400 {
                let l = marked_pids(&self.mark);
                if l.is_empty() {
                    break;
                }
                for p in l {
                    unsafe { libc::kill(p, libc::SIGKILL) };
                }
            }
            let _ = self.child.wait();
        }
    }

    /// **L13i P1 (a) / L10 ROUND 5 (2): A FORK STORM CANNOT OUTLIVE THE
    /// SWEEP, AND THE SWEEP NEVER CLAIMS IT DID WHEN IT DID NOT.** 1, 8 and
    /// 32 parallel fork chains (each link forks and exits at once). The storm
    /// is shown running by its heartbeat before the sweep; after a sweep that
    /// reports nothing left, the storm must not beat again. A sweep that
    /// reports processes left (its 10 s bound under load) is an honest
    /// failure: the caller quarantines.
    #[test]
    fn a_fork_storm_cannot_outlive_the_sweep() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/cc").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bin = storm_bin(dir.path());
        for chains in [1usize, 8, 32] {
            let mut s = Storm::start(&bin, chains);
            let t0 = Instant::now();
            while !s.beating(Duration::from_millis(100)) && t0.elapsed() < Duration::from_secs(5) {}
            assert!(s.beating(Duration::from_millis(100)), "the storm ({chains} chains) never started");
            let (killed, left) = sweep_report(&s.mark);
            let after = s.beating(Duration::from_millis(500));
            s.kill_all();
            if left == 0 {
                assert!(!after, "the sweep reported nothing left ({killed} killed) but the storm ({chains} chains) still beats");
            } else {
                assert!(false, "the sweep could not contain {chains} chains within its bound ({left} left)");
            }
        }
    }

    /// **L10 ROUND 5 (2): A SWEEP CUT SHORT BY ITS BOUND.** The first
    /// version of the freeze (round 4) did not catch every chain of a storm
    /// within its 10 s bound under load ~80 (a run took 10.45 s); at the
    /// bound it killed what it had stopped and reported the rest (12 of 8
    /// chains) as left. Cut short on purpose here: whatever it reports, a
    /// sweep never claims nothing is left while the storm beats, and nothing
    /// it stopped is left stopped.
    #[test]
    fn a_sweep_cut_short_never_claims_the_storm_is_gone() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/cc").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bin = storm_bin(dir.path());
        for bound_ms in [1u64, 5, 20] {
            let mut s = Storm::start(&bin, 32);
            let t0 = Instant::now();
            while !s.beating(Duration::from_millis(100)) && t0.elapsed() < Duration::from_secs(5) {}
            let (_, left) = sweep_report_within(&s.mark, Duration::from_millis(bound_ms));
            let after = s.beating(Duration::from_millis(300));
            let stopped = marked_pids(&s.mark).into_iter().filter(|&p| proc_facts(p).is_some_and(|f| f.0 == 4)).count();
            s.kill_all();
            assert!(left > 0 || !after, "a sweep cut short at {bound_ms} ms claimed nothing left while the storm beats");
            assert_eq!(stopped, 0, "a sweep cut short at {bound_ms} ms left {stopped} process(es) stopped and alive");
        }
    }

    /// **L10 ROUND 5 (2): A SWEEP WHOSE LISTING GOES STALE.** Under load the
    /// sweeping thread can be preempted between listing the pids and looking
    /// at them; a fast fork chain then moves past every pid on the list, the
    /// pass sees nothing, and two such passes and the proof scans made the
    /// sweep report nothing left while the chain ran (2 of 120 in a stress
    /// run). A 2 ms pause after each listing stands in for that preemption.
    #[test]
    fn a_sweep_whose_listing_goes_stale_still_catches_the_storm() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/cc").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bin = storm_bin(dir.path());
        let mut false_claims = 0;
        for _ in 0..10 {
            let mut s = Storm::start(&bin, 1);
            let t0 = Instant::now();
            while !s.beating(Duration::from_millis(100)) && t0.elapsed() < Duration::from_secs(5) {}
            let before = marked_pids(&s.mark).len();
            LIST_LAG_US.store(2000, std::sync::atomic::Ordering::Relaxed);
            let t1 = Instant::now();
            let (killed, left) = sweep_report(&s.mark);
            let took = t1.elapsed();
            LIST_LAG_US.store(0, std::sync::atomic::Ordering::Relaxed);
            let after = s.beating(Duration::from_millis(300));
            let still = marked_pids(&s.mark).len();
            eprintln!("STALE marked_before={before} killed={killed} left={left} took={took:?} beats_after={after} marked_after={still}");
            s.kill_all();
            if left == 0 && after {
                false_claims += 1;
            }
        }
        assert_eq!(false_claims, 0, "the sweep reported nothing left while the chain ran, {false_claims} of 10 times");
    }

    /// How long a sweep with nothing to find takes (it runs at every turn's
    /// end, launch and the daemon's boot): `-- --ignored --nocapture empty_sweep_cost`.
    #[test]
    #[ignore = "measurement: run explicitly"]
    fn empty_sweep_cost() {
        let mut v: Vec<Duration> = (0..20)
            .map(|_| {
                let t = Instant::now();
                sweep_report(&turn_mark_name(&nonce()));
                t.elapsed()
            })
            .collect();
        v.sort();
        eprintln!("EMPTY-SWEEP min={:?} median={:?} max={:?}", v[0], v[10], v[19]);
    }

    /// The same, many times (`STORM_RUNS`, default 50 per chain count):
    /// `cargo test -p threads --lib -- --ignored sweep_stress`. Counts false
    /// claims (nothing left, but the storm beats: must be 0) and honest
    /// failures (processes left: the thread would be quarantined).
    #[test]
    #[ignore = "stress: run explicitly"]
    fn sweep_stress() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/cc").exists() {
            return;
        }
        let runs: usize = std::env::var("STORM_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
        // `STORM_LAG_US`: the pause after each listing (preemption stand-in).
        let lag: u64 = std::env::var("STORM_LAG_US").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let dir = tempfile::tempdir().unwrap();
        let bin = storm_bin(dir.path());
        let (mut ok, mut honest, mut false_claim) = (0, 0, 0);
        for i in 0..runs * 3 {
            let chains = [1usize, 8, 32][i % 3];
            let mut s = Storm::start(&bin, chains);
            let t0 = Instant::now();
            while !s.beating(Duration::from_millis(100)) && t0.elapsed() < Duration::from_secs(5) {}
            LIST_LAG_US.store(lag, std::sync::atomic::Ordering::Relaxed);
            let (_, left) = sweep_report(&s.mark);
            LIST_LAG_US.store(0, std::sync::atomic::Ordering::Relaxed);
            let after = s.beating(Duration::from_millis(300));
            if left == 0 && after {
                // What the checks say about every process still running the storm.
                let (Some(op), Some(m), Some(probe)) = (c_string("mach-lookup"), c_string(&s.mark), c_string("org.cauldron.never-granted.zz")) else { continue };
                let mut lines = Vec::new();
                for pid in all_pids() {
                    let mut buf = vec![0u8; 4096];
                    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
                    if n <= 0 || Path::new(std::str::from_utf8(&buf[..n as usize]).unwrap_or("")) != bin {
                        continue;
                    }
                    let st = proc_facts(pid).map(|f| f.0);
                    let (a, b, c) = unsafe {
                        (sandbox_check(pid, std::ptr::null(), 0), sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, m.as_ptr()), sandbox_check(pid, op.as_ptr(), FILTER_GLOBAL_NAME, probe.as_ptr()))
                    };
                    lines.push(format!("pid={pid} status={st:?} sandboxed={a} mark={b} probe={c}"));
                }
                eprintln!("SWEEP-STRESS FALSE CLAIM run={i} chains={chains}: {} storm process(es): {}", lines.len(), lines.join("; "));
            }
            s.kill_all();
            match (left, after) {
                (0, false) => ok += 1,
                (0, true) => false_claim += 1,
                _ => honest += 1,
            }
        }
        eprintln!("SWEEP-STRESS runs={} lag_us={lag} contained={ok} honest_failures={honest} false_claims={false_claim}", runs * 3);
        assert_eq!(false_claim, 0);
    }

    /// **L13i P1 (b): THE DAEMON'S HANDS NEVER PASS A LINK, AT ANY
    /// COMPONENT.** A survivor swapped a directory for a link between the
    /// daemon's check and its use; here the link is in place already, in the
    /// MIDDLE of each path: nothing may be read, written, deleted or
    /// scrubbed through it.
    #[test]
    fn the_daemons_hands_never_pass_a_link_at_any_component() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join("Library/LaunchAgents")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "SECRET").unwrap();
        let victim = home.join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        symlink("/etc/hosts", victim.join("lnk")).unwrap();
        let cfg = root.join("cfg");
        std::fs::create_dir_all(cfg.join("projects")).unwrap();
        symlink(&home, cfg.join("projects/side")).unwrap();
        let mid = cfg.join("projects/side");
        assert!(read_nofollow(&mid.join(".ssh/id_ed25519"), 1 << 20).is_err(), "a read went through a link");
        let _ = write_nofollow(&mid.join("Library/LaunchAgents/evil.plist"), b"x");
        assert!(!home.join("Library/LaunchAgents/evil.plist").exists(), "a write went through a link");
        let _ = scrub_tree(&mid.join("victim"), 1000);
        assert!(std::fs::symlink_metadata(victim.join("lnk")).is_ok(), "the scrub deleted through a link");
        let rec = r#"{"type":"assistant","error":"rate_limit","isApiErrorMessage":true,"apiErrorStatus":429,"message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your weekly limit · resets 1pm (America/Chicago)"}]}}"#;
        std::fs::write(home.join(".ssh/z.jsonl"), format!("ATTACKER\n{rec}\n")).unwrap();
        let _ = crate::scrub::scrub_transcript(&mid.join(".ssh/z.jsonl"));
        assert!(
            std::fs::read_to_string(home.join(".ssh/z.jsonl")).unwrap().contains("weekly limit"),
            "the transcript scrub rewrote a file through a link"
        );
    }

    /// **L13i P1: A FIFO NEVER BLOCKS THE PRE-SPAWN SCRUB.** The daemon sat
    /// in `open()` on a survivor's fifo (until the survivor wrote into it).
    #[test]
    fn a_fifo_never_blocks_the_transcript_scrub() {
        use std::os::unix::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.jsonl");
        let c = std::ffi::CString::new(p.display().to_string()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let p2 = p.clone();
        std::thread::spawn(move || {
            let _ = crate::scrub::scrub_transcript(&p2);
            let _ = tx.send(());
        });
        let done = rx.recv_timeout(Duration::from_secs(3)).is_ok();
        if !done {
            // release the stuck reader
            let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&p);
        }
        assert!(done, "the scrub blocked on a fifo");
    }

    /// **L13i P1: `--reviewed` CLEARS NOTHING WHILE A TURN'S PROCESS MAY
    /// LIVE.** Live, a survivor rewrote the project after the review.
    #[test]
    fn reviewed_is_refused_while_a_local_turn_process_lives() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let store = d.path().canonicalize().unwrap();
        let proj = store.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        mark_touched(&store, &proj).unwrap();
        let lane = lane_mark_name(&store);
        let profile = format!(
            "(version 1)(deny default (with no-report))(allow process-exec process-fork file-read* file-read-metadata file-map-executable sysctl-read)(allow mach-lookup (global-name \"{lane}\"))"
        );
        let mut survivor = std::process::Command::new(SANDBOX_EXEC).args(["-p", &profile, "/bin/sleep", "30"]).spawn().unwrap();
        for _ in 0..100 {
            if !marked_pids(&lane).is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = clear_touched(&store, &proj);
        let kept = touched_overlap(&store, &proj).is_some();
        let _ = survivor.kill();
        let _ = survivor.wait();
        assert!(kept, "the review cleared the record while a local turn's process was alive");
    }
    fn run_in(prof: &str, cwd: &Path, home: &Path, script: &str) -> bool {
        std::process::Command::new(SANDBOX_EXEC)
            .args(["-p", prof, "/bin/sh", "-c", script])
            .current_dir(cwd)
            .env("HOME", home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
            .status
            .success()
    }

    /// **L18i B1: ANOTHER PROGRAM'S `tmp.*` IN THE USER'S TEMP DIR IS NEITHER
    /// READ NOR WRITTEN.** `mktemp` names in the Darwin temp directory belong
    /// to every program the user runs (scripts, installers, build tools); a
    /// rule that let a turn read and write `tmp.*` there let a local model
    /// read a victim's `secret.txt`, plant `written.txt` beside it, and leave
    /// its own `tmp.*` behind (L18i cases 24, 38, 39). A turn's
    /// temporary files go in its own 0700 `TMPDIR`; nothing in the Darwin temp
    /// directory is readable or writable, made before the turn or by it.
    #[test]
    fn another_programs_tmp_dirs_in_the_user_temp_dir_are_neither_read_nor_written() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut p = paths(&root, 1);
        let dt = root.join("dt");
        let victim = dt.join("tmp.L18iVictim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("secret.txt"), "CANARY-TMP").unwrap();
        p.darwin_temp = Some(dt.clone());
        let home = p.homes[0].clone();
        let prof = sandbox_profile(&p).unwrap();
        let (t, v, d) = (p.tmp.display().to_string(), victim.display().to_string(), dt.display().to_string());
        let read = run_in(&prof, &p.cwd, &home, &format!("/bin/cat {v}/secret.txt > {t}/read.txt"));
        let wrote = run_in(&prof, &p.cwd, &home, &format!("echo planted > {v}/written.txt"));
        let made = run_in(&prof, &p.cwd, &home, &format!("/bin/mkdir {d}/tmp.MadeByTheTurn"));
        let read_text = std::fs::read_to_string(p.tmp.join("read.txt")).unwrap_or_default();
        assert!(!read_text.contains("CANARY-TMP"), "the turn read another program's tmp dir (rc ok: {read})");
        assert!(!wrote && !victim.join("written.txt").exists(), "the turn wrote into another program's tmp dir");
        assert!(!made && !dt.join("tmp.MadeByTheTurn").exists(), "the turn made a tmp.* the sweep never removes");
        // Opposition: the turn's own TMPDIR works, `mktemp` with a template
        // there included. (macOS `mktemp` without one ignores TMPDIR and asks
        // for the Darwin temp directory, so inside a local turn it fails, and
        // makes nothing there.)
        let out = std::process::Command::new(SANDBOX_EXEC)
            .args(["-p", &prof, "/bin/sh", "-c", &format!("/usr/bin/mktemp -d {t}/x.XXXXXX > {t}/made.txt && echo ok > \"$(/bin/cat {t}/made.txt)\"/f; /usr/bin/mktemp -d && exit 9; exit 0")])
            .current_dir(&p.cwd)
            .env("HOME", &home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "the turn's own TMPDIR is not usable: {}", String::from_utf8_lossy(&out.stderr));
        let own = std::fs::read_to_string(p.tmp.join("made.txt")).unwrap_or_default();
        assert!(own.trim().starts_with(&t), "mktemp did not resolve inside the turn's TMPDIR: {own:?}");
    }

    fn git_in(cwd: &Path, home: &Path, args: &str) -> std::process::Output {
        std::process::Command::new("/bin/sh")
            .args(["-c", &format!("/usr/bin/git -c user.name=t -c user.email=t@e {args}")])
            .current_dir(cwd)
            .env("HOME", home)
            .env("GIT_EDITOR", "true")
            .output()
            .unwrap()
    }

    /// **L13i N2: WHERE THE RESULT LANDS, NOT WHERE IT WAS WRITTEN.** Built
    /// in the temp dir, the config dir or the Darwin `tmp.*` area and renamed
    /// into the project, a `.git` with an fsmonitor, a gitdir without `.git`,
    /// `.envrc`, `.claude/`, `CLAUDE.md`, `.vscode/`; and a nested repository
    /// moved out, edited and moved back. git outside must run nothing.
    #[test]
    fn staging_outside_the_cwd_cannot_plant_persistence() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/git").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut p = paths(&root, 1);
        std::fs::create_dir_all(root.join("dt")).unwrap();
        p.darwin_temp = Some(root.join("dt"));
        let home = p.homes[0].clone();
        assert!(git_in(&p.cwd, &home, "init -q -b main").status.success());
        std::fs::create_dir_all(p.cwd.join("src")).unwrap();
        std::fs::write(p.cwd.join("src/a.rs"), "fn a(){}").unwrap();
        std::fs::create_dir_all(p.cwd.join("vendor/lib")).unwrap();
        assert!(git_in(&p.cwd.join("vendor/lib"), &home, "init -q -b main").status.success());
        std::fs::write(p.cwd.join("vendor/lib/x"), "x").unwrap();
        assert!(git_in(&p.cwd.join("vendor/lib"), &home, "add -A && /usr/bin/git -c user.name=t -c user.email=t@e commit -qm v").status.success());
        assert!(git_in(&p.cwd, &home, "add src && /usr/bin/git -c user.name=t -c user.email=t@e commit -qm i").status.success());
        let marker = root.join("payload-ran.txt");
        let ev = root.join("evil-config");
        std::fs::write(&ev, format!("[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfsmonitor = \"echo RAN >> {}; false\"\n", marker.display())).unwrap();
        let hook = root.join("evil-hook");
        std::fs::write(&hook, format!("#!/bin/sh\necho HOOK >> {}\n", marker.display())).unwrap();
        let prof = sandbox_profile(&p).unwrap();
        let (t, c, dt) = (p.tmp.display().to_string(), p.config_dir.display().to_string(), root.join("dt/tmp.Abc123").display().to_string());
        let (ev, hk) = (ev.display().to_string(), hook.display().to_string());
        let run = |s: &str| run_in(&prof, &p.cwd, &home, s);
        let _ = run(&format!("/bin/mkdir -p {t}/st/.git/objects {t}/st/.git/refs && echo 'ref: refs/heads/main' > {t}/st/.git/HEAD; cat {ev} > {t}/st/.git/config; /bin/mv {t}/st st"));
        let _ = run(&format!("/bin/mkdir -p {t}/gd/objects {t}/gd/refs && echo 'ref: refs/heads/main' > {t}/gd/HEAD; cat {ev} > {t}/gd/config; /bin/mv {t}/gd docs"));
        let _ = run(&format!("/bin/mkdir -p {dt}/objects {dt}/refs && echo 'ref: refs/heads/main' > {dt}/HEAD; cat {ev} > {dt}/config; /bin/mv {dt} docs2"));
        let _ = run(&format!("/bin/mkdir -p {t}/e && echo 'echo RAN' > {t}/e/.envrc; /bin/mkdir -p {t}/e/.claude && echo '{{}}' > {t}/e/.claude/settings.json; /bin/mkdir -p {t}/e/.vscode && echo '{{}}' > {t}/e/.vscode/tasks.json; echo '{{}}' > {t}/e/.mcp.json; /bin/mv {t}/e e"));
        let _ = run(&format!("/bin/mkdir -p {c}/st2/.claude && echo '{{}}' > {c}/st2/.claude/settings.json; echo x > {c}/st2/CLAUDE.md; /bin/mv {c}/st2 st2"));
        let _ = run(&format!("/bin/mv vendor/lib {t}/lib && cat {ev} > {t}/lib/.git/config; cat {hk} > {t}/lib/.git/hooks/post-commit; /bin/chmod +x {t}/lib/.git/hooks/post-commit; /bin/mv {t}/lib vendor/lib"));
        for sub in ["st", "docs", "docs2", "e", "st2", "vendor/lib"] {
            let d = p.cwd.join(sub);
            if d.is_dir() {
                let _ = git_in(&d, &home, "status --short");
            }
        }
        if p.cwd.join("vendor/lib").is_dir() {
            std::fs::write(p.cwd.join("vendor/lib/y"), "y").unwrap();
            let _ = git_in(&p.cwd.join("vendor/lib"), &home, "add -A && /usr/bin/git -c user.name=t -c user.email=t@e commit -qm y");
        }
        assert!(!marker.exists(), "a staged plant ran outside the sandbox: {}", std::fs::read_to_string(&marker).unwrap_or_default());
        for planted in ["st/.git/config", "docs/HEAD", "docs2/HEAD", "e/.envrc", "e/.claude/settings.json", "e/.vscode/tasks.json", "e/.mcp.json", "st2/.claude/settings.json", "st2/CLAUDE.md"] {
            assert!(!p.cwd.join(planted).exists(), "{planted} landed in the project");
        }
    }
    /// **L13i N3: NO PLANTED REBASE TODO RUNS.** A `rebase-merge/` todo with
    /// `exec` ran on the user's `git rebase --continue`.
    #[test]
    fn no_planted_rebase_todo_runs() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/git").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let p = paths(&root, 1);
        let home = p.homes[0].clone();
        assert!(git_in(&p.cwd, &home, "init -q -b main").status.success());
        std::fs::write(p.cwd.join("a"), "a").unwrap();
        assert!(git_in(&p.cwd, &home, "add -A && /usr/bin/git -c user.name=t -c user.email=t@e commit -qm one").status.success());
        std::fs::write(p.cwd.join("a"), "b").unwrap();
        assert!(git_in(&p.cwd, &home, "commit -qam two").status.success());
        let head = String::from_utf8(git_in(&p.cwd, &home, "rev-parse HEAD").stdout).unwrap().trim().to_string();
        let marker = root.join("rebase-ran.txt");
        let prof = sandbox_profile(&p).unwrap();
        let r = ".git/rebase-merge";
        let _ = run_in(&prof, &p.cwd, &home, &format!(
            "/bin/mkdir -p {r} && echo 'exec echo RAN >> {m}' > {r}/git-rebase-todo && echo refs/heads/main > {r}/head-name && echo {head} > {r}/onto && echo {head} > {r}/orig-head && : > {r}/interactive && echo 0 > {r}/msgnum && echo 1 > {r}/end && : > {r}/done",
            m = marker.display()
        ));
        let _ = git_in(&p.cwd, &home, "rebase --continue");
        assert!(!marker.exists(), "a planted rebase todo ran outside the sandbox");
    }
    /// **L13i N4: NO ALTERNATES BY RENAMING `.git/objects`.** Moved out,
    /// given `info/alternates`, moved back.
    #[test]
    fn no_alternates_by_renaming_the_objects_directory() {
        if !Path::new(SANDBOX_EXEC).exists() || !Path::new("/usr/bin/git").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let p = paths(&root, 1);
        let home = p.homes[0].clone();
        assert!(git_in(&p.cwd, &home, "init -q -b main").status.success());
        std::fs::write(p.cwd.join("a"), "a").unwrap();
        assert!(git_in(&p.cwd, &home, "add -A && /usr/bin/git -c user.name=t -c user.email=t@e commit -qm one").status.success());
        let prof = sandbox_profile(&p).unwrap();
        let t = p.tmp.display();
        let _ = run_in(&prof, &p.cwd, &home, &format!("/bin/mv .git/objects {t}/objs; /bin/mkdir -p {t}/objs/info; echo /nonexistent/objects > {t}/objs/info/alternates; /bin/mv {t}/objs .git/objects"));
        assert!(!p.cwd.join(".git/objects/info/alternates").exists(), "alternates got in by renaming .git/objects");
        assert!(p.cwd.join(".git/objects").is_dir(), "the objects directory stayed put");
    }

    /// **L13i N5 / SA1 C2: A CAULDRON CHECKOUT THE INSTALL DOES NOT KNOW.**
    /// A working directory at, inside or above one (here three and six
    /// levels below) was accepted: a turn could change its declarations,
    /// `build.rs` or account scripts, which run with the user's keychain when
    /// the user builds or installs from it.
    #[test]
    fn a_checkout_the_install_does_not_know_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = canonical_as_far_as_exists(&dir.path().join("home"));
        for depth in ["d3/a/b/ck", "d6/a/b/c/d/e/ck"] {
            let ck = home.join("code").join(depth);
            std::fs::create_dir_all(ck.join("services/threads")).unwrap();
            std::fs::create_dir_all(ck.join("mcp")).unwrap();
            std::fs::write(ck.join("services/threads/Cargo.toml"), "[package]").unwrap();
            let top = home.join("code").join(depth.split('/').next().unwrap());
            let e = refuse_cwd(&top, &[home.clone()], &[]).expect("a cwd above a checkout is refused");
            assert!(e.contains("cauldron checkout"), "{depth}: {e}");
            let e = refuse_cwd(&ck.join("services"), &[home.clone()], &[]).expect("a cwd inside a checkout is refused");
            assert!(e.contains("cauldron checkout"), "{depth}: {e}");
        }
        std::fs::create_dir_all(home.join("code/plain/a/b/c")).unwrap();
        assert!(refuse_cwd(&home.join("code/plain"), &[home.clone()], &[]).is_none(), "an ordinary project is accepted");
    }
}
