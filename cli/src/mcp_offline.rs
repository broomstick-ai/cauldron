//! **`soup_put` while the `mcp` service is down**: the stdio bridge lands the
//! batch itself.
//!
//! #10, flow 1: an offloaded knowledge packet "must work whether the
//! Cauldron is running or not". `cauldron soup import` always could, from a
//! terminal; this makes the session's own tool do the same. When the bridge
//! finds no service to relay to (no live seam row, or its door refused the
//! connection: never when the service went away mid-call, since that write
//! may have landed), a `soup_put` is answered here, with the same steps and
//! in the same shape as the service's:
//!
//! 1. the arguments as the door reads them (`records`, `cite`, `remint`,
//!    `dry_run`, `allow_duplicate`, `cauldron`; any other is `usage`).
//!    `partial` needs the service's open handle to judge and land in one
//!    hold, so a call with `partial: true` is still refused `service_down`,
//!    saying so;
//! 2. the cauldron resolved and the grant checked as the door does
//!    (`soup_door::grants`: the `cauldron` argument, else `--cauldron` /
//!    `$CAULDRON_CAULDRON`, else the granted project holding the bridge's
//!    working directory; the grant must hold `write`). A cauldron closed to
//!    sessions stays closed: `not_granted`, nothing written;
//! 3. what a read adds is dropped and named in `ignored`, review flags and
//!    ripple provenance are refused, `cite` is added to every record, the
//!    batch's digest is taken, then this session is cited, exactly as the
//!    service's writer does, so the batch-already-landed guard sees the same
//!    batch whichever way it landed;
//! 4. the write itself is `soup_door::import`, the one `cauldron soup import`
//!    makes offline: no live soup daemon, the soup's writer lock held
//!    exclusive, the soup at rest, a held region refused (`region_locked`),
//!    one write, all or nothing;
//! 5. one line in the environment's audit log (`<data root>/mcp/calls.jsonl`,
//!    the service's format), and the answer: the service's document plus
//!    `offline: {landed_by, why}` and the `cursor` after the write.
//!
//! Every other tool is still refused `service_down`: reads and the other
//! writes go through the service only.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use env::Environment;
use serde_json::{json, Map, Value};
use shapewire::envelope::Refusal;
use soup_door::grants::{Grants, Scope};
use soup_door::import::{self, ImportOptions, ImportOutcome};
use soup_door::Target;

use crate::mcp_bridge::Ctx;

/// What `offline.landed_by` says.
pub const LANDED_BY: &str = "the stdio bridge";

/// The arguments `soup_put` takes (besides `_ctx`).
const KEYS: [&str; 7] = ["cauldron", "records", "cite", "remint", "dry_run", "partial", "allow_duplicate"];

fn usage(msg: impl Into<String>) -> Refusal {
    Refusal::new("usage", format!("{}. Nothing was read or written.", msg.into()))
}

fn refusal(e: soup_door::Error) -> Refusal {
    match e.detail {
        Some(d) => Refusal::with_detail(e.code.as_str(), e.message, d),
        None => Refusal::new(e.code.as_str(), e.message),
    }
}

/// The import's sentence, in the door's words rather than the CLI's flags.
fn mcp_words(why: &str) -> String {
    why.replace(
        "If a second copy is really wanted, run the same command with --allow-duplicate.",
        "If a second copy is really wanted, call soup_put again with `allow_duplicate: true`.",
    )
    .replace("--remint", "`remint`")
}

fn ctx_str<'a>(ctx: &'a Ctx, k: &str) -> Option<&'a str> {
    ctx.0.get(k).and_then(Value::as_str)
}

/// The `thread` of the spine initiator, as the service names a session.
fn thread(ctx: &Ctx) -> String {
    let client = ctx_str(ctx, "client").unwrap_or(crate::mcp_bridge::CLIENT);
    match ctx_str(ctx, "session_id") {
        Some(s) => format!("mcp:{client}:{s}"),
        None => format!("mcp:{client}"),
    }
}

/// Does `type` declare a `meta` field in its pool's grammar? A user
/// grammar's type is judged by that cauldron's pin (`user`, read from its
/// pool files, as the service reads it through its handle:
/// `soup_door::grammars::grammar_of_type`), every other type by the built-in
/// grammars.
fn has_meta(user: &[spine::schema_def::PoolGrammar], node_type: Option<&str>) -> bool {
    let Some(t) = node_type else { return false };
    let g = if soup_door::grammars::is_built_in_type(t) {
        soup_door::clusters::grammar_of_type(t)
    } else {
        user.iter().find(|g| g.node_types.contains_key(t)).cloned().or_else(|| soup_door::clusters::grammar_of_type(t))
    };
    let Some(g) = g else { return false };
    g.node_types.get(t).is_some_and(|d| d.fields.contains_key("meta"))
}

/// Add `cite` to `meta.cites` of every record whose type has `meta`, unless
/// an equal citation is already there (`same`). As the service's writer.
fn cite_all(user: &[spine::schema_def::PoolGrammar], records: &[Value], cite: &Value, same: impl Fn(&Value) -> bool) -> Vec<Value> {
    records
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if !has_meta(user, r.get("type").and_then(Value::as_str)) {
                return r;
            }
            let Some(obj) = r.as_object_mut() else { return r };
            let meta = obj.entry("meta").or_insert_with(|| json!({}));
            let Some(meta) = meta.as_object_mut() else { return r };
            let cites = meta.entry("cites").or_insert_with(|| json!([]));
            let Some(list) = cites.as_array_mut() else { return r };
            if !list.iter().any(&same) {
                list.push(cite.clone());
            }
            r
        })
        .collect()
}

fn flag(args: &Map<String, Value>, k: &str) -> Result<bool, Refusal> {
    match args.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(usage(format!("`{k}` of soup_put must be true or false"))),
    }
}

/// The resolved target and the name it resolved to (for the audit line).
fn target(e: &Environment, ctx: &Ctx, explicit: Option<&str>, named: &mut Option<String>) -> Result<Target, Refusal> {
    let grants = Grants::load(e).map_err(refusal)?;
    let cwd = ctx_str(ctx, "cwd").map(std::path::Path::new);
    let res = grants.resolve(&e.name, cwd, explicit, ctx_str(ctx, "cauldron_var")).map_err(refusal)?;
    *named = Some(res.cauldron.clone());
    grants.authorize(e, &res.cauldron, Scope::Write).map_err(refusal)?;
    let cauldron = e
        .find_cauldron(&res.cauldron)
        .ok()
        .flatten()
        .ok_or_else(|| Refusal::new("cauldron_gone", format!("cauldron `{}` no longer exists. Nothing was read or written.", res.cauldron)))?;
    Ok(Target { env: e.clone(), cauldron, resolved_from: Some(res.from.as_text()) })
}

/// **`soup_put`, landed by the bridge** (module docs). `why` is why the
/// service could not be reached. `named` is set to the cauldron the call
/// resolved to, once it is known.
pub fn put(e: &Environment, ctx: &Ctx, args: &Value, why: &str, named: &mut Option<String>) -> Result<Value, Refusal> {
    let Some(args) = args.as_object() else { return Err(usage("the arguments of soup_put must be an object")) };
    if let Some(k) = args.keys().find(|k| k.as_str() != soup_door::catalogue::CTX_KEY && !KEYS.contains(&k.as_str())) {
        return Err(usage(format!("soup_put takes no argument `{k}`")));
    }
    let records = match args.get("records") {
        Some(Value::Array(a)) if !a.is_empty() && a.iter().all(Value::is_object) => a.clone(),
        _ => return Err(usage("`records` of soup_put must be a non-empty list of objects")),
    };
    let cite = match args.get("cite") {
        None | Some(Value::Null) => None,
        Some(c) if c.get("kind").and_then(Value::as_str).is_some_and(|k| !k.is_empty()) => Some(c.clone()),
        Some(_) => return Err(usage("`cite` must be an object with a `kind` (meta.cites form), e.g. {\"kind\":\"url\",\"url\":\"…\"}")),
    };
    let explicit = match args.get("cauldron") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(usage("`cauldron` of soup_put must be a string")),
    };
    let (remint, dry_run, partial, allow_duplicate) =
        (flag(args, "remint")?, flag(args, "dry_run")?, flag(args, "partial")?, flag(args, "allow_duplicate")?);
    if partial {
        return Err(Refusal::new(
            crate::mcp_bridge::SERVICE_DOWN,
            format!(
                "the `mcp` service of environment `{}` is not running ({why}), and a soup_put with `partial: true` lands only \
                 through it. Nothing was read or written. Without `partial`, soup_put still lands while the service is down \
                 (all or nothing); or the owner starts the service from a terminal with `{}`.",
                e.name,
                crate::mcp_door::start_command(&e.name)
            ),
        ));
    }
    let t = target(e, ctx, explicit, named)?;
    let (records, ignored) = soup_door::writeback::strip_read_only(&records);
    soup_door::review::refuse_review_flags(&records).map_err(refusal)?;
    soup_door::review::refuse_ripple_provenance(&records).map_err(refusal)?;
    let mut records = records;
    // The cauldron's user grammars (0.1.20), for which records get `meta`
    // citations; an unreadable pool is refused by the import itself.
    let user = soup_door::grammars::user_pins(&t.cauldron).unwrap_or_default();
    if let Some(c) = &cite {
        records = cite_all(&user, &records, c, |x| x == c);
    }
    let pool = spine::schema_def::PoolName::new(soup_door::reads::DEFAULT_POOL);
    let digest = import::batch_digest(&pool, &records);
    if let Some(s) = ctx_str(ctx, "session_id") {
        let c = json!({"kind": "session", "id": s});
        records = cite_all(&user, &records, &c, |x| x.get("kind") == Some(&json!("session")) && x.get("id") == Some(&json!(s)));
    }
    let opts = ImportOptions { pool: None, dry_run, remint, allow_duplicate, agent: thread(ctx), dispatch: "mcp soup_put".into() };
    let (outcome, cursor) = import::import_digested(&t, &records, &opts, &digest).map_err(refusal)?;
    let offline = json!({
        "landed_by": LANDED_BY,
        "why": format!(
            "the `mcp` service of environment `{}` is not running ({why}), so the bridge judged{} this batch itself, the way \
             `cauldron soup import` does offline, under the same grant",
            e.name,
            if dry_run { "" } else { " and landed" }
        ),
    });
    let mut doc = match outcome {
        ImportOutcome::AlreadyLanded { mut doc, why } => {
            let why = mcp_words(&why);
            doc["why"] = json!(why);
            soup_door::writeback::note_ignored(&mut doc, &ignored);
            return Err(Refusal::with_detail("batch_already_landed", why, doc));
        }
        ImportOutcome::Judged { mut doc, ok: false } if !dry_run => {
            soup_door::writeback::note_ignored(&mut doc, &ignored);
            doc["offline"] = offline;
            let n = doc["refused"].as_u64().unwrap_or(0);
            return Err(Refusal::with_detail(
                "records_refused",
                format!(
                    "{n} of {} record(s) were refused by the soup's grammar, so nothing was written (all or nothing). \
                     `detail.records` names each refused record and why; fix those and call again. (The `mcp` service is \
                     not running, so `partial: true` is not available until it is.)",
                    records.len()
                ),
                doc,
            ));
        }
        ImportOutcome::Judged { doc, .. } => doc,
    };
    soup_door::writeback::note_ignored(&mut doc, &ignored);
    if let Some(from) = &t.resolved_from {
        doc["resolved_from"] = json!(from);
    }
    if let Some(c) = cursor {
        doc["cursor"] = json!(c);
    }
    doc["offline"] = offline;
    Ok(doc)
}

/// One line in `<data root>/mcp/calls.jsonl`, in the service's format: who,
/// which cauldron, how it came out, the transaction and counts; never record
/// text or a citation. A failure to append does not fail the call (the
/// spine's own transaction row is the durable record), and is said on stderr.
pub fn audit(e: &Environment, ctx: &Ctx, cauldron: Option<String>, out: &Result<Value, Refusal>) {
    let doc = match out {
        Ok(d) => Some(d),
        Err(r) => r.detail.as_ref(),
    };
    let mut counts = Map::new();
    let mut tx = None;
    if let Some(d) = doc {
        for k in ["accepted", "refused"] {
            if let Some(n) = d.get(k).and_then(Value::as_u64) {
                counts.insert(k.into(), json!(n));
            }
        }
        if let Some(rs) = d.get("records").and_then(Value::as_array) {
            counts.insert("records".into(), json!(rs.len()));
        }
        tx = d.pointer("/landed/tx").and_then(Value::as_str).map(str::to_string);
    }
    let outcome = match out {
        Ok(d) => d.get("outcome").and_then(Value::as_str).unwrap_or("ok").to_string(),
        Err(r) => r.code.to_string(),
    };
    let line = json!({
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "client": ctx_str(ctx, "client"),
        "session": ctx_str(ctx, "session_id"),
        "cauldron": cauldron,
        "tool": "soup_put",
        "outcome": outcome,
        "tx": tx,
        "counts": counts,
        "via": "bridge",
    });
    let dir = soup_door::grants::store_dir(e);
    let path = dir.join("calls.jsonl");
    // The whole line in ONE write (`O_APPEND`), as the service writes it.
    let wrote = std::fs::create_dir_all(&dir).and_then(|_| {
        std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path).and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()))
    });
    if let Err(err) = wrote {
        eprintln!("cauldron mcp stdio: could not append to the audit log {}: {err}", path.display());
    }
}

/// The JSON-RPC answer to a `soup_put` call `msg` while the service is down
/// (`why`), or `None` for a notification.
pub fn answer(e: &Environment, ctx: &Ctx, msg: &Value, why: &str) -> Option<Value> {
    let id = msg.get("id").filter(|v| !v.is_null())?.clone();
    let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
    let mut named = None;
    let out = put(e, ctx, &args, why, &mut named);
    // Audited as the service audits a write-scoped call: once the arguments
    // were read (a call refused for its arguments alone wrote nothing and
    // named nothing, as at the door, where it is audited too).
    audit(e, ctx, named, &out);
    Some(match out {
        Ok(doc) => shapewire::mcp::result_body(id, shapewire::mcp::tool_result(doc)),
        Err(r) => shapewire::mcp::result_body(id, shapewire::mcp::tool_refused(&r)),
    })
}

/// Is `msg` a `soup_put` call?
pub fn is_put(msg: &Value) -> bool {
    msg.get("method").and_then(Value::as_str) == Some("tools/call") && msg.pointer("/params/name").and_then(Value::as_str) == Some("soup_put")
}
