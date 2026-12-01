//! **`soup_changes`**: what landed in a cauldron since a cursor, read
//! through connections that cannot write (never through a writer thread).
//!
//! There are two streams, each a spine's committed-commit counter: the
//! soup's, and the dumps store's (`soup_door::dumps`). Every write that
//! lands bumps its spine's counter by one and stamps its transaction row
//! with the new value (`committed_at`). A cursor
//! (`v1.<soup instance>.<counter>.<dumps counter>`, see [`crate::cursor`])
//! names a point in both; the changes after it are the rows whose
//! `committed_at` is above it, oldest first, in `changes` (the soup) and
//! `dumps` (the dumps store).
//!
//! Each soup change says what the write did, from the pool files' own `*_tx`
//! columns: `create` (it made nodes; `ids` are those nodes), `link` (it made
//! edges between nodes that already existed; `ids` are the edges' sources),
//! `unlink` (it removed edges and did nothing else: a released claim; `ids`
//! are the edges' sources, read from the write's own recorded deltas, since
//! a removed edge is no longer in its pool) or `update` (it changed nodes it
//! did not make). Every pool of the soup is read, the cluster pool
//! included, so a cluster's creation and a claim are changes like any
//! other, on the one counter every pool's writes share. At most
//! [`IDS_PER_CHANGE`] ids are listed per change; `count` is how many there
//! were. Each dump entry is `{seq, at, op: "dump", id, kind, bytes, state}`
//! (ids and sizes, never text).
//!
//! **The kept history.** Rows of `spine.db`'s `transactions` are never
//! deleted, so the stream reaches back to the cauldron's first write: every
//! answer carries `start`, the cursor before it, and `since: start` reads
//! the whole history in order. With `detail`, each soup change also says
//! WHICH write it was and WHAT it did, from the row's own record: `writer`
//! (its initiator: an agent's thread and dispatch, a ripple's kind, run and
//! step, the machinery's operation) and `deltas` (each node made, field
//! set, edge added or removed, node sealed, in the write's own order:
//! field names and edge kinds, never a value or a note). A `supersedes`
//! edge is a `link` delta of that kind. This reads the record as every
//! release since 0.1.6 has written it; nothing is stored for it.
//!
//! A merge (`crate::merge`) lands its records in at most three soup writes
//! (its main write; its ripple part, the records a ripple wrote that nobody
//! decided; and the edges from the first's records to the second's), each a
//! change of an existing op (`create`, or `link`), and each carries `merge`:
//! `{id, part: main|ripple|links, from: {cauldron_id}, counts: {<type>: n},
//! edges}` (plus `resync` when `ids` could not list every record). The dumps
//! it carried are `dump` entries, one per dump, as every dump is its own
//! write.
//!
//! Refusals: a cursor that is not this door's form, or that belongs to
//! another cauldron (or to one removed and made again under the same name),
//! is `cursor_unknown`; one whose counter is above its stream's is
//! `cursor_stale`. With no `since`, the answer is the current cursor and no
//! changes: never a dump of the soup.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::cursor;
use crate::target::Target;
use crate::{Code, Error};

/// The refusals of this module are soup-door errors; a door hands them back
/// by their code (`cursor_unknown`, `cursor_stale`, `store`, `usage`).
type Refusal = Error;

/// How many changes one call answers when it does not say.
pub const DEFAULT_LIMIT: usize = 100;
/// The most one call answers, whatever it asks.
pub const MAX_LIMIT: usize = 1000;
/// The most ids listed for one change.
pub const IDS_PER_CHANGE: usize = 50;

/// What a budgeted call ([`changes_within`]) leaves, beside the reply's own
/// fixed part, for what a door adds to it.
const ROOM_FOR_THE_DOOR: usize = 200;

/// The hint a cut list carries: how to read on from where it stopped.
pub const NEXT: &str = "more changes landed after these: call soup_changes again with `since` set to this answer's `cursor`";

fn store(t: &Target, e: &dyn std::fmt::Display) -> Refusal {
    Error::new(Code::Store, format!("reading cauldron `{}`'s change stream: {e}", t.cauldron.name))
}

fn unknown(t: &Target, since: &str, why: &str) -> Refusal {
    Error::new(
        Code::CursorUnknown,
        format!(
            "`{since}` is not a cursor of cauldron `{}` as it stands ({why}). Nothing was read. Call soup_changes \
             without `since` (or soup_status) for the current cursor, and read the soup itself for what is \
             already there.",
            t.cauldron.name
        ),
    )
}

/// The counters `since` names (the soup's, the dumps store's), checked
/// against this cauldron and its heads. A cursor with no dumps part (one
/// written before dumps existed) is read as dumps counter 0.
pub fn parse_since(t: &Target, since: &str, head: u64, dumps_head: u64) -> Result<(u64, u64), Refusal> {
    parse_since_with(t, since, head, dumps_head, &|n, d| cursor::mark(&t.cauldron, n, d))
}

/// [`parse_since`], with the history mark at `(counter, dumps counter)`
/// read by `mark_at` (through connections the caller already holds).
fn parse_since_with(t: &Target, since: &str, head: u64, dumps_head: u64, mark_at: &dyn Fn(u64, u64) -> Option<String>) -> Result<(u64, u64), Refusal> {
    let parts: Vec<&str> = since.trim().split('.').collect();
    let (inst, n, d, m) = match parts.as_slice() {
        ["v1", inst, n] => (*inst, *n, None, None),
        ["v1", inst, n, d] => (*inst, *n, Some(*d), None),
        ["v1", inst, n, d, m] => (*inst, *n, Some(*d), Some(*m)),
        _ => return Err(unknown(t, since, "a cursor has the form v1.<instance>.<counter>.<dumps counter>.<history mark>")),
    };
    if inst != cursor::instance(&t.cauldron) {
        return Err(unknown(
            t,
            since,
            "it was answered by another cauldron, or by one of the same name that has since been removed and made again",
        ));
    }
    let n: u64 = n.parse().map_err(|_| unknown(t, since, "its counter is not a number"))?;
    let d: u64 = match d {
        None => 0,
        Some(d) => d.parse().map_err(|_| unknown(t, since, "its dumps counter is not a number"))?,
    };
    if n > head || d > dumps_head {
        return Err(Error::new(
            Code::CursorStale,
            format!(
                "`{since}` is ahead of cauldron `{}`, whose cursor is `{}`: it has not seen that many \
                 writes. Nothing was read. Call soup_changes without `since` for the current cursor.",
                t.cauldron.name,
                cursor::marked(&t.cauldron, head, dumps_head, mark_at(head, dumps_head).as_deref())
            ),
        ));
    }
    // The counters are positions; the mark says in which history. Behind or
    // at the head, a cursor whose writes are not this soup's (a soup
    // restored from a copy, or replaced, since it was answered) is never
    // read on: the writes after its counter are not the ones its holder
    // followed on from.
    if let Some(m) = m {
        if mark_at(n, d).as_deref() != Some(m) {
            return Err(unknown(
                t,
                since,
                "it is a cursor of another history of this cauldron: the write it names is not this soup's write at that \
                 counter, so the soup has been restored from a copy, or replaced, since it was answered, and the writes \
                 after it here are not the ones its holder followed on from",
            ));
        }
    }
    Ok((n, d))
}

/// One transaction row of the stream.
struct Row {
    counter: u64,
    hash: String,
    at: String,
    by: Option<String>,
    /// `by` is a label the caller gave itself (`crate::writer_label`).
    declared: bool,
    /// The stored initiator, as JSON (`Null` when unreadable): `detail`'s
    /// `writer`, and a merge's mark (its `dispatch`, or for its ripple part
    /// its ripple initiator's `step_id`: `crate::provenance::parse_mark`).
    initiator: Value,
}

/// The answer: `{env, cauldron, since, cursor, head, start, changes,
/// dumps, more}` (+ `next` when a list stopped short). `cursor` is where to
/// read on from.
pub fn changes(t: &Target, since: Option<&str>, limit: Option<usize>) -> Result<Value, Refusal> {
    changes_within(t, since, limit, false, None)
}

/// The cursor before the cauldron's first write: `since` set to it reads the
/// whole kept history.
pub fn start(t: &Target) -> String {
    cursor::cursor(&t.cauldron, 0, 0)
}

/// [`changes`], and with `detail` each soup change also carries `writer`
/// and `deltas` (at most [`IDS_PER_CHANGE`], `deltas_count` in all): see the
/// module docs.
pub fn changes_detailed(t: &Target, since: Option<&str>, limit: Option<usize>, detail: bool) -> Result<Value, Refusal> {
    changes_within(t, since, limit, detail, None)
}

/// **[`changes_detailed`] whose WORK is bounded by `budget`** (characters of
/// the compact JSON of the changes built, as `max_chars` counts them): once
/// the changes built so far are longer than `budget`, it builds no more,
/// says `more`, and its `cursor` is the last change it built. The
/// whole-reply bound (`budget::budget`, then [`after_budget`]) still cuts the
/// answer to its exact size; this keeps the work in step with what can be
/// answered, so a small `max_chars` is a cheap call. `None`: no bound but
/// `limit`.
///
/// One call opens each store once: the soup's spine, its pools (each only
/// when a change needs it) and the dumps store's spine. Each write's
/// recorded payload is read and parsed once, and only the ids a change
/// lists ([`IDS_PER_CHANGE`]) are looked up.
pub fn changes_within(t: &Target, since: Option<&str>, limit: Option<usize>, detail: bool, budget: Option<usize>) -> Result<Value, Refusal> {
    let soup = t.soup();
    let rd = Reader::open(&soup).map_err(|e| store(t, &e))?;
    let head = cursor::counter_in(&rd.spine).map_err(|e| store(t, &e))?;
    let dumps_conn = if crate::dumps::exists(&t.cauldron) {
        Some(
            spine::offline::read_only_connection(&crate::dumps::dir(&t.cauldron).join(spine::spine_db::SPINE_FILE))
                .map_err(|e| store(t, &e))?,
        )
    } else {
        None
    };
    let dumps_head = match &dumps_conn {
        Some(d) => cursor::counter_in(d).map_err(|e| store(t, &e))?,
        None => 0,
    };
    let mark_at = |n: u64, d: u64| -> Option<String> {
        let s = cursor::write_at(&rd.spine, n)?;
        let dw = if d == 0 { String::new() } else { cursor::write_at(dumps_conn.as_ref()?, d)? };
        Some(cursor::mark_of(&s, &dw))
    };
    let at = |n: u64, d: u64| cursor::marked(&t.cauldron, n, d, mark_at(n, d).as_deref());
    let head_cursor = at(head, dumps_head);
    let Some(since) = since else {
        return Ok(json!({
            "env": t.env.name,
            "cauldron": t.cauldron.name,
            "since": Value::Null,
            "cursor": head_cursor,
            "head": head_cursor,
            "start": start(t),
            "changes": [],
            "dumps": [],
            "more": false,
            "note": "no `since`: this is the current cursor only; pass it as `since` later to read what landed after it",
        }));
    };
    let (from, dumps_from) = parse_since_with(t, since, head, dumps_head, &mark_at)?;
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let rows = rows_after(&rd.spine, from, head, limit + 1).map_err(|e| store(t, &e))?;
    let mut more_soup = rows.len() > limit;
    let rows = &rows[..rows.len().min(limit)];
    let mut dumps = crate::dumps::landed_after(&t.cauldron, dumps_from, dumps_head, limit).map_err(|e| store(t, &e))?;
    let more_dumps = dumps.len() > limit;
    dumps.truncate(limit);
    // What the budget leaves the changes: the reply without them (its
    // cursors, names, dumps and `next`), with room for what a door adds
    // (`resolved_from`, a `truncated` note), taken off.
    let room = budget.map(|b| {
        let skeleton = json!({
            "env": t.env.name, "cauldron": t.cauldron.name, "since": since, "cursor": head_cursor, "head": head_cursor,
            "start": start(t), "changes": [], "dumps": dumps, "more": true, "next": NEXT,
        });
        b.saturating_sub(crate::budget::size(&skeleton) + ROOM_FOR_THE_DOOR)
    });
    let mut list = Vec::new();
    let mut built: Option<u64> = None;
    let mut used = 0usize;
    for r in rows {
        let p = rd.payload(&r.hash).map_err(|e| store(t, &e))?;
        let mut c = change(&rd, r, &p).map_err(|e| store(t, &e))?;
        if detail {
            add_detail(r, &p, &mut c);
        }
        if let Some(room) = room {
            // Only whole changes that fit are kept; the first is kept
            // whatever its size (the reply bound then cuts its fields), so a
            // call always moves on.
            let size = crate::budget::size(&c) + 1;
            if !list.is_empty() && used + size > room {
                more_soup = true;
                break;
            }
            used += size;
        }
        list.push(c);
        built = Some(r.counter);
    }
    let soup_at = match (more_soup, built) {
        (true, Some(last)) => last,
        (true, None) => from,
        (false, _) => head,
    };
    let dumps_at = match (more_dumps, dumps.last().and_then(|d| d["seq"].as_u64())) {
        (true, Some(last)) => last,
        _ => dumps_head,
    };
    let more = more_soup || more_dumps;
    let mut doc = json!({
        "env": t.env.name,
        "cauldron": t.cauldron.name,
        "since": since,
        "cursor": at(soup_at, dumps_at),
        "head": head_cursor,
        "start": start(t),
        "changes": list,
        "dumps": dumps,
        "more": more,
    });
    if more {
        doc["next"] = json!(NEXT);
    }
    Ok(doc)
}

/// After a whole-reply bound cut a list: the cursor's part for that list is
/// moved back to the last item kept, so reading on from it misses nothing.
pub fn after_budget(t: &Target, doc: &mut Value) {
    let dropped = |k: &str| doc["truncated"]["dropped_from"][k].as_u64().unwrap_or(0);
    let (soup_cut, dumps_cut) = (dropped("changes"), dropped("dumps"));
    if soup_cut == 0 && dumps_cut == 0 {
        return;
    }
    let Some(cur) = doc["cursor"].as_str().map(str::to_string) else { return };
    let parts: Vec<&str> = cur.split('.').collect();
    let (Some(s), Some(d)) = (parts.get(2).and_then(|x| x.parse::<u64>().ok()), parts.get(3).and_then(|x| x.parse::<u64>().ok())) else {
        return;
    };
    let last = |k: &str| doc[k].as_array().and_then(|c| c.last()).and_then(|c| c["seq"].as_u64());
    let s = if soup_cut > 0 { last("changes").unwrap_or(s.min(parse_from(doc))) } else { s };
    let d = if dumps_cut > 0 { last("dumps").unwrap_or(d.min(parse_dumps_from(doc))) } else { d };
    doc["cursor"] = json!(cursor::cursor(&t.cauldron, s, d));
    doc["more"] = json!(true);
    doc["next"] = json!(NEXT);
}

/// The soup counter `since` named (0 when unreadable): where to read on
/// from when a cut left no change in the list.
fn parse_from(doc: &Value) -> u64 {
    doc["since"].as_str().and_then(|s| s.split('.').nth(2)).and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn parse_dumps_from(doc: &Value) -> u64 {
    doc["since"].as_str().and_then(|s| s.split('.').nth(3)).and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn rows_after(conn: &rusqlite::Connection, from: u64, head: u64, n: usize) -> Result<Vec<Row>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT committed_at, hash, ts, initiator FROM transactions
             WHERE committed_at IS NOT NULL AND committed_at > ?1 AND committed_at <= ?2
             ORDER BY committed_at LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([from as i64, head as i64, n as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (counter, hash, at, initiator) = row.map_err(|e| e.to_string())?;
        let initiator = serde_json::from_str::<Value>(&initiator).unwrap_or(Value::Null);
        let by = initiator.get("thread").and_then(Value::as_str).map(str::to_string);
        let declared = crate::writer_label::declared_by_caller(&initiator);
        out.push(Row { counter: counter.max(0) as u64, hash, at, by, declared, initiator });
    }
    Ok(out)
}

/// Every pool file of the soup (`<pool>.db`, not `spine.db`), by name.
fn pool_files(soup: &Path) -> Result<Vec<(String, std::path::PathBuf)>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(soup).map_err(|e| format!("listing {}: {e}", soup.display()))? {
        let p = entry.map_err(|e| e.to_string())?.path();
        let stem = p.file_stem().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if p.extension().and_then(|x| x.to_str()) == Some("db") && stem != "spine" {
            out.push((stem, p));
        }
    }
    out.sort();
    Ok(out)
}

/// **One call's read-only connections**: the spine, and each pool opened the
/// first time a change needs it. (With no writer holding the soup, every
/// read-only connection reads a private copy of its file: opening one per
/// change made a long history slow to read.)
struct Reader {
    spine: rusqlite::Connection,
    pools: Vec<(String, std::path::PathBuf, std::cell::OnceCell<Option<rusqlite::Connection>>)>,
}

impl Reader {
    fn open(soup: &Path) -> Result<Reader, String> {
        let spine = spine::offline::read_only_connection(&soup.join(spine::spine_db::SPINE_FILE)).map_err(|e| e.to_string())?;
        let pools = pool_files(soup)?.into_iter().map(|(n, p)| (n, p, std::cell::OnceCell::new())).collect();
        Ok(Reader { spine, pools })
    }

    /// The position of pool `name` among the soup's pools (by name).
    fn index(&self, name: &str) -> usize {
        self.pools.iter().position(|(n, _, _)| n == name).unwrap_or(usize::MAX)
    }

    fn pool(&self, i: usize) -> Option<&rusqlite::Connection> {
        let (_, path, cell) = self.pools.get(i)?;
        cell.get_or_init(|| spine::offline::read_only_connection(path).ok()).as_ref()
    }

    /// A landed write's recorded payload, parsed.
    fn payload(&self, hash: &str) -> Result<spine::delta::CompiledPayload, String> {
        let payload: String = self
            .spine
            .query_row("SELECT payload FROM transactions WHERE hash = ?1 AND decided = 1", [hash], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&payload).map_err(|e| e.to_string())
    }

    /// `{id, type, handle}` of node `id` of pool `i` (type "" and handle
    /// null when the pool does not hold it).
    fn describe(&self, i: usize, id: &str) -> Value {
        let found = self.pool(i).and_then(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT n.node_type, f.value FROM nodes n LEFT JOIN node_fields f ON f.node_id = n.id AND f.field = 'handle' WHERE n.id = ?1",
                )
                .ok()?;
            stmt.query_row([id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))).ok()
        });
        let (ty, h) = found.unwrap_or_default();
        json!({"id": id, "type": ty, "handle": handle(h)})
    }

    /// Whether the edge `src -kind-> dst` of pool `i` that write `hash`
    /// added still stands (its `created_tx` is that write's).
    fn stands(&self, i: usize, src: &str, kind: &str, dst: &spine::pool::QualifiedNodeId, hash: &str) -> bool {
        let Some(conn) = self.pool(i) else { return false };
        let Ok(mut stmt) = conn.prepare_cached("SELECT 1 FROM edges WHERE src = ?1 AND kind = ?2 AND dst_pool = ?3 AND dst = ?4 AND created_tx = ?5") else {
            return false;
        };
        stmt.exists([src, kind, dst.pool.as_str(), dst.id.0.as_str(), hash]).unwrap_or(false)
    }
}

/// What a landed write did, from its own recorded deltas: `create` (it made
/// nodes; `ids` are those nodes), `link` (it made edges, between nodes that
/// already existed: `ids` are the sources of those that still stand, or,
/// when none does and it changed no node, of all it added), `unlink` (it
/// removed edges and did nothing else) or `update` (it changed nodes it did
/// not make). `edges` counts its edges that still stand.
fn change(rd: &Reader, r: &Row, p: &spine::delta::CompiledPayload) -> Result<Value, String> {
    use spine::delta::Delta;
    let mut created: Vec<(usize, String)> = Vec::new();
    let mut created_types: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut standing: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut edges = 0usize;
    let mut added: BTreeSet<(String, String)> = BTreeSet::new();
    let mut removed: BTreeSet<(String, String)> = BTreeSet::new();
    let mut set: Vec<(String, String)> = Vec::new();
    let mut made: BTreeSet<(String, String)> = BTreeSet::new();
    for part in &p.parts {
        let pool = part.pool.as_str().to_string();
        let pi = rd.index(&pool);
        for d in &part.deltas {
            match d {
                Delta::CreateNode { id, node_type, .. } => {
                    created.push((pi, id.0.clone()));
                    *created_types.entry(node_type.to_string()).or_default() += 1;
                    made.insert((pool.clone(), id.0.clone()));
                }
                Delta::AddEdge { src, kind, dst, .. } => {
                    added.insert((pool.clone(), src.0.clone()));
                    if rd.stands(pi, &src.0, kind, dst, &r.hash) {
                        edges += 1;
                        standing.insert((pi, src.0.clone()));
                    }
                }
                Delta::RemoveEdge { src, .. } => {
                    removed.insert((pool.clone(), src.0.clone()));
                }
                Delta::SetField { node, .. } | Delta::Seal { node } => {
                    let k = (pool.clone(), node.0.clone());
                    if !set.contains(&k) {
                        set.push(k);
                    }
                }
            }
        }
    }
    set.retain(|k| !made.contains(k));
    // Created nodes in the pools' order, each pool's in the write's order.
    created.sort_by_key(|(pi, _)| *pi);
    let by_name = |v: Vec<(String, String)>| -> Vec<(usize, String)> { v.into_iter().map(|(pool, id)| (rd.index(&pool), id)).collect() };
    let (op, ids): (&str, Vec<(usize, String)>) = if !created.is_empty() {
        ("create", created)
    } else if !standing.is_empty() {
        ("link", standing.into_iter().collect())
    } else if set.is_empty() && !added.is_empty() {
        ("link", by_name(added.into_iter().collect()))
    } else if set.is_empty() && !removed.is_empty() {
        ("unlink", by_name(removed.into_iter().collect()))
    } else {
        ("update", by_name(set))
    };
    let count = ids.len();
    let listed: Vec<Value> = ids.iter().take(IDS_PER_CHANGE).map(|(pi, id)| rd.describe(*pi, id)).collect();
    let mut c = Map::new();
    c.insert("seq".into(), json!(r.counter));
    c.insert("at".into(), json!(r.at));
    c.insert("op".into(), json!(op));
    c.insert("tx".into(), json!(r.hash));
    if let Some(by) = &r.by {
        c.insert("by".into(), json!(by));
        if r.declared {
            c.insert(crate::writer_label::DECLARED_KEY.into(), json!(true));
        }
    }
    c.insert("count".into(), json!(count));
    if edges > 0 {
        c.insert("edges".into(), json!(edges));
    }
    // A merge (`crate::merge`) is one `create` change (or, for the edges
    // between its parts, a `link`), which says it is one: which merge, from
    // which cauldron, and how many records of each type. A create counts
    // its types from the write's own deltas; a link part looks up the type
    // of each source (only for a merge's change).
    let mark = r.initiator.get("dispatch").or_else(|| r.initiator.get("step_id")).and_then(Value::as_str).and_then(|d| {
        crate::provenance::parse_mark(d)
            .map(|(m, src, _, _)| ("main".to_string(), m, src))
            .or_else(|| crate::provenance::parse_part(d).map(|(part, m, src, _, _)| (part, m, src)))
    });
    if let Some((part, merge, source_id)) = mark {
        let by_type: std::collections::BTreeMap<String, u64> = if op == "create" {
            created_types
        } else {
            let mut t = std::collections::BTreeMap::new();
            for (pi, id) in &ids {
                *t.entry(rd.describe(*pi, id)["type"].as_str().unwrap_or("").to_string()).or_default() += 1;
            }
            t
        };
        let mut m = json!({"id": merge, "part": part, "from": {"cauldron_id": source_id}, "counts": by_type, "edges": edges});
        if count > IDS_PER_CHANGE {
            m["resync"] = json!(format!(
                "this merge created {count} records and `ids` lists the first {IDS_PER_CHANGE}: read the soup again \
                 (soup_regions, soup_nodes) to see them all"
            ));
        }
        c.insert("merge".into(), m);
    }
    c.insert("ids".into(), Value::Array(listed));
    Ok(Value::Object(c))
}

/// A write's initiator as attribution (`writer`): its class and the fields
/// that say who, from the stored JSON as it stands (a class this build does
/// not know is passed as its class alone; a ripple's flag scope is left out).
pub fn writer(initiator: &Value) -> Value {
    let class = initiator.get("class").and_then(Value::as_str).unwrap_or("unknown");
    let keys: &[&str] = match class {
        "agent" => &["thread", "dispatch"],
        "ripple" => &["kind", "run_id", "step_id"],
        "core_mechanical" => &["operation"],
        _ => &[],
    };
    let mut w = Map::new();
    w.insert("class".into(), json!(class));
    for k in keys {
        if let Some(v) = initiator.get(*k) {
            w.insert((*k).into(), v.clone());
        }
    }
    Value::Object(w)
}

/// A landed write's deltas, in its own order, as `detail` lists them: names
/// and ids only, never a field's value or an edge's note.
fn deltas(p: &spine::delta::CompiledPayload) -> Vec<Value> {
    use spine::delta::Delta;
    let mut out = Vec::new();
    for part in &p.parts {
        let pool = part.pool.as_str();
        let edge = |op: &str, src: &str, kind: &str, dst: &spine::pool::QualifiedNodeId| {
            let mut e = json!({"op": op, "pool": pool, "from": src, "kind": kind, "to": dst.id.0});
            if dst.pool.as_str() != pool {
                e["to_pool"] = json!(dst.pool.as_str());
            }
            e
        };
        for d in &part.deltas {
            out.push(match d {
                Delta::CreateNode { id, node_type, state, fields } => {
                    let mut c = json!({"op": "create", "pool": pool, "id": id.0, "type": node_type,
                                       "fields": fields.keys().collect::<Vec<_>>()});
                    if let Some(s) = state {
                        c["state"] = json!(s);
                    }
                    c
                }
                Delta::SetField { node, path, .. } => json!({"op": "set", "pool": pool, "id": node.0, "field": path.join(".")}),
                Delta::AddEdge { src, kind, dst, .. } => edge("link", &src.0, kind, dst),
                Delta::RemoveEdge { src, kind, dst } => edge("unlink", &src.0, kind, dst),
                Delta::Seal { node } => json!({"op": "seal", "pool": pool, "id": node.0}),
            });
        }
    }
    out
}

/// `writer`, `deltas` and `deltas_count` on change `c` of row `r`.
fn add_detail(r: &Row, p: &spine::delta::CompiledPayload, c: &mut Value) {
    let total: usize = p.parts.iter().map(|part| part.deltas.len()).sum();
    c["writer"] = writer(&r.initiator);
    c["deltas_count"] = json!(total);
    c["deltas"] = Value::Array(deltas(p).into_iter().take(IDS_PER_CHANGE).collect());
}

/// A `handle` field's stored JSON text, as the string it holds.
fn handle(stored: Option<String>) -> Value {
    stored.and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null)
}

// ----------------------------------------------------------------- waiting

/// The longest a `soup_changes` call (or `cauldron soup changes --wait`) may
/// wait for a change, in seconds.
pub const WAIT_MAX_SECS: u64 = 60;

/// What a waiting call sleeps on: a generation number that moves whenever
/// something may have landed, and a way to sleep until it moves (or `max`
/// passes).
pub trait Wake: Sync {
    fn generation(&self) -> u64;
    fn wait_past(&self, generation: u64, max: std::time::Duration);
}

/// A [`Wake`] a writer bumps after every write it lands, so every call
/// waiting on it wakes at once (a condition variable: a waiter sleeps, it
/// never spins).
#[derive(Default)]
pub struct Pulse {
    generation: std::sync::Mutex<u64>,
    moved: std::sync::Condvar,
}

impl Pulse {
    /// Something may have landed: wake every waiter.
    pub fn bump(&self) {
        let mut g = self.generation.lock().unwrap_or_else(|p| p.into_inner());
        *g = g.wrapping_add(1);
        self.moved.notify_all();
    }
}

impl Wake for Pulse {
    fn generation(&self) -> u64 {
        *self.generation.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn wait_past(&self, generation: u64, max: std::time::Duration) {
        let g = self.generation.lock().unwrap_or_else(|p| p.into_inner());
        let _ = self.moved.wait_timeout_while(g, max, |now| *now == generation);
    }
}

/// A [`Wake`] that nothing bumps: each wait is a plain sleep of `max`. What a
/// process that writes nothing itself uses (the command line).
pub struct Sleep;

impl Wake for Sleep {
    fn generation(&self) -> u64 {
        0
    }
    fn wait_past(&self, _: u64, max: std::time::Duration) {
        std::thread::sleep(max);
    }
}

/// **[`changes`] that waits**: answers as soon as anything lands after
/// `since` (a soup write or a dump), or when `wait` has passed with nothing
/// (then `changes` is empty and `cursor` is `since`'s point, unchanged).
/// Between looks it sleeps on `wake`, for at most `look` at a time, so a
/// write `wake` is never told about (another process's) is still seen
/// within `look`. `allowed` runs before every look after the first: a
/// refusal there (the grant was revoked, say) ends the wait with that
/// refusal. Nothing is held while it waits: no writer, no lock, no open
/// store. The answer carries `waited: {asked_secs, ms, ended: "landed" |
/// "timeout"}`. `wait` is at most [`WAIT_MAX_SECS`].
pub fn changes_waiting(
    t: &Target,
    since: &str,
    limit: Option<usize>,
    wait: std::time::Duration,
    wake: &dyn Wake,
    look: std::time::Duration,
    allowed: &mut dyn FnMut() -> Result<(), Refusal>,
    detail: bool,
    budget: Option<usize>,
) -> Result<Value, Refusal> {
    if wait > std::time::Duration::from_secs(WAIT_MAX_SECS) {
        return Err(Error::new(Code::Usage, format!("a change wait is 0 to {WAIT_MAX_SECS} seconds")));
    }
    let start = std::time::Instant::now();
    let deadline = start + wait;
    let mut first = true;
    loop {
        if !first {
            allowed()?;
        }
        first = false;
        // The generation is read BEFORE the store, so a write that lands
        // between the look and the sleep moves it and the sleep returns.
        let g = wake.generation();
        let mut doc = changes_within(t, Some(since), limit, detail, budget)?;
        let landed = doc["changes"].as_array().is_some_and(|a| !a.is_empty()) || doc["dumps"].as_array().is_some_and(|a| !a.is_empty());
        let now = std::time::Instant::now();
        if landed || now >= deadline {
            doc["waited"] = json!({
                "asked_secs": wait.as_secs(),
                "ms": now.duration_since(start).as_millis() as u64,
                "ended": if landed { "landed" } else { "timeout" },
            });
            return Ok(doc);
        }
        wake.wait_past(g, (deadline - now).min(look));
    }
}
