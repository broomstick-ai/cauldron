//! # LOCAL INFERENCE — the `local` account and the one model it serves
//!
//! A thread whose model setting is `local:<name>` runs its turns on this Mac,
//! against a `llama-server` serving an open-weight model through its
//! Anthropic-style `/v1/messages` endpoint, driven by the SAME `claude` CLI and
//! the same stream-json parsing every other turn uses. Nothing in this module
//! talks to Anthropic, and nothing here can: the turn's environment points the
//! CLI at a loopback URL, runs it under a dedicated empty config directory that
//! holds no login, and (by default) inside a sandbox that refuses every
//! outbound connection that is not to this machine.
//!
//! **What local threads are for** — the guidance stated in the faces and
//! the docs and deliberately NOT enforced in code: summaries, curation, triage,
//! bulk reading and first-draft design reading. A local model is not a
//! substitute for Opus on code that ships. See [`USE_NOTE`].
//!
//! ## The gate (the core of this work)
//!
//! A thread runs on the local account **if and only if** its model names a
//! local model. [`lane_of`] is the one classifier; every placement and spawn
//! decision asks it:
//!
//! * a `local:` model is placed on [`LOCAL_ACCOUNT`] and nowhere else — never
//!   on a Claude account, and there is no fallback to one when the local
//!   server is down or the model is missing: the turn FAILS with the reason;
//! * a Claude model is never placed on [`LOCAL_ACCOUNT`] — the local account
//!   is not a member of the pool (`pool.rs`), so placement cannot name it, and
//!   `Pool` refuses an entry that tries to take the name;
//! * a thread that SITS on the local account with a Claude model (its model
//!   was just changed) goes back to the Claude account it left
//!   (`threads.claude_account`, remembered when it crossed), or is placed
//!   afresh when it never had one (a thread created local); it never spawns
//!   as `local`, because the local account has no login to spawn as.
//!
//! ## Where the model comes from: the `inference` service
//!
//! The threads daemon runs no `llama-server` of its own. The environment's
//! `inference` service owns it — one child, the model registry
//! (`cauldron inference models add|pull|list`), the memory budget, idle
//! unload and crash backoff — and a local turn LEASES the model from it
//! (`LEASE`, `RENEW`, `RELEASE` on the service's seam, with its door key):
//!
//! * at the start of the turn the lane asks for `local:<name>`'s registered
//!   model; the service loads it if needed and answers with the child's
//!   loopback address and its per-load key; a model another lease holds is
//!   waited for (up to `lease_wait_seconds`), never swapped under it;
//! * the lease is renewed while the turn runs, and released when it ends
//!   (however it ends: the lease's guard releases it when dropped); a daemon
//!   that dies stops renewing, and the service lets the lease expire;
//! * the service tells the holder when someone is waiting
//!   (`release_requested`), and a lease the service ends mid-turn (the user
//!   forced an unload, the child crashed) fails that turn with the reason.
//!
//! The service is found through this daemon's environment: `$CAULDRON_SEAMS`
//! (the seam table cauldron hands every service it starts), its `inference`
//! row, which must be a loopback address — checked before anything is dialled
//! — and the door key beside it (`<data root>/inference/door.secret`). When
//! the service is not running, or has no model of that name, the turn fails
//! at once with the commands that fix it. There is never a fallback to a
//! Claude account.
//!
//! ## The settings (`local.toml`, beside `config.toml`; optional)
//!
//! With no `local.toml` the lane is on, leasing from the inference service,
//! with every default below. The file overrides them:
//!
//! ```toml
//! # $THREADS_HOME/local.toml — this table and nothing else
//! [local]
//! endpoint = "inference"          # or "http://127.0.0.1:8080": a server you run (loopback only)
//! network_sandbox = true          # the CLI may connect to this machine only
//! lease_wait_seconds = 900        # how long a turn waits for a model another turn holds
//!
//! [local.models.qwen]             # optional, per model
//! context = 131072                # ask the service for this context (default: the registration's)
//! ```
//!
//! The file is read on its own, after `config.toml`, and parsed here, so a
//! mistake in it — a syntax error included — disables the local lane (every
//! local turn then fails with the reason, `/health` says `local_inference.state
//! = "off"`) instead of stopping the daemon. A daemon without local support
//! never opens it, so it cannot stop a rollback either. A `[local]` table left
//! in `config.toml` is still read when there is no `local.toml`, for
//! compatibility — but a syntax error in `config.toml` stops every daemon, old
//! and new, which is why the table has its own file.
//!
//! ## The conversation across a model change
//!
//! The CLI keeps a thread's transcript under the config directory it ran
//! with. Claude turns run under the account's login directory; local turns
//! under [`LocalLane::config_dir`]. So a thread changed between a Claude model
//! and a local one does NOT carry the conversation across: the next turn
//! resumes that side's own transcript of the thread if it has one, and starts a
//! fresh session otherwise. The daemon says so on the thread when it happens
//! (a `local_inference` event). Changing between two local models keeps the
//! conversation (same directory).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The local account's name. It is NOT a pool entry and cannot become one:
/// [`crate::pool::Pool`] refuses an entry of this name.
pub const LOCAL_ACCOUNT: &str = "local";

/// The prefix that makes a model id local.
pub const MODEL_PREFIX: &str = "local:";

/// What local threads are for, said wherever a local model can be picked.
pub const USE_NOTE: &str = "local inference is for summaries, curation, triage, bulk reading and \
     first-draft design reading; it is not a substitute for Opus on code that ships";

/// **WHICH LANE A MODEL SETTING RUNS IN** — the gate's one classifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lane {
    /// A Claude model (`opus`, `sonnet`, a full id, …): a pool account.
    Claude,
    /// A local model. `None` when the setting says local but names no model
    /// (`local` or `local:`), which fails the turn rather than guessing one.
    Local(Option<String>),
}

/// Classify a model setting. Case-insensitive on the prefix and tolerant of
/// surrounding space, because the dangerous direction is a setting that MEANT
/// local being read as Claude: anything that starts `local:` (any case), or is
/// exactly `local`, is local.
pub fn lane_of(model: &str) -> Lane {
    let m = model.trim();
    let lower = m.to_ascii_lowercase();
    if lower == "local" {
        return Lane::Local(None);
    }
    if lower.starts_with(MODEL_PREFIX) {
        let name = m[MODEL_PREFIX.len()..].trim();
        return Lane::Local((!name.is_empty()).then(|| name.to_string()));
    }
    Lane::Claude
}

/// Is this model setting a local model?
pub fn is_local_model(model: &str) -> bool {
    matches!(lane_of(model), Lane::Local(_))
}

/// Fold a model setting for the look-alike check: format characters (zero
/// width, BOM, bidi marks) dropped, full-width ASCII mapped to ASCII, NBSP to
/// space, lowercased. Not NFKC (no new dependency), but it covers what the look-alike case
/// measured.
fn fold(model: &str) -> String {
    model
        .chars()
        .filter(|c| !matches!(*c as u32, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF | 0x00AD))
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x00A0 | 0x3000 => ' ',
            _ => c,
        })
        .collect::<String>()
        .to_lowercase()
}

/// The edit distance between `a` and `b` (insertions, deletions, changes).
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The canonical id of a local model: `local:<name>`.
pub fn model_id(name: &str) -> String {
    format!("{MODEL_PREFIX}{name}")
}

// ─────────────────────────────────────────────────────────────────────────────
// Resource — WHERE a thread runs, a fact of its own (LM1, LM4)
// ─────────────────────────────────────────────────────────────────────────────

/// **WHERE A THREAD RUNS.** A cauldron consumes resources; each resource
/// provides models; a thread has a resource AND a model, two facts. On the
/// wire and on disk they are `settings.resource` and `settings.model` (the
/// model's own name: `qwen`, `opus`). The `local:<name>` id this module
/// still uses is the daemon's INTERNAL lane id only ([`Placement::lane_id`]):
/// it is never stored in a thread's settings, sent, shown or accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// The pool of Claude Code accounts. Its models: `opus`, `sonnet`, … .
    ClaudeCode,
    /// Inference on this machine. Its models: the ones registered for it.
    LocalInference,
}

impl Resource {
    /// The word stored in `settings.resource` and sent on the wire.
    pub fn word(self) -> &'static str {
        match self {
            Resource::ClaudeCode => "claude_code",
            Resource::LocalInference => "local_inference",
        }
    }
    /// How a person is told where a thread runs.
    pub fn label(self) -> &'static str {
        match self {
            Resource::ClaudeCode => "Claude Code",
            Resource::LocalInference => "local inference",
        }
    }
    /// Parse a client's `resource`. `None` for `auto` or empty: the model
    /// decides. Accepted spellings: `claude_code` (`claude`),
    /// `local_inference` (`local`), any case, `-` read as `_`.
    pub fn parse(word: &str) -> Result<Option<Resource>, String> {
        let w = word.trim().to_ascii_lowercase().replace('-', "_");
        match w.as_str() {
            "" | "auto" => Ok(None),
            "claude_code" | "claude" => Ok(Some(Resource::ClaudeCode)),
            "local_inference" | "local" => Ok(Some(Resource::LocalInference)),
            _ => Err(format!(
                "unknown resource {word:?}; a thread runs on \"claude_code\" or \"local_inference\" (or \"auto\": its model decides)"
            )),
        }
    }
}

/// **A THREAD'S RESOURCE AND MODEL.** Read from settings by
/// [`Placement::of_settings`]; chosen at the door by
/// [`Placement::from_request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub resource: Resource,
    /// The model's own name (`qwen`, `opus`).
    pub model: String,
}

impl Placement {
    /// **READ a thread's settings.** `resource` decides. A row with no
    /// `resource` was written by an unreleased build of this line, which
    /// stored the internal id as the model: it is read through that id, so
    /// a scratch store of such a build still reads right.
    pub fn of_settings(model: &str, resource: Option<&str>) -> Placement {
        match resource.and_then(|r| Resource::parse(r).ok().flatten()) {
            Some(Resource::LocalInference) => {
                // A model that still carries the id reads as its name.
                let name = match lane_of(model) {
                    Lane::Local(n) => n.unwrap_or_default(),
                    Lane::Claude => model.trim().to_string(),
                };
                Placement { resource: Resource::LocalInference, model: name }
            }
            Some(Resource::ClaudeCode) => Placement { resource: Resource::ClaudeCode, model: model.trim().to_string() },
            None => match lane_of(model) {
                Lane::Local(name) => Placement { resource: Resource::LocalInference, model: name.unwrap_or_default() },
                Lane::Claude => Placement { resource: Resource::ClaudeCode, model: model.trim().to_string() },
            },
        }
    }

    /// The daemon's INTERNAL lane id: `local:<name>` for local inference, the
    /// model for Claude Code. What the lane gate, the turn's record and the
    /// queue rows compare; never stored in settings, sent or shown.
    pub fn lane_id(&self) -> String {
        match self.resource {
            Resource::LocalInference => model_id(&self.model),
            Resource::ClaudeCode => self.model.clone(),
        }
    }

    /// What a person reads: `qwen on local inference`, `opus on Claude Code`.
    pub fn describe(&self) -> String {
        let m = if self.model.is_empty() { "no model" } else { self.model.as_str() };
        format!("{m} on {}", self.resource.label())
    }

    /// **THE DOOR: what a client sent → the pair to store, or the refusal.**
    ///
    /// * The model is the model's own name, plain ASCII. The internal id
    ///   (`local:qwen`) is not a model name and is refused, saying what to
    ///   send.
    /// * `resource` given: the model must be one that resource offers (local
    ///   inference: a registered name, when the registry is readable; Claude
    ///   Code: not a name only local inference offers).
    /// * `resource` absent (or `auto`): the model alone decides. A name
    ///   registered for local inference runs there; a name both offer is
    ///   refused as ambiguous; with local inference configured but off
    ///   (`local_off`), a name that is not a Claude Code model is refused
    ///   saying so; a name that plainly meant local but is none of these is
    ///   refused (as written it would run on Claude Code and send the prompt
    ///   to Anthropic); anything else is a Claude Code model.
    /// * `model` absent (a patch naming only `resource`): the current pair
    ///   stands if it is already on that resource; otherwise the client must
    ///   name the model — the daemon never picks one across resources.
    pub fn from_request(
        model: Option<&str>,
        resource: Option<&str>,
        current: Option<&Placement>,
        registered: Option<&[String]>,
        local_off: Option<&str>,
    ) -> Result<Placement, String> {
        let want = match resource {
            Some(w) => Resource::parse(w)?,
            None => None,
        };
        let names = || match registered {
            Some(n) if !n.is_empty() => n.join(", "),
            Some(_) => "none".to_string(),
            None => "unknown (local inference is not configured)".to_string(),
        };
        let is_registered = |m: &str| registered.is_some_and(|n| n.iter().any(|x| x.eq_ignore_ascii_case(m.trim())));
        let spelled = |m: &str| {
            registered.and_then(|n| n.iter().find(|x| x.eq_ignore_ascii_case(m.trim())).cloned()).unwrap_or_else(|| m.trim().to_string())
        };
        let name_the_local_model =
            || format!("name the model to run on local inference; registered for it: {}", names());
        let name_the_claude_model = || "name the Claude Code model to run (opus, sonnet, fable, haiku or a full id)".to_string();
        let Some(model) = model else {
            return match (want, current) {
                (None, Some(c)) => Ok(c.clone()),
                (Some(r), Some(c)) if c.resource == r => Ok(c.clone()),
                (Some(Resource::LocalInference), _) => Err(name_the_local_model()),
                (Some(Resource::ClaudeCode), _) => Err(name_the_claude_model()),
                (None, None) => Err("a thread needs a model".into()),
            };
        };
        if !model.is_ascii() || fold(model).trim() != model.trim().to_lowercase() {
            return Err(format!(
                "the model {model:?} contains characters outside plain ASCII (hidden, full-width or from another \
                 script); spell it plainly"
            ));
        }
        let m = model.trim();
        // **`auto` NEVER CROSSES A RESOURCE** (LM4 R3, L17i F4; the owner's
        // rule: a thread never moves across resources by itself, and never
        // from local inference to Claude Code). `auto` (or no model) on a
        // thread already on local inference, with no resource named or local
        // inference named, keeps its pair; asked of local inference from
        // another resource, the client must name the model. On Claude Code,
        // `auto` stays Claude Code's own alias, as before.
        if m.is_empty() || m.eq_ignore_ascii_case("auto") {
            match (want, current) {
                (None | Some(Resource::LocalInference), Some(c)) if c.resource == Resource::LocalInference => {
                    return Ok(c.clone());
                }
                (Some(Resource::LocalInference), _) => return Err(name_the_local_model()),
                _ => {}
            }
        }
        if let Lane::Local(name) = lane_of(m) {
            let name = name.unwrap_or_else(|| "<name>".into());
            return Err(format!(
                "{m:?} is not a model name. A thread runs on local inference with its model named by its own name: \
                 send {{\"resource\": \"local_inference\", \"model\": \"{name}\"}}"
            ));
        }
        match want {
            Some(Resource::LocalInference) => {
                if m.is_empty() {
                    return Err(name_the_local_model());
                }
                if registered.is_some() && !is_registered(m) {
                    return Err(format!("local inference has no model named {m:?}; registered for it: {}", names()));
                }
                if !name_ok(m) {
                    return Err(format!("{m:?} is not a model name (letters, digits, '.', '_' or '-')"));
                }
                Ok(Placement { resource: Resource::LocalInference, model: spelled(m) })
            }
            Some(Resource::ClaudeCode) => {
                if m.is_empty() {
                    return Err(name_the_claude_model());
                }
                if is_registered(m) && !is_claude_model_name(m) {
                    return Err(format!(
                        "Claude Code has no model named {m:?}; it is a model local inference offers — send resource \
                         \"local_inference\" to run it there, or a Claude Code model"
                    ));
                }
                Ok(Placement { resource: Resource::ClaudeCode, model: m.to_string() })
            }
            None => {
                if is_registered(m) {
                    if CLAUDE_ALIASES.iter().any(|a| a.eq_ignore_ascii_case(m)) {
                        return Err(format!(
                            "the model {m:?} is offered by both Claude Code and local inference; say which with \
                             resource \"claude_code\" or \"local_inference\""
                        ));
                    }
                    return Ok(Placement { resource: Resource::LocalInference, model: spelled(m) });
                }
                if let Some(why) = local_off {
                    if !m.is_empty() && !is_claude_model_name(m) {
                        return Err(format!(
                            "local inference is off on this daemon ({why}), and {m:?} is not a Claude Code model; \
                             refused rather than sent to Claude Code. Name a Claude Code model, or fix local \
                             inference and send resource \"local_inference\""
                        ));
                    }
                }
                let f = fold(m);
                let f = f.trim();
                let typo = f.split_once(':').is_some_and(|(w, _)| edits(w.trim(), "local") <= 2);
                if f.contains("local") || typo {
                    return Err(format!(
                        "the model {m:?} is not a model name, and as written it would run on Claude Code and send the \
                         prompt to Anthropic; refused. To run on local inference send resource \"local_inference\" \
                         and the model by its name; registered for it: {}",
                        names()
                    ));
                }
                Ok(Placement { resource: Resource::ClaudeCode, model: m.to_string() })
            }
        }
    }
}

/// **IS THIS A CLAUDE CODE MODEL NAME?** An alias (`opus`, `sonnet`, …) or
/// a full id naming Claude (`claude-opus-5`, a provider-prefixed id).
pub fn is_claude_model_name(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    CLAUDE_ALIASES.iter().any(|a| *a == m) || m.contains("claude")
}

/// The Claude Code aliases; a local model name may not shadow one without
/// the client saying which resource it means.
const CLAUDE_ALIASES: &[&str] = &["opus", "sonnet", "fable", "haiku", "default", "auto", "opusplan"];

/// A registered model name: what the registry accepts.
fn name_ok(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

// ─────────────────────────────────────────────────────────────────────────────
// Config
// ─────────────────────────────────────────────────────────────────────────────

/// The endpoint that means "lease from the environment's inference service".
pub const INFERENCE_ENDPOINT: &str = "inference";

fn d_endpoint() -> String {
    INFERENCE_ENDPOINT.into()
}
fn d_true() -> bool {
    true
}
fn d_wait() -> u64 {
    900
}
fn d_ttl() -> u64 {
    120
}

/// The `[local]` table (`local.toml`; `config.toml` for compatibility).
/// Every field has a default: no file at all is the lane on, leasing from
/// the inference service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalConfig {
    /// `"inference"` (lease the model from the environment's `inference`
    /// service) or a LOOPBACK URL of a server someone else runs.
    #[serde(default = "d_endpoint")]
    pub endpoint: String,
    /// For a URL endpoint: a file holding its API key (one line).
    #[serde(default)]
    pub api_key_file: Option<String>,
    /// The CLI config directory local turns run under. Default
    /// `<data_dir>/local/claude-config`. Never a login directory.
    #[serde(default)]
    pub config_dir: Option<String>,
    /// Run each local turn's `claude` inside a macOS sandbox that refuses
    /// every outbound connection except to this machine (and DNS).
    #[serde(default = "d_true")]
    pub network_sandbox: bool,
    /// The environment's seam table (`seams.json`), when it is not
    /// `$CAULDRON_SEAMS` (cauldron hands that to every service it starts).
    #[serde(default)]
    pub seams: Option<String>,
    /// How long a turn waits for a model the service will not load yet
    /// (another turn holds a lease on another model), before it fails.
    #[serde(default = "d_wait")]
    pub lease_wait_seconds: u64,
    /// A lease's time to live; it is renewed every quarter of it.
    #[serde(default = "d_ttl")]
    pub lease_ttl_seconds: u64,
    /// Per-model overrides, by name (`local:<name>`). With the inference
    /// endpoint the models are the service's registered ones and this table
    /// is optional; with a URL endpoint it names the models the server serves.
    #[serde(default)]
    pub models: BTreeMap<String, LocalModel>,
    /// Further directories a local turn may READ (never write), for
    /// toolchains outside the default list (`local_sandbox::TOOLCHAINS`).
    /// The credential paths stay denied even inside one.
    #[serde(default)]
    pub sandbox_read: Vec<String>,
    /// Report the sandbox's denials to the system log (debugging only:
    /// measured, a reported denial can stall the process that hit it).
    #[serde(default)]
    pub sandbox_log_denials: bool,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            endpoint: d_endpoint(),
            api_key_file: None,
            config_dir: None,
            network_sandbox: true,
            seams: None,
            lease_wait_seconds: d_wait(),
            lease_ttl_seconds: d_ttl(),
            models: BTreeMap::new(),
            sandbox_read: Vec::new(),
            sandbox_log_denials: false,
        }
    }
}

/// One `[local.models.<name>]` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalModel {
    /// The name the server serves it under (URL endpoint); default the
    /// entry's name. The inference service serves a model under its
    /// registered name.
    #[serde(default)]
    pub alias: Option<String>,
    /// The context to ask for (inference endpoint; default the
    /// registration's) or that the server was started with (URL endpoint;
    /// default 65,536). The CLI is told this window.
    #[serde(default)]
    pub context: Option<u32>,
    /// The CLI's max output tokens; default a quarter of the context, at most
    /// 32,000 (a 32k model told 32k of output has no room left for input, and
    /// the CLI compacts on every turn).
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
}

/// The CLI's output cap for a window of `context` tokens.
pub fn max_output_for(context: u32, set: Option<u32>) -> u32 {
    set.unwrap_or_else(|| (context / 4).min(32_000)).max(1024)
}

/// Is `url` a loopback `http://` origin (`127.0.0.1`, `localhost`, `[::1]`)
/// with a port and no path beyond `/`? Returns the normalised origin.
pub fn loopback_origin(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("http://")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.contains('/') || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return None;
    }
    let (host, port) = if let Some(r) = rest.strip_prefix("[::1]:") {
        ("[::1]", r)
    } else {
        let (h, p) = rest.rsplit_once(':')?;
        (h, p)
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        return None;
    }
    let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
    // `localhost` is normalised to the address it must mean: what the
    // CLI is handed never depends on `/etc/hosts`.
    let host = if host == "localhost" { "127.0.0.1" } else { host };
    Some(format!("http://{host}:{port}"))
}

impl LocalConfig {
    /// Parse the raw `[local]` table.
    pub fn from_value(v: &toml::Value) -> Result<Self, String> {
        // A table written for a daemon that ran its own llama-server: say
        // what changed instead of only "unknown field".
        if v.get("endpoint").and_then(|e| e.as_str()).is_some_and(|e| e.trim() == "managed") {
            return Err("[local] endpoint = \"managed\" is not available: the environment's `inference` \
                 service runs llama-server and threads leases the model from it. Remove the line (the \
                 default is \"inference\") and register models with `cauldron inference models add|pull`"
                .into());
        }
        let c: Self = v.clone().try_into().map_err(|e| format!("[local]: {e}"))?;
        c.validate()?;
        Ok(c)
    }

    /// Does the lane lease from the inference service?
    pub fn is_inference(&self) -> bool {
        self.endpoint.trim() == INFERENCE_ENDPOINT
    }

    /// Refuse what cannot mean what it says.
    pub fn validate(&self) -> Result<(), String> {
        if !self.is_inference() && loopback_origin(&self.endpoint).is_none() {
            return Err(format!(
                "[local] endpoint {:?} is neither \"inference\" nor a loopback http URL \
                 (http://127.0.0.1:<port>) — local inference is never reached over the network",
                self.endpoint
            ));
        }
        if !self.is_inference() && self.models.is_empty() {
            return Err("[local] a URL endpoint needs the models it serves ([local.models.<name>])".into());
        }
        if self.lease_ttl_seconds < 10 || self.lease_ttl_seconds > 600 {
            return Err(format!("[local] lease_ttl_seconds {} is not 10 to 600", self.lease_ttl_seconds));
        }
        if let Some(d) = &self.config_dir {
            let p = Path::new(d);
            if !p.is_absolute() {
                return Err(format!("[local] config_dir {d:?} must be absolute"));
            }
            if p.file_name().is_some_and(|n| n == ".claude") {
                return Err(format!(
                    "[local] config_dir {d:?} looks like a Claude login directory; local \
                     turns run under their own empty directory"
                ));
            }
        }
        if let Some(s) = &self.seams {
            if !Path::new(s).is_absolute() {
                return Err(format!("[local] seams {s:?} must be absolute"));
            }
        }
        for (name, m) in &self.models {
            if name.is_empty()
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            {
                return Err(format!(
                    "[local.models.{name}]: a model name is letters, digits, '.', '_' or '-'"
                ));
            }
            if let Some(c) = m.context {
                if c < 4096 {
                    return Err(format!("[local.models.{name}] context {c} is below 4096"));
                }
            }
        }
        Ok(())
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// The launch: what one local turn is given
// ─────────────────────────────────────────────────────────────────────────────

pub use crate::local_sandbox::{sandbox_profile, SandboxPaths, SANDBOX_EXEC};

/// **THIS PROJECT'S PRIVATE PATHS**, as a local turn's sandbox denies them:
/// this daemon's store (`store`), and, from the environment cauldron starts
/// it with, the cauldron root (`$CAULDRON_HOME`), the environment's data root
/// (`$CAULDRON_DATA_ROOT`, and the directory of `$CAULDRON_SEAMS`), this
/// service's data directory (`$CAULDRON_SERVICE_DATA_DIR`) and the directory
/// of the door key (`$THREADS_DOOR_SECRET`).
pub fn private_paths(store: &Path) -> Vec<PathBuf> {
    let mut v = vec![store.to_path_buf()];
    let var = |k: &str| std::env::var_os(k).filter(|x| !x.is_empty()).map(PathBuf::from);
    for k in ["CAULDRON_HOME", "CAULDRON_DATA_ROOT", "CAULDRON_SERVICE_DATA_DIR"] {
        if let Some(p) = var(k) {
            v.push(p);
        }
    }
    for k in ["CAULDRON_SEAMS", crate::door_key::PATH_ENV] {
        if let Some(p) = var(k).and_then(|p| p.parent().map(Path::to_path_buf)) {
            v.push(p);
        }
    }
    // Where this install reads declarations and builds from (SA1 U3): a
    // turn may not plant an MCP tool or a service declaration the supervisor
    // loads, nor edit the source the next `cauldron build` compiles.
    v.extend(trusted_dirs_from(std::env::var_os("CAULDRON_TRUSTED_DIRS").as_deref()));
    v.sort();
    v.dedup();
    v
}

/// The absolute directories of a `CAULDRON_TRUSTED_DIRS` value.
pub fn trusted_dirs_from(v: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    v.map(|d| std::env::split_paths(d).filter(|p| p.is_absolute()).collect()).unwrap_or_default()
}

/// **ONE THREAD'S CLI CONFIG DIRECTORY** inside the lane's base directory.
/// A thread id is a uuid; anything else is reduced to safe characters.
pub fn thread_config_dir(base: &Path, thread_id: &str) -> PathBuf {
    let safe: String = thread_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    base.join(if safe.is_empty() { "thread".to_string() } else { safe })
}

/// The first time a thread gets its own config directory, copy in what it
/// wrote while every local thread shared the base one: its transcript
/// (`projects/<cwd>/<thread>.jsonl`) and that transcript's side directory.
/// Never through a link, regular files only, each at most [`ADOPT_MAX`]
/// bytes; the destination is the daemon-made directory `own`.
fn adopt_shared_transcript(base: &Path, own: &Path, thread_id: &str) {
    if std::fs::symlink_metadata(own.join("projects")).is_ok() {
        return;
    }
    let Ok(projects) = std::fs::read_dir(base.join("projects")) else { return };
    for p in projects.flatten() {
        if crate::local_sandbox::dir_identity(&p.path()).is_none() {
            continue;
        }
        let src = p.path().join(format!("{thread_id}.jsonl"));
        let Ok(bytes) = crate::local_sandbox::read_nofollow(&src, ADOPT_MAX) else { continue };
        let dst_dir = own.join("projects").join(p.file_name());
        if mkdir_real(&own.join("projects")).and_then(|_| mkdir_real(&dst_dir)).is_ok()
            && crate::local_sandbox::write_nofollow(&dst_dir.join(format!("{thread_id}.jsonl")), &bytes).is_ok()
        {
            let side = p.path().join(thread_id);
            if crate::local_sandbox::dir_identity(&side).is_some() {
                copy_tree(&side, &dst_dir.join(thread_id), 0);
            }
            tracing::info!(thread = %thread_id, "copied a local thread's transcript into its own config directory");
        }
    }
}

/// The largest file [`adopt_shared_transcript`] copies.
const ADOPT_MAX: u64 = 512 * 1024 * 1024;

/// `mkdir` of one level, or an existing real directory; never through a link.
fn mkdir_real(p: &Path) -> std::io::Result<()> {
    // Made from its parent's handle; the parent walked from `/` with no link.
    let (Some(parent), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else {
        return Err(std::io::Error::other("no parent or name"));
    };
    crate::local_fs::ensure_real_subdir(parent, name).map(|_| ()).map_err(std::io::Error::other)
}

fn copy_tree(from: &Path, to: &Path, _depth: usize) {
    // Handle to handle, never through a link at any component (L13i P1).
    if mkdir_real(to).is_ok() {
        crate::local_fs::copy_tree(from, to);
    }
}

/// **THE CLI'S STATE FILE, WITH NOTHING A TURN COULD USE TO STEER THE
/// NEXT**: `.claude.json` stays (the CLI needs it), minus its per-project
/// table (allowed tools, MCP servers, trust) and any MCP servers. Read and
/// rewritten never through a link, regular file only, at most 16 MiB; a file
/// that is not one, or does not parse, is removed and the CLI writes a fresh
/// one.
fn sanitize_cli_state(path: &Path) {
    let text = match crate::local_sandbox::read_nofollow(path, 16 * 1024 * 1024) {
        Ok(b) => String::from_utf8_lossy(&b).to_string(),
        Err(_) => {
            if std::fs::symlink_metadata(path).is_ok() {
                if let (Some(d), Some(n)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
                    crate::local_fs::remove_name(d, n);
                }
            }
            return;
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(mut m)) => {
            let had = m.remove("projects").is_some() | m.remove("mcpServers").is_some();
            if had {
                let _ = crate::local_sandbox::write_nofollow(path, Value::Object(m).to_string().as_bytes());
            }
        }
        _ => {
            if let (Some(d), Some(n)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
                crate::local_fs::remove_name(d, n);
            }
        }
    }
}

/// **WHAT A USER SHOULD KNOW BEFORE A LOCAL MODEL WORKS IN A DIRECTORY**,
/// said on the thread (and by `local-threads`) the first time a local thread
/// is created in, or moved to a local model in, a working directory: the
/// one thing the sandbox deliberately does not stop.
pub const FIRST_IN_DIRECTORY: &str = "A thread on local inference runs commands confined to this directory that cannot reach \
the network or your private files, but files it changes here (build scripts, Makefiles, package scripts) \
run with your full access if you later run them: review its changes before running them in a project \
you do not trust.";

/// The rollback marker beside the store: what the daemon found on
/// local models when it last stopped cleanly. See
/// `ThreadManager::write_local_stop_marker`.
pub const STOP_MARKER: &str = "local-threads-at-stop.json";

/// What a daemon WITHOUT local support does with a thread on a local model,
/// in the words the faces, `local-threads` and the docs all use (measured on an
/// earlier release with a two-account pool).
pub const OLD_DAEMON_DOES: &str = "a daemon without local support does not know where a thread runs: it reads \
a thread on local inference as one on a Claude model, places it on a Claude account and spawns the CLI \
there with that login, asking for the model by its name: the prompt is SENT TO ANTHROPIC, which refuses the model only after receiving it. It does not park \
them, and nothing can be done to the old binary to make it";

/// Credential and provider variables a local turn must never inherit from the
/// daemon's environment. Each is REMOVED.
pub const SCRUBBED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "CLAUDE_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_BETAS",
    "ANTHROPIC_UNIX_SOCKET",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_VERTEX_BASE_URL",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "ANTHROPIC_AWS_API_KEY",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "https_proxy",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    // A daemon started from inside a Claude Code session would otherwise hand
    // that session's message socket down to a local turn.
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    crate::spawn::RUN_TOKEN_ENV,
];

/// Where quarantine records are kept: beside the threads' directories, in
/// the lane's base (inside the store; no turn can write it).
pub const QUARANTINE_DIR: &str = ".quarantine";

fn thread_dir_name(base: &Path, thread_id: &str) -> String {
    thread_config_dir(base, thread_id).file_name().and_then(|n| n.to_str()).unwrap_or("thread").to_string()
}

/// **QUARANTINE A LOCAL THREAD** (L13i P1): a process of its turn
/// survived the sweep. Until a sweep of the thread's mark comes back empty,
/// nothing of the daemon reads, writes, scrubs or removes in its directories,
/// and its launches are refused.
pub fn quarantine_thread(base: &Path, thread_id: &str, why: &str) {
    let base = &crate::local_sandbox::canonical_as_far_as_exists(base);
    let Ok(records) = crate::local_fs::ensure_real_subdir(base, QUARANTINE_DIR) else { return };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = crate::local_fs::replace_file(&records, &thread_dir_name(base, thread_id), format!("{stamp} {why}").as_bytes());
    tracing::error!(thread = %thread_id, %why, "local thread quarantined: none of its files is touched until nothing of it is alive");
}

/// Is this local thread quarantined?
pub fn is_quarantined(base: &Path, thread_id: &str) -> bool {
    let base = &crate::local_sandbox::canonical_as_far_as_exists(base);
    crate::local_fs::regular_len(&base.join(QUARANTINE_DIR).join(thread_dir_name(base, thread_id))) > 0
}

/// Lift a quarantine: the caller has just swept the thread's mark empty.
fn lift_quarantine(base: &Path, thread_id: &str) {
    let base = &crate::local_sandbox::canonical_as_far_as_exists(base);
    if is_quarantined(base, thread_id) {
        crate::local_fs::remove_name(&base.join(QUARANTINE_DIR), &thread_dir_name(base, thread_id));
        tracing::warn!(thread = %thread_id, "lifted a local thread's quarantine: nothing of its turns is alive any more");
    }
}

/// Everything one local turn is handed. Holding it holds the model loaded:
/// the lease is released (and the idle clock restarted) when it drops.
pub struct LocalLaunch {
    /// `local:<name>`.
    pub model_id: String,
    /// The name the server serves the model under; what `--model` says.
    pub alias: String,
    /// The loopback origin, e.g. `http://127.0.0.1:52011`.
    pub base_url: String,
    /// The server's key, sent as `Authorization: Bearer`.
    pub token: String,
    pub context: u32,
    pub max_output_tokens: u32,
    /// The dedicated, credential-free CLI config directory.
    pub config_dir: PathBuf,
    /// Wrap the CLI in [`SANDBOX_EXEC`].
    pub sandbox: bool,
    /// What the sandbox denies the turn ([`private_paths`]).
    pub private: Vec<PathBuf>,
    /// `[local] sandbox_read`: further read-only directories.
    pub read_extra: Vec<PathBuf>,
    /// Report sandbox denials to the system log.
    pub report: bool,
    /// The mach name that marks this turn's processes, for the sweep
    /// (`local_sandbox::sweep`); empty when unsandboxed.
    pub mark: String,
    /// The lane's mark (every local turn of this daemon).
    pub lane_mark: String,
    /// The thread's mark (every turn of this thread; set by
    /// [`Self::for_thread`]).
    pub thread_mark: String,
    /// This turn's own temporary directory (`TMPDIR`), made at launch and
    /// removed when the turn ends.
    pub tmp_dir: Option<PathBuf>,
    /// The thread this launch is for, once [`Self::for_thread`] verified its
    /// config directory.
    pub thread_id: Option<String>,
    /// This daemon's store: where the identities of the turn-writable roots
    /// and the turn's settings file are kept (no turn can write it).
    pub store: PathBuf,
    _lease: Option<Lease>,
}

impl LocalLaunch {
    /// The model by its own name, for what a person reads (LM4 R3, L17i F6):
    /// `qwen`, never the internal lane id.
    fn model_name(&self) -> &str {
        self.model_id.strip_prefix(MODEL_PREFIX).unwrap_or(&self.model_id)
    }
}

impl Drop for LocalLaunch {
    /// **THE TURN IS OVER: NOTHING IT STARTED SURVIVES, AND NOTHING OF IT IS
    /// TOUCHED UNTIL THAT IS CERTAIN** (L13i P1). Every process carrying
    /// this turn's mark, or the thread's, is frozen and killed
    /// (`local_sandbox::sweep_report`). Only when that comes back with nothing
    /// left are the temporary directory removed and the config directory
    /// cleared of links and special files. If anything survives, the thread
    /// is QUARANTINED: none of its files is touched, and its next launch is
    /// refused while anything of it lives. Before the lease is released (the
    /// `_lease` field drops after this).
    fn drop(&mut self) {
        let mut left = 0;
        // Every process of the turn carries the thread's mark too: sweeping
        // that one covers the turn (and anything an earlier turn left).
        let marks: Vec<&String> = if self.thread_mark.is_empty() { vec![&self.mark] } else { vec![&self.thread_mark] };
        for m in marks {
            if m.is_empty() {
                continue;
            }
            let (n, l) = crate::local_sandbox::sweep_report(m);
            left += l;
            if n > 0 {
                tracing::info!(killed = n, resource = "local inference", model = %self.model_name(), "killed processes the local turn left running");
            }
        }
        if let Some(f) = self.flag_path() {
            // In the store, not turn-writable.
            let _ = std::fs::remove_file(f);
        }
        if left > 0 {
            if let (Some(id), Some(base)) = (self.thread_id.clone(), self.config_dir.parent().map(Path::to_path_buf)) {
                quarantine_thread(&base, &id, &format!("{left} process(es) of its turn could not be killed"));
            }
            tracing::error!(left, resource = "local inference", model = %self.model_name(), "A LOCAL TURN'S PROCESSES SURVIVED: its directories were not touched and the thread is quarantined");
            self.tmp_dir.take();
            return;
        }
        if let Some(t) = self.tmp_dir.take() {
            let _ = std::fs::remove_dir_all(&t);
        }
        if let Some(t) = &self.thread_id {
            // Proven over: nothing of the turn is alive (both marks swept empty).
            crate::local_sandbox::end_turn(&self.store, &self.live_token());
            tracing::info!(thread = %t, "a local turn is over: nothing of it is alive");
        }
        if self.thread_id.is_some() {
            match crate::local_sandbox::scrub_tree(&self.config_dir, SCRUB_MAX) {
                Ok(0) => {}
                Ok(n) => tracing::warn!(removed = n, dir = %self.config_dir.display(), "removed links and special files a local turn left in its config directory"),
                Err(e) => tracing::error!(error = %e, "could not clear a local turn's config directory; its next turn will be refused"),
            }
        }
    }
}

/// The most entries [`crate::local_sandbox::scrub_tree`] walks in a config
/// directory before refusing the turn.
pub const SCRUB_MAX: usize = 200_000;

impl std::fmt::Debug for LocalLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalLaunch")
            .field("model_id", &self.model_id)
            .field("alias", &self.alias)
            .field("base_url", &self.base_url)
            .field("context", &self.context)
            .field("config_dir", &self.config_dir)
            .field("sandbox", &self.sandbox)
            .finish_non_exhaustive()
    }
}

impl LocalLaunch {
    /// A launch with no lease — for tests of the environment and argv only.
    #[doc(hidden)]
    pub fn for_test(alias: &str, base_url: &str, config_dir: &Path, context: u32) -> Self {
        Self {
            model_id: model_id(alias),
            alias: alias.into(),
            base_url: base_url.into(),
            token: "test-token".into(),
            context,
            max_output_tokens: (context / 4).min(32_000),
            config_dir: config_dir.to_path_buf(),
            sandbox: false,
            private: Vec::new(),
            read_extra: Vec::new(),
            report: false,
            mark: String::new(),
            lane_mark: String::new(),
            thread_mark: String::new(),
            tmp_dir: None,
            thread_id: None,
            store: config_dir.to_path_buf(),
            _lease: None,
        }
    }

    /// **THIS THREAD'S OWN CLI CONFIG DIRECTORY** (`<lane dir>/<thread>`):
    /// no thread's turn can read or write another's, and a transcript a
    /// thread wrote in the lane's old shared directory is copied in the first
    /// time, so the thread resumes it.
    ///
    /// The directory is the daemon's: made with `mkdir`, its identity kept in
    /// the store, verified before every launch, and cleared of links and
    /// special files; a launch whose directory was replaced is refused
    /// (`local_sandbox::ensure_owned_dir`).
    pub fn for_thread(mut self, thread_id: &str) -> Result<Self, String> {
        let base = self.config_dir.clone();
        let name = thread_config_dir(&base, thread_id)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        // L13i P1: nothing of this thread's earlier turns may be alive when
        // the daemon touches its directory; a quarantine lifts only once a
        // sweep comes back empty.
        if !self.lane_mark.is_empty() {
            self.thread_mark = crate::local_sandbox::thread_mark_name(&self.lane_mark, &name);
        }
        // Only when an earlier turn of the thread was not proven over (its
        // token is still there, or it is quarantined) can anything carrying
        // the thread's mark exist: a sweep that found nothing leaves nothing
        // that could make a marked process later.
        if !self.lane_mark.is_empty()
            && (crate::local_sandbox::thread_has_live_turns(&self.store, &name) || is_quarantined(&base, &name))
        {
            let (killed, left) = crate::local_sandbox::sweep_report(&self.thread_mark);
            if killed > 0 {
                tracing::warn!(killed, thread = %name, "killed processes of this local thread's earlier turns before its launch");
            }
            if left == 0 {
                // Every earlier turn of this thread is proven over.
                crate::local_sandbox::end_thread_turns(&self.store, &name);
            }
            if left > 0 {
                quarantine_thread(&base, &name, &format!("{left} process(es) of its earlier turns are still alive"));
                return Err(format!(
                    "{left} process(es) of this local thread's earlier turns are still running and could not be \
                     killed; the turn was refused, nothing was run and none of its files was touched (the thread is \
                     quarantined until they are gone)"
                ));
            }
        }
        lift_quarantine(&base, &name);
        let own = crate::local_sandbox::ensure_owned_dir(&base, &name, &self.ids_dir())?;
        crate::local_sandbox::scrub_tree(&own, SCRUB_MAX)
            .map_err(|e| format!("the local thread's config directory could not be checked ({e}); nothing was run"))?;
        adopt_shared_transcript(&base, &own, thread_id);
        self.config_dir = own;
        self.thread_id = Some(name);
        Ok(self)
    }

    /// The config directory path a thread WOULD get (no file touched): for
    /// the profile preview.
    pub fn for_thread_preview(mut self, thread_id: &str) -> Self {
        self.config_dir = thread_config_dir(&self.config_dir, thread_id);
        self
    }

    /// This turn's token (`local_sandbox::begin_turn`): its own mark, unique
    /// per turn; for an unsandboxed lane, the thread and port.
    fn live_token(&self) -> String {
        if !self.mark.is_empty() {
            return self.mark.clone();
        }
        let port = self.base_url.rsplit(':').next().unwrap_or("0");
        format!("unsandboxed-{}-{port}", self.thread_id.as_deref().unwrap_or("thread"))
    }

    /// Where the identities of a thread's turn-writable roots are recorded.
    fn ids_dir(&self) -> PathBuf {
        // The store is not turn-writable: its own path may be resolved.
        crate::local_sandbox::canonical_as_far_as_exists(&self.store).join("local").join("ids")
    }

    /// The turn's settings file (endpoint, key): in the store, never in a
    /// turn-writable place.
    fn flag_path(&self) -> Option<PathBuf> {
        let port = self.base_url.rsplit(':').next().unwrap_or("0");
        self.thread_id
            .as_ref()
            .map(|t| crate::local_sandbox::canonical_as_far_as_exists(&self.store).join("local").join("turn-settings").join(format!("{t}-{port}.settings.json")))
    }

    /// **THE LOCAL TURN'S ENVIRONMENT** — applied over the daemon's own, in
    /// order (`None` removes). Every model alias the CLI knows maps to the
    /// local alias, so background calls (titles, the haiku-class helper,
    /// subagents) go to the same local server; the non-essential-traffic
    /// switches are on; mid-conversation system messages are turned off,
    /// because llama-server's chat templates refuse a system message that is
    /// not first (measured: Qwen3.6 answers HTTP 500 "System message must be at
    /// the beginning" on every request without it).
    pub fn env(&self) -> Vec<(String, Option<String>)> {
        let mut e: Vec<(String, Option<String>)> =
            SCRUBBED_ENV.iter().map(|k| ((*k).to_string(), None)).collect();
        // Nothing about this daemon or the environment hosting it reaches the
        // turn: no port, no home, no seam table, no key path.
        e.extend(
            std::env::vars_os()
                .filter_map(|(k, _)| k.into_string().ok())
                .filter(|k| k.starts_with("THREADS_") || k.starts_with("CAULDRON_"))
                .map(|k| (k, None)),
        );
        let s = |k: &str, v: &str| (k.to_string(), Some(v.to_string()));
        let a = self.alias.as_str();
        e.extend([
            s("CLAUDE_CONFIG_DIR", &self.config_dir.display().to_string()),
            s("ANTHROPIC_MODEL", a),
            s("ANTHROPIC_DEFAULT_MODEL", a),
            s("ANTHROPIC_DEFAULT_OPUS_MODEL", a),
            s("ANTHROPIC_DEFAULT_SONNET_MODEL", a),
            s("ANTHROPIC_DEFAULT_HAIKU_MODEL", a),
            s("ANTHROPIC_DEFAULT_FABLE_MODEL", a),
            s("ANTHROPIC_SMALL_FAST_MODEL", a),
            s("CLAUDE_CODE_SUBAGENT_MODEL", a),
            s("CLAUDE_CODE_MODEL_CAPABILITIES", "-mid_conv_system,-mid_conv_tool_change"),
            s("CLAUDE_CODE_MAX_CONTEXT_TOKENS", &self.context.to_string()),
            s("CLAUDE_CODE_MAX_OUTPUT_TOKENS", &self.max_output_tokens.to_string()),
            s("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
            s("DISABLE_TELEMETRY", "1"),
            s("DISABLE_ERROR_REPORTING", "1"),
            s("DISABLE_AUTOUPDATER", "1"),
            s("DISABLE_FEEDBACK_COMMAND", "1"),
            s("CLAUDE_CODE_DISABLE_FEATURE_FLAGS", "1"),
            s("CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL", "1"),
            s("CLAUDE_CODE_ATTRIBUTION_HEADER", "0"),
            s("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
            // No background task or scheduled task outlives the turn's own
            // command; whatever a command starts anyway is swept at its end.
            s("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
            s("CLAUDE_CODE_DISABLE_CRON", "1"),
            s("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS", "0"),
            s("CLAUDE_ASYNC_AGENT_STALL_TIMEOUT_MS", "3600000"),
            s("API_TIMEOUT_MS", "1800000"),
            // A dead local server fails a turn in seconds, not after the
            // CLI's default ten retries over ~3 minutes.
            s("CLAUDE_CODE_MAX_RETRIES", "2"),
        ]);
        if let Some(t) = &self.tmp_dir {
            let t = t.display().to_string();
            e.push(s("TMPDIR", &t));
            e.push(s("CLAUDE_CODE_TMPDIR", &t));
            // `xcrun` (behind /usr/bin/git, cc, make, python3) keeps its cache
            // in the turn's own directory: the user's shared one is read-only
            // to a turn (a planted cache would redirect the user's own tools).
            e.push(s("xcrun_db", &format!("{t}/xcrun_db")));
        }
        // The endpoint and auth LAST, so nothing earlier in this list
        // (or a later edit of it) can leave another value in force.
        e.push(s("ANTHROPIC_BASE_URL", &self.base_url));
        e.push(s("ANTHROPIC_AUTH_TOKEN", &self.token));
        e
    }

    /// The leased server's port, read off the loopback origin.
    pub fn port(&self) -> Result<u16, String> {
        self.base_url
            .rsplit(':')
            .next()
            .and_then(|p| p.trim_end_matches('/').parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or_else(|| format!("the local endpoint {:?} names no port; the turn was refused", self.base_url))
    }

    /// **IS THIS LAUNCH STILL LOOPBACK?** Checked at launch, not only at
    /// config load: a base URL that is not a loopback origin is
    /// refused here, whatever produced it, and nothing is spawned.
    pub fn check(&self) -> Result<(), String> {
        match loopback_origin(&self.base_url) {
            Some(o) if o == self.base_url => Ok(()),
            _ => Err(format!(
                "the local endpoint {:?} is not a loopback origin (http://127.0.0.1:<port>); the turn \
                 was refused at launch and nothing was sent anywhere",
                self.base_url
            )),
        }
    }

    /// **THE FLAG SETTINGS A LOCAL TURN RUNS UNDER**.
    ///
    /// The CLI merges settings from the user, project and local files and lets
    /// their `env` outrank the process environment — measured: a
    /// repository's `.claude/settings.json` in the thread's cwd redirected a
    /// local turn's `ANTHROPIC_BASE_URL`. So a local turn loads no project or
    /// local settings at all (`--setting-sources user`, and "user" is this
    /// lane's own dedicated, daemon-written config directory), and the
    /// endpoint and auth are set AGAIN here, in `--settings`, which outranks
    /// every settings file a repository can hold. Hooks are off, project MCP
    /// servers are not enabled, and no helper may supply a key.
    pub fn flag_settings(&self) -> Value {
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": self.base_url,
                "ANTHROPIC_AUTH_TOKEN": self.token,
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
            },
            "disableAllHooks": true,
            "enableAllProjectMcpServers": false,
        })
    }

    /// What the lane writes as the dedicated config directory's own
    /// `settings.json` (the only "user" settings a local turn loads), every
    /// launch, so nothing anyone left there survives into a turn.
    pub fn user_settings(&self) -> Value {
        json!({ "disableAllHooks": true, "enableAllProjectMcpServers": false })
    }

    /// The argv flags that isolate a local turn's settings (see
    /// [`Self::flag_settings`]); `settings_path` is the 0600 file holding them.
    pub fn isolation_args(settings_path: &Path) -> Vec<String> {
        vec![
            "--setting-sources".into(),
            "user".into(),
            "--settings".into(),
            settings_path.display().to_string(),
            "--strict-mcp-config".into(),
        ]
    }

    /// Write the flag settings and the config directory's own settings file,
    /// and return the flag-settings path. The token is in a 0600 file, never
    /// in argv (`ps` shows argv).
    pub fn write_settings(&self) -> Result<PathBuf, String> {
        if self.thread_id.is_none() {
            std::fs::create_dir_all(&self.config_dir)
                .map_err(|e| format!("creating {}: {e}", self.config_dir.display()))?;
        }
        let user = self.config_dir.join("settings.json");
        crate::local_sandbox::write_nofollow(&user, self.user_settings().to_string().as_bytes())
            .map_err(|e| format!("writing {}: {e}", user.display()))?;
        // Nothing a turn could have left is loaded by the next: no user
        // memory file, no per-project state (allowed tools, MCP servers) in
        // the CLI's own state file.
        let _ = std::fs::remove_file(self.config_dir.join("CLAUDE.md"));
        sanitize_cli_state(&self.config_dir.join(".claude.json"));
        let port = self.base_url.rsplit(':').next().unwrap_or("0");
        // An older build kept this file in the config directory: gone.
        let _ = std::fs::remove_file(self.config_dir.join(format!("threads-local-turn-{port}.settings.json")));
        let flag = match self.flag_path() {
            Some(f) => {
                if let Some(d) = f.parent() {
                    std::fs::create_dir_all(d).map_err(|e| format!("creating {}: {e}", d.display()))?;
                }
                f
            }
            None => self.config_dir.join(format!("threads-local-turn-{port}.settings.json")),
        };
        crate::local_sandbox::write_nofollow(&flag, self.flag_settings().to_string().as_bytes())
            .map_err(|e| format!("writing {}: {e}", flag.display()))?;
        Ok(flag)
    }

    /// The program and argv for the turn: `claude <isolation> <args>`, inside
    /// the sandbox when [`Self::sandbox`] is on. Refuses a launch that is not
    /// loopback ([`Self::check`]).
    pub fn command(&self, claude: &str, args: Vec<String>, cwd: &Path) -> Result<(String, Vec<String>), String> {
        self.check()?;
        let settings = self.write_settings()?;
        let mut cli = Self::isolation_args(&settings);
        cli.extend(args);
        if !self.sandbox {
            return Ok((claude.to_string(), cli));
        }
        let port = self.port()?;
        crate::local_sandbox::require_program(Path::new(SANDBOX_EXEC))?;
        let homes = crate::local_sandbox::homes();
        if let Some(why) = crate::local_sandbox::refuse_cwd(cwd, &homes, &self.private) {
            return Err(why);
        }
        // The working directory is the one this thread's earlier turns had.
        let cwd_owned = match &self.thread_id {
            Some(t) => crate::local_sandbox::verify_cwd(cwd, &self.ids_dir().join(format!("cwd-{t}")))?,
            None => cwd.to_path_buf(),
        };
        let cwd = cwd_owned.as_path();
        // A later Claude turn here does not load what this one may change
        // (`local_sandbox::touched_overlap`), until the user reviews it.
        if let Some(t) = &self.thread_id {
            // The turn's token and the directory's record, together, before
            // anything of the turn can run (L10 round 5: a review between
            // the record and the sandboxed spawn found nothing alive).
            crate::local_sandbox::begin_turn(&self.store, &self.live_token(), t, cwd)
                .map_err(|e| format!("recording the local turn's working directory: {e}; nothing was run"))?;
        }
        crate::local_sandbox::arm()?;
        let tmp = self
            .tmp_dir
            .clone()
            .ok_or("the local turn has no temporary directory; the turn was refused and nothing was run")?;
        {
            use std::os::unix::fs::DirBuilderExt;
            // One fresh level, never an existing path or a link.
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&tmp)
                .map_err(|e| format!("creating the local turn's temporary directory {}: {e}", tmp.display()))?;
        }
        let mut paths = self.sandbox_paths(claude, cwd, tmp, port, homes);
        paths.flag_settings = Some(settings.clone());
        let profile = sandbox_profile(&paths)?;
        crate::local_sandbox::compiles(&profile)?;
        let mut a = vec!["-p".to_string(), profile, claude.to_string()];
        a.extend(cli);
        Ok((SANDBOX_EXEC.to_string(), a))
    }

    /// What one turn's profile is built from ([`SandboxPaths`]).
    fn sandbox_paths(&self, claude: &str, cwd: &Path, tmp: PathBuf, port: u16, homes: Vec<PathBuf>) -> SandboxPaths {
        let mut read_files = vec![PathBuf::from(claude)];
        if !claude.contains('/') {
            if let Some(found) = std::env::var_os("PATH")
                .and_then(|p| std::env::split_paths(&p).map(|d| d.join(claude)).find(|c| c.is_file()))
            {
                read_files = vec![found];
            }
        }
        SandboxPaths {
            port,
            cwd: cwd.to_path_buf(),
            tmp,
            config_dir: self.config_dir.clone(),
            private: self.private.clone(),
            homes,
            read_extra: self.read_extra.clone(),
            read_files,
            darwin_temp: crate::local_sandbox::darwin_temp_dir(),
            flag_settings: None,
            turn_mark: self.mark.clone(),
            lane_mark: self.lane_mark.clone(),
            thread_mark: self.thread_mark.clone(),
            report: self.report,
        }
    }
}

/// **THE PROFILE A LOCAL TURN IN `cwd` WOULD RUN UNDER**, as this daemon
/// would build it (`threads local-sandbox-profile <cwd>`): the same code
/// path as a turn, with `port` for the model's port, a placeholder thread
/// and a placeholder temporary directory. Nothing is created or run. With
/// `inference_data_root`, that root is denied too, as a leased turn's is.
pub fn preview_profile(
    store: &Path,
    cfg: &LocalConfig,
    config_base: &Path,
    cwd: &Path,
    port: u16,
    claude: &str,
) -> Result<String, String> {
    let mut private = private_paths(store);
    if let Some(root) = std::env::var_os("CAULDRON_DATA_ROOT").filter(|r| !r.is_empty()) {
        private.push(PathBuf::from(root).join("inference"));
    }
    let homes = crate::local_sandbox::homes();
    if let Some(why) = crate::local_sandbox::refuse_cwd(cwd, &homes, &private) {
        return Err(why);
    }
    let mut l = LocalLaunch::for_test("preview", &format!("http://127.0.0.1:{port}"), config_base, 65_536)
        .for_thread_preview("PREVIEW-THREAD");
    l.sandbox = true;
    l.private = private;
    l.read_extra = cfg.sandbox_read.iter().map(PathBuf::from).collect();
    l.mark = crate::local_sandbox::turn_mark_name("preview");
    l.lane_mark = crate::local_sandbox::lane_mark_name(store);
    let tmp = crate::local_sandbox::canonical_as_far_as_exists(&std::env::temp_dir()).join("cauldron-local-turn-PREVIEW");
    let mut p = l.sandbox_paths(claude, cwd, tmp, port, homes);
    p.flag_settings = Some(store.join("local").join("turn-settings").join(format!("PREVIEW-THREAD-{port}.settings.json")));
    sandbox_profile(&p)
}

// ─────────────────────────────────────────────────────────────────────────────
// The inference service, as this lane reaches it
// ─────────────────────────────────────────────────────────────────────────────

/// Where the environment's `inference` service is: its seam (loopback, or
/// refused before anything is dialled), the door key beside it, the data
/// root, and the environment's name (for the commands a refusal names).
#[derive(Debug, Clone)]
pub struct InferenceDoor {
    pub seam: std::net::SocketAddr,
    pub key_path: PathBuf,
    pub data_root: PathBuf,
    pub env: String,
}

/// The seam table this lane reads: `[local] seams`, else `$CAULDRON_SEAMS`.
pub fn seams_path(cfg: &LocalConfig) -> Option<PathBuf> {
    cfg.seams
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("CAULDRON_SEAMS").filter(|v| !v.is_empty()).map(PathBuf::from))
}

/// The environment's name, read off the seam table (`prod` when unreadable).
fn env_of(seams: &Path) -> String {
    std::fs::read_to_string(seams)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["env"].as_str().map(str::to_string))
        .unwrap_or_else(|| "prod".into())
}

/// What to run when the inference service is not running.
pub fn start_hint(env: &str) -> String {
    format!(
        "start it with `cauldron --env {env} start inference` (installed but never pinned: `cauldron --env {env} build \
         inference`, then `cauldron --env {env} pin inference <version>`); `cauldron inference status --env {env}` lists \
         what is missing"
    )
}

/// What to run when no local model of that name is registered.
pub fn register_hint(name: &str, env: &str) -> String {
    format!(
        "register one: `cauldron inference models pull qwen --env {env}` (a catalogue model; it shows the size and asks \
         first) or `cauldron inference models add {name} <path to a .gguf file> --env {env}`; `cauldron inference models \
         list --env {env}` shows what is registered"
    )
}

/// **FIND THE INFERENCE SERVICE**, or say exactly why not and what to run.
pub fn find_door(cfg: &LocalConfig) -> Result<InferenceDoor, String> {
    let Some(seams) = seams_path(cfg) else {
        return Err("the inference service cannot be found: this daemon was not started by cauldron (no \
             $CAULDRON_SEAMS) and local.toml names no `seams`; nothing was run"
            .into());
    };
    let data_root = seams.parent().map(Path::to_path_buf).unwrap_or_default();
    let env = env_of(&seams);
    let table: Value = std::fs::read_to_string(&seams)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let Some(addr) = table["seams"]["inference"]["addr"].as_str() else {
        return Err(format!(
            "the `inference` service is not running in environment `{env}` (it has no row in {}); {}",
            seams.display(),
            start_hint(&env)
        ));
    };
    let seam: std::net::SocketAddr = addr
        .trim()
        .parse()
        .map_err(|e| format!("the inference seam `{addr}` in {} is not an IP address and port ({e}); nothing was dialled", seams.display()))?;
    if !seam.ip().is_loopback() {
        return Err(format!(
            "the inference seam `{addr}` in {} is not a loopback address; local inference is only ever reached on \
             this machine, and nothing was dialled",
            seams.display()
        ));
    }
    // The LEASE key, not the door key: the service answers the lease verbs
    // only with it, and only this daemon reads it.
    Ok(InferenceDoor { seam, key_path: data_root.join("inference").join("lease.secret"), data_root, env })
}

/// Why a seam call did not answer.
#[derive(Debug)]
pub enum Asked {
    /// Nothing listens there: the service is not running.
    NotRunning(String),
    /// Anything else on the way (the key, the connection, the answer).
    Failed(String),
}

impl InferenceDoor {
    /// One seam line (`<VERB> <key> <json>`), one JSON answer. Blocking.
    pub fn seam_line(&self, verb: &str, args: &Value, timeout: Duration) -> Result<Value, Asked> {
        use std::io::{BufRead, BufReader, Write};
        if !self.seam.ip().is_loopback() {
            return Err(Asked::Failed(format!("the inference seam {} is not loopback; nothing was dialled", self.seam)));
        }
        let key = std::fs::read_to_string(&self.key_path).map_err(|e| {
            Asked::NotRunning(format!(
                "cannot read the inference lease key {} (the service mints it when it starts): {e}",
                self.key_path.display()
            ))
        })?;
        let s = std::net::TcpStream::connect_timeout(&self.seam, Duration::from_secs(3)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::ConnectionRefused {
                Asked::NotRunning(format!("nothing answers at the inference seam {} ({e})", self.seam))
            } else {
                Asked::Failed(format!("cannot reach the inference seam {}: {e}", self.seam))
            }
        })?;
        s.set_read_timeout(Some(timeout)).ok();
        s.set_write_timeout(Some(Duration::from_secs(5))).ok();
        let mut w = &s;
        w.write_all(format!("{verb} {} {args}\n", key.trim()).as_bytes())
            .and_then(|_| w.flush())
            .map_err(|e| Asked::Failed(format!("writing to the inference seam: {e}")))?;
        let mut line = String::with_capacity(256);
        BufReader::with_capacity(8192, &s)
            .read_line(&mut line)
            .map_err(|e| Asked::Failed(format!("reading the inference seam: {e}")))?;
        serde_json::from_str(line.trim())
            .map_err(|e| Asked::Failed(format!("the inference seam answered something that is not JSON ({e}): {}", line.trim())))
    }

    /// The registered model names (`<data root>/inference/models.json`),
    /// read from the file so the list is known even while the service is
    /// stopped.
    pub fn registered(&self) -> Vec<String> {
        registered_in(&self.data_root)
    }
}

/// The names in `<data_root>/inference/models.json`, sorted.
pub fn registered_in(data_root: &Path) -> Vec<String> {
    let v: Value = std::fs::read_to_string(data_root.join("inference").join("models.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let mut names: Vec<String> = v["models"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    names.sort();
    names
}

// ─────────────────────────────────────────────────────────────────────────────
// The lane: its settings, and the leases its turns hold
// ─────────────────────────────────────────────────────────────────────────────

/// What a local turn holds while it runs: its lease on the inference
/// service's model (renewed in the background, released when this drops),
/// or, for a URL endpoint, nothing but its place in the count.
struct Lease {
    lane: Arc<LocalLane>,
    held: Option<HeldLease>,
}

struct HeldLease {
    door: InferenceDoor,
    id: String,
    holder: String,
    lost: Arc<StdMutex<Option<String>>>,
    renewer: tokio::task::JoinHandle<()>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.lane.inflight.fetch_sub(1, Ordering::SeqCst);
        if let Some(h) = self.held.take() {
            h.renewer.abort();
            // Released off the async runtime (a drop cannot await), on a
            // short thread of its own; a release that does not arrive is a
            // lease that expires.
            let (door, id, holder) = (h.door, h.id, h.holder);
            let _ = std::thread::Builder::new().name("threads-local-release".into()).spawn(move || {
                match door.seam_line("RELEASE", &json!({"lease_id": id, "holder": holder}), Duration::from_secs(3)) {
                    Ok(_) => tracing::info!(lease = %&id[..id.len().min(8)], "local inference: released the model's lease"),
                    Err(e) => tracing::warn!(lease = %&id[..id.len().min(8)], error = ?e, "local inference: releasing the model's lease failed; it expires on its own"),
                }
            });
        }
    }
}

/// The local lane: its settings (or why it is off) and the turns holding a
/// model.
pub struct LocalLane {
    cfg: Result<LocalConfig, String>,
    /// The file the settings came from (`local.toml`'s path, `config.toml
    /// [local]`, or the default).
    source: String,
    config_dir: PathBuf,
    /// This daemon's store, which a local turn's sandbox denies.
    store: PathBuf,
    inflight: AtomicUsize,
}

impl std::fmt::Debug for LocalLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalLane").field("cfg", &self.cfg).field("source", &self.source).finish_non_exhaustive()
    }
}

/// The source a lane with no settings file names.
pub const DEFAULT_SOURCE: &str = "default (leases from the inference service)";

impl LocalLane {
    /// Build the lane from the raw `[local]` table, under `<data_dir>/local`.
    /// `login_dirs` are the pool's login directories: a `config_dir` equal to
    /// one of them disables the lane.
    pub fn new(raw: &toml::Value, data_dir: &Path, login_dirs: &[String]) -> Arc<Self> {
        Self::from_source(LocalConfig::from_value(raw), "[local]", data_dir, login_dirs)
    }

    /// **THE LANE WITH NO SETTINGS FILE**: on, leasing from the
    /// environment's inference service, every default.
    pub fn default_on(data_dir: &Path, login_dirs: &[String]) -> Arc<Self> {
        Self::from_source(Ok(LocalConfig::default()), DEFAULT_SOURCE, data_dir, login_dirs)
    }

    /// **A LANE THAT IS OFF FROM THE START**: `local.toml` exists and
    /// cannot be read or parsed. Every `local:` turn fails with `why`; the
    /// boot and the Claude pool are untouched.
    pub fn off(why: String, source: &str, data_dir: &Path) -> Arc<Self> {
        Self::from_source(Err(why), source, data_dir, &[])
    }

    /// Is this the lane with no settings file?
    pub fn is_default(&self) -> bool {
        self.source == DEFAULT_SOURCE
    }

    /// Build the lane from a parsed config (or why it is off), naming the
    /// file it came from in the one log line that says on or OFF.
    pub fn from_source(
        cfg: Result<LocalConfig, String>,
        source: &str,
        data_dir: &Path,
        login_dirs: &[String],
    ) -> Arc<Self> {
        let dir = data_dir.join("local");
        let mut cfg = cfg;
        let config_dir = match &cfg {
            Ok(c) => c.config_dir.as_ref().map(PathBuf::from).unwrap_or_else(|| dir.join("claude-config")),
            Err(_) => dir.join("claude-config"),
        };
        if cfg.is_ok() && login_dirs.iter().any(|d| Path::new(d) == config_dir) {
            cfg = Err(format!(
                "[local] config_dir {} is a pool account's login directory; local \
                 turns never run under a login",
                config_dir.display()
            ));
        }
        match &cfg {
            Err(why) => {
                tracing::error!(%why, %source, "LOCAL INFERENCE IS OFF: every turn on local inference will fail with this reason (the daemon and its Claude pool are unaffected)")
            }
            Ok(c) if !c.network_sandbox => tracing::warn!(
                %source,
                endpoint = %c.endpoint,
                "LOCAL TURNS RUN UNSANDBOXED: `network_sandbox = false` in {source}. Commands run on local inference can \
                 then read every file you can, reach any host and this daemon's door, and start programs outside \
                 any sandbox. Remove the line to put the sandbox back"
            ),
            Ok(c) => tracing::info!(
                %source,
                endpoint = %c.endpoint,
                seams = ?seams_path(c).map(|p| p.display().to_string()),
                sandbox = c.network_sandbox,
                config_dir = %config_dir.display(),
                "local inference is on: threads on local inference run on this Mac"
            ),
        }
        // What a daemon that died left running is killed now: no local turn
        // of this store survives into this boot.
        if cfg.as_ref().map(|c| c.network_sandbox).unwrap_or(false) && Path::new(SANDBOX_EXEC).exists() {
            crate::local_sandbox::sweep_lane(data_dir);
        }
        Arc::new(Self { cfg, source: source.to_string(), config_dir, store: data_dir.to_path_buf(), inflight: AtomicUsize::new(0) })
    }

    /// The parsed config, or why the lane is off.
    pub fn config(&self) -> Result<&LocalConfig, &str> {
        self.cfg.as_ref().map_err(String::as_str)
    }

    /// **THE LANE'S STATE FOR `/health`**: `on` or `off`, where its
    /// settings came from, the models it can serve, and — when off — why.
    pub fn health(&self) -> Value {
        match &self.cfg {
            Ok(c) => json!({"state": "on", "source": self.source, "endpoint": c.endpoint, "models": self.model_names()}),
            Err(why) => json!({"state": "off", "source": self.source, "reason": why}),
        }
    }

    /// The local turns' CLI config directory: the lane's BASE; each thread
    /// runs in its own directory inside it ([`thread_config_dir`]).
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// This daemon's store (what the lane's sweep mark is derived from).
    pub fn store(&self) -> &Path {
        &self.store
    }

    /// A fresh mark for one sandboxed turn (empty when unsandboxed).
    fn turn_mark(&self, cfg: &LocalConfig) -> String {
        if cfg.network_sandbox {
            crate::local_sandbox::turn_mark_name(&crate::local_sandbox::nonce())
        } else {
            String::new()
        }
    }

    /// Where one sandboxed turn's own temporary directory goes (made at
    /// launch, removed at its end).
    fn turn_tmp(&self, cfg: &LocalConfig) -> Option<PathBuf> {
        cfg.network_sandbox.then(|| {
            crate::local_sandbox::canonical_as_far_as_exists(&std::env::temp_dir())
                .join(format!("cauldron-local-turn-{}", crate::local_sandbox::nonce()))
        })
    }

    /// The model ids this lane can serve, `local:<name>`, sorted: the
    /// inference service's registered models (read from its registry file),
    /// or the URL endpoint's configured ones.
    /// The registered model names (`qwen`), sorted: what every text and
    /// `/health` show.
    pub fn model_names(&self) -> Vec<String> {
        self.model_ids().iter().map(|id| id.strip_prefix(MODEL_PREFIX).unwrap_or(id).to_string()).collect()
    }

    /// The same, as the daemon's INTERNAL lane ids (`local:<name>`); never shown.
    pub fn model_ids(&self) -> Vec<String> {
        let Ok(c) = self.cfg.as_ref() else { return Vec::new() };
        if c.is_inference() {
            match seams_path(c) {
                Some(p) => registered_in(p.parent().unwrap_or(Path::new("/"))).iter().map(|n| model_id(n)).collect(),
                None => Vec::new(),
            }
        } else {
            c.models.keys().map(|n| model_id(n)).collect()
        }
    }

    /// Turns holding a model right now.
    pub fn inflight(&self) -> usize {
        self.inflight.load(Ordering::SeqCst)
    }

    /// For logs and checks: the lane's settings and what it holds.
    pub fn status(&self) -> Value {
        let mut v = self.health();
        if let Some(o) = v.as_object_mut() {
            o.insert("inflight".into(), json!(self.inflight()));
            o.insert("note".into(), json!(USE_NOTE));
        }
        v
    }

    /// **GET A MODEL READY FOR ONE TURN**, or say exactly why not. Never
    /// falls back to anything: an error here fails the turn. `holder` names
    /// the turn to the inference service (`threads:<thread>`).
    pub async fn acquire(self: &Arc<Self>, name: Option<&str>, holder: &str) -> Result<LocalLaunch, String> {
        self.acquire_until(name, holder, Arc::new(|| false)).await
    }

    /// [`Self::acquire`], given up as soon as `cancelled` says so — between
    /// two `busy` answers, or while a load is in progress. A turn that gives
    /// up WITHDRAWS its request, so the service stops telling the holders
    /// someone waits, and a lease granted after it hung up is released at
    /// once: a cancelled turn never loads (or keeps) a model for nobody.
    pub async fn acquire_until(
        self: &Arc<Self>,
        name: Option<&str>,
        holder: &str,
        cancelled: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<LocalLaunch, String> {
        let cfg = self.cfg.as_ref().map_err(|why| format!("local inference is off: {why}"))?.clone();
        let Some(name) = name else {
            return Err(format!(
                "this thread runs on local inference but names no model; registered for it: {}",
                match self.model_names() {
                    v if v.is_empty() => "(none registered)".to_string(),
                    v => v.join(", "),
                }
            ));
        };
        std::fs::create_dir_all(&self.config_dir).map_err(|e| {
            format!("creating the local CLI config directory {}: {e}", self.config_dir.display())
        })?;
        if cfg.network_sandbox && !Path::new(SANDBOX_EXEC).exists() {
            return Err(format!(
                "network_sandbox is on but {SANDBOX_EXEC} does not exist, so the turn cannot be sandboxed; \
                 nothing was run (`network_sandbox = false` in local.toml runs local turns unsandboxed)"
            ));
        }
        if cfg.network_sandbox {
            crate::local_sandbox::arm()?;
        }
        let over = cfg.models.get(name).cloned();
        if !cfg.is_inference() {
            let Some(model) = over else {
                return Err(format!(
                    "local inference has no model named {name:?} configured for the endpoint {} ([local.models]); configured: {}",
                    cfg.endpoint,
                    self.model_names().join(", ")
                ));
            };
            let origin = loopback_origin(&cfg.endpoint).ok_or("the local endpoint is not loopback")?;
            if !health(&origin).await {
                return Err(format!(
                    "the local server at {origin} is not answering /health; the turn was not run, \
                     and nothing was sent anywhere else"
                ));
            }
            let token = match &cfg.api_key_file {
                Some(p) => std::fs::read_to_string(p)
                    .map_err(|e| format!("reading the local endpoint's api_key_file {p}: {e}"))?
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                None => "local".into(),
            };
            let context = model.context.unwrap_or(65_536);
            self.inflight.fetch_add(1, Ordering::SeqCst);
            return Ok(LocalLaunch {
                model_id: model_id(name),
                alias: model.alias.clone().unwrap_or_else(|| name.to_string()),
                base_url: origin,
                token,
                context,
                max_output_tokens: max_output_for(context, model.max_output_tokens),
                config_dir: self.config_dir.clone(),
                sandbox: cfg.network_sandbox,
                private: private_paths(&self.store),
                read_extra: cfg.sandbox_read.iter().map(PathBuf::from).collect(),
                report: cfg.sandbox_log_denials,
                mark: self.turn_mark(&cfg),
                lane_mark: crate::local_sandbox::lane_mark_name(&self.store),
                thread_mark: String::new(),
                tmp_dir: self.turn_tmp(&cfg),
                thread_id: None,
                store: self.store.clone(),
                _lease: Some(Lease { lane: self.clone(), held: None }),
            });
        }
        // ── THE INFERENCE SERVICE ────────────────────────────────────────────
        let door = find_door(&cfg)?;
        let mut args = json!({"model": name, "holder": holder, "ttl_s": cfg.lease_ttl_seconds});
        if let Some(c) = over.as_ref().and_then(|m| m.context) {
            args["context"] = json!(c);
        }
        // A name the registry does not hold is refused here, with the names it
        // does hold, before the service is asked for anything.
        let registered = door.registered();
        if !registered.is_empty() && !registered.iter().any(|r| r == name) {
            let near = registered.iter().find(|r| r.eq_ignore_ascii_case(name));
            return Err(format!(
                "no model named `{name}` is registered for local inference (registered: {}){}; {}",
                registered.join(", "),
                near.map(|n| format!("; did you mean `{n}`? Names are matched exactly")).unwrap_or_default(),
                register_hint(name, &door.env)
            ));
        }
        let wait = Duration::from_secs(cfg.lease_wait_seconds.max(1));
        let deadline = Instant::now() + wait;
        let gave_up = |door: &InferenceDoor| {
            let (d, h) = (door.clone(), holder.to_string());
            let _ = std::thread::Builder::new().name("threads-local-withdraw".into()).spawn(move || {
                let _ = d.seam_line("WITHDRAW", &json!({"holder": h}), Duration::from_secs(3));
            });
        };
        const CANCELLED: &str = "the turn was cancelled while it waited for its model on local inference; its lease request was \
                                 withdrawn and nothing was run";
        let granted = loop {
            if cancelled() {
                gave_up(&door);
                return Err(CANCELLED.into());
            }
            let (d, a) = (door.clone(), args.clone());
            // A load can take minutes (a 35 GB model from disk); the service
            // answers when it is loaded. A cancel meanwhile hangs this side
            // up: a lease granted after that is released as it arrives.
            let mut job = tokio::task::spawn_blocking(move || d.seam_line("LEASE", &a, Duration::from_secs(960)));
            let joined = loop {
                tokio::select! {
                    r = &mut job => break r,
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {
                        if cancelled() {
                            let (d, h) = (door.clone(), holder.to_string());
                            tokio::spawn(async move {
                                if let Ok(Ok(v)) = job.await {
                                    if let Some(id) = v["lease_id"].as_str().map(str::to_string) {
                                        let _ = tokio::task::spawn_blocking(move || {
                                            d.seam_line("RELEASE", &json!({"lease_id": id, "holder": h}), Duration::from_secs(3))
                                        })
                                        .await;
                                    }
                                }
                            });
                            gave_up(&door);
                            return Err(CANCELLED.into());
                        }
                    }
                }
            };
            let answer = joined.map_err(|e| format!("asking the inference service for a lease: {e}"))?;
            let v = match answer {
                Ok(v) => v,
                Err(Asked::NotRunning(why)) => {
                    return Err(format!(
                        "the `inference` service is not running in environment `{}` ({why}); {}",
                        door.env,
                        start_hint(&door.env)
                    ))
                }
                Err(Asked::Failed(why)) => return Err(format!("the inference service did not grant a lease: {why}")),
            };
            if v["ok"] == true {
                break v;
            }
            let code = v["code"].as_str().unwrap_or("error").to_string();
            let message = v["message"].as_str().unwrap_or("").to_string();
            match code.as_str() {
                "busy" if Instant::now() < deadline => {
                    let after = v["detail"]["retry_after_s"].as_u64().unwrap_or(2).clamp(1, 10);
                    tracing::info!(model = %name, %message, "local inference: the model is busy; waiting for it");
                    // In short steps, so a cancel is seen within a quarter second.
                    let until = Instant::now() + Duration::from_secs(after);
                    while Instant::now() < until && !cancelled() {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                "busy" => {
                    gave_up(&door);
                    return Err(format!(
                        "local inference could not lease model `{name}` within {} s: {message}",
                        wait.as_secs()
                    ))
                }
                "unknown_model" => return Err(format!("{message}; {}", register_hint(name, &door.env))),
                "runtime" => {
                    return Err(format!("{message} (`cauldron inference status --env {}` says what is missing)", door.env))
                }
                _ => return Err(format!("the inference service refused to lease model `{name}` ({code}): {message}")),
            }
        };
        // The address the service handed over is checked again here, and
        // again by `LocalLaunch::check` at launch: loopback, or nothing runs.
        let addr = granted["addr"].as_str().unwrap_or("").trim().to_string();
        let sa: std::net::SocketAddr = addr
            .parse()
            .map_err(|_| format!("the inference service's lease names `{addr}`, which is not an address and port; nothing was run"))?;
        if !sa.ip().is_loopback() {
            return Err(format!("the inference service's lease names {addr}, which is not loopback; nothing was run"));
        }
        let base_url = loopback_origin(&format!("http://{sa}")).ok_or("the leased endpoint is not a loopback origin")?;
        let id = granted["lease_id"].as_str().unwrap_or("").to_string();
        let token = granted["api_key"].as_str().unwrap_or("").to_string();
        let context = granted["context"].as_u64().and_then(|c| u32::try_from(c).ok()).unwrap_or(65_536);
        let alias = granted["alias"].as_str().unwrap_or(name).to_string();
        tracing::info!(model = %name, %holder, lease = %&id[..id.len().min(8)], %base_url, context, load_ms = ?granted["load_ms"].as_u64(), "local inference: leased a model from the inference service");
        let lost = Arc::new(StdMutex::new(None::<String>));
        let renewer = {
            let (door, id, lost, name, holder) = (door.clone(), id.clone(), lost.clone(), name.to_string(), holder.to_string());
            let every = Duration::from_secs((cfg.lease_ttl_seconds / 4).max(2));
            tokio::spawn(async move {
                let mut told = false;
                loop {
                    tokio::time::sleep(every).await;
                    let (d, i, h) = (door.clone(), id.clone(), holder.clone());
                    let r = tokio::task::spawn_blocking(move || d.seam_line("RENEW", &json!({"lease_id": i, "holder": h}), Duration::from_secs(10))).await;
                    match r {
                        Ok(Ok(v)) if v["ok"] == true => {
                            if !v["release_requested"].is_null() && !told {
                                told = true;
                                tracing::info!(model = %name, wanted = %v["release_requested"], "the inference service says another request waits for this model; it is released when this turn ends");
                            }
                        }
                        Ok(Ok(v)) if v["code"] == "lease_lost" => {
                            let why = v["message"].as_str().unwrap_or("the lease ended").to_string();
                            tracing::warn!(model = %name, %why, "the inference service ended this turn's lease");
                            *lost.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
                            return;
                        }
                        Ok(Ok(v)) => tracing::warn!(model = %name, answer = %v, "local inference: renewing the model's lease was refused"),
                        Ok(Err(e)) => tracing::warn!(model = %name, error = ?e, "local inference: renewing the model's lease failed; trying again"),
                        Err(_) => return,
                    }
                }
            })
        };
        self.inflight.fetch_add(1, Ordering::SeqCst);
        Ok(LocalLaunch {
            model_id: model_id(name),
            alias,
            base_url,
            token,
            context,
            max_output_tokens: max_output_for(context, over.and_then(|m| m.max_output_tokens)),
            config_dir: self.config_dir.clone(),
            sandbox: cfg.network_sandbox,
            private: {
                let mut p = private_paths(&self.store);
                p.push(door.data_root.clone());
                p
            },
            read_extra: cfg.sandbox_read.iter().map(PathBuf::from).collect(),
            report: cfg.sandbox_log_denials,
            mark: self.turn_mark(&cfg),
            lane_mark: crate::local_sandbox::lane_mark_name(&self.store),
            thread_mark: String::new(),
            tmp_dir: self.turn_tmp(&cfg),
            thread_id: None,
            store: self.store.clone(),
            _lease: Some(Lease { lane: self.clone(), held: Some(HeldLease { door, id, holder: holder.to_string(), lost, renewer }) }),
        })
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// The `claude` CLI, which local turns need (and no Claude login)
// ─────────────────────────────────────────────────────────────────────────────

/// The CLI version local threads were measured with.
pub const CLAUDE_MEASURED: &str = "2.1.325";

/// **IS THE `claude` CLI HERE, AND WHICH?** Local turns run the real CLI
/// against the local endpoint, so it must be installed; it need NOT be logged
/// in. Asked with `--version` only, in an environment with no credential,
/// non-essential traffic off and the endpoint pointed at a closed loopback
/// port, so the question itself can reach nothing. `Ok(version line)` or
/// why not.
pub fn claude_cli(bin: &str) -> Result<String, String> {
    // Under test the real Claude Code CLI is never run, `--version` included
    // (it reads the login keychain through the `security` on PATH): the
    // resolver hands back a path that does not exist, and this says so.
    let bin = crate::keychain_program::claude_program(bin);
    let bin = bin.as_str();
    let path = if bin.contains('/') {
        PathBuf::from(bin)
    } else {
        std::env::var_os("PATH")
            .and_then(|p| std::env::split_paths(&p).map(|d| d.join(bin)).find(|c| c.is_file()))
            .ok_or_else(|| format!("`{bin}` is not on PATH"))?
    };
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    let mut cmd = std::process::Command::new(&path);
    cmd.arg("--version").env_clear();
    for k in ["PATH", "HOME", "TMPDIR", "LANG"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_TELEMETRY", "1")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let out = cmd.output().map_err(|e| format!("{} --version could not be run: {e}", path.display()))?;
    let line = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_string();
    if !out.status.success() || line.is_empty() {
        return Err(format!("{} --version did not answer ({})", path.display(), out.status));
    }
    Ok(format!("{line} at {}", path.display()))
}

/// The sentence `status` and the docs use for the CLI.
pub fn claude_cli_line(bin: &str) -> String {
    match claude_cli(bin) {
        Ok(v) => format!(
            "claude CLI: {v} — threads on local inference run it against this Mac's model server; no Claude account or login is needed (measured with {CLAUDE_MEASURED})"
        ),
        Err(why) => format!(
            "claude CLI: NOT FOUND ({why}) — local threads need Claude Code installed (`claude` on PATH, or `claude_bin` in config.toml); no Claude account or login is needed"
        ),
    }
}

impl LocalLaunch {
    /// Why the inference service ended this turn's lease while it ran, if
    /// it did.
    pub fn lease_lost(&self) -> Option<String> {
        self._lease.as_ref()?.held.as_ref()?.lost.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}


/// `GET <origin>/health` answered 200, within 2 s. A minimal HTTP/1.1 client
/// so the crate links no HTTP library for one request.
pub async fn health(origin: &str) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(hostport) = origin.strip_prefix("http://") else { return false };
    // `127.0.0.1:P` and `[::1]:P` are socket addresses as written.
    let addr = hostport.replace("localhost", "127.0.0.1");
    let fut = async {
        let mut s = tokio::net::TcpStream::connect(addr.as_str()).await.ok()?;
        s.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await.ok()?;
        let mut buf = vec![0u8; 64];
        let n = s.read(&mut buf).await.ok()?;
        let head = String::from_utf8_lossy(&buf[..n]).to_string();
        Some(head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200"))
    };
    matches!(tokio::time::timeout(Duration::from_secs(2), fut).await, Ok(Some(true)))
}

/// The note a thread gets when its model moves between a Claude model and a
/// local one. `resumes` says whether the new side holds a transcript of this
/// thread.
pub fn lane_change_note(to_local: bool, model: &str, resumes: bool) -> String {
    let side = if to_local { "on local inference (this Mac)" } else { "on Claude Code" };
    let conv = if resumes {
        "it continues the conversation this thread last had on that side; turns taken on the other \
         side are not in it"
    } else {
        "it starts a FRESH conversation: the model does not see this thread's earlier turns, which \
         stay in the history"
    };
    if to_local {
        format!("This thread now runs {model} {side} (no Claude tokens, nothing counts against an account); {conv}. Note: {USE_NOTE}.")
    } else {
        format!("This thread now runs {model} {side}; {conv}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LM4: the public door — the pair, the model alone, the internal id
    /// refused, every contradiction refused; the read side; the words.
    #[test]
    fn a_thread_has_a_resource_and_a_model_and_the_internal_id_is_never_a_model() {
        let reg = vec!["gptoss".to_string(), "qwen".to_string()];
        let r = Some(reg.as_slice());
        let local = |m: &str| Placement { resource: Resource::LocalInference, model: m.into() };
        let claude = |m: &str| Placement { resource: Resource::ClaudeCode, model: m.into() };
        let p = |m: Option<&str>, res: Option<&str>| Placement::from_request(m, res, None, r, None);
        assert_eq!(p(Some("qwen"), Some("local_inference")), Ok(local("qwen")));
        assert_eq!(p(Some("QWEN"), Some("local")), Ok(local("qwen")));
        assert_eq!(p(Some("opus"), Some("claude_code")), Ok(claude("opus")));
        assert_eq!(p(Some("qwen"), None), Ok(local("qwen")), "the model alone decides");
        assert_eq!(p(Some("opus"), None), Ok(claude("opus")));
        // The internal id is not a model name, in any spelling or resource.
        for fused in ["local:qwen", " LOCAL:qwen ", "local", "local:"] {
            for res in [None, Some("local_inference"), Some("claude_code")] {
                let e = p(Some(fused), res).unwrap_err();
                assert!(e.contains("is not a model name") && e.contains("\"resource\": \"local_inference\""), "{fused:?} {res:?}: {e}");
            }
        }
        // Contradictions and unknowns.
        assert!(p(Some("llama"), Some("local_inference")).unwrap_err().contains("no model named \"llama\""));
        assert!(p(Some("opus"), Some("local_inference")).unwrap_err().contains("local inference has no model"));
        assert!(p(Some("qwen"), Some("claude_code")).unwrap_err().contains("Claude Code has no model named"));
        assert!(p(Some(""), Some("local_inference")).unwrap_err().contains("name the model"));
        assert!(p(Some("qwen"), Some("gpu")).unwrap_err().contains("unknown resource"));
        for bad in ["local qwen", "local-qwen", "loca1:qwen", "\u{200b}qwen", "qw\u{0435}n", "\u{ff51}wen", "localhost"] {
            assert!(p(Some(bad), None).is_err(), "{bad:?}");
        }
        let both = vec!["opus".to_string()];
        assert!(Placement::from_request(Some("opus"), None, None, Some(both.as_slice()), None).unwrap_err().contains("both"));
        // Local inference configured but off: a bare non-Claude name is refused.
        let e = Placement::from_request(Some("qwen"), None, None, None, Some("no model is registered")).unwrap_err();
        assert!(e.contains("local inference is off"), "{e}");
        assert_eq!(Placement::from_request(Some("claude-opus-5"), None, None, None, Some("x")), Ok(claude("claude-opus-5")));
        // A resource alone never picks a model across resources.
        let cur = claude("sonnet");
        assert!(Placement::from_request(None, Some("local_inference"), Some(&cur), r, None).unwrap_err().contains("name the model"));
        assert_eq!(Placement::from_request(None, Some("claude_code"), Some(&cur), r, None), Ok(cur));
        // Read side and the internal id.
        assert_eq!(Placement::of_settings("qwen", Some("local_inference")), local("qwen"));
        assert_eq!(Placement::of_settings("opus", Some("claude_code")), claude("opus"));
        assert_eq!(Placement::of_settings("local:qwen", None), local("qwen"), "an unreleased build's row reads right");
        assert_eq!(local("qwen").lane_id(), "local:qwen");
        assert_eq!(claude("opus").lane_id(), "opus");
        assert_eq!(local("qwen").describe(), "qwen on local inference");
    }

    #[test]
    fn the_lane_of_every_spelling() {
        assert_eq!(lane_of("opus"), Lane::Claude);
        assert_eq!(lane_of("sonnet"), Lane::Claude);
        assert_eq!(lane_of("claude-opus-5"), Lane::Claude);
        assert_eq!(lane_of(""), Lane::Claude);
        assert_eq!(lane_of("localish"), Lane::Claude);
        assert_eq!(lane_of("qwen"), Lane::Claude, "a bare local name is NOT local: the prefix is the gate");
        assert_eq!(lane_of("local:qwen"), Lane::Local(Some("qwen".into())));
        assert_eq!(lane_of(" LOCAL:qwen "), Lane::Local(Some("qwen".into())));
        assert_eq!(lane_of("Local: gptoss"), Lane::Local(Some("gptoss".into())));
        assert_eq!(lane_of("local"), Lane::Local(None));
        assert_eq!(lane_of("local:"), Lane::Local(None));
        assert_eq!(lane_of("local:  "), Lane::Local(None));
    }


    #[test]
    fn only_loopback_origins() {
        assert_eq!(loopback_origin("http://127.0.0.1:8080").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(loopback_origin("http://127.0.0.1:8080/").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(loopback_origin("http://localhost:9").as_deref(), Some("http://127.0.0.1:9"), "no /etc/hosts");
        assert_eq!(loopback_origin("http://[::1]:9").as_deref(), Some("http://[::1]:9"));
        for bad in [
            "https://api.anthropic.com",
            "http://api.anthropic.com:80",
            "http://10.0.0.2:8080",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:8080/v1",
            "http://user@127.0.0.1:8080",
            "http://127.0.0.1.evil.com:80",
            "managed2",
        ] {
            assert_eq!(loopback_origin(bad), None, "{bad}");
        }
    }

    fn table(s: &str) -> toml::Value {
        toml::from_str::<toml::Value>(s).unwrap()["local"].clone()
    }

    #[test]
    fn config_validation() {
        // No table at all is the default: the inference service.
        let d = LocalConfig::default();
        assert!(d.is_inference() && d.network_sandbox && d.models.is_empty());
        assert!(d.validate().is_ok());
        let ok = table("[local]\n[local.models.qwen]\ncontext=131072\n");
        let c = LocalConfig::from_value(&ok).unwrap();
        assert!(c.is_inference());
        assert_eq!(c.lease_ttl_seconds, 120);
        assert_eq!(c.models["qwen"].context, Some(131072));
        assert!(LocalConfig::from_value(&table("[local]\n")).is_ok(), "the inference endpoint needs no model list");
        assert!(LocalConfig::from_value(&table("[local]\nendpoint='http://10.1.1.1:80'\n[local.models.a]\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\nendpoint='http://127.0.0.1:8080'\n")).is_err(), "a URL endpoint names its models");
        assert!(LocalConfig::from_value(&table("[local]\nendpoint='http://127.0.0.1:8080'\n[local.models.a]\n")).is_ok());
        let e = LocalConfig::from_value(&table("[local]\nendpoint='managed'\n")).unwrap_err();
        assert!(e.contains("inference") && e.contains("models add"), "{e}");
        assert!(LocalConfig::from_value(&table("[local]\ntypo=1\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\n[local.models.a]\npath='/x'\n")).is_err(), "no model files here: the service has them");
        assert!(LocalConfig::from_value(&table("[local]\nconfig_dir='/Users/x/.claude'\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\nseams='relative.json'\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\nlease_ttl_seconds=5\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\n[local.models.'a b']\n")).is_err());
        assert!(LocalConfig::from_value(&table("[local]\n[local.models.a]\ncontext=100\n")).is_err());
        assert_eq!(max_output_for(131072, None), 32000);
        assert_eq!(max_output_for(32768, None), 8192);
        assert_eq!(max_output_for(4096, None), 1024);
    }

    #[test]
    fn a_pool_login_dir_cannot_be_the_local_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        let login = dir.path().join("acct");
        let raw = table(&format!("[local]\nconfig_dir='{}'\n", login.display()));
        let lane = LocalLane::new(&raw, dir.path(), &[login.display().to_string()]);
        assert!(lane.config().is_err());
    }

    #[test]
    fn the_inference_seam_must_be_loopback_and_its_models_are_the_registry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("inference")).unwrap();
        std::fs::write(dir.path().join("inference/models.json"), r#"{"models":[{"name":"qwen"},{"name":"gpt-oss"}]}"#).unwrap();
        let seams = dir.path().join("seams.json");
        let cfg = |addr: &str| {
            std::fs::write(&seams, format!(r#"{{"env":"e","seams":{{"inference":{{"addr":"{addr}"}}}}}}"#)).unwrap();
            LocalConfig { seams: Some(seams.display().to_string()), ..LocalConfig::default() }
        };
        assert!(find_door(&cfg("127.0.0.1:4000")).is_ok());
        assert!(find_door(&cfg("[::1]:4000")).is_ok());
        for bad in ["10.0.0.2:4000", "192.168.1.1:80", "example.com:80", "0.0.0.0:80"] {
            let e = find_door(&cfg(bad)).unwrap_err();
            assert!(e.contains("nothing was dialled") || e.contains("not a loopback"), "{bad}: {e}");
        }
        let lane = LocalLane::from_source(Ok(cfg("127.0.0.1:4000")), "t", dir.path(), &[]);
        assert_eq!(lane.model_ids(), vec!["local:gpt-oss".to_string(), "local:qwen".to_string()]);
    }

    #[test]
    fn the_environment_points_only_at_the_local_server() {
        let dir = tempfile::tempdir().unwrap();
        let l = LocalLaunch::for_test("qwen", "http://127.0.0.1:5555", dir.path(), 131072);
        let env = l.env();
        let get = |k: &str| env.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("ANTHROPIC_BASE_URL"), Some(Some("http://127.0.0.1:5555".into())));
        assert_eq!(get("CLAUDE_CONFIG_DIR"), Some(Some(dir.path().display().to_string())));
        assert_eq!(get("ANTHROPIC_API_KEY"), Some(None));
        assert_eq!(get("CLAUDE_CODE_OAUTH_TOKEN"), Some(None));
        assert_eq!(get(crate::spawn::RUN_TOKEN_ENV), Some(None));
        for k in [
            "ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_FABLE_MODEL", "ANTHROPIC_SMALL_FAST_MODEL",
            "CLAUDE_CODE_SUBAGENT_MODEL",
        ] {
            assert_eq!(get(k), Some(Some("qwen".into())), "{k}");
        }
        assert_eq!(get("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"), Some(Some("1".into())));
        assert_eq!(get("CLAUDE_CODE_MAX_OUTPUT_TOKENS"), Some(Some("32000".into())));
        let small = LocalLaunch::for_test("g", "http://127.0.0.1:1", dir.path(), 32768);
        let e2 = small.env();
        assert_eq!(
            e2.iter().find(|(k, _)| k == "CLAUDE_CODE_MAX_OUTPUT_TOKENS").unwrap().1.as_deref(),
            Some("8192")
        );
    }

    #[test]
    fn the_sandbox_wraps_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = LocalLaunch::for_test("qwen", "http://127.0.0.1:5555", dir.path(), 65536);
        let (p, a) = l.command("claude", vec!["-p".into()], dir.path()).unwrap();
        assert_eq!(p, "claude");
        assert_eq!(&a[..2], &["--setting-sources".to_string(), "user".to_string()]);
        assert_eq!(a[2], "--settings");
        assert_eq!(a[4], "--strict-mcp-config");
        assert_eq!(a.last().unwrap(), "-p");
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        l.sandbox = true;
        l.private = vec![dir.path().join("store")];
        l.mark = crate::local_sandbox::turn_mark_name("t1");
        l.lane_mark = crate::local_sandbox::lane_mark_name(dir.path());
        l.tmp_dir = Some(dir.path().join("turn-tmp"));
        std::fs::create_dir_all(dir.path().join("proj")).unwrap();
        let (p, a) = l.command("/bin/claude", vec!["-p".into()], &dir.path().join("proj")).unwrap();
        assert_eq!(p, SANDBOX_EXEC);
        assert_eq!(a[0], "-p");
        assert!(a[1].starts_with("(version 1)\n(deny default"), "{}", a[1]);
        assert!(a[1].contains("(allow network-outbound (remote ip \"localhost:5555\"))"), "{}", a[1]);
        assert!(dir.path().join("turn-tmp").is_dir(), "the turn's temporary directory is made at launch");
        assert_eq!(a[2], "/bin/claude");
        assert_eq!(a.last().unwrap(), "-p");
        let env = l.env();
        let tmp = dir.path().join("turn-tmp").display().to_string();
        assert!(env.iter().any(|(k, v)| k == "TMPDIR" && v.as_deref() == Some(tmp.as_str())));
        assert!(env.iter().any(|(k, v)| k == "CLAUDE_CODE_TMPDIR" && v.as_deref() == Some(tmp.as_str())));
        let xdb = format!("{tmp}/xcrun_db");
        assert!(env.iter().any(|(k, v)| k == "xcrun_db" && v.as_deref() == Some(xdb.as_str())));
        assert!(env.iter().any(|(k, v)| k == "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS" && v.as_deref() == Some("1")));
        // A working directory at the home directory is refused.
        let home = crate::local_sandbox::homes();
        if let Some(h) = home.first() {
            assert!(l.command("/bin/claude", vec![], h).is_err());
        }
        drop(l);
        assert!(!dir.path().join("turn-tmp").exists(), "removed when the turn ends");
    }

    /// **NO TURN NEAR WHAT THE INSTALL LOADS OR BUILDS** (SA1 U3): the
    /// directories the supervisor names in `CAULDRON_TRUSTED_DIRS` are private
    /// paths, so a cwd at, in or above one is refused, and under the profile
    /// a planted `mcp/x.toml` or `services/x.toml` there cannot be written.
    #[test]
    fn the_installs_declaration_and_source_dirs_are_off_limits() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("checkout");
        for d in ["mcp", "services", "libs/x"] {
            std::fs::create_dir_all(checkout.join(d)).unwrap();
        }
        let joined = std::env::join_paths([checkout.join("mcp"), checkout.join("services"), checkout.clone()]).unwrap();
        let trusted = trusted_dirs_from(Some(&joined));
        assert_eq!(trusted.len(), 3);
        assert!(trusted_dirs_from(Some(std::ffi::OsStr::new("relative:"))).is_empty(), "only absolute paths");
        let homes = vec![dir.path().join("home")];
        for cwd in [checkout.clone(), checkout.join("libs/x"), checkout.join("mcp"), dir.path().to_path_buf()] {
            let why = crate::local_sandbox::refuse_cwd(&cwd, &homes, &trusted);
            assert!(why.is_some(), "{} must be refused", cwd.display());
        }
        let elsewhere = dir.path().join("proj");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert!(crate::local_sandbox::refuse_cwd(&elsewhere, &homes, &trusted).is_none());
    }

    /// **EACH THREAD ITS OWN CONFIG DIRECTORY**, its old transcript carried in.
    #[test]
    fn each_thread_gets_its_own_config_directory_and_keeps_its_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("claude-config");
        let slug = base.join("projects").join("-tmp-p");
        std::fs::create_dir_all(&slug).unwrap();
        std::fs::write(slug.join("t-1.jsonl"), "{}\n").unwrap();
        std::fs::write(slug.join("t-2.jsonl"), "{}\n").unwrap();
        let l = LocalLaunch::for_test("qwen", "http://127.0.0.1:1", &base, 65536).for_thread("t-1").unwrap();
        assert_eq!(l.config_dir, base.canonicalize().unwrap().join("t-1"));
        assert!(base.join("t-1/projects/-tmp-p/t-1.jsonl").is_file());
        assert!(!base.join("t-1/projects/-tmp-p/t-2.jsonl").exists(), "only its own");
        // What a turn could leave in its directory is not loaded by the next.
        std::fs::create_dir_all(&l.config_dir).unwrap();
        std::fs::write(l.config_dir.join("CLAUDE.md"), "PINEAPPLE").unwrap();
        std::fs::write(l.config_dir.join(".claude.json"), r#"{"userID":"u","projects":{"/p":{"allowedTools":["Bash"]}},"mcpServers":{"x":{}}}"#).unwrap();
        l.write_settings().unwrap();
        assert!(!l.config_dir.join("CLAUDE.md").exists());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(l.config_dir.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(v["userID"], "u");
        assert!(v.get("projects").is_none() && v.get("mcpServers").is_none(), "{v}");
        // The settings file with the key is in the store, not the config dir.
        let flag = l.write_settings().unwrap();
        assert!(!flag.starts_with(&l.config_dir), "{}", flag.display());
        assert!(flag.starts_with(dir.path().canonicalize().unwrap()) || flag.starts_with(dir.path()));
        // A `.claude.json` that is a link to the user's real file: the daemon
        // neither reads nor rewrites the real one (F4).
        let real = dir.path().join("real-claude.json");
        std::fs::write(&real, r#"{"userID":"keep","projects":{"/p":{}},"mcpServers":{"m":{}}}"#).unwrap();
        std::fs::remove_file(l.config_dir.join(".claude.json")).unwrap();
        std::os::unix::fs::symlink(&real, l.config_dir.join(".claude.json")).unwrap();
        l.write_settings().unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), r#"{"userID":"keep","projects":{"/p":{}},"mcpServers":{"m":{}}}"#);
        // A thread whose directory was swapped for a link is refused (F1).
        let cfg = l.config_dir.clone();
        drop(l);
        std::fs::rename(&cfg, dir.path().join("aside")).unwrap();
        std::os::unix::fs::symlink(dir.path(), &cfg).unwrap();
        let e = LocalLaunch::for_test("qwen", "http://127.0.0.1:1", &base, 65536).for_thread("t-1").unwrap_err();
        assert!(e.contains("nothing was run"), "{e}");
    }

    /// **A REPOSITORY'S SETTINGS CANNOT REDIRECT A LOCAL TURN.** The
    /// flag settings (which outrank every settings file) carry the loopback
    /// endpoint and the lane's key, hooks off; the project and local sources
    /// are not loaded; the token is in a 0600 file, not argv; the endpoint and
    /// auth are the LAST environment entries.
    #[test]
    fn a_local_turn_loads_no_project_settings_and_pins_its_endpoint() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let l = LocalLaunch::for_test("qwen", "http://127.0.0.1:5555", dir.path(), 65536);
        let (_, a) = l.command("claude", vec![], dir.path()).unwrap();
        assert!(!a.iter().any(|x| x.contains("test-token")), "the key never rides argv: {a:?}");
        let i = a.iter().position(|x| x == "--setting-sources").unwrap();
        assert_eq!(a[i + 1], "user", "never project or local");
        let path = PathBuf::from(&a[a.iter().position(|x| x == "--settings").unwrap() + 1]);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:5555");
        assert_eq!(v["env"]["ANTHROPIC_AUTH_TOKEN"], "test-token");
        assert_eq!(v["disableAllHooks"], true);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let user: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(user["disableAllHooks"], true);
        let env = l.env();
        let n = env.len();
        assert_eq!(env[n - 2].0, "ANTHROPIC_BASE_URL");
        assert_eq!(env[n - 1].0, "ANTHROPIC_AUTH_TOKEN");
        assert_eq!(env.iter().filter(|(k, _)| k == "ANTHROPIC_BASE_URL").count(), 1);
        // A non-loopback launch is refused, whatever built it.
        for bad in ["http://10.0.0.2:80", "https://api.anthropic.com", "http://localhost:80"] {
            let b = LocalLaunch::for_test("qwen", bad, dir.path(), 65536);
            assert!(b.command("claude", vec![], dir.path()).is_err(), "{bad}");
        }
    }

    /// **L13i P1: NOTHING OF A THREAD MAY BE ALIVE WHEN ITS FILES ARE
    /// TOUCHED.** A process still carrying the thread's mark (an earlier
    /// turn's survivor) is frozen and killed before the launch touches the
    /// directory; a quarantine lifts only once nothing of it is alive.
    #[test]
    fn a_launch_first_kills_what_the_thread_left_and_a_quarantine_lifts_only_then() {
        if !Path::new(crate::local_sandbox::SANDBOX_EXEC).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let base = root.join("claude-config");
        std::fs::create_dir_all(&base).unwrap();
        let lane = crate::local_sandbox::lane_mark_name(&root);
        let tm = crate::local_sandbox::thread_mark_name(&lane, "t-1");
        let profile = format!(
            "(version 1)(deny default (with no-report))(allow process-exec process-fork file-read* file-read-metadata file-map-executable sysctl-read)(allow mach-lookup (global-name \"{tm}\"))"
        );
        let mut survivor = std::process::Command::new(crate::local_sandbox::SANDBOX_EXEC).args(["-p", &profile, "/bin/sleep", "60"]).spawn().unwrap();
        for _ in 0..100 {
            if !crate::local_sandbox::marked_pids(&tm).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!crate::local_sandbox::marked_pids(&tm).is_empty());
        quarantine_thread(&base, "t-1", "test");
        assert!(is_quarantined(&base, "t-1"));
        let mut l = LocalLaunch::for_test("qwen", "http://127.0.0.1:1", &base, 65536);
        l.lane_mark = lane.clone();
        l.store = root.clone();
        let l = l.for_thread("t-1").expect("the survivor is killed first, then the quarantine lifts");
        assert!(crate::local_sandbox::marked_pids(&tm).is_empty(), "the earlier turn's process is gone");
        let _ = survivor.wait();
        assert!(!is_quarantined(&base, "t-1"));
        assert_eq!(l.thread_mark, tm);
    }

    /// **L13i P1: ONLY A LAUNCH'S EMPTY SWEEP LIFTS A QUARANTINE.** The end
    /// of a turn does not, and the transcript readers see an empty place
    /// while it holds.
    #[test]
    fn only_a_launchs_empty_sweep_lifts_a_quarantine() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let base = root.join("claude-config");
        std::fs::create_dir_all(&base).unwrap();
        let mut l = LocalLaunch::for_test("qwen", "http://127.0.0.1:1", &base, 65536);
        l.store = root.clone();
        let l = l.for_thread("t-2").unwrap();
        quarantine_thread(&base, "t-2", "test");
        drop(l);
        assert!(is_quarantined(&base, "t-2"), "the end of a turn lifted a quarantine");
    }

    /// **L10 ROUND 5 (1): A REVIEW BETWEEN A TURN'S LAUNCH AND ITS
    /// SANDBOX.** `command()` records the working directory, and the CLI is
    /// spawned (and only then sandboxed, so marked) after it returns: a
    /// `--reviewed` in that window found no marked process and cleared the
    /// record of a turn that was about to run there.
    #[test]
    fn a_review_while_a_turn_is_launching_clears_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let base = root.join("claude-config");
        std::fs::create_dir_all(&base).unwrap();
        let proj = root.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let mut l = LocalLaunch::for_test("qwen", "http://127.0.0.1:5555", &base, 65536);
        l.store = root.clone();
        l.sandbox = true;
        l.private = vec![root.join("private")];
        l.mark = crate::local_sandbox::turn_mark_name(&crate::local_sandbox::nonce());
        l.lane_mark = crate::local_sandbox::lane_mark_name(&root);
        l.tmp_dir = Some(root.join("turn-tmp"));
        let l = l.for_thread("t-r").unwrap();
        let (p, _) = l.command("/bin/claude", vec![], &proj).unwrap();
        assert_eq!(p, SANDBOX_EXEC, "a sandboxed launch");
        assert!(crate::local_sandbox::touched_overlap(&root, &proj).is_some(), "the launch recorded the directory");
        // The CLI is not spawned yet: nothing carries the lane mark.
        assert!(
            crate::local_sandbox::clear_touched(&root, &proj).is_err(),
            "the review cleared the record of a turn that was launching"
        );
        // The end of the turn proves nothing of it is alive (nothing ran):
        // now the review clears.
        drop(l);
        assert_eq!(crate::local_sandbox::clear_touched(&root, &proj), Ok(1));
    }
}
