//! **Versions of a user grammar** (issue #28, "version it, … a documented
//! way to move to a new version").
//!
//! Records are immutable: a record keeps the version it was written under
//! (its `schema_version` stamp) forever, and moves to a newer version only
//! by being superseded by a record written under it. So a new version never
//! rewrites a record. What it changes is what NEW writes may use:
//!
//! - **taken without a mapping** (every record valid under the version
//!   before stays valid): a new type, a new optional field, a new edge kind,
//!   a new state, a new endpoint of an edge kind, a cap raised or a floor
//!   lowered, a required field made optional, a field widened to `any`, an
//!   at-most-one rule dropped, a mint rule dropped or loosened;
//! - **taken only with an explicit mapping** (the file's `retired` block,
//!   format `cauldron-grammar/2`): a type, field, edge kind or state the new
//!   version no longer declares. Each is listed as removed (`{}`) or renamed
//!   (`{"renamed_to": …}`, naming a thing new in this version). A retired name
//!   STAYS in the pool's pin (a retired field becomes optional), so every
//!   record written under an earlier version stays valid; the door refuses a
//!   new write that uses it, naming the version and the new name;
//! - **refused** (no mapping can make it safe, because a stored record could
//!   stop being valid): a kept field narrowed (made required, its kind
//!   changed other than to `any`, a cap lowered, a floor raised), a new
//!   required field on a kept type, an id prefix changed, an endpoint
//!   removed, an at-most-one rule added, a mint rule added or tightened, a
//!   retired name declared again, and a version number that is not the next.
//!   The way out is a new name (a new field, type or edge kind) with the old
//!   one retired.
//!
//! **The pins.** Nothing is overwritten in place. The pool file keeps its
//! first pin row (`pool_meta`) as `grammar add` wrote it, and each later pin
//! is a new row of its `pool_pins` history (insert-only; the newest is the
//! pool's pin): the version's own grammar plus every retired declaration.
//! The spine's registry row is likewise left as written, and every
//! version's pin, file grammar and mapping are inserted into
//! `user_pool_versions`, so each record's stamp names a grammar that can
//! still be read, in the pool file and in the spine.
//!
//! **The fence.** The first time a soup's user grammar gets a second
//! version, the spine's schema version moves from 1 to 2
//! ([`crate::spine_db::SPINE_SCHEMA_VERSIONED`]). A release that knows no
//! versions refuses to open such a soup for writing by name (its pins
//! declare retired names that release would let a write use); this one and
//! later ones open it.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::error::{Result, SpineError};
use crate::schema_def::{FieldDef, FieldKind, NodeTypeDef, PoolGrammar, TypeRef};
use crate::user_grammar::Problem;

/// The history table: one row per version of a user pool, insert-only.
pub const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS user_pool_versions (
  pool         TEXT NOT NULL,
  version      INTEGER NOT NULL,
  digest       TEXT NOT NULL,
  pin          TEXT NOT NULL CHECK (json_valid(pin)),
  file         TEXT NOT NULL CHECK (json_valid(file)),
  retired_here TEXT NOT NULL CHECK (json_valid(retired_here)),
  retired_all  TEXT NOT NULL CHECK (json_valid(retired_all)),
  at           TEXT NOT NULL,
  by           TEXT NOT NULL,
  PRIMARY KEY (pool, version)
) WITHOUT ROWID;
"#;

/// One retired name: removed, or renamed to a name new in its version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_to: Option<String>,
}

/// A `retired` block: the names a version no longer declares, each mapped.
/// Fields and states are named `<type>.<name>` (no name holds a `.`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retired {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_types: BTreeMap<String, Retire>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Retire>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub edge_kinds: BTreeMap<String, Retire>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, Retire>,
}

impl Retired {
    pub fn is_empty(&self) -> bool {
        self.node_types.is_empty() && self.fields.is_empty() && self.edge_kinds.is_empty() && self.states.is_empty()
    }
    pub fn is_retired_type(&self, t: &str) -> bool {
        self.node_types.contains_key(t)
    }
    /// `t.f` retired, or `f` of a retired type.
    pub fn is_retired_field(&self, t: &str, f: &str) -> bool {
        self.is_retired_type(t) || self.fields.contains_key(&format!("{t}.{f}"))
    }
    pub fn is_retired_edge(&self, k: &str) -> bool {
        self.edge_kinds.contains_key(k)
    }
    pub fn is_retired_state(&self, t: &str, s: &str) -> bool {
        self.is_retired_type(t) || self.states.contains_key(&format!("{t}.{s}"))
    }
    /// Every retired name, in words (`node type `x` (renamed `y`)`), sorted.
    pub fn described(&self) -> Vec<String> {
        let mut out = Vec::new();
        let say = |what: &str, name: &str, r: &Retire| match &r.renamed_to {
            Some(to) => format!("{what} `{name}` (renamed `{to}`)"),
            None => format!("{what} `{name}` (removed)"),
        };
        for (n, r) in &self.node_types {
            out.push(say("node type", n, r));
        }
        for (n, r) in &self.fields {
            out.push(say("field", n, r));
        }
        for (n, r) in &self.edge_kinds {
            out.push(say("edge kind", n, r));
        }
        for (n, r) in &self.states {
            out.push(say("state", n, r));
        }
        out.sort();
        out
    }
    /// Where a name went, following renames to the end of the chain:
    /// `None` when `name` is not retired; `Some(Some(live))` when it was
    /// renamed (perhaps several times) to `live`, which is not retired;
    /// `Some(None)` when it, or a name it was renamed to, was removed.
    fn follow(map: &BTreeMap<String, Retire>, name: &str) -> Option<Option<String>> {
        let mut cur = map.get(name)?;
        for _ in 0..1024 {
            let Some(to) = &cur.renamed_to else { return Some(None) };
            match map.get(to) {
                None => return Some(Some(to.clone())),
                Some(next) => cur = next,
            }
        }
        Some(None)
    }
    /// The live name of edge kind `k` ([`Self::follow`]).
    pub fn live_edge(&self, k: &str) -> Option<Option<String>> {
        Self::follow(&self.edge_kinds, k)
    }
    /// The live name of node type `t`.
    pub fn live_type(&self, t: &str) -> Option<Option<String>> {
        Self::follow(&self.node_types, t)
    }
    /// The live name of field `f` of type `t` (the field's own name).
    pub fn live_field(&self, t: &str, f: &str) -> Option<Option<String>> {
        Self::follow(&self.fields, &format!("{t}.{f}")).map(|o| o.map(|tf| tf.split_once('.').map(|(_, f)| f.to_string()).unwrap_or(tf)))
    }
    /// The live name of state `s` of type `t`.
    pub fn live_state(&self, t: &str, s: &str) -> Option<Option<String>> {
        Self::follow(&self.states, &format!("{t}.{s}")).map(|o| o.map(|ts| ts.split_once('.').map(|(_, s)| s.to_string()).unwrap_or(ts)))
    }
    /// A one-of alternative of type `t` with every retired name it names
    /// mapped to its live name; `None` when it names a removed name (no new
    /// write can meet it: a dead alternative).
    pub fn map_alternative(&self, t: &str, a: &crate::schema_def::MintAlternative) -> Option<crate::schema_def::MintAlternative> {
        let mut out = crate::schema_def::MintAlternative::default();
        for (k, n) in &a.edges {
            let k = match self.live_edge(k) {
                None => k.clone(),
                Some(Some(live)) => live,
                Some(None) => return None,
            };
            let e = out.edges.entry(k).or_insert(0);
            *e = (*e).max(*n);
        }
        for f in &a.fields {
            out.fields.insert(match self.live_field(t, f) {
                None => f.clone(),
                Some(Some(live)) => live,
                Some(None) => return None,
            });
        }
        Some(out)
    }

    /// `self` with `more` added (a later version's own block over the ones
    /// before it).
    pub fn with(&self, more: &Retired) -> Retired {
        let mut r = self.clone();
        r.node_types.extend(more.node_types.clone());
        r.fields.extend(more.fields.clone());
        r.edge_kinds.extend(more.edge_kinds.clone());
        r.states.extend(more.states.clone());
        r
    }
}

/// One version of a user pool, as the spine records it.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionRow {
    pub pool: String,
    pub version: u32,
    /// [`crate::user_grammar::digest`] of `pin`.
    pub digest: String,
    /// The pool's pin under this version: `file` plus every retired name.
    pub pin: PoolGrammar,
    /// The version's own grammar, as its file declared it.
    pub file: PoolGrammar,
    /// The names this version retired (its file's `retired` block).
    pub retired_here: Retired,
    /// Every name retired by this version and the ones before it.
    pub retired_all: Retired,
    pub at: String,
    pub by: String,
}

fn has_table(conn: &Connection) -> Result<bool> {
    let n: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'user_pool_versions'", [], |r| r.get(0))?;
    Ok(n > 0)
}

fn parse<T: serde::de::DeserializeOwned>(pool: &str, what: &str, text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| {
        SpineError::hard(format!(
            "the spine's record of user pool `{pool}`'s versions (table `user_pool_versions`, its `{what}`) will not parse: {e}. \
             It was edited by hand; restore the whole soup directory (spine and every pool) from one backup"
        ))
    })
}

/// Every recorded version of `pool`, oldest first. Empty for a pool that
/// never had a second version (its one version is its registry row,
/// [`crate::user_registry::Row`]).
pub fn versions(conn: &Connection, pool: &str) -> Result<Vec<VersionRow>> {
    if !has_table(conn)? {
        return Ok(vec![]);
    }
    let mut q = conn.prepare(
        "SELECT version, digest, pin, file, retired_here, retired_all, at, by FROM user_pool_versions WHERE pool = ?1 ORDER BY version",
    )?;
    let rows = q.query_map([pool], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (version, digest, pin, file, here, all, at, by) = row?;
        out.push(VersionRow {
            pool: pool.to_string(),
            version: u32::try_from(version).unwrap_or(0),
            digest,
            pin: parse(pool, "pin", &pin)?,
            file: parse(pool, "file", &file)?,
            retired_here: parse(pool, "retired_here", &here)?,
            retired_all: parse(pool, "retired_all", &all)?,
            at,
            by,
        });
    }
    Ok(out)
}

/// The history of a registered pool: its recorded versions, or, for a pool
/// that has only ever had one, that one version made from its registry row.
pub fn history(conn: &Connection, row: &crate::user_registry::Row) -> Result<Vec<VersionRow>> {
    let vs = versions(conn, &row.pool)?;
    if !vs.is_empty() {
        return Ok(vs);
    }
    Ok(vec![VersionRow {
        pool: row.pool.clone(),
        version: row.version,
        digest: crate::user_grammar::digest(&row.grammar),
        pin: row.grammar.clone(),
        file: row.grammar.clone(),
        retired_here: Retired::default(),
        retired_all: Retired::default(),
        at: added_at(conn, &row.pool)?.unwrap_or_default(),
        by: "grammar add".into(),
    }])
}

fn added_at(conn: &Connection, pool: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(conn.query_row("SELECT added_at FROM user_pools WHERE pool = ?1", [pool], |r| r.get(0)).optional()?)
}

/// The names retired in `pool` (every version's), empty when none.
pub fn retired(conn: &Connection, pool: &str) -> Result<Retired> {
    Ok(versions(conn, pool)?.last().map(|v| v.retired_all.clone()).unwrap_or_default())
}

/// **Names the code gives a fixed meaning** in a user grammar's pool, by
/// name alone, each with what it means. The one rule for them: a user
/// grammar may declare one (or not), and once declared, no later version
/// renames or retires it (`name_has_fixed_meaning`); its declaration may
/// change only as any other may (an endpoint added, a cap raised). The
/// door, the merge and the reads would otherwise go on treating the old
/// name as the meaning, or stop treating any name as it.
pub const FIXED_EDGE_KINDS: &[(&str, &str)] = &[
    ("supersedes", "supersession: reads compute `superseded_by` and hide superseded records from it, a merge carries a superseded record as history by it, and it is written only with the record that supersedes, never in a loop"),
    ("narrows", "the door refuses a loop of it"),
];
/// The fields with a fixed meaning ([`FIXED_EDGE_KINDS`]'s rule).
pub const FIXED_FIELDS: &[(&str, &str)] = &[
    ("meta", "it carries `meta.cites` (`soup cite`, citation checks) and `meta.merged_from` (what a merge writes)"),
    ("handle", "reads, search and the change feed show a record by it"),
    ("body", "search reads it, and a sealed record's body is erased by it"),
];

/// **What every user pool of a soup retires and stores**, by kind: what a
/// new record of any pool can still point at.
#[derive(Debug, Clone, Default)]
pub struct SoupView {
    /// Per kind, the types retired by its versions.
    pub retired: BTreeMap<String, BTreeSet<String>>,
    /// Per kind, the types of which its pool file stores a record.
    pub held: BTreeMap<String, BTreeSet<String>>,
    /// Every live registered user pool's pin, by kind.
    pub pins: BTreeMap<String, PoolGrammar>,
}

impl SoupView {
    /// Can a new record point at a `t` of the pool of `kind`?
    pub fn reach_ok(&self, kind: &str, t: &str) -> bool {
        !self.retired.get(kind).is_some_and(|r| r.contains(t)) || self.held.get(kind).is_some_and(|h| h.contains(t))
    }
    fn retired_of(&self, kind: &str) -> BTreeSet<String> {
        self.retired.get(kind).cloned().unwrap_or_default()
    }
    fn held_of(&self, kind: &str) -> BTreeSet<String> {
        self.held.get(kind).cloned().unwrap_or_default()
    }
}

/// The types of which the pool file at `file` stores a record.
fn held_types(file: &std::path::Path) -> Result<BTreeSet<String>> {
    let mut h = BTreeSet::new();
    if file.exists() {
        let p = crate::pool::Pool::open_read_only(file)?;
        let snap = p.snapshot()?;
        for t in p.grammar().node_types.keys() {
            if !snap.nodes_of(t, None)?.is_empty() {
                h.insert(t.clone());
            }
        }
    }
    Ok(h)
}

/// The [`SoupView`] of the soup at `dir`, read through connections that
/// cannot write.
pub fn soup_view(dir: &std::path::Path) -> Result<SoupView> {
    let mut v = SoupView::default();
    let spine = dir.join(crate::spine_db::SPINE_FILE);
    if !spine.exists() {
        return Ok(v);
    }
    let conn = crate::offline::read_only_connection(&spine)?;
    for row in crate::user_registry::read(&conn)?.unwrap_or_default().into_values().filter(crate::user_registry::Row::is_live) {
        let last = history(&conn, &row)?.pop();
        v.retired.insert(row.kind.clone(), last.map(|l| l.retired_all.node_types.into_keys().collect()).unwrap_or_default());
        v.held.insert(row.kind.clone(), held_types(&crate::pool::Pool::path_in(dir, &crate::schema_def::PoolName::new(row.pool.clone())))?);
        v.pins.insert(row.kind.clone(), row.grammar.clone());
    }
    Ok(v)
}

fn unwritable_problem(at: String, why: String, fix: Vec<serde_json::Value>) -> Problem {
    let mut pr = problem("type_unwritable", at, why);
    pr.fix = Some(fix);
    pr
}

/// **The `type_unwritable` problems of the pin `j` makes**, across the soup
/// at `dir` ([`crate::user_grammar::unwritable_with`]): this pool's own
/// types, judged with what it retires and stores; and every other user
/// pool's types, judged as they would stand with this version's
/// retirements, when one of them becomes unwritable by it (another pool's
/// mint rule reaching a type this version retires, of which none is stored).
pub fn unwritable_problems(j: &Judged, dir: &std::path::Path) -> Result<Vec<Problem>> {
    use crate::user_grammar::{fix_remove, fix_set, unwritable_with};
    let kind = j.pin.kind.as_str().to_string();
    let before = soup_view(dir)?;
    let mut after = before.clone();
    after.retired.insert(kind.clone(), j.retired_all.node_types.keys().cloned().collect());
    after.held.entry(kind.clone()).or_insert_with(|| held_types(&crate::pool::Pool::path_in(dir, &j.pin.pool)).unwrap_or_default());
    let mut out = Vec::new();
    let (own_r, own_h) = (after.retired_of(&kind), after.held_of(&kind));
    for (t, why) in unwritable_with(&j.pin, &own_r, &|t| own_h.contains(t), &|k, t| after.reach_ok(k, t)) {
        out.push(unwritable_problem(
            format!("node_types/{t}"),
            format!("{why}. Drop the rule (or give its edge a target a new record can point at)"),
            vec![fix_remove(&["node_types", &t, "required_edges_at_mint"]), fix_remove(&["node_types", &t, "required_at_mint_any_of"])],
        ));
    }
    // Newly retired here: what the other pools may reach that this version takes away.
    let newly: BTreeSet<String> = after.retired_of(&kind).difference(&before.retired_of(&kind)).cloned().collect();
    for (k, pin) in before.pins.iter().filter(|(k, _)| **k != kind) {
        let (r, h) = (before.retired_of(k), before.held_of(k));
        let was: BTreeSet<String> = unwritable_with(pin, &r, &|t| h.contains(t), &|kk, t| before.reach_ok(kk, t)).into_iter().map(|(t, _)| t).collect();
        for (t, why) in unwritable_with(pin, &r, &|t| h.contains(t), &|kk, tt| after.reach_ok(kk, tt)) {
            if was.contains(&t) {
                continue;
            }
            // The types of this pool that pool's rule reaches and this version retires: kept, they fix it.
            let needed: Vec<String> = pin
                .edge_kinds
                .values()
                .flat_map(|e| e.to.iter())
                .filter_map(|r| match r {
                    TypeRef::Reach { kind: rk, node_type } if rk.as_str() == kind && newly.contains(node_type) => Some(node_type.clone()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let mut fix = Vec::new();
            for x in &needed {
                fix.push(fix_remove(&["retired", "node_types", x]));
                if let Ok(def) = serde_json::to_value(j.pin.node_types.get(x)) {
                    fix.push(fix_set(&["node_types", x], def));
                }
            }
            out.push(unwritable_problem(
                format!("pools/{}/node_types/{t}", pin.pool),
                format!(
                    "pool `{}`'s {why} once this version retires {} with none stored. Keep {} in this version, or first add a version of `{}` whose edge reaches the new name",
                    pin.pool,
                    needed.iter().map(|x| format!("`{kind}:{x}`")).collect::<Vec<_>>().join(", "),
                    needed.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", "),
                    pin.pool
                ),
                fix,
            ));
        }
    }
    Ok(out)
}

/// The `type_unwritable` problems of the pool of `kind` as it stands in the
/// soup at `dir` (what `grammar check` of a registered version's file, or of
/// a new grammar, adds to the rules that need no soup).
pub fn unwritable_now(g: &PoolGrammar, dir: &std::path::Path) -> Result<Vec<Problem>> {
    let view = soup_view(dir)?;
    let k = g.kind.as_str();
    let (r, h) = (view.retired_of(k), view.held_of(k));
    Ok(crate::user_grammar::unwritable_with(g, &r, &|t| h.contains(t), &|kk, t| view.reach_ok(kk, t))
        .into_iter()
        .map(|(t, why)| {
            unwritable_problem(
                format!("node_types/{t}"),
                format!("{why}. Drop the rule (or give its edge a target a new record can point at)"),
                vec![crate::user_grammar::fix_remove(&["node_types", &t, "required_edges_at_mint"]), crate::user_grammar::fix_remove(&["node_types", &t, "required_at_mint_any_of"])],
            )
        })
        .collect())
}

/// **The grammar operations' test seam**: `SPINE_GRAMMAR_FAULT=<step>`
/// aborts the process right after that step, in a build with this crate's
/// `fault-injection` feature only (ignored otherwise). The steps:
/// `pool-linked` (a first pool's file linked into the soup, before the
/// spine registers it), `version-recorded` (a version's spine transaction
/// committed, before the pool file's pin is appended), `remove-moved` (a
/// removed pool's file moved to `.removed/`, before the registry marks it).
pub fn grammar_fault(step: &str) {
    #[cfg(feature = "fault-injection")]
    if std::env::var("SPINE_GRAMMAR_FAULT").is_ok_and(|v| v == step) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "SPINE_GRAMMAR_FAULT: aborting after `{step}`");
        std::process::abort();
    }
    #[cfg(not(feature = "fault-injection"))]
    let _ = step;
}

/// What judging a new version found.
#[derive(Debug, Clone)]
pub struct Judged {
    /// The pin the version would give the pool.
    pub pin: PoolGrammar,
    /// What it adds or loosens, in words (taken with no mapping).
    pub added: Vec<String>,
    /// What it retires, in words (taken with the mapping).
    pub retired: Vec<String>,
    /// Every cumulative retired name, with this version's.
    pub retired_all: Retired,
    /// Everything refused; empty when the version is taken.
    pub problems: Vec<Problem>,
    /// Taken, but worth knowing: a renamed type no edge lets its new type
    /// point at (its stored records cannot be superseded by the new type).
    pub notes: Vec<String>,
}

/// The edge kinds of `pin` by which a record of `from` may point at a
/// stored record of `to` (a local endpoint of `to`; `same_as_source` only
/// when the two are the same type).
pub fn edges_between(pin: &PoolGrammar, from: &str, to: &str) -> Vec<String> {
    pin.edge_kinds
        .iter()
        .filter(|(_, e)| {
            let leaves = e.from.iter().any(|r| matches!(r, TypeRef::Local { node_type } if node_type == from) || matches!(r, TypeRef::SameAsSource));
            let arrives = e.to.iter().any(|r| matches!(r, TypeRef::Local { node_type } if node_type == to) || (from == to && matches!(r, TypeRef::SameAsSource)));
            leaves && arrives
        })
        .map(|(k, _)| k.clone())
        .collect()
}

/// "a" or "an" before a backticked name (`an `author``, `a `book``).
pub fn article(name: &str) -> &'static str {
    if name.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" }
}

/// **Can a `live` record supersede an `old` one in `pin`?** By the edge kind
/// `supersedes` (the one name the code treats as supersession,
/// [`FIXED_EDGE_KINDS`]): `Ok` when it leaves `live` and arrives at `old`
/// (`same_as_source` arrives when the two are one type). Else what a version
/// must change, every part of it: in words (each an imperative clause), and
/// as `fix` operations on the version's file
/// ([`crate::user_grammar::apply_fix`]).
pub fn supersede_how(pin: &PoolGrammar, live: &str, old: &str) -> std::result::Result<(), (String, Vec<serde_json::Value>)> {
    use serde_json::to_value;
    let local = |t: &str| TypeRef::Local { node_type: t.to_string() };
    let Some(e) = pin.edge_kinds.get("supersedes") else {
        let mut def = crate::schema_def::EdgeKindDef {
            from: Default::default(),
            to: Default::default(),
            at_most_one_per_from: true,
            at_most_one_per_to: false,
            fields: Default::default(),
        };
        def.from.insert(local(live));
        def.to.insert(TypeRef::SameAsSource);
        if live != old {
            def.to.insert(local(old));
        }
        let v = to_value(&def).unwrap_or_default();
        return Err((
            format!("declare an edge kind `supersedes` (the pool declares no edge kind `supersedes`), leaving `{live}` and arriving at `{old}`: \"supersedes\": {v}"),
            vec![crate::user_grammar::fix_set(&["edge_kinds", "supersedes"], v)],
        ));
    };
    let leaves = e.from.iter().any(|r| matches!(r, TypeRef::Local { node_type } if node_type == live) || matches!(r, TypeRef::SameAsSource));
    let arrives = e.to.iter().any(|r| matches!(r, TypeRef::Local { node_type } if node_type == old) || (live == old && matches!(r, TypeRef::SameAsSource)));
    let (mut words, mut ops) = (Vec::new(), Vec::new());
    if !arrives {
        let mut to = e.to.clone();
        to.insert(local(old));
        words.push(format!("add {{\"at\": \"local\", \"node_type\": \"{old}\"}} to the `to` of edge kind `supersedes`"));
        ops.push(crate::user_grammar::fix_set(&["edge_kinds", "supersedes", "to"], to_value(to.iter().collect::<Vec<_>>()).unwrap_or_default()));
    }
    if !leaves {
        let mut from = e.from.clone();
        from.insert(local(live));
        words.push(format!("add `{live}` to its `from` ({{\"at\": \"local\", \"node_type\": \"{live}\"}})"));
        ops.push(crate::user_grammar::fix_set(&["edge_kinds", "supersedes", "from"], to_value(from.iter().collect::<Vec<_>>()).unwrap_or_default()));
    }
    if words.is_empty() {
        Ok(())
    } else {
        Err((words.join(", and "), ops))
    }
}


fn problem(rule: &'static str, at: impl Into<String>, detail: impl Into<String>) -> Problem {
    Problem { rule, at: at.into(), detail: detail.into(), fix: None }
}

/// **Judge `next` (its grammar and `retired` block) as the version after
/// `prev`.** `prev.file` is what is live; `prev.retired_all` what earlier
/// versions retired. Answers the pin and every problem.
pub fn judge(prev: &VersionRow, next: &PoolGrammar, retired: &Retired) -> Judged {
    let old = &prev.file;
    let gone = &prev.retired_all;
    let mut ps: Vec<Problem> = Vec::new();
    let mut added: Vec<String> = Vec::new();
    let mut p = |rule, at: String, detail: String| ps.push(problem(rule, at, detail));

    if next.kind != old.kind {
        p("kind_differs", "kind".into(), format!("a version of `{}` keeps its kind; this file's is `{}`", old.kind, next.kind));
    }
    if next.version != prev.version + 1 {
        p(
            "version_not_next",
            "version".into(),
            format!(
                "pool `{}` holds `{}@{}`; its next version is {} (a version number is never taken twice and never skipped), not {}",
                prev.pool,
                old.kind,
                prev.version,
                prev.version + 1,
                next.version
            ),
        );
    }

    // Names an earlier version retired are never declared again.
    for t in next.node_types.keys() {
        if gone.is_retired_type(t) {
            p("retired_name_reused", format!("node_types/{t}"), format!("node type `{t}` was retired by an earlier version; its records keep that meaning, so the name is not declared again"));
        }
    }
    for k in next.edge_kinds.keys() {
        if gone.is_retired_edge(k) {
            p("retired_name_reused", format!("edge_kinds/{k}"), format!("edge kind `{k}` was retired by an earlier version; the name is not declared again"));
        }
    }
    for (t, d) in &next.node_types {
        for f in d.fields.keys() {
            if gone.fields.contains_key(&format!("{t}.{f}")) {
                p("retired_name_reused", format!("node_types/{t}/fields/{f}"), format!("field `{t}.{f}` was retired by an earlier version; the name is not declared again"));
            }
        }
        for s in &d.states {
            if gone.states.contains_key(&format!("{t}.{s}")) {
                p("retired_name_reused", format!("node_types/{t}/states/{s}"), format!("state `{t}.{s}` was retired by an earlier version; the name is not declared again"));
            }
        }
    }

    // Every mapping names something the version before declared, and a
    // rename names something new in this version.
    let new_type = |t: &str| next.node_types.contains_key(t) && !old.node_types.contains_key(t);
    let mut targets: BTreeSet<String> = BTreeSet::new();
    let mut rename = |p: &mut dyn FnMut(&'static str, String, String), at: String, what: &str, name: &str, r: &Retire, is_new: bool| {
        if let Some(to) = &r.renamed_to {
            if !is_new {
                p("rename_target_not_new", at.clone(), format!("{what} `{name}` is renamed `{to}`, which is not a {what} this version adds; a rename names where the meaning went, a name new in this version"));
            }
            if !targets.insert(format!("{what}:{to}")) {
                p("rename_target_twice", at, format!("two retired names are renamed `{to}`"));
            }
        }
    };
    for (t, r) in &retired.node_types {
        let at = format!("retired/node_types/{t}");
        if !old.node_types.contains_key(t) {
            p("retired_unknown", at.clone(), format!("node type `{t}` is not one version {} declares", prev.version));
        } else if next.node_types.contains_key(t) {
            p("retired_still_declared", at.clone(), format!("node type `{t}` is retired and declared in the same file"));
        }
        rename(&mut p, at, "node type", t, r, r.renamed_to.as_deref().is_some_and(new_type));
    }
    for (tf, r) in &retired.fields {
        let at = format!("retired/fields/{tf}");
        let Some((t, f)) = tf.split_once('.') else {
            p("retired_name_shape", at, format!("a retired field is named `<type>.<field>`, not `{tf}`"));
            continue;
        };
        match (old.node_types.get(t), next.node_types.get(t)) {
            (Some(o), _) if !o.fields.contains_key(f) => p("retired_unknown", at.clone(), format!("type `{t}` has no field `{f}` in version {}", prev.version)),
            (None, _) => p("retired_unknown", at.clone(), format!("version {} declares no type `{t}`", prev.version)),
            (Some(_), None) => p("retired_needless", at.clone(), format!("type `{t}` is retired whole (`retired.node_types`), and its fields with it")),
            (Some(_), Some(n)) if n.fields.contains_key(f) => p("retired_still_declared", at.clone(), format!("field `{tf}` is retired and declared in the same file")),
            _ => {}
        }
        let is_new = r.renamed_to.as_deref().is_some_and(|to| match to.split_once('.') {
            Some((tt, ff)) => tt == t && next.node_types.get(tt).is_some_and(|d| d.fields.contains_key(ff)) && !old.node_types.get(tt).is_some_and(|d| d.fields.contains_key(ff)),
            None => false,
        });
        rename(&mut p, at, "field", tf, r, is_new);
    }
    for (k, r) in &retired.edge_kinds {
        let at = format!("retired/edge_kinds/{k}");
        if !old.edge_kinds.contains_key(k) {
            p("retired_unknown", at.clone(), format!("edge kind `{k}` is not one version {} declares", prev.version));
        } else if next.edge_kinds.contains_key(k) {
            p("retired_still_declared", at.clone(), format!("edge kind `{k}` is retired and declared in the same file"));
        }
        let is_new = r.renamed_to.as_deref().is_some_and(|to| next.edge_kinds.contains_key(to) && !old.edge_kinds.contains_key(to));
        rename(&mut p, at, "edge kind", k, r, is_new);
    }
    for (ts, r) in &retired.states {
        let at = format!("retired/states/{ts}");
        let Some((t, s)) = ts.split_once('.') else {
            p("retired_name_shape", at, format!("a retired state is named `<type>.<state>`, not `{ts}`"));
            continue;
        };
        match (old.node_types.get(t), next.node_types.get(t)) {
            (Some(o), _) if !o.states.iter().any(|x| x == s) => p("retired_unknown", at.clone(), format!("type `{t}` has no state `{s}` in version {}", prev.version)),
            (None, _) => p("retired_unknown", at.clone(), format!("version {} declares no type `{t}`", prev.version)),
            (Some(_), None) => p("retired_needless", at.clone(), format!("type `{t}` is retired whole, and its states with it")),
            (Some(_), Some(n)) if n.states.iter().any(|x| x == s) => p("retired_still_declared", at.clone(), format!("state `{ts}` is retired and declared in the same file")),
            _ => {}
        }
        let is_new = r.renamed_to.as_deref().is_some_and(|to| match to.split_once('.') {
            Some((tt, ss)) => tt == t && next.node_types.get(tt).is_some_and(|d| d.states.iter().any(|x| x == ss)) && !old.node_types.get(tt).is_some_and(|d| d.states.iter().any(|x| x == ss)),
            None => false,
        });
        rename(&mut p, at, "state", ts, r, is_new);
    }

    // A name the code gives a fixed meaning is never renamed or retired.
    for (k, why) in FIXED_EDGE_KINDS {
        if let Some(r) = retired.edge_kinds.get(*k) {
            let how = if r.renamed_to.is_some() { "renamed" } else { "retired" };
            p(
                "name_has_fixed_meaning",
                format!("retired/edge_kinds/{k}"),
                format!("edge kind `{k}` is not {how}: the code gives that name a fixed meaning ({why}), so every version keeps it. It may gain endpoints (a type rename adds the old type to its `to`)"),
            );
        }
    }

    // ... nor is anything renamed INTO one: the stored records hold the old
    // name, which no reader follows, so the mapping would claim a meaning the
    // code does not give them.
    for (k, r) in &retired.edge_kinds {
        if let Some((to, why)) = r.renamed_to.as_deref().and_then(|to| FIXED_EDGE_KINDS.iter().find(|(n, _)| *n == to)) {
            p(
                "name_has_fixed_meaning",
                format!("retired/edge_kinds/{k}"),
                format!("edge kind `{k}` is not renamed `{to}`: the code gives `{to}` a fixed meaning ({why}) by its name alone, and the edges stored under `{k}` would not have it. Retire `{k}` as removed, and declare `{to}` as a new edge kind if it is wanted"),
            );
        }
    }
    for (tf, r) in &retired.fields {
        let Some(to) = r.renamed_to.as_deref().and_then(|to| to.split_once('.')).map(|(_, f)| f) else { continue };
        if let Some((_, why)) = FIXED_FIELDS.iter().find(|(n, _)| *n == to) {
            p(
                "name_has_fixed_meaning",
                format!("retired/fields/{tf}"),
                format!("field `{tf}` is not renamed `{to}`: the code gives `{to}` a fixed meaning ({why}) by its name alone, and the values stored under the old name would not have it. Retire `{tf}` as removed, and declare `{to}` as a new field if it is wanted"),
            );
        }
    }
    for (tf, r) in &retired.fields {
        let Some((t, f)) = tf.split_once('.') else { continue };
        if let Some((_, why)) = FIXED_FIELDS.iter().find(|(n, _)| *n == f) {
            let how = if r.renamed_to.is_some() { "renamed" } else { "retired" };
            p(
                "name_has_fixed_meaning",
                format!("retired/fields/{tf}"),
                format!("field `{t}.{f}` is not {how}: the code gives the name `{f}` a fixed meaning ({why}), so every version of a type that declares it keeps it"),
            );
        }
    }

    // What the version before declared and this one does not: mapped, or refused.
    let unmapped = |what: &str, name: &str, key: &str| {
        format!("{what} `{name}` is in version {} and not in this file. A removal or a rename is taken only when the file maps it: format `cauldron-grammar/2` and `\"retired\": {{\"{key}\": {{\"{name}\": {{}}}}}}` (removed) or `{{\"renamed_to\": \"<new name>\"}}` (renamed)", prev.version)
    };
    for (t, od) in &old.node_types {
        let Some(nd) = next.node_types.get(t) else {
            if !retired.node_types.contains_key(t) {
                p("removed_without_mapping", format!("node_types/{t}"), unmapped("node type", t, "node_types"));
            }
            continue;
        };
        let at = format!("node_types/{t}");
        if od.id_prefix != nd.id_prefix {
            p("prefix_changed", format!("{at}/id_prefix"), format!("type `{t}`'s id prefix is `{}` and stays so: every id it minted keeps naming its record. A new prefix is a new type (and the old one retired)", od.id_prefix.clone().unwrap_or_default()));
        }
        for (f, of) in &od.fields {
            let fat = format!("{at}/fields/{f}");
            match nd.fields.get(f) {
                None => {
                    if !retired.fields.contains_key(&format!("{t}.{f}")) {
                        p("removed_without_mapping", fat, unmapped("field", &format!("{t}.{f}"), "fields"));
                    }
                }
                Some(nf) => field_change(&mut p, &fat, &format!("field `{t}.{f}`"), of, nf, &mut added),
            }
        }
        for (f, nf) in &nd.fields {
            if !od.fields.contains_key(f) {
                if nf.required {
                    p("new_field_required", format!("{at}/fields/{f}"), format!("field `{t}.{f}` is new and required, so every record of `{t}` written before would stop being valid. Declare it optional, or make a new type"));
                } else {
                    added.push(format!("field `{t}.{f}`"));
                }
            }
        }
        for s in &od.states {
            if !nd.states.contains(s) && !retired.states.contains_key(&format!("{t}.{s}")) {
                p("removed_without_mapping", format!("{at}/states/{s}"), unmapped("state", &format!("{t}.{s}"), "states"));
            }
        }
        for s in &nd.states {
            if !od.states.contains(s) {
                added.push(format!("state `{t}.{s}`"));
            }
        }
        for (k, n) in &nd.required_edges_at_mint {
            // A rule moved onto the new name of an edge kind this version
            // renames is the same rule.
            let renamed_from = retired.edge_kinds.iter().find(|(_, r)| r.renamed_to.as_deref() == Some(k.as_str())).map(|(o, _)| o);
            match od.required_edges_at_mint.get(k).or_else(|| renamed_from.and_then(|o| od.required_edges_at_mint.get(o))) {
                Some(o) if n <= o => {}
                _ => p("mint_rule_tightened", format!("{at}/required_edges_at_mint/{k}"), format!("type `{t}` now needs {n} `{k}` edge(s) at mint, more than version {} did; a mint rule is only dropped or loosened by a version", prev.version)),
            }
        }
        // One-of rules. An old alternative, its retired names mapped to their
        // live names through `retired_all`, is kept when the new rule has
        // an alternative no stricter than it (the same, or with fewer
        // edges, lower counts or fewer fields); an old alternative naming a
        // REMOVED name is dead (no new write can meet it) and need not be
        // kept. A rule dropped whole loosens; one added where there was
        // none narrows.
        let all_now = gone.with(retired);
        if !nd.required_at_mint_any_of.is_empty() && od.required_at_mint_any_of.is_empty() {
            p("mint_rule_tightened", format!("{at}/required_at_mint_any_of"), format!("type `{t}` gains a one-of mint rule version {} did not have; a new record would have to meet it, so a version only drops or loosens a mint rule", prev.version));
        } else if !nd.required_at_mint_any_of.is_empty() {
            let no_stricter = |n: &crate::schema_def::MintAlternative, o: &crate::schema_def::MintAlternative| {
                n.edges.iter().all(|(k, c)| o.edges.get(k).is_some_and(|oc| c <= oc)) && n.fields.is_subset(&o.fields)
            };
            let mut loosened = false;
            for (i, oa) in od.required_at_mint_any_of.iter().enumerate() {
                let Some(mapped) = all_now.map_alternative(t, oa) else { continue };
                match nd.required_at_mint_any_of.iter().find(|n| no_stricter(n, &mapped)) {
                    Some(n) => loosened |= *n != mapped,
                    None => p(
                        "mint_rule_tightened",
                        format!("{at}/required_at_mint_any_of"),
                        format!(
                            "type `{t}`'s one-of mint rule drops alternative {i} of version {} ({}), which a new record can still meet; keep it (with any renamed name under its new name), loosen it, or drop the whole rule",
                            prev.version,
                            describe_alternative(&mapped)
                        ),
                    ),
                }
            }
            if loosened || nd.required_at_mint_any_of.len() > od.required_at_mint_any_of.len() {
                added.push(format!("type `{t}` one-of mint rule loosened"));
            }
        }
    }
    for t in next.node_types.keys() {
        if !old.node_types.contains_key(t) {
            added.push(format!("node type `{t}`"));
        }
    }
    for (k, oe) in &old.edge_kinds {
        let at = format!("edge_kinds/{k}");
        let Some(ne) = next.edge_kinds.get(k) else {
            if !retired.edge_kinds.contains_key(k) {
                p("removed_without_mapping", at, unmapped("edge kind", k, "edge_kinds"));
            }
            continue;
        };
        for (side, o, n) in [("from", &oe.from, &ne.from), ("to", &oe.to, &ne.to)] {
            for r in o.difference(n) {
                let all = gone.with(retired);
                let remedy = match r {
                    TypeRef::Local { node_type } if all.is_retired_type(node_type) => match all.live_type(node_type).flatten() {
                        Some(live) => format!(
                            "Type `{node_type}` is retired (its live name is `{live}`), and its stored records keep their `{k}` edges: keep `{node_type}` among its `{side}` endpoints and add `{live}` beside it"
                        ),
                        None => format!("Type `{node_type}` is retired, and its stored records keep their `{k}` edges: keep `{node_type}` among its `{side}` endpoints"),
                    },
                    _ => "A narrower edge is a new edge kind (and this one retired)".to_string(),
                };
                p("endpoint_removed", format!("{at}/{side}"), format!("edge kind `{k}` no longer lists {} among its `{side}` endpoints; a stored edge may use it. {remedy}", type_ref(r)));
            }
            for r in n.difference(o) {
                added.push(format!("edge kind `{k}` {side} {}", type_ref(r)));
            }
        }
        for (flag, o, n) in [("at_most_one_per_from", oe.at_most_one_per_from, ne.at_most_one_per_from), ("at_most_one_per_to", oe.at_most_one_per_to, ne.at_most_one_per_to)] {
            if n && !o {
                p("at_most_one_added", format!("{at}/{flag}"), format!("edge kind `{k}` gains `{flag}`; records written before may hold more than one"));
            }
        }
        for (f, of) in &oe.fields {
            match ne.fields.get(f) {
                None => p("edge_field_removed", format!("{at}/fields/{f}"), format!("edge field `{k}.{f}` is gone; stored edges carry it. An edge field is kept, or the edge kind is retired for a new one")),
                Some(nf) => field_change(&mut p, &format!("{at}/fields/{f}"), &format!("edge field `{k}.{f}`"), of, nf, &mut added),
            }
        }
        for (f, nf) in &ne.fields {
            if !oe.fields.contains_key(f) {
                if nf.required {
                    p("new_field_required", format!("{at}/fields/{f}"), format!("edge field `{k}.{f}` is new and required; stored `{k}` edges have none"));
                } else {
                    added.push(format!("edge field `{k}.{f}`"));
                }
            }
        }
    }
    for k in next.edge_kinds.keys() {
        if !old.edge_kinds.contains_key(k) {
            added.push(format!("edge kind `{k}`"));
        }
    }

    // The pin: this version's grammar, every retired declaration kept.
    let retired_all = gone.with(retired);
    // A mint rule may not require a retired name: no new record could meet
    // it, so the type could never be written again, nor a stored record of
    // it superseded (the one way a record moves to a new version). The
    // remedy names the live name, following renames to the end.
    let instead = |live: Option<Option<String>>, what: &str, name: &str| match live {
        Some(Some(n)) => format!("name the {what} `{n}` instead of `{name}` (its live name)"),
        _ => format!("remove `{name}` from the rule (it was removed)"),
    };
    for (t, d) in &next.node_types {
        for k in d.required_edges_at_mint.keys() {
            if retired_all.is_retired_edge(k) {
                p(
                    "mint_rule_names_retired",
                    format!("node_types/{t}/required_edges_at_mint/{k}"),
                    format!(
                        "type `{t}` requires edge kind `{k}` at mint, which is retired: no new `{t}` could be written. Drop the rule, or {}, at the same count",
                        instead(retired_all.live_edge(k), "edge kind", k)
                    ),
                );
            }
        }
        for (i, alt) in d.required_at_mint_any_of.iter().enumerate() {
            let mut fixes: Vec<String> = alt.edges.keys().filter(|k| retired_all.is_retired_edge(k)).map(|k| instead(retired_all.live_edge(k), "edge kind", k)).collect();
            fixes.extend(alt.fields.iter().filter(|f| retired_all.is_retired_field(t, f)).map(|f| instead(retired_all.live_field(t, f), "field", f)));
            if !fixes.is_empty() {
                p(
                    "mint_rule_names_retired",
                    format!("node_types/{t}/required_at_mint_any_of/{i}"),
                    format!("type `{t}`'s one-of mint rule, alternative {i}, needs a retired name: {} (or drop the whole rule)", fixes.join("; ")),
                );
            }
        }
    }
    for pr in ps.iter_mut() {
        pr.fix = fix_for(pr, prev, next, &retired_all);
    }
    let pin = pin_of(&prev.pin, next, &retired_all);
    added.sort();
    added.dedup();
    let mut notes = Vec::new();
    for (t, r) in &retired.node_types {
        let Some(to) = &r.renamed_to else { continue };
        if let Err((how, _)) = supersede_how(&pin, to, t) {
            notes.push(format!(
                "no edge lets {} `{to}` point at {} `{t}`, so a stored `{t}` cannot be superseded by {} `{to}` (a `same_as_source` endpoint reaches the record's own type only); to let it, a version must {how}",
                article(to), article(t), article(to)
            ));
        }
    }
    // A record holding a field, state or edge kind this version retires
    // moves to it only by being superseded by a record of its own type.
    let mut touched: BTreeSet<String> = BTreeSet::new();
    touched.extend(retired.fields.keys().chain(retired.states.keys()).filter_map(|k| k.split_once('.').map(|(t, _)| t.to_string())));
    for k in retired.edge_kinds.keys() {
        if let Some(e) = old.edge_kinds.get(k) {
            touched.extend(e.from.iter().filter_map(|r| match r {
                TypeRef::Local { node_type } => Some(node_type.clone()),
                _ => None,
            }));
        }
    }
    for t in touched.iter().filter(|t| pin.node_types.contains_key(*t) && !retired_all.is_retired_type(t)) {
        if let Err((how, _)) = supersede_how(&pin, t, t) {
            notes.push(format!(
                "records of `{t}` written before that hold a name this version retires move to it only by being superseded, and no edge kind lets {} `{t}` supersede {} `{t}`; to let it, a version must {how}",
                article(t), article(t)
            ));
        }
    }
    Judged { pin, added, retired: retired.described(), retired_all, problems: ps, notes }
}

/// **The edit of the file a problem's remedy describes**
/// ([`crate::user_grammar::Problem::fix`]), from its rule and where it is:
/// what was there in the version before, put back; a retirement that was
/// not mapped, mapped as a removal; a rule naming a retired name, moved onto
/// the live name; a number, the next. `None` for a problem whose way out is a
/// choice the owner makes (another name).
fn fix_for(pr: &Problem, prev: &VersionRow, next: &PoolGrammar, all_now: &Retired) -> Option<Vec<serde_json::Value>> {
    use crate::user_grammar::{fix_remove as rm, fix_set as set};
    use serde_json::{json, to_value, Value};
    let old = &prev.file;
    let seg: Vec<&str> = pr.at.split('/').collect();
    let f2 = || set(&["format"], json!(crate::user_grammar::FORMAT_2));
    let old_field = |seg: &[&str]| -> Option<FieldDef> {
        match seg {
            ["node_types", t, "fields", f, ..] => old.node_types.get(*t)?.fields.get(*f).cloned(),
            ["edge_kinds", k, "fields", f, ..] => old.edge_kinds.get(*k)?.fields.get(*f).cloned(),
            _ => None,
        }
    };
    let map_list = |t: &str, list: &[crate::schema_def::MintAlternative]| -> Value {
        json!(list.iter().filter_map(|a| all_now.map_alternative(t, a)).collect::<Vec<_>>())
    };
    Some(match (pr.rule, seg.as_slice()) {
        ("removed_without_mapping", ["node_types", t]) => vec![f2(), set(&["retired", "node_types", t], json!({}))],
        ("removed_without_mapping", ["node_types", t, "fields", f]) => vec![f2(), set(&["retired", "fields", &format!("{t}.{f}")], json!({}))],
        ("removed_without_mapping", ["node_types", t, "states", st]) => vec![f2(), set(&["retired", "states", &format!("{t}.{st}")], json!({}))],
        ("removed_without_mapping", ["edge_kinds", k]) => vec![f2(), set(&["retired", "edge_kinds", k], json!({}))],
        ("prefix_changed", ["node_types", t, "id_prefix"]) => vec![set(&["node_types", t, "id_prefix"], json!(old.node_types.get(*t)?.id_prefix))],
        ("field_now_required" | "new_field_required", path) => {
            let mut p: Vec<&str> = path.to_vec();
            p.push("required");
            vec![set(&p, json!(false))]
        }
        ("field_kind_changed", path @ [.., "kind"]) => vec![set(path, json!(old_field(path)?.kind))],
        ("cap_lowered", path @ [.., "max_chars"]) => match old_field(path)?.max_chars {
            Some(c) => vec![set(path, json!(c))],
            None => vec![rm(path)],
        },
        ("floor_raised", path @ [.., "min_chars"]) => match old_field(path)?.min_chars {
            Some(c) => vec![set(path, json!(c))],
            None => vec![rm(path)],
        },
        ("endpoint_removed", ["edge_kinds", k, side]) => {
            let (o, n) = (old.edge_kinds.get(*k)?, next.edge_kinds.get(*k)?);
            let (o, n) = if *side == "from" { (&o.from, &n.from) } else { (&o.to, &n.to) };
            vec![set(&["edge_kinds", k, side], to_value(o.union(n).collect::<Vec<_>>()).ok()?)]
        }
        ("at_most_one_added", ["edge_kinds", k, flag]) => vec![set(&["edge_kinds", k, flag], json!(false))],
        ("edge_field_removed", path @ ["edge_kinds", _, "fields", _]) => vec![set(path, to_value(old_field(path)?).ok()?)],
        ("mint_rule_tightened", ["node_types", t, "required_edges_at_mint", k]) => {
            let back = all_now
                .edge_kinds
                .iter()
                .find(|(_, r)| r.renamed_to.as_deref() == Some(*k))
                .map(|(o, _)| o.as_str())
                .unwrap_or(k);
            match old.node_types.get(*t)?.required_edges_at_mint.get(back) {
                Some(c) => vec![set(&["node_types", t, "required_edges_at_mint", k], json!(c))],
                None => vec![rm(&["node_types", t, "required_edges_at_mint", k])],
            }
        }
        ("mint_rule_tightened", ["node_types", t, "required_at_mint_any_of"]) => {
            let o = &old.node_types.get(*t)?.required_at_mint_any_of;
            if o.is_empty() {
                vec![rm(&["node_types", t, "required_at_mint_any_of"])]
            } else {
                vec![set(&["node_types", t, "required_at_mint_any_of"], map_list(t, o))]
            }
        }
        ("mint_rule_names_retired", ["node_types", t, "required_edges_at_mint", k]) => {
            let n = next.node_types.get(*t)?.required_edges_at_mint.get(*k)?;
            let mut ops = vec![rm(&["node_types", t, "required_edges_at_mint", k])];
            if let Some(Some(live)) = all_now.live_edge(k) {
                ops.push(set(&["node_types", t, "required_edges_at_mint", &live], json!(n)));
            }
            ops
        }
        ("mint_rule_names_retired", ["node_types", t, "required_at_mint_any_of", _]) => {
            let list = map_list(t, &next.node_types.get(*t)?.required_at_mint_any_of);
            if list.as_array().is_some_and(Vec::is_empty) {
                vec![rm(&["node_types", t, "required_at_mint_any_of"])]
            } else {
                vec![set(&["node_types", t, "required_at_mint_any_of"], list)]
            }
        }
        ("name_has_fixed_meaning", ["retired", key, name]) if renamed_into_fixed(pr) => {
            vec![set(&["retired", key, name], json!({}))]
        }
        ("name_has_fixed_meaning", ["retired", "edge_kinds", k]) => {
            vec![rm(&["retired", "edge_kinds", k]), set(&["edge_kinds", k], to_value(old.edge_kinds.get(*k)?).ok()?)]
        }
        ("name_has_fixed_meaning", ["retired", "fields", tf]) => {
            let (t, f) = tf.split_once('.')?;
            vec![rm(&["retired", "fields", tf]), set(&["node_types", t, "fields", f], to_value(old.node_types.get(t)?.fields.get(f)?).ok()?)]
        }
        ("version_not_next", _) => vec![set(&["version"], json!(prev.version + 1))],
        ("kind_differs", _) => vec![set(&["kind"], json!(old.kind.as_str()))],
        ("retired_unknown" | "retired_still_declared" | "retired_needless" | "retired_name_shape", path @ ["retired", _, _]) => vec![rm(path)],
        ("rename_target_not_new" | "rename_target_twice", path @ ["retired", _, _]) => vec![set(path, json!({}))],
        ("retired_name_reused", ["node_types", t, "states", st]) => {
            let left: Vec<&String> = next.node_types.get(*t)?.states.iter().filter(|x| x.as_str() != *st).collect();
            vec![set(&["node_types", t, "states"], json!(left))]
        }
        ("retired_name_reused", path) => vec![rm(path)],
        _ => return None,
    })
}

/// Is a `name_has_fixed_meaning` problem at `retired/<key>/<name>` a rename
/// INTO a fixed-meaning name (its remedy: make it a removal), rather than
/// one away from one? Only the into-refusal says "is not renamed `<name>`".
fn renamed_into_fixed(pr: &Problem) -> bool {
    pr.detail.contains("is not renamed `")
}

fn describe_alternative(a: &crate::schema_def::MintAlternative) -> String {
    let mut parts: Vec<String> = a.edges.iter().map(|(k, n)| format!("{n} `{k}`")).collect();
    parts.extend(a.fields.iter().map(|f| format!("field `{f}`")));
    if parts.is_empty() { "nothing".into() } else { parts.join(" and ") }
}

fn type_ref(r: &TypeRef) -> String {
    match r {
        TypeRef::Local { node_type } => format!("`{node_type}`"),
        TypeRef::Reach { kind, node_type } => format!("`{kind}:{node_type}`"),
        TypeRef::SameAsSource => "`same_as_source`".into(),
    }
}

/// A kept field (or edge field): only loosened.
fn field_change(p: &mut impl FnMut(&'static str, String, String), at: &str, what: &str, o: &FieldDef, n: &FieldDef, added: &mut Vec<String>) {
    if n.required && !o.required {
        p("field_now_required", at.to_string(), format!("{what} becomes required; records written before may not carry it"));
    }
    if n.kind != o.kind && n.kind != FieldKind::Any {
        p("field_kind_changed", format!("{at}/kind"), format!("{what} changes kind from `{}` to `{}`; only a widening to `any` keeps every stored value valid", o.kind.name(), n.kind.name()));
    }
    match (o.max_chars, n.max_chars) {
        (None, Some(c)) => p("cap_lowered", format!("{at}/max_chars"), format!("{what} gains a cap of {c}; a stored value may be longer")),
        (Some(a), Some(b)) if b < a => p("cap_lowered", format!("{at}/max_chars"), format!("{what}'s cap goes from {a} to {b}; a stored value may be longer")),
        _ => {}
    }
    if n.min_chars.unwrap_or(0) > o.min_chars.unwrap_or(0) {
        p("floor_raised", format!("{at}/min_chars"), format!("{what}'s floor goes from {} to {}; a stored value may be shorter", o.min_chars.unwrap_or(0), n.min_chars.unwrap_or(0)));
    }
    if n != o && !(n.required && !o.required) {
        added.push(format!("{what} loosened"));
    }
}

/// The pin under a new version: `next`, plus every retired declaration
/// taken from the pin before it (a retired field made optional).
pub fn pin_of(prev_pin: &PoolGrammar, next: &PoolGrammar, retired_all: &Retired) -> PoolGrammar {
    let mut pin = next.clone();
    pin.pool = prev_pin.pool.clone();
    for (t, d) in &prev_pin.node_types {
        if retired_all.is_retired_type(t) && !pin.node_types.contains_key(t) {
            pin.node_types.insert(t.clone(), d.clone());
        }
    }
    for (t, d) in &prev_pin.node_types {
        let Some(nd) = pin.node_types.get_mut(t) else { continue };
        if retired_all.is_retired_type(t) {
            continue;
        }
        for (f, fd) in &d.fields {
            if retired_all.fields.contains_key(&format!("{t}.{f}")) && !nd.fields.contains_key(f) {
                let mut keep = fd.clone();
                keep.required = false;
                nd.fields.insert(f.clone(), keep);
            }
        }
        for s in &d.states {
            if retired_all.states.contains_key(&format!("{t}.{s}")) && !nd.states.contains(s) {
                nd.states.push(s.clone());
            }
        }
    }
    for (k, e) in &prev_pin.edge_kinds {
        if retired_all.is_retired_edge(k) && !pin.edge_kinds.contains_key(k) {
            pin.edge_kinds.insert(k.clone(), e.clone());
        }
    }
    // What each renamed edge kind and field counts as now, followed to the
    // end of its chain: every rule keyed on a name (a mint rule, an
    // at-most-one slice, unlink's required edge) counts the old name's edges
    // and fields under the live one (`PoolGrammar::edge_family`,
    // `PoolGrammar::holds_field`).
    pin.renamed = Default::default();
    for k in retired_all.edge_kinds.keys() {
        if let Some(Some(live)) = retired_all.live_edge(k) {
            pin.renamed.edges.insert(k.clone(), live);
        }
    }
    for tf in retired_all.fields.keys() {
        if let Some((t, f)) = tf.split_once('.') {
            if let Some(Some(live)) = retired_all.live_field(t, f) {
                pin.renamed.fields.insert(tf.clone(), live);
            }
        }
    }
    pin
}

/// **A retired name a write would use**, through the names retired in its
/// pool: the record's type, a field it sets, its state, or the kind of an
/// edge it holds. `None` when the write uses none. The sentence names the
/// version that retired it and the new name, if any.
pub fn retired_use(history: &[VersionRow], node_type: &str, fields: &[&str], state: Option<&str>, edges: &[&str]) -> Option<(String, String)> {
    let last = history.last()?;
    let all = &last.retired_all;
    let short = |o: Option<String>| o.map(|t| t.split_once('.').map(|(_, n)| n.to_string()).unwrap_or(t));
    if all.is_retired_type(node_type) {
        let (v, r) = when(history, |h| h.node_types.get(node_type).cloned());
        let live = all.live_type(node_type).flatten();
        return Some(("retired-type".into(), sentence(&format!("node type `{node_type}`"), &last.pin, v, r.and_then(|r| r.renamed_to), live, "type")));
    }
    for f in fields {
        let key = format!("{node_type}.{f}");
        if all.fields.contains_key(&key) {
            let (v, r) = when(history, |h| h.fields.get(&key).cloned());
            let live = all.live_field(node_type, f).flatten();
            return Some(("retired-field".into(), sentence(&format!("field `{key}`"), &last.pin, v, short(r.and_then(|r| r.renamed_to)), live, "field")));
        }
    }
    if let Some(st) = state {
        let key = format!("{node_type}.{st}");
        if all.states.contains_key(&key) {
            let (v, r) = when(history, |h| h.states.get(&key).cloned());
            let live = all.live_state(node_type, st).flatten();
            return Some(("retired-state".into(), sentence(&format!("state `{key}`"), &last.pin, v, short(r.and_then(|r| r.renamed_to)), live, "state")));
        }
    }
    for k in edges {
        if all.is_retired_edge(k) {
            let (v, r) = when(history, |h| h.edge_kinds.get(*k).cloned());
            let live = all.live_edge(k).flatten();
            return Some(("retired-edge-kind".into(), sentence(&format!("edge kind `{k}`"), &last.pin, v, r.and_then(|r| r.renamed_to), live, "edge kind")));
        }
    }
    None
}

/// **Every retired name a stored record holds**, in words with its live
/// name: its type, the fields it carries, its state, and the kinds of its
/// edges, judged against `all` (the pool's current retirements). Empty for
/// a record that holds none.
pub fn retired_held(all: &Retired, node_type: &str, fields: &[&str], state: Option<&str>, edges: &[&str]) -> Vec<String> {
    let say = |what: String, live: Option<Option<String>>| match live {
        Some(Some(l)) => format!("{what} (now `{l}`)"),
        _ => format!("{what} (removed)"),
    };
    let mut out = Vec::new();
    if all.is_retired_type(node_type) {
        out.push(say(format!("node type `{node_type}`"), all.live_type(node_type)));
    }
    for f in fields {
        if all.fields.contains_key(&format!("{node_type}.{f}")) {
            out.push(say(format!("field `{node_type}.{f}`"), all.live_field(node_type, f)));
        }
    }
    if let Some(st) = state {
        if all.states.contains_key(&format!("{node_type}.{st}")) {
            out.push(say(format!("state `{node_type}.{st}`"), all.live_state(node_type, st)));
        }
    }
    let mut seen = BTreeSet::new();
    for k in edges {
        if all.is_retired_edge(k) && seen.insert(*k) {
            out.push(say(format!("edge kind `{k}`"), all.live_edge(k)));
        }
    }
    out
}

/// The version a record of a pool of `kind` was written under: its stamp,
/// or, for a copy a merge carried (`merged_from` given, read from a record
/// the merge's own transaction created), the version its `merged_from`
/// names, when that is a version of `kind`.
pub fn written_under(kind: &str, stamp: u32, merged_from: Option<&serde_json::Value>) -> u32 {
    merged_from
        .and_then(|m| m.get("schema"))
        .and_then(|s| s.as_str())
        .and_then(|s| s.split_once('@'))
        .filter(|(k, _)| *k == kind)
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(stamp)
}

fn when(history: &[VersionRow], get: impl Fn(&Retired) -> Option<Retire>) -> (u32, Option<Retire>) {
    for v in history {
        if let Some(r) = get(&v.retired_here) {
            return (v.version, Some(r));
        }
    }
    (history.last().map(|v| v.version).unwrap_or(0), None)
}

/// The refusal sentence. `first` is the name the retirement gave; `live`
/// the name at the end of the rename chain (never itself retired), the one
/// a new write uses.
fn sentence(what: &str, pin: &PoolGrammar, v: u32, first: Option<String>, live: Option<String>, noun: &str) -> String {
    let now = format!("`{}@{}`", pin.kind, pin.version);
    let renamed = match (&first, &live) {
        (Some(f), Some(l)) if f == l => format!("and renamed `{f}`"),
        (Some(f), Some(l)) => format!("and renamed `{f}`, which was renamed again since: its live name is `{l}`"),
        (Some(f), None) => format!("and renamed `{f}`, which was removed since"),
        (None, _) => "(removed)".into(),
    };
    match live {
        Some(l) => format!(
            "{what} was retired by `{}@{v}` {renamed}: records written before keep it, and a new write uses the {noun} `{l}` (pool `{}` is at {now}; `cauldron soup grammar show {} --env <env> --cauldron <name>` prints it)",
            pin.kind, pin.pool, pin.pool
        ),
        None => format!("{what} was retired by `{}@{v}` {renamed}: records written before keep it, and no new write uses it (pool `{}` is at {now})", pin.kind, pin.pool),
    }
}

/// Record version `j` of the pool `row` holds: the history (version 1 made
/// from the registry row when this is the pool's first new version), the
/// registry row left as `grammar add` wrote it, and the spine's schema moved to
/// [`crate::spine_db::SPINE_SCHEMA_VERSIONED`]. One transaction on the
/// spine; the caller moves the pool file's pin after it commits.
pub(crate) fn record(conn: &mut Connection, row: &crate::user_registry::Row, file: &PoolGrammar, retired_here: &Retired, j: &Judged, by: &str) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(DDL)?;
    let at: String = tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| r.get(0))?;
    let first = versions(&tx, &row.pool)?.is_empty();
    if first {
        let h = history(&tx, row)?.remove(0);
        tx.execute(
            "INSERT INTO user_pool_versions (pool, version, digest, pin, file, retired_here, retired_all, at, by) VALUES (?1, ?2, ?3, ?4, ?5, '{}', '{}', ?6, ?7)",
            params![row.pool, h.version, h.digest, json(&h.pin), json(&h.file), h.at, h.by],
        )?;
    }
    tx.execute(
        "INSERT INTO user_pool_versions (pool, version, digest, pin, file, retired_here, retired_all, at, by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            row.pool,
            j.pin.version,
            crate::user_grammar::digest(&j.pin),
            json(&j.pin),
            json(file),
            json(retired_here),
            json(&j.retired_all),
            at,
            by
        ],
    )?;
    // The registry row is not written: it stays what `grammar add` wrote,
    // and a read answers the newest version from this history
    // (`user_registry::read`).
    tx.execute(
        "UPDATE spine_state SET spine_schema_version = ?1 WHERE singleton = 1 AND spine_schema_version < ?1",
        params![crate::spine_db::SPINE_SCHEMA_VERSIONED],
    )?;
    tx.commit()?;
    Ok(())
}

/// Serialization for the history's JSON columns.
fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("a grammar serializes")
}

/// When `pin` (a pool file's) is the pin of an EARLIER recorded version of
/// the pool `row` registers: that version. A pool file left there by an add
/// that died between the spine's record and the file's pin, or a copy
/// restored from before a version was added. Such a pin is not a refusal:
/// the newer pin only adds to it, and the next open for writing moves it
/// forward ([`crate::Cauldron::open`]).
pub fn behind(conn: &Connection, row: &crate::user_registry::Row, pin: &PoolGrammar) -> Result<Option<u32>> {
    if pin.version >= row.version {
        return Ok(None);
    }
    Ok(versions(conn, &row.pool)?.into_iter().find(|v| v.version == pin.version && v.pin == *pin).map(|v| v.version))
}

/// How many records of each version a pool file holds (by stamp).
pub fn records_by_version(file: &std::path::Path) -> Result<BTreeMap<u32, usize>> {
    let conn = crate::offline::read_only_connection(file)?;
    let mut q = conn.prepare("SELECT schema_version, count(*) FROM nodes GROUP BY schema_version")?;
    let rows = q.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    let mut out = BTreeMap::new();
    for r in rows {
        let (v, n) = r?;
        out.insert(u32::try_from(v).unwrap_or(0), usize::try_from(n).unwrap_or(0));
    }
    Ok(out)
}

/// A node type's declaration in `pin`, for a reader naming what a record's
/// version declared.
pub fn declared(pin: &PoolGrammar, t: &str) -> Option<NodeTypeDef> {
    pin.node_types.get(t).cloned()
}
