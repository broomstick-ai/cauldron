//! **THE ACCOUNT LOGIN: THE INTERFACE RUNS IT, THE DAEMON GUARDS IT** (#30).
//!
//! `claude auth login --claudeai` prints a URL and then waits for a
//! `code#state` pasted onto its STDIN: a conversation with a person in the
//! middle. Until 0.1.22 the daemon ran it — `add-account --login` on pipes,
//! with no terminal, from a headless process — and the interface relayed the
//! URL and the code. A real login stalled there with no URL, and issue #30
//! asks for the login to be shown in the interface, not run as an
//! interactive command line in a headless daemon.
//!
//! So the work is split where it belongs:
//!
//! * **The interface runs the login** — `add-account --login <account>
//!   --no-browser` and, through it, `claude auth login` — in the person's own
//!   session (their PATH, their keychain session, where a macOS dialog is
//!   seen), shows the URL in its modal and writes the pasted code to the
//!   child. The pipe-driving rules measured against the real `claude`
//!   (v2.1.220: plain UTF-8 on a pipe, the code written only AFTER the paste
//!   prompt, EOF on stdin ignored so the parent owns every timeout) moved
//!   with it, into the terminal interface's `cauldron::login_child`.
//! * **The daemon keeps what only it can do**: before the child starts,
//!   [`LoginSessions::prepare`] snapshots the slot and names the command;
//!   after it exits, [`LoginSessions::settle`] asks the server who the slot
//!   now authenticates as, refuses and reverts a crossed or unreadable login,
//!   reloads the pool and re-checks the account's flags.
//!   [`LoginSessions::cancel`] and a per-login expiry settle a login nobody
//!   finished the same careful way.
//!
//! `accounts/login/begin` and `…/complete` (the daemon-run login) are refused
//! with words saying which interface to use instead (`crate::server`).
//!
//! # It DRIVES `add-account`; it does not reimplement it
//!
//! `add-account` holds the credential guards that make this safe — it refuses
//! when `CLAUDE_CODE_OAUTH_TOKEN` is set (upstream #37512: `claude` then deletes
//! the machine-default keychain item on exit, destroying the live login), it
//! refuses when `CLAUDE_CONFIG_DIR` is already set because it needs the machine
//! login as its baseline, it verifies the new credential is a genuinely
//! DISTINCT account rather than a second copy of one already held, and it
//! carries conformance vectors for all of it. None of that is restated here.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;

use crate::error::{Error, Result};

/// How long the pre-login snapshot of the slot (a keychain read and, when a
/// credential is there, a keychain copy) may take before the login is
/// refused (#30). Each `security` call answers in milliseconds; a wait this
/// long is a dialog or a locked keychain, not a slow machine.
pub const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a prepared login may stay unsettled before the daemon settles it
/// as abandoned. A person is reading a browser page in this window, so it is
/// generous; the interface ends its own child well before it.
pub const SESSION_TTL: Duration = Duration::from_secs(15 * 60);


// ── THE CROSSED-LOGIN GUARD, DAEMON SIDE (R12.5b) ───────────────────────────
//
// The interface runs `add-account` DIRECTLY, never through `claude-accounts
// login`, so the script guard (R12.5) does not run on it: a consent page
// answered as b@ for a slot meant for a@ lands b@'s grant in a@'s slot and
// `add-account` exits 0. This is the same guard, in the daemon, around the
// interface's run (#30: before 0.1.22 it was around the daemon's own child):
//
// 1. BEFORE the child starts (`prepare`), a snapshot of the slot `add-account` signs in
//    (`<home>/accounts/<label>`, the home handed to it as
//    `CLAUDE_ACCOUNTS_HOME`): its `.claude.json`, `manifest.toml` and
//    `login-hint` (or that each was absent), the keychain item's secret HASH,
//    and a keychain→keychain copy of a previous credential under a dormant
//    `Claude Code-prelogin.*` name, so a refusal can put it back byte for byte.
// 2. AFTER the child exits (`settle`), a login LANDED iff the slot's item changed. A
//    landed login is asked of the SERVER (R12.1 `IdentityGuard`, the same guard
//    `recheck_flags` asks): another email ⇒ REFUSED and REVERTED, `wanted X,
//    got Y`; unreadable ⇒ refused and reverted too, never a pass. `add-account`
//    exiting 0 with nothing landed in the checked slot ⇒ refused (R12.5
//    inspect B2: the login landed somewhere nobody checked).
// 3. The revert is the script's: the crossed credential is RETIRED (copied to a
//    dormant `Claude Code-retired.*` name, then deleted — the other account's
//    grant is parked, not destroyed), the previous one is copied back and
//    verified by hash, the slot's files are restored or removed.
//
// A secret never leaves a [`SlotKeychain`] implementation: the guard sees an
// 8-hex hash, and the copy goes keychain→keychain on `security -i`'s stdin.

/// The keychain operations the guard needs, and nothing that hands a secret
/// back. Production is [`SecurityKeychain`]; a test supplies its own.
pub trait SlotKeychain: Send + Sync {
    /// First 8 hex of sha256 of the item's secret, newlines removed (the
    /// script's `kc_secret_sha8`). `None` = no such item.
    fn secret_sha8(&self, service: &str) -> Option<String>;
    /// Create or update `to` with `from`'s secret. `true` only when `to` then
    /// hashes as `from` did.
    fn copy(&self, from: &str, to: &str) -> bool;
    /// Delete the item. `true` when it is gone.
    fn delete(&self, service: &str) -> bool;
}

/// The production [`SlotKeychain`]: `/usr/bin/security`. The secret is read
/// into this process's memory, hashed or hex-encoded onto `security -i`'s
/// STDIN, and dropped — never an argv, a log line or a file. Every call trips
/// the CON-28 test tripwire first.
pub struct SecurityKeychain;

impl SecurityKeychain {
    fn tripwire(service: &str) {
        if crate::accounts::real_keychain_tripwire_armed() {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "CON-28 tripwire: the daemon login guard reached the REAL keychain in a test \
                 process (service {service:?}). Install a fake with \
                 `LoginSessions::set_keychain_for_test`. Aborting before any keychain call."
            );
            std::process::abort();
        }
    }

    fn read_secret(service: &str) -> Option<Vec<u8>> {
        Self::tripwire(service);
        let out = crate::accounts::security_command()
            .args(["find-generic-password", "-a", &crate::accounts::keychain_account(), "-w", "-s", service])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let mut bytes = out.stdout;
        bytes.retain(|b| *b != b'\n');
        Some(bytes)
    }
}

fn sha8_bytes(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(b);
    hash.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

impl SlotKeychain for SecurityKeychain {
    fn secret_sha8(&self, service: &str) -> Option<String> {
        Self::read_secret(service).map(|s| sha8_bytes(&s))
    }

    fn copy(&self, from: &str, to: &str) -> bool {
        use std::io::Write;
        let Some(secret) = Self::read_secret(from) else {
            return false;
        };
        let want = sha8_bytes(&secret);
        Self::tripwire(to);
        let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        drop(secret);
        let Ok(mut child) = crate::accounts::security_command()
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let line = format!(
                "add-generic-password -U -a \"{}\" -s \"{}\" -X {hex}\n",
                crate::accounts::keychain_account(),
                to
            );
            let _ = stdin.write_all(line.as_bytes());
        }
        let _ = child.wait();
        self.secret_sha8(to).as_deref() == Some(want.as_str())
    }

    fn delete(&self, service: &str) -> bool {
        Self::tripwire(service);
        let _ = crate::accounts::security_command()
            .args(["delete-generic-password", "-a", &crate::accounts::keychain_account(), "-s", service])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        self.secret_sha8(service).is_none()
    }
}

/// The dormant names, the script's own (`claude-accounts`
/// `PRELOGIN_SERVICE_PREFIX` / `RETIRED_SERVICE_PREFIX`), so one inventory
/// reads both tools' parked items.
pub const PRELOGIN_SERVICE_PREFIX: &str = "Claude Code-prelogin";
pub const RETIRED_SERVICE_PREFIX: &str = "Claude Code-retired";

/// The slot files a login may write, restored or removed by a revert.
const SLOT_FILES: [&str; 3] = [".claude.json", "manifest.toml", "login-hint"];

/// The pre-login snapshot of one slot (step 1 above). It is also written,
/// mode 0600, to `<home>/accounts/.login-holds/<session>.json` so a
/// restarted daemon still judges (and cleans up after) a login it prepared
///. `.claude.json` carries no token; the credential itself never leaves
/// the keychain (the parked copy is a keychain item).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Snapshot {
    home: std::path::PathBuf,
    slot: std::path::PathBuf,
    service: String,
    /// Who this login is FOR, normalised: `--email`, else the slot's
    /// `login-hint`, else the address its `.claude.json` named before. `None`
    /// = any identity the server can READ passes; an unreadable one never does.
    want: Option<String>,
    secret_sha8: Option<String>,
    parked: Option<String>,
    files: Vec<(String, Option<Vec<u8>>)>,
    /// Whether the slot's directory existed before: a put-back of a NEW
    /// account removes the directory the login made.
    #[serde(default = "yes")]
    slot_existed: bool,
}

fn yes() -> bool {
    true
}

/// What the guard decided about a finished (or abandoned) login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardVerdict {
    /// The login landed and the server says it is the wanted account.
    Verified { email: String },
    /// Nothing landed in the slot and `add-account` did not claim success:
    /// its own exit status is the verdict.
    NothingLanded,
    /// Refused (and, where something landed, reverted). `code` mirrors the
    /// script: 3 = another account, 4 = unreadable, 5 = landed elsewhere;
    /// 6 = cancelled or abandoned, what landed was put back; 7 = it landed
    /// after the login's hold had ended.
    Refused { code: i32, reason: String },
}

/// A verdict, and — when the slot was left holding something the guard could
/// not put right — why the account must not be used. The caller marks
/// the account so: it is never placeable on a grant nobody verified.
struct Judged {
    verdict: GuardVerdict,
    unusable: Option<String>,
    /// Words for the outcome when the verdict alone would mislead.
    note: Option<String>,
}

impl Judged {
    fn with_note(mut self, note: String) -> Judged {
        self.note = Some(note);
        self
    }
}

/// How the guard is asked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// The interface reports its script ended with this status being 0.
    Settle { exit_ok: bool },
    /// Cancelled, or replaced by the same interface starting over: the
    /// interface said so of its OWN live login, so whatever landed is put
    /// back, verified or not.
    Abandon,
    /// Its time ran out (or it came back from disk after a restart or a
    /// restore) with nobody's word on it. A credential that reads as the
    /// account the login was for is KEPT — a stale or replayed hold never
    /// undoes a login verified after it; another account's is put back; one
    /// that cannot be read is left as it is and the account marked.
    Expire,
}

fn want_for(slot: &std::path::Path, email: Option<&str>) -> Result<Option<String>> {
    if let Some(e) = email {
        return crate::accounts::AccountId::parse(e)
            .map(|id| Some(id.as_str().to_string()))
            .map_err(|why| Error::Config(format!("--email: {why}")));
    }
    let slot_s = slot.to_string_lossy();
    if let Some(h) = crate::accounts::recorded_login_address(Some(&slot_s)) {
        if let Ok(id) = crate::accounts::AccountId::parse(&h) {
            return Ok(Some(id.as_str().to_string()));
        }
    }
    // The address the slot held before, as the WANTED identity only: a
    // re-login must not switch accounts silently. Never the answer.
    let prior = std::fs::read_to_string(slot.join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["oauthAccount"]["emailAddress"].as_str().map(str::to_string))
        .and_then(|e| crate::accounts::AccountId::parse(&e).ok());
    Ok(prior.map(|id| id.as_str().to_string()))
}

fn take_snapshot(
    kc: &dyn SlotKeychain,
    home: &std::path::Path,
    account: &str,
    email: Option<&str>,
    parked_name: &str,
) -> Result<Snapshot> {
    let slot = home.join("accounts").join(account);
    let service = crate::accounts::keychain_service_for(Some(&slot.to_string_lossy()));
    let want = want_for(&slot, email)?;
    let slot_existed = slot.is_dir();
    let mut files = Vec::new();
    for f in SLOT_FILES {
        let p = slot.join(f);
        files.push((f.to_string(), if p.is_file() { Some(std::fs::read(&p)?) } else { None }));
    }
    let secret_sha8 = kc.secret_sha8(&service);
    let parked = match &secret_sha8 {
        None => None,
        Some(_) => {
            let name = parked_name.to_string();
            if !kc.copy(&service, &name) {
                return Err(Error::Config(format!(
                    "could not snapshot {account}'s credential before signing in, so a \
                     wrong-account login could not be undone. NOTHING was started; the slot \
                     is exactly as it was."
                )));
            }
            Some(name)
        }
    };
    Ok(Snapshot { home: home.to_path_buf(), slot, service, want, secret_sha8, parked, files, slot_existed })
}

impl Snapshot {
    /// Drop a snapshot whose login passed or never landed: the parked copy is
    /// this guard's own scratch.
    fn discard(self, kc: &dyn SlotKeychain) {
        if let Some(p) = &self.parked {
            kc.delete(p);
        }
    }

    /// Put the slot's FILES back (or, for a slot this login created, remove
    /// the directory it made). Problems are added to `problems`.
    fn restore_files(&self, problems: &mut Vec<String>) {
        if !self.slot_existed {
            if self.slot.exists() {
                if let Err(e) = std::fs::remove_dir_all(&self.slot) {
                    problems.push(format!("{}: {e}", self.slot.display()));
                }
            }
            return;
        }
        for (name, content) in &self.files {
            let p = self.slot.join(name);
            let r = match content {
                Some(bytes) => std::fs::write(&p, bytes),
                None if p.exists() => std::fs::remove_file(&p),
                None => Ok(()),
            };
            if let Err(e) = r {
                problems.push(format!("{}: {e}", p.display()));
            }
        }
    }

    /// REVERT (step 3). `Err` lists every part that could not be undone; the
    /// parked copy is then kept, and named.
    fn revert(self, kc: &dyn SlotKeychain, reason: &str) -> std::result::Result<(), Vec<String>> {
        let mut problems = Vec::new();
        if let Some(crossed) = kc.secret_sha8(&self.service) {
            if Some(&crossed) != self.secret_sha8.as_ref() {
                if !retire(kc, &self.home, &self.service, &crossed, reason) {
                    problems.push(format!(
                        "the credential {:?} could NOT be retired; it is still in the slot",
                        self.service
                    ));
                }
            }
        }
        if let Some(parked) = &self.parked {
            if kc.copy(parked, &self.service) && kc.secret_sha8(&self.service) == self.secret_sha8 {
                kc.delete(parked);
            } else {
                problems.push(format!(
                    "the previous credential could not be put back; it is parked at {parked:?}"
                ));
            }
        }
        self.restore_files(&mut problems);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// THE VERDICT (step 2), then the revert when it refuses (or, for an
    /// abandoned login, whenever anything landed).
    fn judge(self, kc: &dyn SlotKeychain, account: &str, ask: Ask, protect: &[(String, String)]) -> Judged {
        let now = kc.secret_sha8(&self.service);
        // KILLED MID-REVERT (round 5): the slot's credential is GONE while
        // the snapshot had one (a revert retired what landed and stopped
        // before putting the previous one back). In every mode, the
        // previous credential is put back from the parked copy — restoring
        // into an empty slot destroys nothing — or the account is marked.
        if now.is_none() && self.secret_sha8.is_some() {
            let restored = self.parked.as_ref().is_some_and(|p| kc.copy(p, &self.service) && kc.secret_sha8(&self.service) == self.secret_sha8);
            if restored {
                let mut problems = Vec::new();
                self.restore_files(&mut problems);
                self.discard(kc);
                return Judged {
                    verdict: GuardVerdict::NothingLanded,
                    unusable: None,
                    note: Some(format!("{account}'s slot had lost its credential (a revert stopped half-way); the previous one was put back")),
                };
            }
            let parked = self.parked.clone().unwrap_or_else(|| "<none>".into());
            return Judged {
                verdict: GuardVerdict::Refused {
                    code: 4,
                    reason: format!("{account}'s slot has no credential and the previous one could not be put back (parked at {parked:?}); {account} is marked not to be used until it is signed in again."),
                },
                unusable: Some("the slot lost its credential and the previous one could not be put back".into()),
                note: None,
            };
        }
        let landed = now.is_some() && now != self.secret_sha8;
        // BOUND TO ITS OWN LOGIN (round 5): what is in the slot is ANOTHER
        // login's verified credential (verified after this one started).
        // This login's cancel or timeout does not own it, and never undoes it.
        if landed && ask == Ask::Abandon {
            if let Some((_, other)) = protect.iter().find(|(sha, _)| Some(sha) == now.as_ref()) {
                self.discard(kc);
                return Judged {
                    verdict: GuardVerdict::NothingLanded,
                    unusable: None,
                    note: None,
                }
                .with_note(format!(
                    "what is in {account}'s slot is another login's verified credential (login {other}), \
                     not this one's; it was left as it is"
                ));
            }
            // The bytes differ, but another login of this slot was verified
            // later than this one started: a token refresh rewrites the item
            // for the same account (round 6). If the slot still signs in as
            // the account, it is that login's credential: left as it is.
            if let Some((_, other)) = protect.first() {
                let dir = self.slot.to_string_lossy().to_string();
                let read = crate::accounts::trusted_identity_guard().authenticated_as(Some(&dir));
                if let Ok(got) = read {
                    if self.want.as_deref().is_none_or(|w| w == got.as_str()) {
                        self.discard(kc);
                        return Judged { verdict: GuardVerdict::NothingLanded, unusable: None, note: None }.with_note(format!(
                            "{account}'s slot still signs in as {} — another login of it (login {other}) was verified \
                             after this one started, and this is its credential, refreshed; it was left as it is",
                            got.as_str()
                        ));
                    }
                }
            }
        }
        if !landed {
            let slot = self.slot.display().to_string();
            if ask == Ask::Abandon {
                // Nothing landed; a slot directory this login made is removed.
                let mut problems = Vec::new();
                self.restore_files(&mut problems);
            }
            self.discard(kc);
            if ask == (Ask::Settle { exit_ok: true }) {
                return Judged {
                    verdict: GuardVerdict::Refused {
                        code: 5,
                        reason: format!(
                            "add-account reported a login for {account}, but no new credential is \
                             in the slot that was checked ({slot}). The login landed where it was \
                             not checked; it is NOT verified. Nothing here changed."
                        ),
                    },
                    unusable: None,
                    note: None,
                };
            }
            return Judged { verdict: GuardVerdict::NothingLanded, unusable: None, note: None };
        }
        let wanted = self.want.clone().unwrap_or_else(|| "<any readable identity>".into());
        // UNREADABLE NEVER DESTROYS (round 4, property 1): when the server
        // cannot say who the slot is, the credential is left exactly as it
        // is, whatever asked — it may be a login verified by another path —
        // and the account is MARKED (property 2), with the parked copy named.
        let unreadable = |what: String, slot_kept: &Snapshot| -> Judged {
            let parked = slot_kept.parked.clone().map(|p| format!(" The previous credential is parked at {p:?}.")).unwrap_or_default();
            let reason = format!(
                "{account}'s login could not be checked: what is in its slot now could not be read ({what}). \
                 It was left as it is.{parked} {account} is marked not to be used until it is signed in again."
            );
            Judged {
                verdict: GuardVerdict::Refused { code: 4, reason },
                unusable: Some(format!("a login left a credential that could not be checked ({what})")),
                note: None,
            }
        };
        let (code, what) = if ask == Ask::Abandon {
            (6, "the login was cancelled (or its interface went away) before it finished".to_string())
        } else {
            let guard = crate::accounts::trusted_identity_guard();
            let dir = self.slot.to_string_lossy().to_string();
            let before = guard.binding_of(Some(&dir));
            let read = guard.authenticated_as(Some(&dir));
            let after = guard.binding_of(Some(&dir));
            match read {
                Err(e) => return unreadable(format!("wanted {wanted}, got <unreadable: {e}>"), &self),
                Ok(got) if self.want.as_deref().is_some_and(|w| w != got.as_str()) => {
                    (3, format!("wanted {wanted}, got {}", got.as_str()))
                }
                Ok(_) if after != before => {
                    return unreadable(format!("wanted {wanted}, got <unreadable: the credential changed during the read>"), &self)
                }
                Ok(got) => {
                    self.discard(kc);
                    return Judged { verdict: GuardVerdict::Verified { email: got.as_str().to_string() }, unusable: None, note: None };
                }
            }
        };
        let mut reason = if code == 6 {
            format!("{account} is NOT signed in by this run: {what}.")
        } else {
            format!("REFUSED — the login for {account} did not authenticate as the account it was for: {what}.")
        };
        let mut unusable = None;
        match self.revert(kc, &what) {
            Ok(()) => reason.push_str(if code == 6 {
                " What it had landed was put back: the slot's files and keychain item are as they were \
                 before this login (a new account's slot is removed), and any grant it got is parked \
                 (dormant), not used."
            } else {
                " Reverted: the slot's files and keychain item are back to what they were before \
                 this login, and the other account's grant is parked (dormant), not used."
            }),
            Err(problems) => {
                reason.push_str(" The revert was INCOMPLETE: ");
                reason.push_str(&problems.join("; "));
                reason.push_str(". The account is marked not to be used until it is signed in again.");
                unusable = Some(format!("a login was refused and could not be fully reverted ({what})"));
            }
        }
        if code != 6 {
            reason.push_str(&format!(" {account} is NOT signed in by this run; sign in again and pick {wanted}."));
        }
        Judged { verdict: GuardVerdict::Refused { code, reason }, unusable, note: None }
    }
}

/// Retire the credential in `service`: copied to a dormant name, then
/// deleted, with a paper trail (hashes only). `true` when it is gone from
/// `service`.
fn retire(kc: &dyn SlotKeychain, home: &std::path::Path, service: &str, sha8: &str, reason: &str) -> bool {
    let dormant = format!(
        "{RETIRED_SERVICE_PREFIX}.{}.{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        crate::accounts::sha8(service)
    );
    if !(kc.copy(service, &dormant) && kc.delete(service)) {
        return false;
    }
    let ledger = home.join("accounts").join("retired-keychain-items.log");
    let line = format!(
        "{}\tretired={service}\tsecret_sha8={sha8}\tdormant={dormant}\treason=refused login: {reason}\n",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
    );
    use std::io::Write;
    let _ = std::fs::OpenOptions::new().create(true).append(true).open(&ledger).and_then(|mut f| f.write_all(line.as_bytes()));
    true
}

/// How long after its hold has ended a login is still judged in full,
/// against its snapshot, when the interface settles it late. Past this
/// the snapshot is settled as abandoned and only a tombstone is left.
pub const LATE_GRACE: Duration = Duration::from_secs(15 * 60);

/// The highest order number a home's counter adopts from disk. It grows by
/// at most two per login; 2^40 is beyond any real home's life.
const SEQ_CEILING: u64 = 1 << 40;

/// How long a tombstone (a login that ended) is kept, so a settle or cancel
/// that comes after still checks the slot rather than nothing.
pub const TOMBSTONE_KEEP: Duration = Duration::from_secs(7 * 24 * 3600);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// **ONE LOGIN IN FLIGHT, HELD FOR THE INTERFACE THAT RUNS IT** (#30).
///
/// No child: the interface runs `add-account` in the person's own session
/// and reports back. The daemon holds the pre-login snapshot, so it can judge
/// (and put right) whatever lands while the interface's child runs. A hold is
/// LIVE for its TTL — no other interface may start a login for the account —
/// then LATE for [`LATE_GRACE`] (a late settle is still judged in full; a new
/// login first settles it as abandoned), then it is settled as abandoned.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Hold {
    session_id: String,
    account: String,
    /// When it was prepared, by the wall clock (what is written to disk).
    started_ms: i64,
    snapshot: Snapshot,
    /// When THIS daemon prepared it or read it back, by the monotonic
    /// clock: a wall clock set back cannot stretch a hold past its end.
    #[serde(skip, default = "std::time::Instant::now")]
    mono: std::time::Instant,
    /// Its place in this home's order of login events ([`LoginSessions::next_seq`]).
    #[serde(default)]
    seq: u64,
}

/// A login that ended: enough to check the slot if anything is said about it
/// afterwards. `sha8_after` is what the slot held when it ended.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Tomb {
    session_id: String,
    account: String,
    home: std::path::PathBuf,
    slot: std::path::PathBuf,
    service: String,
    want: Option<String>,
    sha8_after: Option<String>,
    ended_ms: i64,
    how: String,
    /// The credential this login left VERIFIED in the slot (its hash), if
    /// it was verified: no other login's cancel may undo it (round 5).
    #[serde(default)]
    verified_sha8: Option<String>,
    /// When it was verified (wall-clock ms), for a reader.
    #[serde(default)]
    verified_ms: Option<i64>,
    /// When it was verified, in this home's ORDER of login events (not a
    /// clock): a cancel of a login whose `seq` is lower does not own the
    /// credential, whatever the wall clock did.
    #[serde(default)]
    verified_seq: Option<u64>,
}

fn holds_dir(home: &std::path::Path) -> std::path::PathBuf {
    home.join("accounts").join(".login-holds")
}

fn write_private(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = path.with_extension("tmp");
    let ok = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes))
        .is_ok();
    if ok {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The logins in flight, keyed by session id.
#[derive(Clone)]
pub struct LoginSessions {
    inner: Arc<Mutex<HashMap<String, Hold>>>,
    ended: Arc<Mutex<HashMap<String, Tomb>>>,
    /// The keychain the crossed-login guard snapshots and reverts through.
    keychain: Arc<std::sync::RwLock<Arc<dyn SlotKeychain>>>,
    /// How long a hold is live ([`SESSION_TTL`]; a test shortens it).
    ttl: Arc<std::sync::RwLock<Duration>>,
    grace: Arc<std::sync::RwLock<Duration>>,
    /// The threads home whose records a restarted daemon reads back.
    home: Arc<std::sync::RwLock<Option<std::path::PathBuf>>>,
    recovered: Arc<Mutex<bool>>,
    /// THE ONE DAEMON THAT OWNS THIS HOME'S LOGINS: an exclusive `flock` on
    /// `<home>/accounts/.login-holds/.lock`, held for the life of the
    /// process (the kernel releases it when the process dies). A second
    /// daemon on the same home does not get it, so it never reads back,
    /// settles or ends a hold it does not own, and refuses new logins.
    owned: Arc<std::sync::Mutex<Option<std::fs::File>>>,
    /// Set when a held lock turned out not to be the file at `.lock` any
    /// more: the holds in memory are given up if this daemon cannot own the
    /// home again ([`Self::ensure_owner`]).
    lost: Arc<std::sync::atomic::AtomicBool>,
    /// **EVERY OUTCOME IS APPLIED** (round 4): how an account is marked not
    /// to be used, called for every judgment that leaves the slot holding
    /// something nobody verified — whatever ended the login (a settle, a
    /// cancel, a replaced login, its own timer, a sweep). Set by the manager
    /// (its store); `None` in a library use, where the caller applies it.
    marker: Arc<std::sync::RwLock<Option<Marker>>>,
    /// **ONE GATE PER ACCOUNT** (round 5): an async mutex held across a
    /// prepare's check, snapshot and record, and across every judgment of
    /// that account's logins (settle, cancel, its timer, a sweep, a late
    /// check). So no two of them interleave: a second prepare sees the
    /// first one's hold (and is refused), and a prepare during a judgment
    /// snapshots the slot as the judgment left it.
    gates: Arc<std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// Logins taken out of the table and being judged (session → account),
    /// so a settle or cancel of one meanwhile still finds its account (and
    /// waits on its gate) instead of answering "no such login".
    judging: Arc<std::sync::Mutex<HashMap<String, String>>>,
    /// This home's order of login events: every hold and every verification
    /// takes the next number. Read back as the largest number on disk.
    seq: Arc<std::sync::atomic::AtomicU64>,
    /// A test's pause point (`set_pause_for_test`): never set in production.
    pause: Arc<std::sync::RwLock<Option<PausePoint>>>,
}

/// A named point a test can stop a login operation at: the operation tells
/// `reached`, then waits for `go`.
#[derive(Clone)]
struct PausePoint {
    at: &'static str,
    reached: Arc<tokio::sync::Notify>,
    go: Arc<tokio::sync::Notify>,
}

/// Marks `account` not to be used, with `why`.
pub type Marker = Arc<dyn Fn(&str, &str) + Send + Sync>;

impl Default for LoginSessions {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            ended: Arc::default(),
            keychain: Arc::new(std::sync::RwLock::new(Arc::new(SecurityKeychain))),
            ttl: Arc::new(std::sync::RwLock::new(SESSION_TTL)),
            grace: Arc::new(std::sync::RwLock::new(LATE_GRACE)),
            home: Arc::default(),
            recovered: Arc::default(),
            owned: Arc::default(),
            lost: Arc::default(),
            marker: Arc::default(),
            gates: Arc::default(),
            judging: Arc::default(),
            seq: Arc::default(),
            pause: Arc::default(),
        }
    }
}

/// **WHAT THE INTERFACE IS TO RUN** (#30): the program, its arguments and the
/// variables to set on top of its own, hardened, environment.
#[derive(Debug, Clone)]
pub struct LoginCommand {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The directory to run it from (the threads home).
    pub cwd: std::path::PathBuf,
}

/// What [`LoginSessions::prepare`] hands back.
#[derive(Debug)]
pub struct Prepared {
    pub session_id: String,
    pub account: String,
    /// The address the login must come back as, when one is known.
    pub email: Option<String>,
    pub command: LoginCommand,
    /// How long the hold is live: every wait of the interface must end
    /// inside it.
    pub hold: Duration,
}

/// What [`LoginSessions::settle`] (or a cancel) hands back.
#[derive(Debug)]
pub struct Completed {
    pub account: String,
    /// The script exited 0 AND the guard passed the login (R12.5b).
    pub ok: bool,
    pub exit_code: Option<i32>,
    /// The crossed-login guard's verdict. `ok` is never true unless it is
    /// [`GuardVerdict::Verified`].
    pub guard: GuardVerdict,
    /// The daemon's own words about the outcome.
    pub output: String,
    /// Set when the slot was left holding a grant nobody verified: the
    /// account must be marked not to be used.
    pub unusable: Option<String>,
}

/// Options a caller may pass through to `add-account`.
#[derive(Default)]
pub struct LoginOptions {
    pub email: Option<String>,
    /// Historically `--force --allow-same-account`. Both refusals they
    /// unlocked are gone and the script accepts and ignores the flags; kept
    /// because callers still set it.
    pub force: bool,
    /// The interface's own earlier login for this account, which this one
    /// replaces (its child is already stopped). Any OTHER live login for the
    /// account refuses this one.
    pub supersedes: Option<String>,
}

impl LoginSessions {
    /// Where this daemon's login records live (its data dir). Set once, by
    /// the manager; holds and tombstones are read back from there on first
    /// use after a restart.
    /// The gate of `account` (made on first use).
    fn gate(&self, account: &str) -> Arc<Mutex<()>> {
        self.gates.lock().unwrap_or_else(|e| e.into_inner()).entry(account.to_string()).or_default().clone()
    }

    /// The account a session belongs to: its hold's, else its tombstone's.
    async fn account_of(&self, session_id: &str) -> Option<String> {
        if let Some(h) = self.inner.lock().await.get(session_id) {
            return Some(h.account.clone());
        }
        if let Some(a) = self.judging.lock().unwrap_or_else(|e| e.into_inner()).get(session_id) {
            return Some(a.clone());
        }
        self.ended.lock().await.get(session_id).map(|t| t.account.clone())
    }

    /// The next number in this home's order of login events.
    fn next_seq(&self) -> u64 {
        // Saturating: never an overflow panic, whatever was read back.
        let prev = self
            .seq
            .fetch_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |v| Some(v.saturating_add(1)))
            .unwrap_or(u64::MAX);
        prev.saturating_add(1)
    }

    /// Raise the order to at least `n` (a number read back from disk).
    fn seen_seq(&self, n: u64) {
        self.seq.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// Take a hold out of the table to judge it: it stays findable
    /// ([`Self::account_of`]) until its tombstone is in place.
    async fn take(&self, session_id: &str) -> Option<Hold> {
        let mut live = self.inner.lock().await;
        let h = live.remove(session_id)?;
        self.judging.lock().unwrap_or_else(|e| e.into_inner()).insert(h.session_id.clone(), h.account.clone());
        Some(h)
    }

    /// Stop at `at` when a test asked to (see [`Self::set_pause_for_test`]).
    async fn pause_at(&self, at: &'static str) {
        let p = self.pause.read().unwrap().clone();
        if let Some(p) = p.filter(|p| p.at == at) {
            p.reached.notify_one();
            p.go.notified().await;
        }
    }

    /// For TESTS: the next operation reaching `at` tells `reached` and waits
    /// for `go`. Points: `prepare:checked` (after the check, before the
    /// snapshot), `judge:taken` (a settle or cancel has taken its hold and
    /// not yet judged it).
    #[doc(hidden)]
    pub fn set_pause_for_test(&self, at: &'static str, reached: Arc<tokio::sync::Notify>, go: Arc<tokio::sync::Notify>) {
        *self.pause.write().unwrap() = Some(PausePoint { at, reached, go });
    }

    /// How an account is marked not to be used (the manager's store).
    pub fn set_marker(&self, m: Marker) {
        *self.marker.write().unwrap() = Some(m);
    }

    fn mark(&self, account: &str, why: &str) {
        let m = self.marker.read().unwrap().clone();
        match m {
            Some(m) => m(account, why),
            None => tracing::warn!(account, "{why} (no marker set: the caller applies it)"),
        }
    }

    pub fn set_home(&self, home: &std::path::Path) {
        *self.home.write().unwrap() = Some(home.to_path_buf());
    }

    /// **READ BACK WHAT A PREVIOUS RUN OF THIS DAEMON LEFT**: every hold
    /// it prepared and did not settle (each still judged on a late settle,
    /// and settled as abandoned when its time is up — so its parked copy is
    /// never orphaned), and the tombstones of logins that ended. Runs once;
    /// every public method calls it first.
    pub async fn recover(&self) {
        let mut done = self.recovered.lock().await;
        if *done {
            return;
        }
        let Some(home) = self.home.read().unwrap().clone() else {
            *done = true;
            return;
        };
        // Only the daemon that owns the home's logins reads them back; one
        // that does not try again on its next call (the owner may be gone).
        if let Err(why) = self.own_home() {
            tracing::warn!("{why}");
            return;
        }
        *done = true;
        let dir = holds_dir(&home);
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut holds = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            let Ok(bytes) = std::fs::read(&p) else { continue };
            if name.ends_with(".pending.json") {
                // A prepare killed between naming its parked copy and writing
                // its hold: no login was handed out; the copy goes.
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(parked) = v.get("parked").and_then(|p| p.as_str()) {
                        // Still the owner, just before the delete (round 6): a
                        // note found after a handover may be the NEW owner's
                        // live prepare, whose copy is not this daemon's to drop.
                        if self.own_home().is_err() {
                            *done = false;
                            return;
                        }
                        let kc = self.keychain();
                        let parked = parked.to_string();
                        let _ = tokio::task::spawn_blocking(move || {
                            if kc.secret_sha8(&parked).is_some() {
                                kc.delete(&parked);
                            }
                        })
                        .await;
                    }
                }
                let _ = std::fs::remove_file(&p);
                continue;
            }
            if name.ends_with(".ended.json") {
                if let Ok(t) = serde_json::from_slice::<Tomb>(&bytes) {
                    if now_ms() - t.ended_ms > TOMBSTONE_KEEP.as_millis() as i64 {
                        let _ = std::fs::remove_file(&p);
                    } else {
                        if let Some(v) = t.verified_seq.filter(|v| *v < SEQ_CEILING) {
                            self.seen_seq(v);
                        }
                        self.ended.lock().await.insert(t.session_id.clone(), t);
                    }
                }
            } else if name.ends_with(".json") {
                if let Ok(mut h) = serde_json::from_slice::<Hold>(&bytes) {
                    // An order number no daemon could have written (a hand
                    // edit) is REFUSED (round 6): the hold takes the lowest
                    // place, so its cancel can undo nothing any other login
                    // verified, and the home's counter never adopts it.
                    if h.seq >= SEQ_CEILING {
                        tracing::warn!(account = %h.account, seq = h.seq, "a login record's order number is not one this daemon writes; it is refused (the login takes the lowest place)");
                        h.seq = 0;
                    }
                    self.seen_seq(h.seq);
                    holds.push(h);
                }
            }
        }
        let ended = self.ended.lock().await.clone();
        for h in holds {
            // SETTLED EXACTLY ONCE: a record that comes back for a login
            // that already ended (a kill between its verdict and the
            // record's removal, a home restored from a backup) is not held
            // again, and never touches the slot.
            if ended.contains_key(&h.session_id) {
                tracing::info!(account = %h.account, "a login record came back for a login that already ended; it is dropped, and the slot is not touched");
                Self::unpersist(&h.snapshot.home, &h.session_id);
                continue;
            }
            tracing::info!(account = %h.account, "a login prepared before this daemon started is held again (it is judged when settled, or when its time is up)");
            let id = h.session_id.clone();
            self.inner.lock().await.insert(id.clone(), h);
            self.schedule_end(id);
        }
    }

    /// **OWN THIS HOME'S LOGINS, OR SAY WHO DOES.** `Ok` when there is no
    /// home (a library use) or this process holds the lock; otherwise the
    /// refusal, naming the daemon that does.
    fn own_home(&self) -> std::result::Result<(), String> {
        let Some(home) = self.home.read().unwrap().clone() else { return Ok(()) };
        let mut owned = self.owned.lock().unwrap_or_else(|e| e.into_inner());
        let dir = holds_dir(&home);
        // RE-VERIFIED ON EVERY CALL (round 5): the lock this daemon holds
        // must still be the file at `.lock`. A `.lock` removed or replaced
        // (a restore, a hand edit) would let another daemon lock the new
        // file and own the home too; so a held lock that is no longer the
        // file there is let go of, and the home is owned only if the file
        // there now can be locked.
        if let Some(f) = owned.as_ref() {
            use std::os::unix::fs::MetadataExt;
            let same = match (f.metadata(), std::fs::metadata(dir.join(".lock"))) {
                (Ok(held), Ok(there)) => held.dev() == there.dev() && held.ino() == there.ino(),
                _ => false,
            };
            if same {
                return Ok(());
            }
            tracing::warn!(home = %home.display(), "the login lock file was removed or replaced; ownership of this home's logins is checked again");
            *owned = None;
            self.lost.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = std::fs::create_dir_all(&dir);
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let lock_path = dir.join(".lock");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("the account logins of {} cannot be served: {}: {e}", home.display(), lock_path.display()))?;
        use std::os::unix::io::AsRawFd;
        // SAFETY: a valid, open descriptor; flock has no other precondition.
        let got = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        if !got {
            let who = std::fs::read_to_string(dir.join(".owner")).unwrap_or_default();
            let who = who.trim();
            return Err(format!(
                "another threads daemon serves the account logins of this home ({}){}: this one does not \
                 start, settle or end logins here. Stop the other daemon, or run this one on its own home. \
                 Nothing was changed.",
                home.display(),
                if who.is_empty() { String::new() } else { format!(" — {who}") }
            ));
        }
        write_private(
            &dir.join(".owner"),
            format!("pid {}, since {}\n", std::process::id(), chrono::Utc::now().to_rfc3339()).as_bytes(),
        );
        *owned = Some(f);
        Ok(())
    }

    /// **OWN THE HOME BEFORE EVERY LOGIN STATE CHANGE** ([`Self::own_home`]).
    /// A daemon that lost the home (its lock file was replaced and another
    /// daemon locked the new one) gives up the holds in memory without
    /// judging them: their records are on disk for the owner to read back
    /// and judge. It then refuses, naming the owner.
    async fn ensure_owner(&self) -> std::result::Result<(), String> {
        match self.own_home() {
            Ok(()) => {
                self.lost.store(false, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
            Err(why) => {
                if self.lost.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    let n = {
                        let mut live = self.inner.lock().await;
                        let n = live.len();
                        live.clear();
                        n
                    };
                    *self.recovered.lock().await = false;
                    tracing::warn!("this daemon no longer owns the home's logins; {n} held login(s) are left to the daemon that does");
                }
                Err(why)
            }
        }
    }

    /// Let go of the home (as a daemon that exits does). For TESTS that
    /// stand a second manager on the same home as a restart.
    #[doc(hidden)]
    pub fn release_home_for_test(&self) {
        *self.owned.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn ttl(&self) -> Duration {
        *self.ttl.read().unwrap()
    }

    fn grace(&self) -> Duration {
        *self.grace.read().unwrap()
    }

    /// **HOW OLD A HOLD IS**: the larger of its MONOTONIC age (since this
    /// daemon prepared it or read it back) and its wall-clock age (since it
    /// was prepared, never below zero). A wall clock set back cannot keep a
    /// hold alive past its end; one set forward only ends it sooner; one
    /// read back after a restart keeps the age it had.
    fn age(&self, h: &Hold) -> Duration {
        let wall = Duration::from_millis((now_ms() - h.started_ms).max(0) as u64);
        h.mono.elapsed().max(wall)
    }

    fn persist(&self, h: &Hold) {
        if let Ok(b) = serde_json::to_vec(h) {
            write_private(&holds_dir(&h.snapshot.home).join(format!("{}.json", h.session_id)), &b);
        }
    }

    fn unpersist(home: &std::path::Path, id: &str) {
        let _ = std::fs::remove_file(holds_dir(home).join(format!("{id}.json")));
    }

    /// A hold's own end: settled as abandoned once it is past its TTL and
    /// the late grace, wherever it came from.
    fn schedule_end(&self, id: String) {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let end = me.ttl() + me.grace();
                let age = match me.inner.lock().await.get(&id) {
                    Some(h) => me.age(h),
                    None => return,
                };
                if age >= end {
                    break;
                }
                tokio::time::sleep((end - age).min(Duration::from_secs(1))).await;
            }
            me.end_abandoned(&id, "its time ran out with nothing settled").await;
        });
    }

    /// **GET READY FOR A LOGIN THE INTERFACE WILL RUN** (#30).
    ///
    /// Issue #30 asks for the login to be shown in the interface and not run
    /// as an interactive command line in a headless daemon. So the daemon
    /// does the part only it can do — the snapshot the crossed-login guard
    /// reverts to — and names what the interface is to run.
    ///
    /// **One live login per account**. A live login for the account,
    /// other than the one this interface says it replaces
    /// ([`LoginOptions::supersedes`]), REFUSES this one, naming when it
    /// started and when it ends by itself: silently replacing it would leave
    /// the first interface's child running with nothing to judge what it
    /// lands. A login past its live time is settled as abandoned first.
    pub async fn prepare(
        &self,
        script: &std::path::Path,
        threads_home: &std::path::Path,
        account: &str,
        opts: LoginOptions,
    ) -> Result<Prepared> {
        self.recover().await;
        self.ensure_owner().await.map_err(Error::Config)?;
        crate::helpers::check(script, "the account login script").map_err(|why| {
            Error::Config(format!(
                "{why} (the login runs that script rather than reimplementing its credential guards, so it \
                 cannot run without it)"
            ))
        })?;
        // THE CHECK, THE SNAPSHOT AND THE RECORD ARE ONE STEP for this
        // account: its gate is held until the hold is in the table.
        let gate = self.gate(account);
        let _gate = gate.lock().await;
        // Ownership again after the gate (round 6): the replaced holds below
        // are judged only by the home's owner.
        self.ensure_owner().await.map_err(Error::Config)?;
        let ttl = self.ttl();
        let replaced: Vec<Hold> = {
            let mut live = self.inner.lock().await;
            let mine: Vec<(String, Duration)> =
                live.values().filter(|h| h.account == account).map(|h| (h.session_id.clone(), self.age(h))).collect();
            for (id, age) in &mine {
                let age = *age;
                if age < ttl && opts.supersedes.as_deref() != Some(id.as_str()) {
                    let left = ttl - age;
                    return Err(Error::Config(format!(
                        "a login for {account} is already running in another interface (started {}s ago). \
                         Finish or cancel it there. If that interface is gone, its login ends by itself \
                         in {} min {} s, and this one can start then. Nothing was changed.",
                        age.as_secs(),
                        left.as_secs() / 60,
                        left.as_secs() % 60
                    )));
                }
            }
            let taken: Vec<Hold> = mine.iter().filter_map(|(id, _)| live.remove(id)).collect();
            let mut j = self.judging.lock().unwrap_or_else(|e| e.into_inner());
            for h in &taken {
                j.insert(h.session_id.clone(), h.account.clone());
            }
            taken
        };
        for h in replaced {
            if opts.supersedes.as_deref() == Some(h.session_id.as_str()) {
                // The interface's OWN earlier login (it stopped that child):
                // its word, so whatever landed is put back, as a cancel.
                tracing::info!(account = %h.account, "the interface's own earlier login is settled as cancelled first");
                self.finish_abandoned(h, "the same interface started the login again").await;
            } else {
                // Anyone else's login past its live time: nobody's word on
                // it, so it is judged as Expire — a verified credential is
                // kept (round 4: never Abandon on another's hold).
                tracing::info!(account = %h.account, "a login past its live time is judged before the new one starts");
                self.finish_expired(h, "a newer login for the account started after its live time").await;
            }
        }

        self.pause_at("prepare:checked").await;
        // KILLED MID-SNAPSHOT (round 5): the parked copy is named, and that
        // name written down (`<id>.pending.json`), BEFORE the copy is made.
        // A daemon killed after the copy and before the hold's record finds
        // the pending note at read-back and removes the copy: no login was
        // handed out, so nothing else can depend on it.
        let session_id = uuid::Uuid::new_v4().to_string();
        let parked_name = format!(
            "{PRELOGIN_SERVICE_PREFIX}.{account}.{}.{}",
            chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let pending = holds_dir(threads_home).join(format!("{session_id}.pending.json"));
        write_private(&pending, serde_json::json!({ "account": account, "parked": parked_name }).to_string().as_bytes());
        let snapshot = {
            let kc = self.keychain();
            let home = threads_home.to_path_buf();
            let (acct, email, pn) = (account.to_string(), opts.email.clone(), parked_name.clone());
            let mut task =
                tokio::task::spawn_blocking(move || take_snapshot(kc.as_ref(), &home, &acct, email.as_deref(), &pn));
            match tokio::time::timeout(SNAPSHOT_TIMEOUT, &mut task).await {
                Ok(joined) => {
                    let r = joined.map_err(|e| Error::Config(format!("the login snapshot task failed: {e}"))).and_then(|r| r);
                    if r.is_err() {
                        let _ = std::fs::remove_file(&pending);
                    }
                    r?
                }
                Err(_) => {
                    // The late copy is dropped when it lands; the note goes
                    // with it.
                    let pending_late = pending.clone();
                    let kc = self.keychain();
                    tokio::spawn(async move {
                        if let Ok(Ok(late)) = task.await {
                            let _ = tokio::task::spawn_blocking(move || late.discard(kc.as_ref())).await;
                        }
                        let _ = std::fs::remove_file(&pending_late);
                    });
                    return Err(Error::Config(format!(
                        "the login was not started: the threads daemon's read of {account}'s keychain item, \
                         before the login, took longer than {}s. The keychain may be locked, or macOS may \
                         be asking the daemon for access (a dialog). Nothing was changed.",
                        SNAPSHOT_TIMEOUT.as_secs()
                    )));
                }
            }
        };
        // OWNERSHIP AGAIN, AFTER THE SLOW STEP (round 6). The snapshot can
        // take up to SNAPSHOT_TIMEOUT (a keychain dialog). If the home was
        // handed to another daemon meanwhile (its `.lock` replaced, a second
        // daemon started and read the home back), this daemon must not record
        // a hold or hand a login out there: that daemon would never see it.
        // So it is checked here, under the account's gate, immediately before
        // the record; on a loss the snapshot is dropped (its parked copy and
        // pending note) and the login refused. Nothing in the slot changed.
        if let Err(why) = self.ensure_owner().await {
            let kc = self.keychain();
            let _ = tokio::task::spawn_blocking(move || snapshot.discard(kc.as_ref())).await;
            let _ = std::fs::remove_file(&pending);
            return Err(Error::Config(format!(
                "the login for {account} was not started: this threads daemon stopped serving this home's \
                 logins while it read the account's keychain item. {why}"
            )));
        }
        let email = snapshot.want.clone();

        let mut args = vec!["--login".to_string(), account.to_string(), "--no-browser".to_string()];
        if let Some(e) = &opts.email {
            args.push("--email".into());
            args.push(e.clone());
        }
        if opts.force {
            args.push("--force".into());
            args.push("--allow-same-account".into());
        }
        let home = threads_home.to_string_lossy().to_string();
        let mut env = vec![("THREADS_HOME".to_string(), home.clone()), ("CLAUDE_ACCOUNTS_HOME".to_string(), home)];
        if let Some(bin) = crate::helpers::threads_bin() {
            env.push((crate::helpers::THREADS_BIN_VAR.to_string(), bin.to_string_lossy().to_string()));
        }
        let command = LoginCommand { program: script.to_path_buf(), args, env, cwd: threads_home.to_path_buf() };

        let seq = self.next_seq();
        let hold = Hold { session_id: session_id.clone(), account: account.to_string(), started_ms: now_ms(), snapshot, mono: std::time::Instant::now(), seq };
        self.persist(&hold);
        let _ = std::fs::remove_file(&pending);
        self.inner.lock().await.insert(session_id.clone(), hold);
        self.schedule_end(session_id.clone());
        Ok(Prepared { session_id, account: account.to_string(), email, command, hold: ttl })
    }

    /// **JUDGE THE LOGIN THE INTERFACE RAN** (R12.5b, #30). A settle that
    /// comes after the hold's live time — or after a restart — is
    /// still judged in full against the snapshot, and says it was late. One
    /// that comes after the snapshot is gone checks the slot anyway
    /// ([`Self::check_ended`]). Only a session this daemon never prepared is
    /// refused.
    pub async fn settle(&self, session_id: &str, exit_code: Option<i32>) -> Result<Completed> {
        self.recover().await;
        self.ensure_owner().await.map_err(Error::Config)?;
        let Some(account) = self.account_of(session_id).await else {
            return Err(Error::Config(format!(
                "no login session {session_id:?}: this threads daemon has no record of preparing it. \
                 Nothing was checked; look at the account's row, and sign in again if it is not \
                 signed in as it should be."
            )));
        };
        let gate = self.gate(&account);
        let _gate = gate.lock().await;
        // Ownership again AFTER the wait for the gate (round 6): the wait can
        // be a whole judgment of another login of the account.
        self.ensure_owner().await.map_err(Error::Config)?;
        let taken = self.take(session_id).await;
        if taken.is_some() {
            self.pause_at("judge:taken").await;
        }
        let Some(hold) = taken else {
            if let Some(done) = self.check_ended(session_id, exit_code).await {
                return Ok(done);
            }
            return Err(Error::Config(format!(
                "no login session {session_id:?}: this threads daemon has no record of preparing it. \
                 Nothing was checked; look at the account's row, and sign in again if it is not \
                 signed in as it should be."
            )));
        };
        let late = self.age(&hold) >= self.ttl();
        let exit_ok = exit_code == Some(0);
        let mut done = self.finish(hold, Ask::Settle { exit_ok }, exit_code, "settled").await;
        if late {
            done.output = format!(
                "This login was settled after its hold had ended; it was checked all the same. {}",
                done.output
            );
        }
        Ok(done)
    }

    /// Judge `hold` (blocking work off the runtime), leave its tombstone,
    /// and say what happened.
    async fn finish(&self, hold: Hold, ask: Ask, exit_code: Option<i32>, how: &str) -> Completed {
        let kc = self.keychain();
        let (acct, snap) = (hold.account.clone(), hold.snapshot.clone());
        let tomb_base = Tomb {
            session_id: hold.session_id.clone(),
            account: hold.account.clone(),
            home: snap.home.clone(),
            slot: snap.slot.clone(),
            service: snap.service.clone(),
            want: snap.want.clone(),
            sha8_after: None,
            ended_ms: 0,
            how: how.to_string(),
            verified_sha8: None,
            verified_ms: None,
            verified_seq: None,
        };
        // What this login does NOT own: the credentials other logins of this
        // slot verified after it started (their tombstones).
        let protect: Vec<(String, String)> = if ask == Ask::Abandon {
            self.ended
                .lock()
                .await
                .values()
                .filter(|t| t.service == hold.snapshot.service && t.session_id != hold.session_id && t.verified_seq.is_some_and(|v| v > hold.seq))
                .filter_map(|t| t.verified_sha8.clone().map(|v| (v, t.session_id.clone())))
                .collect()
        } else {
            Vec::new()
        };
        let judged = tokio::task::spawn_blocking(move || snap.judge(kc.as_ref(), &acct, ask, &protect)).await.unwrap_or_else(|e| {
            Judged {
                verdict: GuardVerdict::Refused { code: 4, reason: format!("the identity check did not run ({e}); NOT verified") },
                unusable: Some("the login's identity check did not run".into()),
                note: None,
            }
        });
        if let Some(why) = &judged.unusable {
            self.mark(&hold.account, why);
        }
        let kc = self.keychain();
        let service = tomb_base.service.clone();
        let sha8_after = tokio::task::spawn_blocking(move || kc.secret_sha8(&service)).await.ok().flatten();
        let verified_sha8 = matches!(judged.verdict, GuardVerdict::Verified { .. }).then(|| sha8_after.clone()).flatten();
        let verified_ms = verified_sha8.as_ref().map(|_| now_ms());
        let verified_seq = verified_sha8.as_ref().map(|_| self.next_seq());
        let tomb = Tomb { sha8_after, ended_ms: now_ms(), verified_sha8, verified_ms, verified_seq, ..tomb_base };
        // The tombstone FIRST, then the hold's record goes: a record found
        // beside its tombstone is a login that already ended.
        if let Ok(b) = serde_json::to_vec(&tomb) {
            write_private(&holds_dir(&tomb.home).join(format!("{}.ended.json", tomb.session_id)), &b);
        }
        Self::unpersist(&hold.snapshot.home, &hold.session_id);
        let id = tomb.session_id.clone();
        self.ended.lock().await.insert(id.clone(), tomb);
        self.judging.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let exit_ok = exit_code == Some(0);
        let output = match &judged.verdict {
            GuardVerdict::Refused { reason, .. } => {
                tracing::error!(account = %hold.account, "{reason}");
                reason.clone()
            }
            GuardVerdict::Verified { email } => {
                tracing::info!(account = %hold.account, %email, "identity verified by the server");
                if exit_ok {
                    format!("{} is signed in as {email}", hold.account)
                } else {
                    format!(
                        "the slot authenticates as {email}, but the login script exited {} so the login is \
                         not counted as done",
                        exit_code.map_or_else(|| "without a status".to_string(), |c| c.to_string())
                    )
                }
            }
            GuardVerdict::NothingLanded => judged
                .note
                .clone()
                .unwrap_or_else(|| format!("no new credential landed in {}'s slot; nothing changed", hold.account)),
        };
        Completed {
            account: hold.account,
            ok: exit_ok && matches!(judged.verdict, GuardVerdict::Verified { .. }),
            exit_code,
            guard: judged.verdict,
            output,
            unusable: judged.unusable,
        }
    }

    async fn finish_abandoned(&self, hold: Hold, how: &str) -> Completed {
        self.finish_with(hold, Ask::Abandon, how).await
    }

    /// A login whose time ran out: judged without anyone's word on it
    /// ([`Ask::Expire`]).
    async fn finish_expired(&self, hold: Hold, how: &str) -> Completed {
        self.finish_with(hold, Ask::Expire, how).await
    }

    async fn finish_with(&self, hold: Hold, ask: Ask, how: &str) -> Completed {
        let done = self.finish(hold, ask, None, how).await;
        if let GuardVerdict::Refused { reason, .. } = &done.guard {
            tracing::error!(account = %done.account, "abandoned login ({how}): {reason}");
        }
        done
    }

    /// End one hold whose time is up (its own timer calls this).
    async fn end_abandoned(&self, session_id: &str, how: &str) -> Option<Completed> {
        let account = self.inner.lock().await.get(session_id).map(|h| h.account.clone())?;
        let gate = self.gate(&account);
        let _gate = gate.lock().await;
        if let Err(why) = self.ensure_owner().await {
            tracing::warn!("the end of login {session_id} is left to the home's owner: {why}");
            return None;
        }
        let taken = self.take(session_id).await;
        match taken {
            Some(h) => Some(self.finish_expired(h, how).await),
            None => None,
        }
    }

    /// **A LOGIN THAT ALREADY ENDED IS SPOKEN OF AGAIN**: its snapshot is
    /// gone, so the slot is checked as it is. Nothing new since it ended:
    /// said so. Something landed since: asked of the server — the wanted
    /// account passes; anything else is RETIRED (parked, deleted from the
    /// slot) and the account marked not to be used, never left in place
    /// unchecked. `None`: no such login ever ended here.
    async fn check_ended(&self, session_id: &str, exit_code: Option<i32>) -> Option<Completed> {
        let tomb = self.ended.lock().await.get(session_id).cloned()?;
        let kc = self.keychain();
        let t = tomb.clone();
        let (verdict, unusable, sha_now) = tokio::task::spawn_blocking(move || {
            let now = kc.secret_sha8(&t.service);
            if now == t.sha8_after || now.is_none() {
                let v = GuardVerdict::NothingLanded;
                return (v, None, now);
            }
            let dir = t.slot.to_string_lossy().to_string();
            let read = crate::accounts::trusted_identity_guard().authenticated_as(Some(&dir));
            let wanted = t.want.clone().unwrap_or_else(|| "<any readable identity>".into());
            let what = match read {
                Ok(got) if t.want.as_deref().is_none_or(|w| w == got.as_str()) => {
                    return (GuardVerdict::Verified { email: got.as_str().to_string() }, None, now);
                }
                Ok(got) => format!("wanted {wanted}, got {}", got.as_str()),
                Err(e) => {
                    // Unreadable never destroys: left as it is, and marked.
                    let what = format!("wanted {wanted}, got <unreadable: {e}>");
                    let reason = format!(
                        "a credential landed in {}'s slot after its login had ended ({}), and it could not be \
                         checked ({what}). It was left as it is; {} is marked not to be used until it is signed in again.",
                        t.account, t.how, t.account
                    );
                    return (GuardVerdict::Refused { code: 7, reason: reason.clone() }, Some(reason), now);
                }
            };
            let retired = retire(kc.as_ref(), &t.home, &t.service, now.as_deref().unwrap_or(""), &what);
            let reason = format!(
                "REFUSED — a credential landed in {}'s slot after its login had ended ({}), and it is not \
                 the account the login was for: {what}. {} {} is marked not to be used until it is signed in \
                 again.",
                t.account,
                t.how,
                if retired {
                    "It was retired (parked, dormant) and the slot now holds no credential."
                } else {
                    "It could NOT be retired; it is still in the slot."
                },
                t.account
            );
            let after = kc.secret_sha8(&t.service);
            (GuardVerdict::Refused { code: 7, reason: reason.clone() }, Some(reason), after)
        })
        .await
        .ok()?;
        if let Some(why) = &unusable {
            self.mark(&tomb.account, why);
        }
        if let Some(t) = self.ended.lock().await.get_mut(session_id) {
            if matches!(verdict, GuardVerdict::Verified { .. }) {
                t.verified_sha8 = sha_now.clone();
                t.verified_ms = Some(now_ms());
                t.verified_seq = Some(self.next_seq());
            }
            t.sha8_after = sha_now;
            if let Ok(b) = serde_json::to_vec(&*t) {
                write_private(&holds_dir(&t.home).join(format!("{}.ended.json", t.session_id)), &b);
            }
        }
        let exit_ok = exit_code == Some(0);
        let output = match &verdict {
            GuardVerdict::NothingLanded => format!(
                "this login had already ended ({}), and nothing has landed in {}'s slot since; nothing changed",
                tomb.how, tomb.account
            ),
            GuardVerdict::Verified { email } => format!(
                "this login had already ended ({}); what landed since was checked: {} signs in as {email}",
                tomb.how, tomb.account
            ),
            GuardVerdict::Refused { reason, .. } => reason.clone(),
        };
        Some(Completed {
            account: tomb.account,
            ok: exit_ok && matches!(verdict, GuardVerdict::Verified { .. }),
            exit_code,
            guard: verdict,
            output,
            unusable,
        })
    }

    /// The keychain the guard uses (production unless a test replaced it).
    fn keychain(&self) -> Arc<dyn SlotKeychain> {
        self.keychain.read().unwrap().clone()
    }

    /// Replace the guard's keychain for this [`LoginSessions`]. For TESTS: the
    /// production one trips the CON-28 tripwire in a test process.
    #[doc(hidden)]
    pub fn set_keychain_for_test(&self, kc: Arc<dyn SlotKeychain>) {
        *self.keychain.write().unwrap() = kc;
    }

    /// Shorten (or restore) how long a hold is live. For TESTS.
    #[doc(hidden)]
    pub fn set_ttl_for_test(&self, ttl: Duration) {
        *self.ttl.write().unwrap() = ttl;
    }

    /// Shorten (or restore) the late grace. For TESTS.
    #[doc(hidden)]
    pub fn set_grace_for_test(&self, grace: Duration) {
        *self.grace.write().unwrap() = grace;
    }

    /// **CANCEL A LOGIN** (the interface stops its child first). Whatever
    /// landed is put back. A cancel for a login that already ended
    /// checks the slot as [`Self::check_ended`] does. `None`: no such login.
    pub async fn cancel(&self, session_id: &str) -> Option<Completed> {
        self.recover().await;
        if let Err(why) = self.ensure_owner().await {
            tracing::warn!("cancel of {session_id} not acted on: {why}");
            return None;
        }
        let account = self.account_of(session_id).await?;
        let gate = self.gate(&account);
        let _gate = gate.lock().await;
        if let Err(why) = self.ensure_owner().await {
            tracing::warn!("cancel of {session_id} not acted on: {why}");
            return None;
        }
        let taken = self.take(session_id).await;
        if taken.is_some() {
            self.pause_at("judge:taken").await;
        }
        match taken {
            Some(h) => Some(self.finish_abandoned(h, "it was cancelled").await),
            None => self.check_ended(session_id, None).await,
        }
    }

    /// Settle every hold past its TTL and grace now (the per-hold timer is
    /// the normal path). Returns how many.
    pub async fn sweep(&self) -> usize {
        self.recover().await;
        let end = self.ttl() + self.grace();
        let ids: Vec<String> = {
            let live = self.inner.lock().await;
            live.values().filter(|h| self.age(h) >= end).map(|h| h.session_id.clone()).collect()
        };
        let mut n = 0;
        for id in ids {
            if self.end_abandoned(&id, "its time ran out with nothing settled").await.is_some() {
                n += 1;
            }
        }
        n
    }

    /// LIVE logins: `(session_id, account)` (a login past its live time is
    /// not listed; it no longer holds the account).
    pub async fn list(&self) -> Vec<(String, String)> {
        self.recover().await;
        let ttl = self.ttl();
        self.inner
            .lock()
            .await
            .values()
            .filter(|h| self.age(h) < ttl)
            .map(|h| (h.session_id.clone(), h.account.clone()))
            .collect()
    }

    /// Every login held, live or late.
    pub async fn held(&self) -> Vec<(String, String)> {
        self.recover().await;
        self.inner.lock().await.values().map(|h| (h.session_id.clone(), h.account.clone())).collect()
    }
}

/// What the daemon's settle hands back (R12.5b).
#[derive(Debug)]
pub struct DaemonLogin {
    pub done: Completed,
    /// The labels whose login bar the verified re-check lifted.
    pub reopened: Vec<String>,
    /// R12.10's re-check, run as the LAST act of a login that passed the
    /// guard. `None` = the login did not pass.
    pub recheck: Option<crate::accounts::FlagRecheck>,
}

/// **ACT ON A LOGIN'S OUTCOME** (#30): the pool reload (unconditional:
/// `add-account` may have adopted the slot before failing), the mark on an
/// account left holding a grant nobody verified, and — only for a login
/// that passed — the flag re-check.
pub fn apply_outcome(manager: &crate::runtime::ThreadManager, done: Completed) -> DaemonLogin {
    manager.reload_pool();
    if let Some(why) = &done.unusable {
        let now = chrono::Utc::now().to_rfc3339();
        if let Err(e) = manager.store.set_account_health(&done.account, Some((&now, why))) {
            tracing::error!(account = %done.account, "could not mark the account not to be used: {e}");
        }
    }
    let (recheck, reopened) = if done.ok {
        let (r, o) = manager.note_login_restored_checked(&done.account);
        (Some(r), o)
    } else {
        (None, Vec::new())
    };
    DaemonLogin { done, reopened, recheck }
}

/// **SETTLE THE LOGIN — one call** (R12.5b, #30).
pub async fn settle_daemon_login(
    manager: &crate::runtime::ThreadManager,
    session_id: &str,
    exit_code: Option<i32>,
) -> Result<DaemonLogin> {
    let done = manager.logins.settle(session_id, exit_code).await?;
    Ok(apply_outcome(manager, done))
}
/// **A ROTATION PASS, with its progress on the event stream.**
///
/// `claude-accounts rotate --json` prints ONE structured blob when the whole
/// pass finishes, and writes a line per slot to `accounts/rotation.log` as it
/// goes. The interface wanted both, and got the second one by TAILING THAT
/// FILE: it captured a byte offset before starting, seeked to it, read
/// incrementally every 150 milliseconds, and regex-parsed another program's
/// sentences (`^\S+\s+(ROLLED|skip|MANUAL|ERROR|same|dry|\?)\s+…`) into
/// outcomes. It then classified the results by STRING PREFIX and decided which
/// accounts needed a manual login with `"needs" in status`.
///
/// Two things are wrong with that and only one of them is the parsing. The
/// other is that `rotation.log` is a SHARED, APPEND-ONLY file: a rotation
/// started from the CLI at the same time interleaves into the same tail, and
/// the client attributes those lines to its own run.
///
/// So the pass is driven here instead:
///
/// * The log is pointed at a PRIVATE file through the script's own
///   `CLAUDE_ACCOUNTS_LOG` seam, so this run's lines belong to this run and
///   nothing else can interleave into them.
/// * Each line becomes a [`crate::event::Push::Progress`] frame with a
///   MACHINE-READABLE `phase`. The prose translation happens here, once, beside
///   the script whose format it tracks — rather than in a client that has no
///   way to know the format changed.
/// * The OUTCOME is the `--json` blob, not the log. The log is progress;
///   `--json` is the verdict, and the two are no longer the same channel.
pub async fn rotate(
    script: &std::path::Path,
    threads_home: &std::path::Path,
    run_id: &str,
    dry_run: bool,
    mut on_progress: impl FnMut(&str, String),
) -> Result<(bool, serde_json::Value, String)> {
    crate::helpers::check(script, "the accounts script").map_err(|why| {
        Error::Config(format!("{why} (rotation drives that script rather than reimplementing its keychain handling)"))
    })?;
    // The PRIVATE log for this pass. `claude-accounts` reads
    // `CLAUDE_ACCOUNTS_LOG` as a seam and appends there instead of to the
    // shared `accounts/rotation.log`, which is what makes these lines
    // attributable to THIS run and not to a pass the operator started from the
    // CLI a second earlier.
    //
    // Under the data dir rather than `/tmp`, and named for the run: if a pass
    // dies mid-way the file is still there to be read, which is the one
    // situation where somebody actually wants it.
    let dir = threads_home.join("accounts").join(".rotate-runs");
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::Config(format!("creating {}: {e}", dir.display())))?;
    let log = dir.join(format!("{run_id}.log"));
    std::fs::write(&log, "")
        .map_err(|e| Error::Config(format!("creating {}: {e}", log.display())))?;

    let mut cmd = tokio::process::Command::new(script);
    crate::helpers::harden(&mut cmd, threads_home);
    cmd.arg("rotate").arg("--json");
    if dry_run {
        cmd.arg("--dry-run");
    }
    if let Some(bin) = crate::helpers::threads_bin() {
        cmd.env(crate::helpers::THREADS_BIN_VAR, bin);
    }
    cmd.env("THREADS_HOME", threads_home)
        // The store is named, not derived from where the script sits: an
        // installed copy has no store beside it.
        .env("CLAUDE_ACCOUNTS_HOME", threads_home)
        .env("CLAUDE_ACCOUNTS_LOG", &log)
        .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Config(format!("spawning {}: {e}", script.display())))?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");

    let errors = Arc::new(Mutex::new(String::new()));
    let sink = errors.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => sink
                    .lock()
                    .await
                    .push_str(&String::from_utf8_lossy(&buf[..n])),
            }
        }
    });

    // Read stdout to completion while polling the private log for progress.
    let mut out = String::new();
    let mut buf = [0u8; 8192];
    let mut consumed = 0usize;
    loop {
        // Drain whatever the pass has written since the last look.
        if let Ok(text) = std::fs::read_to_string(&log) {
            if text.len() > consumed {
                for line in text[consumed..].lines() {
                    if let Some((phase, detail)) = classify_rotation_line(line) {
                        on_progress(phase, detail);
                    }
                }
                consumed = text.len();
            }
        }
        match tokio::time::timeout(Duration::from_millis(200), stdout.read(&mut buf)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => out.push_str(&String::from_utf8_lossy(&buf[..n])),
            Ok(Err(e)) => return Err(Error::Config(format!("reading the rotation output: {e}"))),
            // A tick with nothing on stdout is the normal case: a slot probe
            // takes seconds and says nothing until the whole pass ends. The
            // loop exists to keep reading the LOG during exactly that silence.
            Err(_) => continue,
        }
    }
    if let Ok(text) = std::fs::read_to_string(&log) {
        for line in text[consumed.min(text.len())..].lines() {
            if let Some((phase, detail)) = classify_rotation_line(line) {
                on_progress(phase, detail);
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| Error::Config(format!("waiting for the rotation pass: {e}")))?;
    let errs = errors.lock().await.clone();
    // The progress log has served its purpose the moment the pass ends: the
    // VERDICT is the JSON below, and a stale log left behind would be a second
    // source of truth for anyone who found it. Kept only when the pass failed.
    if status.success() {
        let _ = std::fs::remove_file(&log);
    }

    // THE VERDICT IS THE JSON, and its absence is a failure rather than an
    // empty success. A pass that printed nothing parseable did not rotate
    // anything, and reporting `{}` as a result would read as "nothing needed
    // doing".
    let parsed: serde_json::Value = serde_json::from_str(out.trim()).map_err(|_| {
        Error::Config(format!(
            "the rotation pass produced no parseable JSON result. It said: {}",
            if errs.trim().is_empty() {
                out.trim()
            } else {
                errs.trim()
            }
        ))
    })?;
    Ok((status.success(), parsed, errs))
}

/// One `rotation.log` line → a machine-readable phase and a human detail.
///
/// The translation lives HERE, once, beside the script whose format it tracks —
/// not in a client that cannot know when that format moved. A caller switches
/// on the phase and never reads the prose to learn an outcome.
///
/// Lines are `<rfc3339> <word> <label> — <note>`. An unrecognised line is
/// forwarded as `note` rather than dropped: a line this function does not
/// understand is exactly the line worth showing a human.
fn classify_rotation_line(line: &str) -> Option<(&'static str, String)> {
    let rest = line.split_once(' ').map(|(_, r)| r).unwrap_or(line).trim();
    if rest.is_empty() {
        return None;
    }
    let word = rest.split_whitespace().next().unwrap_or("");
    let phase = match word {
        "rotate:" => {
            if rest.contains("start") {
                "started"
            } else {
                "finished"
            }
        }
        "ROLLED" => "rotated",
        "skip" => "skipped",
        "MANUAL" => "needs_login",
        "ERROR" => "error",
        "same" => "unchanged",
        "dry" => "dry_run",
        "!!" => "alarm",
        _ => "note",
    };
    Some((phase, rest.to_string()))
}
