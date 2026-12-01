//! **V1.6 — Config › Accounts, real and global, toggled per cauldron.**
//!
//! The V1 release plan, item 6: *"Accounts are real and global, logged in
//! once, and toggled per cauldron. The global default is on. The default is
//! configurable, for example off for work accounts."*
//!
//! - **The roster is the daemon's.** Claude Code's accounts are the `accounts`
//!   shape's rows, off the face's ONE connection ([`crate::cauldron::live::Live::pool`],
//!   the same mirror Status › Tokens reads) — never the seed's `global.json`.
//! - **Two switches, named apart.** *in the pool* is the daemon's `disabled`
//!   cell, machine-wide, read off the shape and flipped with
//!   `accounts/{account}/enable|disable` through the seam ([`Act::InPool`]).
//!   *on in new cauldrons* is the global setting
//!   `pools.{pool}.accounts.{account}.enabled` (default on), which every
//!   cauldron's `cauldron.accounts.{pool}.{account}.allowed` inherits.
//! - **Logged in once.** `+ add account` and an account's `log in` run the
//!   login HERE, in this session (#30): `accounts/login/prepare` (the daemon
//!   snapshots the slot and names the command) → this face runs it
//!   ([`crate::cauldron::login_child`]) → the URL in the modal → the pasted
//!   code to the script's stdin → `accounts/login/{session_id}/settle` (the
//!   daemon checks who signed in; refused and reverted when it is the wrong
//!   account), `cancel` on Esc at every step before that. The new account
//!   arrives on the shape (rule 2.4: the ack is never the row).
//! - **No address is ever drawn whole.** An account keyed by an email is
//!   shown through the ONE masker, `pool::model::shown_name` (twins told
//!   apart by `shown_among`); anything the daemon says back is masked the
//!   same way (`pool::model::masked_text`); the pasted code is drawn as dots,
//!   is never printed by `{:?}` ([`LoginCode`]), and never leaves this face
//!   but on the login script's stdin (#30: it no longer goes to the daemon).
//!
//! [`Act::InPool`]: crate::cauldron::manage::Act::InPool

use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

use crate::acts::AccountVerb;
use crate::cauldron::app::{App, Modal};
use crate::cauldron::live::AccountReply;
use crate::cauldron::login_child;

use crate::pool::model::{masked_text, shown_among};

/// **THE LOGIN CODE, WHICH NO `{:?}` PRINTS** (V1-ACCT, V1.6-I residual).
/// The code he pastes rides `Modal::Login`, and `Modal` derives `Debug` — a
/// test diagnostic or a log of `app.modal` would print a live code. This
/// holds it with a `Debug` that says only how long it is; it derefs to the
/// `String` it holds, so typing, pasting and the one `complete` request read
/// it as before.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LoginCode(String);

impl std::fmt::Debug for LoginCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<redacted login code, {} chars>", self.0.chars().count())
    }
}

impl std::ops::Deref for LoginCode {
    type Target = String;
    fn deref(&self) -> &String {
        &self.0
    }
}

impl std::ops::DerefMut for LoginCode {
    fn deref_mut(&mut self) -> &mut String {
        &mut self.0
    }
}

/// Where a login in the modal stands (#30: this face runs the login).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStage {
    /// `prepare` is asked: the threads daemon snapshots the account's slot.
    Starting,
    /// The login script runs here, in this session; its address is awaited.
    Running { session_id: String, command: String },
    /// The script is waiting for the code: open `url`, paste it.
    AwaitCode { session_id: String, url: String },
    /// The code went to the script, which exchanges it.
    Exchanging { session_id: String },
    /// The script is done; the daemon checks who the slot signs in as.
    Verifying { session_id: String },
    /// Finished, either way: what was said, masked.
    Done { ok: bool, said: String },
}

/// The modal's own words for its stage — the view draws these, each a run
/// of selectable text; none carries the code.
pub fn stage_lines(stage: &LoginStage, bounds: &LoginBounds) -> Vec<(String, bool)> {
    match stage {
        LoginStage::Starting => vec![(format!("step 1 of 4: asking the threads daemon to snapshot the account before the login, so a wrong-account sign-in can be undone (it answers within {}s)…", PREPARE_TIMEOUT.as_secs()), false)],
        LoginStage::Running { command, .. } => vec![
            (format!("step 2 of 4: running the login here, in this terminal's session (waiting up to {}s for its sign-in address):", bounds.url.as_secs()), false),
            (command.clone(), false),
            ("if macOS asks for keychain access, the dialog is on this screen".into(), false),
        ],
        LoginStage::AwaitCode { url, .. } => vec![
            ("step 3 of 4: open this address and sign in:".into(), false),
            (url.clone(), false),
            ("then paste the code it gives you, and Enter:".into(), false),
        ],
        LoginStage::Exchanging { .. } => vec![(format!("step 3 of 4: the login script is exchanging the code (waiting up to {}s)…", bounds.exchange.as_secs()), false)],
        LoginStage::Verifying { .. } => vec![(format!("step 4 of 4: the threads daemon is checking which account the login signed in as (waiting up to {}s)…", SETTLE_TIMEOUT.as_secs()), false)],
        LoginStage::Done { ok: true, said } => vec![(said.clone(), false)],
        LoginStage::Done { ok: false, said } => vec![(said.clone(), true)],
    }
}

/// How long the face waits for `prepare` (the daemon's snapshot is bounded
/// at 20 s): `crate::seam::commands::LOGIN_PREPARE_TIMEOUT`.
pub const PREPARE_TIMEOUT: std::time::Duration = crate::seam::commands::LOGIN_PREPARE_TIMEOUT;
/// How long the face waits for `settle` (the server's identity read):
/// `crate::seam::commands::LOGIN_SETTLE_TIMEOUT`.
pub const SETTLE_TIMEOUT: std::time::Duration = crate::seam::commands::LOGIN_SETTLE_TIMEOUT;

/// **THE LOGIN THIS FACE IS RUNNING** (#30): the child, for the modal with
/// the same `tag`, and the daemon's session it settles into.
#[derive(Debug)]
pub struct LoginRun {
    pub tag: u64,
    pub session_id: String,
    pub child: login_child::LoginChild,
    /// Past this, no code was pasted: the child is ended well before the
    /// daemon's own hold expires.
    pub code_by: std::time::Instant,
    /// What the face saw end the script (an exit status, a timeout), for
    /// the verdict's words.
    pub note: String,
}

/// **HOW LONG THE LOGIN WAITS FOR EACH THING** (#30), each said in the
/// words of the timeout it ends in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginBounds {
    /// For the script to print the sign-in address.
    pub url: std::time::Duration,
    /// For the script to finish once the code is written.
    pub exchange: std::time::Duration,
    /// For a code to be pasted (ended a minute before the daemon's hold).
    pub code: std::time::Duration,
}

impl LoginBounds {
    /// The defaults, or `TUI_LOGIN_URL_SECS`, `TUI_LOGIN_EXCHANGE_SECS`,
    /// `TUI_LOGIN_CODE_SECS` (seconds), for a driven run that cannot wait
    /// a minute.
    pub fn from_env() -> LoginBounds {
        fn var(name: &str, default: std::time::Duration) -> std::time::Duration {
            std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).filter(|s| *s > 0).map_or(default, std::time::Duration::from_secs)
        }
        LoginBounds {
            url: var("TUI_LOGIN_URL_SECS", login_child::URL_TIMEOUT),
            exchange: var("TUI_LOGIN_EXCHANGE_SECS", login_child::EXCHANGE_TIMEOUT),
            code: var("TUI_LOGIN_CODE_SECS", CODE_WAIT),
        }
    }
}

/// One login's tag, so a reply that arrives after he left it is known for
/// what it is.
static LOGIN_TAG: AtomicU64 = AtomicU64::new(1);

/// Replies of the in-pool switch, tagged apart from any login's.
const IN_POOL_TAG: u64 = 0;

/// What Claude Code's roster is now, for a page that lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Roster {
    /// The daemon's accounts are in (their keys, in its order).
    Known(Vec<String>),
    /// Not yet: why, in words (`connecting…`, `loading…`, `threads is down`,
    /// `not connected`).
    Waiting(String),
}

impl App {
    /// **CLAUDE CODE'S ACCOUNTS, AS THE DAEMON HOLDS THEM** — every registered
    /// row and every member named without one yet (drawn loading, never left
    /// out). Never the seed's.
    pub fn roster(&self) -> Roster {
        let Some(pool) = self.live.pool() else {
            return Roster::Waiting(format!("not connected: {}", self.live.why_not.clone().unwrap_or_else(|| "not connected to a threads daemon".into())));
        };
        if !pool.known {
            return Roster::Waiting(match &self.live.store.link {
                tui_render::LinkState::Disconnected { reason, .. } => format!("threads is down: {reason}"),
                tui_render::LinkState::Connected => "loading the account pool…".into(),
                _ => "connecting to the threads daemon…".into(),
            });
        }
        let mut keys: Vec<String> = pool.board.cards.iter().map(|c| c.label.clone()).collect();
        keys.extend(pool.loading.iter().filter(|k| !keys.contains(k)).cloned().collect::<Vec<_>>());
        Roster::Known(keys)
    }

    /// The keys of [`App::roster`], none while it is waiting.
    pub fn roster_keys(&self) -> Vec<String> {
        match self.roster() {
            Roster::Known(k) => k,
            Roster::Waiting(_) => Vec::new(),
        }
    }

    /// **CARRY EVERY KNOWN ACCOUNT'S SETTINGS TO ITS ID NOW** (V1-ACCT):
    /// the daemon's roster for Claude Code, and every other pool's seed and
    /// added accounts, through [`crate::cauldron::settings::Settings::adopt_account_ids`].
    /// Called when the face opens and whenever the connection brought
    /// something; it writes only when an old id is found, so once moved it
    /// is a read. A failure is said, masked, never a crash.
    pub fn adopt_account_ids(&mut self) -> usize {
        use crate::cauldron::menu::CLAUDE_CODE;
        let mut by_pool: Vec<(String, Vec<String>)> = Vec::new();
        let roster = self.roster_keys();
        if !roster.is_empty() {
            by_pool.push((CLAUDE_CODE.to_string(), roster));
        }
        for p in &self.dash.pools {
            let mut labels: Vec<String> = p.accounts.clone();
            labels.extend(self.settings.added.iter().filter(|a| a.pool == p.id).map(|a| a.label.clone()));
            by_pool.push((p.id.clone(), labels));
        }
        for a in &self.settings.added {
            if !by_pool.iter().any(|(p, _)| *p == a.pool) {
                by_pool.push((a.pool.clone(), vec![a.label.clone()]));
            } else if let Some((_, l)) = by_pool.iter_mut().find(|(p, _)| *p == a.pool) {
                if !l.contains(&a.label) {
                    l.push(a.label.clone());
                }
            }
        }
        let mut moved = 0;
        for (pool, labels) in by_pool {
            match self.settings.adopt_account_ids(&pool, &labels) {
                Ok(n) => moved += n,
                Err(e) => self.error = Some(masked_text(&format!("carrying account settings to their new ids: {e:#}"))),
            }
        }
        // What it decided that he should know (an old id two accounts
        // shared, a value dropped for a newer one): said, never silent
        // (V1-ACCT-I N1/N2). Masked names only, and once more through the
        // masker in case.
        let notes = std::mem::take(&mut self.settings.adoption_notes);
        if !notes.is_empty() {
            self.notice = Some(masked_text(&notes.join("; ")));
        }
        moved
    }

    /// What daemon account `key` is drawn as: the one masker, told apart
    /// from a twin on the roster that masks the same (V1-ACCT).
    pub fn shown_key(&self, key: &str) -> String {
        let keys = self.roster_keys();
        shown_among(key, keys.iter().map(String::as_str))
    }

    /// Whether account `key` is IN THE POOL, by the daemon's `disabled` cell:
    /// `None` while its row has not arrived.
    pub fn in_pool(&self, key: &str) -> Option<bool> {
        let pool = self.live.pool()?;
        pool.board.cards.iter().find(|c| c.label == key).map(|c| !c.disabled())
    }

    /// What the *in the pool* cell says for `key`: the producer's mark when
    /// the `disabled` cell carries one (consumer §7), else `in` / `out`, else
    /// `loading`.
    pub fn in_pool_words(&self, key: &str) -> String {
        if let Some(mk) = self.live.pool().and_then(|p| p.marks.get(key).and_then(|m| m.get("disabled")).cloned()) {
            return masked_text(&mk.words());
        }
        match self.in_pool(key) {
            Some(true) => "in".into(),
            Some(false) => "out".into(),
            None => "loading".into(),
        }
    }

    /// The account's login, in the pool board's words (`login ok`,
    /// `EXPIRED`, …), or the producer's mark on its `credential` cell.
    pub fn login_words(&self, key: &str) -> String {
        let Some(pool) = self.live.pool() else { return "—".into() };
        if let Some(mk) = pool.marks.get(key).and_then(|m| m.get("credential")) {
            return masked_text(&mk.words());
        }
        pool.board.cards.iter().find(|c| c.label == key).map_or_else(|| "loading".into(), |c| c.slot.badge().0)
    }

    /// The daemon's pressure for `key` (∞ as infinity), when it has one.
    pub fn live_pressure(&self, key: &str) -> Option<f64> {
        let pool = self.live.pool()?;
        let c = pool.board.cards.iter().find(|c| c.label == key)?;
        if c.infinite {
            return Some(f64::INFINITY);
        }
        c.pressure
    }

    /// The confirm said yes: say `enable` or `disable` for `key` to the
    /// daemon. The row moves when the shape does — never here.
    pub(crate) fn send_in_pool(&mut self, key: &str, on: bool) -> Result<String, String> {
        self.live.account(AccountVerb::InPool { account: key.to_string(), on }, IN_POOL_TAG)?;
        Ok(format!("asked the threads daemon to {} {} — the table follows when it does", if on { "put" } else { "take" }, self.shown_key(key)) + if on { " back in the pool" } else { " out of the pool" })
    }

    /// **START A LOGIN** for `account` — a new slot's name (from `+ add
    /// account`) or an existing account's key (its `log in`). #30: the
    /// threads daemon is asked to PREPARE (snapshot the slot, name the
    /// command); this face then runs the login itself ([`Self::account_tick`]).
    pub fn start_login(&mut self, account: &str) {
        let account = account.trim().to_string();
        // #35: an address is case-insensitive and names ONE slot.
        let account = if account.contains('@') { account.to_lowercase() } else { account };
        if let Some(Modal::AddAccount { error, .. }) = &mut self.modal {
            // A NEW account is named by its email address, the one name it
            // has (the daemon accepts the same rule; an existing account's
            // older name still logs in through its own row).
            if !is_address_label(&account) {
                *error = Some(if account.is_empty() {
                    "type the account's email address".into()
                } else {
                    "type the account's email address: it is the account's name (no separate label)".into()
                });
                return;
            }
        }
        // One login at a time in this face: a run still open is ended first,
        // and named to the daemon as the one this replaces (any OTHER
        // live login for the account refuses this one).
        let supersedes = self.end_login_run(true);
        let tag = LOGIN_TAG.fetch_add(1, Ordering::SeqCst);
        let title = format!("Log in {}", self.shown_key(&account));
        match self.live.account(AccountVerb::LoginPrepare { account: account.clone(), supersedes }, tag) {
            Ok(()) => self.modal = Some(Modal::Login { title, stage: LoginStage::Starting, code: LoginCode::default(), tag }),
            Err(why) => self.modal = Some(Modal::Login { title, stage: LoginStage::Done { ok: false, said: format!("not started: {}", crate::pool::model::masked_in(&why, &account)) }, code: LoginCode::default(), tag }),
        }
    }

    /// End the login this face is running, if any: its child is killed (the
    /// whole process group) and, when `cancel`, the daemon is told, so it
    /// puts back whatever landed and drops its snapshot. Returns the session
    /// it ended, if one ran.
    fn end_login_run(&mut self, cancel: bool) -> Option<String> {
        let mut run = self.login_run.take()?;
        run.child.kill();
        if cancel {
            let _ = self.live.account(AccountVerb::LoginCancel { session_id: run.session_id.clone() }, run.tag);
        }
        Some(run.session_id)
    }

    /// Keys while the login modal is open: the code is typed or pasted into
    /// its field, Enter hands it to the login script, Esc leaves — and at
    /// every step before the daemon's verdict, cancels the login.
    pub(crate) fn login_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(Modal::Login { stage, code, .. }) = &mut self.modal else { return };
        match (key.code, stage.clone()) {
            (KeyCode::Esc | KeyCode::Left, LoginStage::Running { .. } | LoginStage::AwaitCode { .. } | LoginStage::Exchanging { .. }) => {
                code.clear();
                self.modal = None;
                self.end_login_run(true);
                self.notice = Some("login cancelled: the login script was stopped, and the threads daemon puts the account back as it was before".into());
            }
            (KeyCode::Esc | KeyCode::Left, LoginStage::Starting) => {
                // `prepare` is still out: its session is cancelled when its
                // reply finds the modal gone (`account_reply`).
                self.modal = None;
                self.notice = Some("login cancelled".into());
            }
            (KeyCode::Esc | KeyCode::Left, LoginStage::Verifying { .. }) => {
                // The script is done; the daemon's check runs to its end
                // either way (a crossed login is still reverted).
                self.modal = None;
                self.login_run = None;
                self.notice = Some("closed; the threads daemon is still checking the login, and the account's row shows the result".into());
            }
            (KeyCode::Esc | KeyCode::Left | KeyCode::Enter | KeyCode::Right, LoginStage::Done { .. }) => {
                self.modal = None;
                self.login_run = None;
            }
            (KeyCode::Enter | KeyCode::Right, LoginStage::AwaitCode { session_id, .. }) => {
                let c = std::mem::take(&mut **code).trim().to_string();
                if c.is_empty() {
                    return;
                }
                let sent = match &mut self.login_run {
                    Some(run) => run.child.send_code(&c),
                    None => Err("the login script is no longer running".into()),
                };
                match sent {
                    Ok(()) => *stage = LoginStage::Exchanging { session_id },
                    Err(why) => {
                        *stage = LoginStage::Done { ok: false, said: format!("not signed in: {why}") };
                        self.end_login_run(true);
                    }
                }
            }
            (KeyCode::Backspace, LoginStage::AwaitCode { .. }) => {
                code.pop();
            }
            (KeyCode::Char('u'), LoginStage::AwaitCode { .. }) if ctrl => code.clear(),
            (KeyCode::Char(ch), LoginStage::AwaitCode { .. }) if !ctrl && code.len() < login_child::MAX_CODE_BYTES => code.push(ch),
            _ => {}
        }
    }

    /// A paste into the login modal: the code field takes it, trimmed.
    /// A paste longer than any code is not taken: it is said, and the
    /// field keeps what it had.
    pub(crate) fn login_paste(&mut self, s: &str) {
        if let Some(Modal::Login { stage: LoginStage::AwaitCode { .. }, code, .. }) = &mut self.modal {
            let s = s.trim();
            if code.len() + s.len() > login_child::MAX_CODE_BYTES {
                self.notice = Some(format!(
                    "that paste is {} KiB, and a sign-in code is under 1 KiB: it was not taken. Paste only the code the sign-in page shows.",
                    s.len().div_ceil(1024)
                ));
                return;
            }
            code.push_str(s);
        }
    }

    /// What the login script has said, its last lines (masked but for the
    /// account's own name), for the modal to show under its step.
    pub fn login_said(&self, n: usize) -> Vec<String> {
        let Some(run) = &self.login_run else { return Vec::new() };
        let own = match &self.modal {
            Some(Modal::Login { title, .. }) => title.strip_prefix("Log in ").unwrap_or("").to_string(),
            _ => String::new(),
        };
        run.child.tail(n).into_iter().map(|l| crate::pool::model::masked_in(&l, &own)).collect()
    }

    /// **WHAT THE DAEMON ANSWERED, AND WHERE THE LOGIN SCRIPT IS**, folded
    /// into the modal (or a notice). Called on every tick; returns how many
    /// things moved.
    pub fn account_tick(&mut self) -> usize {
        let replies = self.live.take_account_replies();
        let mut n = replies.len();
        for r in replies {
            self.account_reply(r);
        }
        n += self.login_child_tick();
        n
    }

    /// Read the login script this face runs, and move the modal with it.
    fn login_child_tick(&mut self) -> usize {
        let (tag, session_id) = match &self.login_run {
            Some(r) => (r.tag, r.session_id.clone()),
            None => return 0,
        };
        let stage = match &self.modal {
            Some(Modal::Login { tag: t, stage, .. }) if *t == tag => stage.clone(),
            _ => {
                // The modal is gone (or another login's): end this one.
                self.end_login_run(true);
                return 1;
            }
        };
        if matches!(stage, LoginStage::Verifying { .. } | LoginStage::Done { .. }) {
            return 0;
        }
        let run = self.login_run.as_mut().expect("checked above");
        let poll = run.child.poll();
        let late = matches!(stage, LoginStage::AwaitCode { .. }) && std::time::Instant::now() >= run.code_by;
        match poll {
            login_child::Poll::Pending if late => {
                let secs = self.login_bounds.code.as_secs();
                let within = if secs >= 120 { format!("{} minutes", secs / 60) } else { format!("{secs} seconds") };
                self.end_login_run(true);
                self.set_login_stage(LoginStage::Done { ok: false, said: format!("timed out waiting for the code: none was pasted within {within}, so the login script was stopped and the login cancelled. Log in again when ready.") });
                1
            }
            login_child::Poll::Pending => 0,
            login_child::Poll::Url(url) => {
                self.set_login_stage(LoginStage::AwaitCode { session_id, url });
                1
            }
            login_child::Poll::Exited(code) => {
                let shown = code.map_or_else(|| "by a signal".to_string(), |c| c.to_string());
                let printed = self.login_run.as_ref().is_some_and(|r| r.child.printed_url());
                let note = if matches!(stage, LoginStage::Running { .. }) && !printed {
                    format!("the login script stopped before it printed the sign-in address (exit {shown})")
                } else if code == Some(0) {
                    String::new()
                } else if matches!(stage, LoginStage::Exchanging { .. }) {
                    format!("the login script exited {shown} after the code was pasted")
                } else {
                    format!("the login script exited {shown} before a code was pasted")
                };
                self.settle_login(tag, session_id, code, note);
                1
            }
            login_child::Poll::TimedOut(why) => {
                self.settle_login(tag, session_id, None, why);
                1
            }
        }
    }

    fn set_login_stage(&mut self, next: LoginStage) {
        if let Some(Modal::Login { stage, .. }) = &mut self.modal {
            *stage = next;
        }
    }

    /// The script is done (or was stopped): ask the daemon for its verdict.
    fn settle_login(&mut self, tag: u64, session_id: String, exit_code: Option<i32>, note: String) {
        if let Some(run) = &mut self.login_run {
            run.note = note;
        }
        self.set_login_stage(LoginStage::Verifying { session_id: session_id.clone() });
        if let Err(why) = self.live.account(AccountVerb::LoginSettle { session_id, exit_code }, tag) {
            self.set_login_stage(LoginStage::Done { ok: false, said: format!("the login script finished, but the threads daemon could not be asked to check it: {why}. The daemon checks it on its own when its hold expires.") });
        }
    }

    fn account_reply(&mut self, r: AccountReply) {
        if r.tag == IN_POOL_TAG {
            if let Err(why) = r.result {
                self.error = Some(format!("the in-pool switch was refused: {}", masked_text(&why)));
            }
            return;
        }
        let current = matches!(&self.modal, Some(Modal::Login { tag, .. }) if *tag == r.tag);
        if !current {
            // He left this login: a session the daemon opened for it after
            // he did is cancelled, so nothing is left holding a login open.
            if r.verb == "prepare" {
                if let Some(session_id) = r.result.as_ref().ok().and_then(|p| p.get("session_id")).and_then(Value::as_str) {
                    let _ = self.live.account(AccountVerb::LoginCancel { session_id: session_id.to_string() }, r.tag);
                }
            }
            return;
        }
        let Some(Modal::Login { title, .. }) = &self.modal else { return };
        // The account's own name, kept in full in the daemon's words (#35
        // round 2): only ANOTHER address in them is masked.
        let own = title.strip_prefix("Log in ").unwrap_or("").to_string();
        let masked_text = |t: &str| crate::pool::model::masked_in(t, &own);
        let next = match (r.verb, r.result) {
            ("prepare", Ok(p)) => {
                let session_id = p.get("session_id").and_then(Value::as_str).unwrap_or("").to_string();
                match login_child::LoginCommand::from_prepare(&p) {
                    Err(why) if session_id.is_empty() => LoginStage::Done { ok: false, said: format!("the threads daemon prepared no login ({why})") },
                    Err(why) => {
                        let _ = self.live.account(AccountVerb::LoginCancel { session_id }, r.tag);
                        LoginStage::Done { ok: false, said: format!("not started: {why}") }
                    }
                    Ok(cmd) => match login_child::LoginChild::spawn_with(&cmd, self.login_bounds.url, self.login_bounds.exchange, &self.login_env) {
                        Err(why) => {
                            let _ = self.live.account(AccountVerb::LoginCancel { session_id }, r.tag);
                            LoginStage::Done { ok: false, said: format!("not started: {}", masked_text(&why)) }
                        }
                        Ok(child) => {
                            // ONE SOURCE: the daemon's hold. The code is
                            // waited for until the hold, less the whole
                            // exchange and a minute, so every wait of this
                            // face ends inside the hold.
                            let held = p.get("expires_in_secs").and_then(Value::as_u64).map(std::time::Duration::from_secs).unwrap_or(crate::cauldron::accounts::DEFAULT_HOLD);
                            let wait = self.login_bounds.code.min(code_wait_within(held, self.login_bounds.exchange));
                            self.login_run = Some(LoginRun { tag: r.tag, session_id: session_id.clone(), child, code_by: std::time::Instant::now() + wait, note: String::new() });
                            LoginStage::Running { session_id, command: cmd.shown() }
                        }
                    },
                }
            }
            ("prepare", Err(why)) if why.starts_with(crate::seam::commands::UNKNOWN_METHOD_PREFIX) => LoginStage::Done { ok: false, said: OLD_DAEMON.into() },
            ("prepare", Err(why)) => LoginStage::Done { ok: false, said: format!("the threads daemon did not prepare the login: {}", masked_text(&why)) },
            ("settle", Ok(p)) => {
                let note = self.login_run.as_ref().map(|r| r.note.clone()).unwrap_or_default();
                let said = self.login_said(8);
                self.login_run = None;
                if p.get("ok").and_then(Value::as_bool) == Some(true) {
                    let who = p.get("identity").and_then(Value::as_str).map(|e| format!(" as {}", masked_text(e))).unwrap_or_default();
                    LoginStage::Done { ok: true, said: format!("signed in{who}: the threads daemon checked it with the server. The account is listed here when the daemon lists it.") }
                } else {
                    let daemon = p.get("refused").and_then(Value::as_str).or(p.get("output").and_then(Value::as_str)).map(|t| masked_text(t)).unwrap_or_else(|| "the login did not complete".into());
                    let mut out = String::from("not signed in: ");
                    if !note.is_empty() {
                        out.push_str(&masked_text(&note));
                        out.push_str(". ");
                    }
                    out.push_str("The threads daemon: ");
                    out.push_str(&daemon);
                    if !said.is_empty() && !note.contains("The last it said") {
                        out.push_str("\nThe login script's last lines:\n");
                        out.push_str(&said.join("\n"));
                    }
                    LoginStage::Done { ok: false, said: out }
                }
            }
            ("settle", Err(why)) => {
                self.login_run = None;
                LoginStage::Done { ok: false, said: format!("the login script finished, but the threads daemon's check did not answer: {}. The daemon still checks this login when its hold ends, and puts the slot back if it is not the right account; the account's row then shows the result.", masked_text(&why)) }
            }
            (_, _) => return,
        };
        if let Some(Modal::Login { stage, .. }) = &mut self.modal {
            *stage = next;
        }
    }
}

/// How long the modal waits for a pasted code before it ends the login, at
/// most: the daemon's own hold decides ([`code_wait_within`]).
pub const CODE_WAIT: std::time::Duration = std::time::Duration::from_secs(11 * 60);

/// The daemon's hold when its reply names none (its `SESSION_TTL`).
pub const DEFAULT_HOLD: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// **THE CODE WAIT, INSIDE THE HOLD**: the hold, less the whole
/// exchange and a minute's margin, so a code pasted at the last moment still
/// finishes its exchange (and is settled) while the daemon holds the login.
pub fn code_wait_within(hold: std::time::Duration, exchange: std::time::Duration) -> std::time::Duration {
    hold.saturating_sub(exchange).saturating_sub(std::time::Duration::from_secs(60))
}

/// What a face says when the daemon is older than it (#30): it serves no
/// `accounts/login/prepare`.
pub const OLD_DAEMON: &str = "not started: this threads daemon is older than this interface. It does not offer accounts/login/prepare, so it cannot hand the login to this interface (older daemons run the login themselves, without a terminal: issue #30). Upgrade threads to the same release (re-run the installer with --replace-running), or log in from a terminal with `claude-accounts login <address>`.";


/// **An account name that is an email address** (#35), by the rule the
/// threads daemon and the helper scripts share (`accounts::is_address_label`):
/// lowercase `local@domain.tld`, `[a-z0-9._%+-]` before the `@`, `[a-z0-9-]`
/// labels after it, at most 254 characters, no `..`, the local part neither
/// starting nor ending with `.`.
pub fn is_address_label(name: &str) -> bool {
    if name.is_empty() || name.len() > 254 || name.contains("..") {
        return false;
    }
    let Some((local, domain)) = name.split_once('@') else { return false };
    let local_ok = !local.is_empty()
        && !local.starts_with('.')
        && !local.ends_with('.')
        && local.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'%' | b'+' | b'-'));
    let labels: Vec<&str> = domain.split('.').collect();
    local_ok && labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')))
}

#[cfg(test)]
mod address_label_tests {
    use super::is_address_label;

    #[test]
    fn the_same_rule_as_the_daemon() {
        for good in ["ann@example.com", "a.b+tag@mail.example.co", "x_y-z%1@a-b.example"] {
            assert!(is_address_label(good), "{good}");
        }
        for bad in ["", "work", "Ann@example.com", "ann@example", "@example.com", ".ann@example.com", "ann.@example.com", "a..b@example.com", "ann@exa_mple.com", "a@b@example.com", "ann@example.com/x"] {
            assert!(!is_address_label(bad), "{bad}");
        }
    }
}
