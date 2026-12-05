//! **A SCRATCH INSTALL FOR THE LOGIN THIS FACE RUNS** (#30).
//!
//! The REAL `services/threads/scripts/add-account`, copied into a scratch
//! directory this user owns (the face runs only a trusted `add-account`),
//! driven against stand-ins in `tests/fixtures/login/`: a fake `claude` (a
//! URL, a code read from stdin, a "credential" written to a scratch
//! keychain directory; failure modes by `FAKE_CLAUDE_MODE`), a file-backed
//! fake `security`, and a fake `threads` for the registry step. Nothing here
//! reaches the network, a browser or a keychain: the PATH the script is given
//! starts with the fakes, and every call they answer is logged.
//!
//! [`LoginFix::prepare`] is what a threads daemon's `accounts/login/prepare`
//! answers, plus the variables that point the script at the fakes.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn fakes() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/login")
}

/// **WHERE A FIXTURE MAY PUT A SCRIPT THE FACE WILL RUN.** The face runs
/// only a login script that passes `env::trust` (no directory on its path
/// writable by group or others, `/private/tmp` included despite its sticky
/// bit), so a copy under a `TMPDIR` in such a directory is refused before it
/// starts, and the test then times out waiting for the script. The system's
/// temporary directory when it passes; otherwise Cargo's own temporary
/// directory for this target.
pub fn trusted_scratch() -> PathBuf {
    fn passes(dir: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let uid = env::trust::current_uid();
        let Ok(canonical) = std::fs::canonicalize(dir) else { return false };
        [dir.to_path_buf(), canonical].iter().all(|p| {
            p.ancestors().all(|a| match std::fs::metadata(a) {
                Ok(m) => (m.uid() == 0 || Some(m.uid()) == uid) && m.mode() & 0o022 == 0,
                Err(_) => false,
            })
        })
    }
    let tmp = std::env::temp_dir();
    if passes(&tmp) {
        return tmp;
    }
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&target).unwrap();
    assert!(
        passes(&target),
        "neither TMPDIR ({}) nor Cargo's target temporary directory ({}) passes the face's trust check for the login script",
        tmp.display(),
        target.display()
    );
    target
}

pub struct LoginFix {
    pub root: PathBuf,
    pub script: PathBuf,
    pub store: PathBuf,
    pub kc: PathBuf,
    pub log: PathBuf,
    pub home: PathBuf,
}

impl LoginFix {
    pub fn new(tag: &str) -> LoginFix {
        static N: AtomicUsize = AtomicUsize::new(0);
        let root = trusted_scratch().join(format!(
            "login-fix-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        for d in ["bin", "store", "kc", "home"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let script = root.join("bin/add-account");
        crate::login_fixture::copy_guarded_add_account(&script);
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        LoginFix { script, store: root.join("store"), kc: root.join("kc"), log: root.join("log"), home: root.join("home"), root }
    }

    /// The variables that point the script at the fakes.
    pub fn fake_env(&self) -> Vec<(String, String)> {
        vec![
            ("PATH".into(), format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", fakes().display())),
            ("HOME".into(), self.home.display().to_string()),
            ("FAKE_KEYCHAIN_DIR".into(), self.kc.display().to_string()),
            ("FAKE_LOG".into(), self.log.display().to_string()),
        ]
    }

    /// The fakes' variables plus `extra`, for the FACE to add to its login
    /// child (`App::login_env`): the daemon-named ones are not applied.
    pub fn env_with(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut v = self.fake_env();
        v.extend(extra.iter().map(|(k, x)| (k.to_string(), x.to_string())));
        v
    }

    /// `accounts/login/prepare`'s answer for `account`, as the daemon names
    /// it, with `extra` variables (a fake's mode) on top.
    pub fn prepare(&self, session: &str, account: &str, extra: &[(&str, &str)]) -> Value {
        let store = self.store.display().to_string();
        let mut env = serde_json::Map::new();
        env.insert("THREADS_HOME".into(), json!(store));
        env.insert("CLAUDE_ACCOUNTS_HOME".into(), json!(store));
        env.insert("CAULDRON_THREADS_BIN".into(), json!(fakes().join("threads").display().to_string()));
        for (k, v) in self.fake_env() {
            env.insert(k, json!(v));
        }
        for (k, v) in extra {
            env.insert(k.to_string(), json!(v));
        }
        json!({
            "session_id": session,
            "account": account,
            "email": account,
            "command": {
                "program": self.script.display().to_string(),
                "args": ["--login", account, "--no-browser", "--email", account],
                "env": env,
                "cwd": store,
            },
            "next": "accounts/login/{session_id}/settle",
            "expires_in_secs": 900,
        })
    }

    /// Every call the fakes answered.
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// The "credential" the fake `claude` wrote for `account`'s slot.
    pub fn item(&self, account: &str) -> Option<String> {
        let slot = self.store.join("accounts").join(account);
        let sha = {
            use std::process::Command;
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg("printf %s \"$1\" | shasum -a 256 | cut -c1-8")
                .arg("sh")
                .arg(slot.display().to_string())
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        std::fs::read_to_string(self.kc.join(format!("Claude Code-credentials-{sha}"))).ok()
    }
}

/// Whether process `pid` is alive.
pub fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Whether any process's command line contains `needle`.
pub fn any_process_with(needle: &str) -> bool {
    std::process::Command::new("/usr/bin/pgrep").args(["-f", needle]).stdout(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

pub fn is_trusted_scratch(p: &Path) -> bool {
    env::trust::trusted_executable(p, false).is_ok()
}

/// **THE TEST COPY OF `add-account`, GUARDED**: the real script, with one
/// line after its shebang that refuses to run unless the fakes are first on
/// PATH and their keychain directory is named. A test that forgets to give
/// the face its stand-ins fails here, and can never reach the real `claude`
/// or the real `security`.
pub fn copy_guarded_add_account(to: &Path) {
    let real = std::fs::read_to_string(repo().join("services/threads/scripts/add-account")).unwrap();
    let (shebang, rest) = real.split_once('\n').unwrap();
    let guard = format!(
        "case \"${{PATH%%:*}}\" in {fakes}) ;; *) echo \"test copy of add-account: the fakes are not first on PATH; refusing\" >&2; exit 97 ;; esac\n\
         [ -d \"${{FAKE_KEYCHAIN_DIR:-}}\" ] || {{ echo \"test copy of add-account: FAKE_KEYCHAIN_DIR is not set; refusing\" >&2; exit 97; }}\n",
        fakes = fakes().display()
    );
    std::fs::write(to, format!("{shebang}\n{guard}{rest}")).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)).unwrap();
}
