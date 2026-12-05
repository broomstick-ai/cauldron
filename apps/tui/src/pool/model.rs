//! The pool board's held state and its projection into cards.
//!
//! [`Fold`] holds what the daemon's shapes said, frame by frame — the same
//! fold the Python board's `shapes.py::ShapeMirror` performs: `op: read`
//! replaces one key's row (a keyless `read` with `epoch.state: dead` is the
//! death notice), `op: live` applies a `row` / `gone` / `transition` /
//! `shared` event. Nothing here touches a file or a socket.
//!
//! [`project`] turns the two folds the board subscribes to (`accounts` and
//! `threads/non-idle`) into [`Board`], the only thing the view draws.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::Value;
use shapewire::subtree::{is_active, Rollup};

/// **THE MASKER** (V1-CLEAN1 F1, V1-CLEAN2 B1): an address (anything holding
/// `@`) masked to the first character of each side, `p•••@e•••`; a key that
/// is not an address is returned as it is.
///
/// **Where it is still used, and why** (#35). It was made the one
/// way an account key reached any screen, dump or log, when account keys
/// first became addresses (V1.5's inspection, F1). Since 0.1.18 an account's
/// address IS its one name, so the face draws the name in full
/// ([`shown_among`]) wherever it names the account. The mask stays where it
/// was meant to protect an address from leaving the screen it belongs to:
/// * an account's **id** (`menu::account_id`, the slug of this plus a keyed
///   digest): the id is a settings key, a `--settings` path and a file
///   name, so it must never carry the address (unchanged, so no stored
///   setting moves);
/// * **prose the face did not write** ([`masked_text`]: a daemon's refusal,
///   a tool's stderr, a shape's dead reason): it can name an address that is
///   not this account's — the other identity of a crossed login, the
///   machine's login — and is the text most often copied into a report;
///   the account's own name in it is kept ([`masked_in`]).
pub fn shown_name(key: &str) -> String {
    match key.split_once('@') {
        None => key.to_string(),
        Some((local, domain)) => {
            let first = |s: &str| s.chars().next().map_or(String::new(), |c| c.to_string());
            format!("{}•••@{}•••", first(local), first(domain))
        }
    }
}

/// `text`, prose the face did not write about account `key` (a daemon's
/// refusal, a tool's stderr), with the account's own name kept in full (it
/// is the name the face draws, #35) and every OTHER address in it masked
/// ([`masked_text`]).
pub fn masked_in(text: &str, key: &str) -> String {
    if key.is_empty() {
        return masked_text(text);
    }
    text.split(key).map(masked_text).collect::<Vec<_>>().join(key)
}

/// `text` with every ADDRESS in it drawn through [`shown_name`] — for prose
/// that may quote an address the face does not know the key of (a daemon's
/// refusal, a producer's pending mark). An address is a run of the
/// characters an address is written with (letters, digits, `._%+-`) holding
/// one `@` with something on both sides; whatever surrounds it — a method
/// path's `/`, brackets, a sentence's full stop — is kept, and a name the
/// masker already drew (`a•••@e•••`) is left as it is. V1-ACCT: this replaced
/// V1.6's second masker (`accounts::mask_emails`, `a…@e….com`); the format
/// is [`shown_name`]'s alone.
pub fn masked_text(text: &str) -> String {
    let addr = |c: char| c.is_alphanumeric() || "._%+-@".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        // A trailing `.` or `-` ends a sentence, not an address.
        let core_len = run.trim_end_matches(['.', '-']).len();
        let (core, tail) = run.split_at(core_len);
        match core.split_once('@') {
            Some((l, d)) if !l.is_empty() && !d.is_empty() => {
                out.push_str(&shown_name(core));
                out.push_str(tail);
            }
            _ => out.push_str(run),
        }
        run.clear();
    };
    for c in text.chars() {
        if addr(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// **THE PRE-SALT DIGEST** (V1-CLEAN2 to V1-ACCT): FNV-1a, 64-bit, over the
/// key alone. It is kept ONLY so that settings written under the ids it made
/// are found and moved (`menu::legacy_account_ids`). Nothing is drawn or
/// stored from it any more: anyone could compute it from a guessed address
/// and confirm the guess against a tag on screen or an id on disk
/// (V1-ACCT-I N3).
pub fn unsalted_digest(key: &str) -> u64 {
    key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The six hex digits of [`unsalted_digest`] an account id carried before
/// V1-ACCT2: read-migration only.
pub fn unsalted_digest_hex(key: &str) -> String {
    format!("{:06x}", unsalted_digest(key) & 0xff_ffff)
}

/// **A KEY'S DIGEST, KEYED BY THIS INSTALL'S SECRET** (V1-ACCT2, V1-ACCT-I
/// N3): SipHash-2-4 under the 128-bit key of [`install_key`]. Stable across
/// runs on one install (the key is stored beside the settings it keys), and
/// meaningless without the key, so a tag on screen or an id in
/// `settings.toml` can no longer be checked against a guessed address. Its
/// low 24 bits, as six hex digits, are the tail of an address-keyed
/// account's id (`cauldron::menu::account_id`) and the source of
/// [`shown_among`]'s disambiguator — so both say the same thing.
pub fn key_digest(key: &str) -> u64 {
    use std::hash::Hasher;
    let (k0, k1) = install_key::get();
    #[allow(deprecated)] // std's SipHasher is SipHash-2-4 with a caller's key: exactly what is wanted here.
    let mut h = std::hash::SipHasher::new_with_keys(k0, k1);
    h.write(key.as_bytes());
    h.finish()
}

/// The six hex digits of [`key_digest`] an account id carries.
pub fn digest_hex(key: &str) -> String {
    format!("{:06x}", key_digest(key) & 0xff_ffff)
}

/// **THIS INSTALL'S DIGEST KEY** (V1-ACCT2): 128 random bits in
/// `<data>/shared/tui/install.key` — beside the global `settings.toml` and
/// `accounts.json` whose ids it keys — written (0600, temp then hard link,
/// so the first face to write one wins) the first time a face that may write
/// opens its settings there, and read on every open after.
///
/// One key per PROCESS: the first install a process binds is the one every
/// digest in it uses, and an install directory with no key yet that the
/// same process opens later is given that key (so the ids this process
/// writes there are ids that directory's key makes). Before any bind (the
/// standalone pool board with no environment, a `--dump`, a unit test) the
/// key is a random one held in memory only; a bind that creates the file
/// writes THAT key, so a digest drawn before the bind still holds.
///
/// **IT FAILS SAFE** (V1-ACCT3, V1-ACCT2-I N-a/N-b/N-c). An id is never
/// drawn from an unsalted digest, and a key is never swapped silently:
///
/// - **N-a, another install's key.** A process bound to install A that
///   opens install B holding a DIFFERENT key gets [`KeyError::OtherInstall`]
///   and keeps A's key: B's settings open read-only and the user is told, rather
///   than ids made with A's key being written into B. The same holds when
///   another face creates B's key between this one's read and its write.
/// - **N-b, a lost or unreadable key.** A key file that cannot be read
///   ([`KeyError::Unreadable`]) or is not a key ([`KeyError::Corrupt`]) is
///   never rewritten; and a key that is MISSING where one was made
///   ([`MARKER`] says so) is [`KeyError::Lost`], never silently replaced.
///   Either way the settings open read-only with a notice: what the user switched
///   off under the old key would otherwise read on again, and anything
///   written would be keyed by a key no later open can reproduce.
/// - **N-c, digests drawn before the bind.** A process that drew a digest
///   under its temporary key and then binds an install with a different key
///   adopts the install's key (the right one) and returns [`Bind::Redrew`],
///   so the caller says that ids drawn before changed.
pub mod install_key {
    use std::path::{Path, PathBuf};
    use std::sync::RwLock;

    /// The file's name, in the global settings directory.
    pub const FILE: &str = "install.key";
    /// Written beside [`FILE`] once a key is bound there: a key file missing
    /// while this exists was LOST, not never made. Holds no key material.
    pub const MARKER: &str = "install.key.made";

    /// What a [`bind`] did.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Bind {
        /// The directory's key was read (or is the one this process holds).
        Read,
        /// The directory had no key: this process's was written there.
        Created,
        /// The directory's key was adopted, and digests drawn before it under
        /// the temporary key no longer hold (N-c).
        Redrew,
        /// Nothing to bind: no key there, and this face may not write one.
        Unbound,
    }

    /// Why an install's key could not be bound. The process keeps the key
    /// it had; the caller opens that install read-only and says so. No
    /// variant carries key material.
    #[derive(Debug)]
    pub enum KeyError {
        /// N-a: this process holds another install's key.
        OtherInstall(PathBuf),
        /// N-b: the file is there and could not be read.
        Unreadable(PathBuf, std::io::Error),
        /// N-b: the file is there and is not a key.
        Corrupt(PathBuf),
        /// N-b: a key was made here and the file is gone.
        Lost(PathBuf),
        /// No key was there and writing one failed.
        Write(PathBuf, std::io::Error),
    }

    impl std::fmt::Display for KeyError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::OtherInstall(p) => write!(f, "{} is another install's account-id key than the one this face opened first", p.display()),
                Self::Unreadable(p, e) => write!(f, "the account-id key {} cannot be read ({})", p.display(), e.kind()),
                Self::Corrupt(p) => write!(f, "the account-id key {} is not a key", p.display()),
                Self::Lost(p) => write!(f, "the account-id key {} is missing although one was made there (remove {} to start a new key; settings saved under the old one stay unread)", p.display(), p.with_file_name(MARKER).display()),
                Self::Write(p, e) => write!(f, "the account-id key {} could not be written ({})", p.display(), e.kind()),
            }
        }
    }

    impl std::error::Error for KeyError {}

    /// One process's key: the global [`get`] / [`bind`] are this behind a
    /// lock. Public so its rules can be driven without the process-wide one.
    #[derive(Debug, Default)]
    pub struct KeyState {
        key: Option<(u64, u64)>,
        /// The key came from (or was written to) an install's file.
        bound: bool,
        /// A digest was drawn under the key while it was not bound.
        drawn: bool,
        /// Every directory bound in this process: each held the process's
        /// key when it was bound (V1-ACCT5).
        dirs: Vec<PathBuf>,
    }

    fn random() -> (u64, u64) {
        let b = uuid::Uuid::new_v4().into_bytes();
        let c = uuid::Uuid::new_v4().into_bytes();
        // A v4 uuid fixes 6 of its 128 bits: two of them, xor-folded, leave
        // every bit of the key random.
        let lo = u64::from_le_bytes(b[..8].try_into().expect("8")) ^ u64::from_le_bytes(c[8..].try_into().expect("8")).rotate_left(7);
        let hi = u64::from_le_bytes(b[8..].try_into().expect("8")) ^ u64::from_le_bytes(c[..8].try_into().expect("8")).rotate_left(13);
        (lo, hi)
    }

    fn parse(text: &str) -> Option<(u64, u64)> {
        let t = text.trim();
        if t.len() != 32 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some((u64::from_str_radix(&t[..16], 16).ok()?, u64::from_str_radix(&t[16..], 16).ok()?))
    }

    /// The key in `path`: `None` when there is no file.
    fn read(path: &Path) -> Result<Option<(u64, u64)>, KeyError> {
        match std::fs::read_to_string(path) {
            Ok(t) => parse(&t).map(Some).ok_or_else(|| KeyError::Corrupt(path.to_path_buf())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(KeyError::Unreadable(path.to_path_buf(), e)),
        }
    }

    fn write(path: &Path, k: (u64, u64)) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension(format!("key.tmp-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(&tmp)?;
            f.write_all(format!("{:016x}{:016x}\n", k.0, k.1).as_bytes())?;
            f.sync_all()?;
        }
        // Never over a key another face wrote first: the first one stays.
        let r = std::fs::hard_link(&tmp, path);
        let _ = std::fs::remove_file(&tmp);
        r
    }

    /// Say, beside the key, that one was made here (best effort: without it
    /// a later loss is only as loud as before).
    fn mark(dir: &Path) {
        let m = dir.join(MARKER);
        if !m.exists() {
            if let Err(e) = std::fs::write(&m, "an account-id key was made in this directory; see install.key\n") {
                tracing::warn!(error = %e.kind(), "could not mark the install's key as made");
            }
        }
    }

    impl KeyState {
        pub fn new() -> Self {
            Self::default()
        }

        /// The key every digest uses now.
        pub fn get(&mut self) -> (u64, u64) {
            if !self.bound {
                self.drawn = true;
            }
            *self.key.get_or_insert_with(random)
        }

        /// **BIND THE INSTALL IN `dir`** (the global settings directory):
        /// read its key, or — when `create` and it has none — write one (this
        /// process's). On `Err` nothing changed: the process keeps its key
        /// and the file is left as it was.
        pub fn bind(&mut self, dir: &Path, create: bool) -> Result<Bind, KeyError> {
            let path = dir.join(FILE);
            let on_disk = match read(&path)? {
                Some(k) => k,
                None if dir.join(MARKER).exists() => return Err(KeyError::Lost(path)),
                None if !create => return Ok(Bind::Unbound),
                None => {
                    // The key this process has used so far, if any: ids it
                    // drew before this bind stay the ids it writes.
                    let k = *self.key.get_or_insert_with(random);
                    match write(&path, k) {
                        Ok(()) => {
                            self.bound = true;
                            self.dirs.push(dir.to_path_buf());
                            mark(dir);
                            return Ok(Bind::Created);
                        }
                        // Another face wrote one between the read and the
                        // link: that one is the install's, judged as read.
                        Err(_) if path.exists() => read(&path)?.ok_or_else(|| KeyError::Lost(path.clone()))?,
                        Err(e) => return Err(KeyError::Write(path, e)),
                    }
                }
            };
            let had = self.key;
            if self.bound && had != Some(on_disk) {
                return Err(KeyError::OtherInstall(path));
            }
            let redrew = !self.bound && self.drawn && had.is_some_and(|k| k != on_disk);
            self.key = Some(on_disk);
            self.bound = true;
            if !self.dirs.iter().any(|d| d == dir) {
                self.dirs.push(dir.to_path_buf());
            }
            if create {
                mark(dir);
            }
            Ok(if redrew { Bind::Redrew } else { Bind::Read })
        }

        /// This process bound `dir` before, so the key it digests with is
        /// the one `dir` held then: the ids saved there are the ids it draws,
        /// even if `dir`'s key is unusable now (V1-ACCT5).
        pub fn has_bound(&self, dir: &Path) -> bool {
            self.dirs.iter().any(|d| d == dir)
        }
    }

    static STATE: RwLock<KeyState> = RwLock::new(KeyState { key: None, bound: false, drawn: false, dirs: Vec::new() });

    /// The key every digest in this process uses now.
    pub fn get() -> (u64, u64) {
        {
            let g = STATE.read().unwrap_or_else(|e| e.into_inner());
            if let (Some(k), true) = (g.key, g.bound || g.drawn) {
                return k;
            }
        }
        STATE.write().unwrap_or_else(|e| e.into_inner()).get()
    }

    /// [`KeyState::bind`] on this process's key.
    pub fn bind(dir: &Path, create: bool) -> Result<Bind, KeyError> {
        STATE.write().unwrap_or_else(|e| e.into_inner()).bind(dir, create)
    }

    /// [`KeyState::has_bound`] on this process's key.
    pub fn has_bound(dir: &Path) -> bool {
        STATE.read().unwrap_or_else(|e| e.into_inner()).has_bound(dir)
    }
}

/// **AN ACCOUNT'S NAME AS THE FACE DRAWS IT: THE KEY, IN FULL** (#35 round
/// 2, N3). An account named by its address has that address as its one
/// name, and two addresses are told apart by themselves. (Until 0.1.18 this
/// drew [`shown_name`]'s mask, told apart from a twin that masked the same
/// by a digest suffix, `c•••@b••• ·d64`; `keys` is what that compared
/// against, kept so every caller stays as it was.)
pub fn shown_among<'a>(key: &str, keys: impl IntoIterator<Item = &'a str>) -> String {
    let _ = keys;
    key.to_string()
}

/// The masked form [`shown_among`] drew before 0.1.18, still used where a
/// mask is meant (an id's slug); not a name.
#[allow(dead_code)]
fn masked_among<'a>(key: &str, keys: impl IntoIterator<Item = &'a str>) -> String {
    let shown = shown_name(key);
    if shown == key {
        return shown;
    }
    let twins: Vec<String> = keys.into_iter().filter(|k| *k != key && shown_name(k) == shown).map(digest_hex).collect();
    if twins.is_empty() {
        return shown;
    }
    let mine = digest_hex(key);
    let n = (3..=6).find(|&n| twins.iter().all(|t| t[..n] != mine[..n])).unwrap_or(6);
    format!("{shown} ·{}", &mine[..n])
}

/// The shapes this board reads. Nothing else is subscribed and no read
/// request is ever sent (board-rebuild.md §1: "no new ways to request data").
pub const ACCOUNTS: &str = "accounts";
pub const NON_IDLE: &str = "threads/non-idle";
/// The one key of `threads/non-idle`.
pub const FLEET: &str = "fleet";
/// **KEYED, FOR EVERY ROSTER THREAD AND EVERY PARENT ONE NAMES** (TUI-P1d).
/// Two cells are read off it: `rolled`, the daemon's status rolled up over
/// the thread's whole subtree (R9.TS1) — the ONE source of a card's status, the
/// same cell the thread view reads — and `status.detail`, the daemon's reason
/// a parked thread is parked (`threads/non-idle` dropped `detail` on purpose,
/// a paragraph on every export).
pub const THREADS: &str = "threads";
/// **KEYED, FOR NAMES** — every roster thread and every parent a roster
/// thread names. A hash id is never drawn (DIR-16); a name not yet read is
/// `a thread`.
pub const SUMMARY: &str = "threads/summary";

/// One shape's held state.
#[derive(Debug, Clone, Default)]
pub struct Fold {
    pub name: String,
    pub rows: BTreeMap<String, Value>,
    pub shared: Value,
    /// True once any `op: read` for a key arrived.
    pub exported: bool,
    /// `Some(reason)` once the producer said the shape task died. The rows are
    /// KEPT (a board that empties itself on a dead fold looks like a pool whose
    /// accounts all went away); the view marks them last-known.
    pub dead: Option<String>,
    pub last_frame_at: Option<DateTime<Utc>>,
}

impl Fold {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), shared: Value::Null, ..Default::default() }
    }

    /// Apply one wire frame. Returns true if anything a reader can see moved.
    /// A frame for another shape is ignored, not an error.
    pub fn on_frame(&mut self, f: &Value) -> bool {
        if f["type"] != "shape" || f["shape"].as_str() != Some(self.name.as_str()) {
            return false;
        }
        if f["epoch"]["state"] == "dead" {
            self.dead = Some(
                // Daemon prose: masked before it is held (V1-ACCT-I N5).
                masked_text(f["epoch"]["dead_reason"].as_str().unwrap_or("the shape task died")),
            );
        } else if f["epoch"]["state"] == "known" {
            self.dead = None;
        }
        match f["op"].as_str() {
            Some("read") => {
                self.stamp(&f["as_of"]);
                if let Some(s) = f.get("shared").filter(|s| s.is_object()) {
                    self.shared = s.clone();
                }
                if let Some(k) = f["key"].as_str() {
                    let row = if f["row"].is_object() { f["row"].clone() } else { Value::Null };
                    self.rows.insert(k.to_string(), row);
                    self.exported = true;
                }
                // A `rows` map (detail=rows exports) carries several keys at once.
                if let Some(rows) = f["rows"].as_object() {
                    for (k, r) in rows {
                        self.rows.insert(k.clone(), r.clone());
                    }
                    self.exported = true;
                }
                true
            }
            Some("live") => {
                self.stamp(&f["at"]);
                let ev = &f["event"];
                let key = f["key"].as_str();
                match (ev["kind"].as_str(), key) {
                    (Some("shared"), _) => {
                        if ev["shared"].is_object() {
                            self.shared = ev["shared"].clone();
                        }
                        true
                    }
                    (Some("row"), Some(k)) if ev["row"].is_object() => {
                        self.rows.insert(k.to_string(), ev["row"].clone());
                        true
                    }
                    (Some("gone"), Some(k)) => self.rows.remove(k).is_some(),
                    (Some("transition"), Some(k)) => {
                        let (Some(cell), true) = (ev["cell"].as_str(), ev["item"].is_object())
                        else {
                            return false;
                        };
                        let Some(row) = self.rows.get_mut(k).and_then(|r| r.as_object_mut())
                        else {
                            return false;
                        };
                        let mut item = ev["item"].clone();
                        if item.get("at").is_none() {
                            item["at"] = f["at"].clone();
                        }
                        let list = row.entry(cell.to_string()).or_insert(Value::Array(vec![]));
                        if !list.is_array() {
                            *list = Value::Array(vec![]);
                        }
                        list.as_array_mut().unwrap().push(item);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn stamp(&mut self, v: &Value) {
        if let Some(t) = v.as_str().and_then(parse_ts) {
            self.last_frame_at = Some(t);
        }
    }
}

pub fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

/// A timestamp field that may be RFC 3339 text or epoch milliseconds.
fn ts(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::String(s) => parse_ts(s),
        Value::Number(n) => n.as_i64().and_then(DateTime::from_timestamp_millis),
        _ => None,
    }
}

/// The login slot's state, `credential.slot_state` on the `accounts` shape
/// (`SlotHealth`, threads `accounts.rs`). Typed so that the view cannot draw a
/// wiped slot with the live slot's words: there is one match, in
/// [`Slot::badge`], and no string passes through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Live,
    NoLogin,
    Wiped,
    Stranded,
    Expired,
    CloneOf(String),
    /// The credential cell is not known yet, or carries a value this face
    /// does not recognise. Drawn as `?`, never as live.
    Unknown,
}

impl Slot {
    pub fn from_credential(c: &Value) -> Self {
        match c["slot_state"].as_str() {
            Some("live") => Slot::Live,
            Some("no-login") => Slot::NoLogin,
            Some("wiped") => Slot::Wiped,
            Some("stranded") => Slot::Stranded,
            Some("expired") => Slot::Expired,
            Some("clone-of") => Slot::CloneOf(
                c["clone_of"].as_str().or(c["of"].as_str()).unwrap_or("?").to_string(),
            ),
            _ => Slot::Unknown,
        }
    }

    /// The badge word and whether it is an alarm (red/amber) or fine.
    pub fn badge(&self) -> (String, Tone) {
        match self {
            Slot::Live => ("login ok".into(), Tone::Good),
            Slot::NoLogin => ("NO LOGIN".into(), Tone::Warn),
            Slot::Wiped => ("WIPED".into(), Tone::Bad),
            Slot::Stranded => ("STRANDED".into(), Tone::Bad),
            Slot::Expired => ("EXPIRED".into(), Tone::Bad),
            Slot::CloneOf(of) => (format!("CLONE of {of}"), Tone::Bad),
            Slot::Unknown => ("login ?".into(), Tone::Muted),
        }
    }

    /// The board-warning note for an ENABLED account in a bad login state.
    pub fn warning(&self) -> Option<(&'static str, Tone)> {
        match self {
            Slot::Wiped => Some(("login was WIPED — sign it in again", Tone::Bad)),
            Slot::Stranded => Some(("login is STRANDED — its slot lost the credential", Tone::Bad)),
            Slot::Expired => Some(("login has EXPIRED — sign it in again", Tone::Bad)),
            Slot::NoLogin => Some(("has no login yet", Tone::Warn)),
            Slot::CloneOf(_) => Some(("login is a clone of another slot", Tone::Bad)),
            Slot::Live | Slot::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Bad,
    Muted,
    Plain,
}

/// One quota axis reading from `row.gauge.<axis>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Gauge {
    pub axis: String,
    /// 0–100, as the daemon publishes it. `None` = no reading on this axis.
    pub pct: Option<f64>,
    pub resets_at: Option<DateTime<Utc>>,
    pub confidence: Option<f64>,
}

/// The axes drawn, in order, and the label each is drawn with.
pub const AXES: &[(&str, &str)] =
    &[("session", "session"), ("weekly-all", "weekly"), ("weekly-fable", "fable")];

/// Disabled is independent of everything else on the card (board-rebuild.md
/// §1): a disabled account is OUT of the pool and its card collapses to one
/// line. The variant carries only what that line draws, so a disabled card
/// has no gauges to rank by construction.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    Enabled,
    Disabled { at: Option<DateTime<Utc>>, note: Option<String> },
}

/// A thread homed on an account — the `threads/non-idle` roster entry whose
/// `account` is this card.
#[derive(Debug, Clone, PartialEq)]
pub struct Homed {
    pub id: String,
    pub state: String,
    pub executing: bool,
    pub queued: u64,
    /// **THE THREAD THAT SPAWNED THIS ONE**, off the roster row's `parent_id`.
    /// `None` is a root — or a daemon too old to say, which reads the same.
    pub parent_id: Option<String>,
    /// When it entered this state (`since`).
    pub since: Option<DateTime<Utc>>,
    /// Its name, off `threads/summary`; `None` until that row is read.
    pub name: Option<String>,
    /// The parent's name, when it has a parent and the name has been read.
    pub parent_name: Option<String>,
    /// `status.detail` off the keyed `threads` row — WHY it is parked. Read
    /// only for parked entries.
    pub detail: Option<String>,
    /// Every ancestor, nearest first, off the roster row (R9.UI1).
    pub ancestors: Vec<String>,
    /// **THE STATUS THIS THREAD SHOWS** — read, never computed (TUI-P1d,
    /// TC-12): its own when it is active itself, else `active` when the
    /// daemon's `rolled.status` says so, else its own word. Exactly the rule
    /// the thread view's `Store::subtree_rollup` reads after TUI-P1c, so the
    /// board and the thread view cannot disagree. No `rolled` cell held yet is
    /// its own word. There is no parked rollup: an error does not roll up
    /// (R9.TS1).
    pub rollup: Rollup,
    /// The same reading for its PARENT, which is usually not on the roster (a
    /// parent waiting on children is idle) — what the parent line draws.
    pub parent_rollup: Option<Rollup>,
}

impl Homed {
    /// The name to draw: the summary's title, else `a thread`. Never the id.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| "a thread".to_string())
    }
}

/// The key the threads daemon gives local inference in its `accounts` shape
/// (its wire and stored spelling). Local inference is where a thread runs,
/// not an account: every reader of that shape drops this key.
pub const LOCAL_LABEL: &str = "local";

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub label: String,
    pub standing: Standing,
    pub slot: Slot,
    /// `credential.is_live_login`: this account IS the machine's login.
    pub is_live_login: bool,
    pub registered: Option<bool>,
    pub gauges: Vec<Gauge>,
    pub limit_until: Option<DateTime<Utc>>,
    pub limit_prose: Option<String>,
    pub not_answering: Option<String>,
    pub share: Option<f64>,
    pub pressure: Option<f64>,
    /// **∞ PRESSURE** (R9.PR1): the daemon's `pressure` blob says
    /// `infinite: true` with `pressure: null` — the final 60 s before the
    /// weekly reset with room left under the cap. Placement ranks it FIRST, so
    /// the card says `∞`, never nothing and never unranked.
    pub infinite: bool,
    pub unranked_reason: Option<String>,
    pub login_expires: Option<DateTime<Utc>>,
    pub homed: Vec<Homed>,
    /// What the card is drawn under: [`shown_among`] its board's other keys
    /// (V1-ACCT) — set by [`project`], never the raw key.
    pub shown: String,
}

impl Card {
    /// **THE NAME A CARD IS DRAWN UNDER — NEVER A RAW EMAIL** (V1-CLEAN1,
    /// V1.5-I F1). `label` is the `accounts` ROW KEY, and the producer's
    /// account id IS its email (`services/threads/src/accounts.rs`, "R12.1 —
    /// AN ACCOUNT IS ITS EMAIL"); once R12.2 rekeys the rows, the key is an
    /// address. `label` stays the key every action is sent with; what is
    /// DRAWN goes through [`shown_name`].
    pub fn title(&self) -> String {
        self.shown.clone()
    }
    pub fn disabled(&self) -> bool {
        matches!(self.standing, Standing::Disabled { .. })
    }
    pub fn running(&self) -> usize {
        self.homed.iter().filter(|h| h.executing).count()
    }
    pub fn retrying(&self) -> usize {
        self.homed.iter().filter(|h| h.state == "retrying").count()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub running: usize,
    /// Of `running`, how many are managed subagents (have a parent).
    pub running_sub: usize,
    /// Of `parked`, how many are subagents, and how many have no parent.
    pub parked_sub: usize,
    pub parked_root: usize,
    pub queued_msgs: u64,
    /// Threads parked in the POOL (parked threads belong to the pool, not to
    /// an account; `account` on them is only where they last sat).
    pub parked: usize,
    pub roster_known: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Board {
    pub cards: Vec<Card>,
    pub totals: Totals,
    pub exported: bool,
    pub dead: Option<String>,
    /// The `shared.machine_login` sentence, when there is a machine login.
    pub machine_login: Option<String>,
    pub warn_below_days: f64,
}

/// The title `threads/summary` holds for `id`, if read and non-empty.
pub fn title_of(summary: &Fold, id: &str) -> Option<String> {
    summary
        .rows
        .get(id)
        .and_then(|r| r["title"]["title"].as_str())
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty())
}

/// **THE KEYS THIS BOARD WANTS HELD**, given the roster: a name and the
/// `threads` row (its `rolled` cell, and a parked one's reason) for every
/// roster thread and every parent one names. The app subscribes what it has
/// not asked for yet.
pub fn wanted(non_idle: &Fold) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for (_, h) in roster(non_idle).unwrap_or_default() {
        out.push((SUMMARY, h.id.clone()));
        out.push((THREADS, h.id.clone()));
        if let Some(p) = &h.parent_id {
            out.push((SUMMARY, p.clone()));
            out.push((THREADS, p.clone()));
        }
    }
    out
}

/// **THE DAEMON'S `rolled.status` FOR `id`**, off the keyed `threads` fold —
/// `active`, `idle` or `error` (R9.TS1). `None` until that row is read.
pub fn rolled_status<'a>(threads: &'a Fold, id: &str) -> Option<&'a str> {
    threads.rows.get(id).and_then(|r| r["rolled"]["status"].as_str())
}

/// **THE STATUS A THREAD SHOWS, READ OFF THE DAEMON** (TUI-P1d): the same three
/// arms as the thread view's `Store::subtree_rollup` — itself active, else the
/// daemon's `rolled` says active, else its own word. Nothing here walks the
/// roster.
pub fn shown(state: &str, executing: bool, rolled: Option<&str>) -> Rollup {
    if is_active(state, executing) {
        Rollup::SelfActive
    } else if rolled == Some(shapewire::rolled::ACTIVE) {
        Rollup::SubtreeActive
    } else {
        Rollup::Own
    }
}

/// The roster entries from the `threads/non-idle` fold.
pub fn roster(non_idle: &Fold) -> Option<Vec<(String, Homed)>> {
    let row = non_idle.rows.get(FLEET)?;
    let list = row["threads"].as_array()?;
    Some(
        list.iter()
            .map(|t| {
                (
                    t["account"].as_str().unwrap_or("").to_string(),
                    Homed {
                        id: t["id"].as_str().unwrap_or("?").to_string(),
                        state: t["state"].as_str().unwrap_or("?").to_string(),
                        executing: t["executing"].as_bool().unwrap_or(false),
                        queued: t["queued"].as_u64().unwrap_or(0),
                        parent_id: t["parent_id"].as_str().filter(|p| !p.is_empty()).map(str::to_string),
                        since: ts(&t["since"]),
                        name: None,
                        parent_name: None,
                        detail: None,
                        ancestors: t["ancestors"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                            .unwrap_or_default(),
                        rollup: Rollup::Own,
                        parent_rollup: None,
                    },
                )
            })
            .collect(),
    )
}

fn str_of(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Fold → cards. Pure; `now` is only used to drop a limit that has passed.
/// **THE DAEMON'S LOCAL LANE IS NOT AN ACCOUNT** (DF1i F3). A threads
/// daemon with local inference names it `local` on its `accounts` shape;
/// local inference is a resource, never an account and never a model, so
/// no account list, count or login shows it.
pub fn is_local_lane(key: &str) -> bool {
    key == LOCAL_LANE
}

/// The key a daemon with local inference gives its local lane.
pub const LOCAL_LANE: &str = "local";

pub fn project(
    accounts: &Fold,
    non_idle: &Fold,
    threads: &Fold,
    summary: &Fold,
    now: DateTime<Utc>,
) -> Board {
    // The roster, each entry decorated with what the keyed folds hold — its
    // status and its parent's READ off the daemon's `rolled` cell (TUI-P1d),
    // never rolled up here over the roster.
    let raw = roster(non_idle);
    let roll = |id: &str, state: &str, executing: bool| -> Rollup {
        shown(state, executing, rolled_status(threads, id))
    };
    let own = |id: &str| -> (String, bool) {
        raw.as_deref()
            .unwrap_or_default()
            .iter()
            .find(|(_, x)| x.id == id)
            .map(|(_, x)| (x.state.clone(), x.executing))
            // Not on the roster is idle: the roster's membership predicate.
            .unwrap_or_else(|| ("idle".to_string(), false))
    };
    let roster = raw.clone().map(|r| {
        r.into_iter()
            .map(|(a, mut h)| {
                h.rollup = roll(&h.id, &h.state, h.executing);
                h.parent_rollup = h.parent_id.as_deref().map(|p| {
                    let (s, e) = own(p);
                    roll(p, &s, e)
                });
                h.name = title_of(summary, &h.id);
                h.parent_name = h.parent_id.as_deref().and_then(|p| title_of(summary, p));
                h.detail = threads
                    .rows
                    .get(&h.id)
                    .and_then(|r| r["status"]["detail"].as_str())
                    .map(str::to_string);
                (a, h)
            })
            .collect::<Vec<_>>()
    });
    let folds_into = &accounts.shared["folds_into"];
    let home_of = |acct: &str| -> String {
        folds_into[acct].as_str().unwrap_or(acct).to_string()
    };

    let mut totals = Totals { roster_known: roster.is_some(), ..Default::default() };
    if let Some(r) = &roster {
        for (_, h) in r {
            let sub = h.parent_id.is_some();
            if h.executing {
                totals.running += 1;
                totals.running_sub += sub as usize;
            }
            if h.state == "parked" {
                totals.parked += 1;
                if sub {
                    totals.parked_sub += 1;
                } else {
                    totals.parked_root += 1;
                }
            }
            totals.queued_msgs += h.queued;
        }
    }

    let cards = accounts
        .rows
        .iter()
        .filter(|(k, _)| k.as_str() != "default" && !is_local_lane(k))
        .map(|(label, row)| {
            let disabled = row["disabled"]["disabled"].as_bool().unwrap_or(false)
                || row["share"]["disabled"].as_bool().unwrap_or(false)
                || row["pressure"]["disabled"].as_bool().unwrap_or(false);
            let standing = if disabled {
                Standing::Disabled {
                    at: ts(&row["disabled"]["disabled_at"]).or(ts(&row["share"]["disabled_at"])),
                    note: str_of(&row["disabled"]["note"]).or(str_of(&row["share"]["disabled_note"])),
                }
            } else {
                Standing::Enabled
            };
            let gauges = AXES
                .iter()
                .map(|(axis, _)| {
                    let g = &row["gauge"][*axis];
                    Gauge {
                        axis: axis.to_string(),
                        pct: g["observed_pct"].as_f64(),
                        resets_at: ts(&g["resets_at"]),
                        confidence: g["confidence"].as_f64(),
                    }
                })
                .collect();
            let limit_until = ts(&row["limit"]["until"]).filter(|u| *u > now);
            let homed = roster
                .as_ref()
                .map(|r| {
                    r.iter()
                        .filter(|(a, _)| home_of(a) == *label)
                        .map(|(_, h)| h.clone())
                        .collect()
                })
                .unwrap_or_default();
            Card {
                label: label.clone(),
                standing,
                slot: Slot::from_credential(&row["credential"]),
                is_live_login: row["credential"]["is_live_login"].as_bool().unwrap_or(false),
                registered: row["registered"].as_bool(),
                gauges,
                limit_until,
                // Daemon prose that may quote an account key: masked here, once,
                // for every surface that draws a card (V1-ACCT-I N5).
                limit_prose: if limit_until.is_some() { str_of(&row["limit"]["prose"]).map(|p| masked_text(&p)) } else { None },
                not_answering: if row["health"]["dead_since"].is_null() {
                    None
                } else {
                    Some(masked_text(&str_of(&row["health"]["dead_reason"]).unwrap_or_else(|| "no reason given".into())))
                },
                share: row["share"]["share"].as_f64().or(row["pressure"]["share"].as_f64()),
                pressure: row["pressure"]["pressure"].as_f64(),
                infinite: row["pressure"]["infinite"].as_bool().unwrap_or(false),
                unranked_reason: str_of(&row["pressure"]["unranked_reason"]).map(|w| masked_text(&w)),
                login_expires: ts(&row["credential"]["refresh_expires_at_ms"]),
                homed,
                shown: String::new(),
            }
        })
        .collect::<Vec<Card>>();
    // Drawn names last, when every key is known: twins are told apart.
    let keys: Vec<String> = cards.iter().map(|c| c.label.clone()).collect();
    let mut cards = cards;
    for c in &mut cards {
        c.shown = shown_among(&c.label, keys.iter().map(String::as_str));
    }

    Board {
        cards,
        totals,
        exported: accounts.exported,
        // Whoever filled the fold (its own `on_frame`, or the seam's mirror
        // through `live::pool_of`), the daemon's reason is masked (N5).
        dead: accounts.dead.as_deref().map(masked_text),
        machine_login: {
            let ml = &accounts.shared["machine_login"];
            match (str_of(&ml["hosted_by"]), ml["unhosted"].as_bool()) {
                (Some(acct), _) => Some(format!("machine login is {}", shown_among(&acct, keys.iter().map(String::as_str)))),
                (None, Some(true)) => Some("machine login is signed in as an account NOT in the pool".into()),
                _ => None,
            }
        },
        warn_below_days: accounts.shared["warn_below_days"].as_f64().unwrap_or(7.0),
    }
}
