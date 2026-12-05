//! **A cauldron's grammars, and the user grammars it may gain**
//! (`cauldron soup grammar check | add | list | show`).
//!
//! A soup is made with two pools, `ws` (`workspace@6`) and `cauldron`
//! (`cauldron@1`). A user grammar (an "ontology": its kind always has a
//! hyphen) joins as a third pool by [`add`], an owner act the command line
//! gates (`owner_acts`), after [`spine::user_grammar::parse_file`] and
//! [`spine::user_grammar::check_user`] found nothing wrong with the file.
//!
//! Once it is there, a record of one of its types is written like any other:
//! [`routes`] sends it to its pool by type (types are unique across a
//! cauldron), from `cauldron soup import` and from `soup_put` alike, and the
//! reads find it by type (`nodes`, `search`) and by id (`get`).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use spine::pool::Pool;
use spine::schema_def::{PoolGrammar, PoolName};
use spine::user_grammar::{self as ug, Problem};

use crate::target::Target;
use crate::{refuse, Code, Error, Result};

fn store(err: impl std::fmt::Display) -> Error {
    Error::new(Code::Store, err.to_string())
}

/// Every pool of the cauldron's soup and its pinned grammar, read from the
/// pool files themselves (no writer is needed, and none is taken), and
/// judged: a user pool file `grammar add` would refuse, or one not bound to
/// this soup's spine, is refused by name with the way out
/// ([`spine::user_grammar::refusal`]), so no read routes by it.
pub fn pins(c: &env::Cauldron) -> Result<Vec<PoolGrammar>> {
    let found = pins_as_found(c)?;
    let refs: Vec<&PoolGrammar> = found.iter().collect();
    if let Some(why) = ug::refusal(&c.soup(), &refs).map_err(|e| store(format!("checking cauldron `{}`'s pool files: {e}", c.name)))? {
        refuse!(Code::Store, "REFUSED: cauldron `{}`'s soup: {why}", c.name);
    }
    Ok(found)
}

/// [`pins`] as the files hold them, unjudged (for `grammar list`, which
/// shows what is wrong rather than refusing).
pub fn pins_as_found(c: &env::Cauldron) -> Result<Vec<PoolGrammar>> {
    let soup = c.soup();
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(&soup) else { return Ok(out) };
    let mut files: Vec<std::path::PathBuf> = dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.sort();
    for f in files {
        if f.extension().and_then(|e| e.to_str()) != Some("db") || f.file_name().and_then(|n| n.to_str()) == Some(spine::spine_db::SPINE_FILE) {
            continue;
        }
        let pool = Pool::open_read_only(&f).map_err(|e| store(format!("reading cauldron `{}`'s soup: {}", c.name, ug::unreadable(&f, e))))?;
        // A pool's file is `<pool>.db`, as the spine's open requires: a copy
        // under another name (`reading-list-backup.db`) is not read as the
        // pool it holds.
        if Pool::path_in(&soup, &pool.grammar().pool) != f {
            refuse!(
                Code::Store,
                "REFUSED: cauldron `{}`'s soup holds `{}`, a file of pool `{}` under another name (its file is `{}.db`): a copy \
                 of a pool file left in the soup directory. Move it out of the soup directory; nothing reads or writes the soup's \
                 user pools while it is there",
                c.name,
                f.display(),
                pool.grammar().pool,
                pool.grammar().pool
            );
        }
        out.push(pool.grammar().clone());
    }
    Ok(out)
}

/// The spine's registry of this soup's user pools (`spine::user_registry`),
/// read through a connection that cannot write; empty when it has none.
pub fn registry(c: &env::Cauldron) -> Result<BTreeMap<String, spine::user_registry::Row>> {
    let spine_file = c.soup().join(spine::spine_db::SPINE_FILE);
    if !spine_file.exists() {
        return Ok(BTreeMap::new());
    }
    let conn = spine::offline::read_only_connection(&spine_file).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    Ok(spine::user_registry::read(&conn).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?.unwrap_or_default())
}

/// The live registered user pools whose files are not in the soup.
pub fn missing(c: &env::Cauldron) -> Result<Vec<PoolGrammar>> {
    let soup = c.soup();
    Ok(registry(c)?.into_values().filter(|r| r.is_live() && !Pool::path_in(&soup, &r.grammar.pool).exists()).map(|r| r.grammar).collect())
}

/// What to say about a registered pool whose file is missing.
pub fn missing_note(c: &env::Cauldron, g: &PoolGrammar) -> String {
    let file = Pool::path_in(&c.soup(), &g.pool);
    let written = spine::offline::pool_has_history(&c.soup(), g.pool.as_str()).unwrap_or(true);
    if !written {
        return format!(
            "user pool `{}` (`{}@{}`) is registered in cauldron `{}`'s soup, and its file `{}` was never linked: an add of it was \
             cut short. Run the same `cauldron soup grammar add <file> --env {} --cauldron {}` again to finish it (`cauldron soup \
             grammar show {} --file --env {} --cauldron {} > <file>` writes the registered grammar); nothing was written to the pool",
            g.pool,
            g.kind,
            g.version,
            c.name,
            file.display(),
            c.env,
            c.name,
            g.pool,
            c.env,
            c.name
        );
    }
    format!(
        "user pool `{}` (`{}@{}`) is registered in cauldron `{}`'s soup, but its file `{}` is not there (moved out). Its records \
         cannot be read or written until it is back: put the file back (a copy older than the pool's last write is taken by \
         `cauldron soup grammar rebind {}`). Its kind, types and id prefixes stay registered meanwhile, so no other pool mints \
         its ids",
        g.pool,
        g.kind,
        g.version,
        c.name,
        file.display(),
        g.pool
    )
}

/// When `node_type` is a type of a registered user pool whose file is out,
/// the refusal that says so (reads by type, and writes, of its records).
pub fn refuse_missing_type(c: &env::Cauldron, node_type: &str) -> Result<()> {
    if let Some(g) = missing(c)?.into_iter().find(|g| g.node_types.contains_key(node_type)) {
        return Err(Error::new(Code::NotFound, format!("REFUSED: type `{node_type}` lives in a pool whose file is out: {}", missing_note(c, &g)))
            .with_detail(json!({"reason": "pool-file-missing", "pool": g.pool.as_str(), "type": node_type})));
    }
    Ok(())
}

/// The user grammars among [`pins`]./// The user grammars among [`pins`].
pub fn user_pins(c: &env::Cauldron) -> Result<Vec<PoolGrammar>> {
    Ok(pins(c)?.into_iter().filter(|g| ug::is_user_kind(g.kind.as_str())).collect())
}

/// The pool a record of `node_type` goes to when it is a user type of this
/// cauldron (`None`: a built-in type, or no such type).
pub fn pool_of_type(c: &env::Cauldron, node_type: &str) -> Result<Option<PoolName>> {
    if is_built_in_type(node_type) {
        return Ok(None);
    }
    Ok(user_pins(c)?.into_iter().find(|g| g.node_types.contains_key(node_type)).map(|g| g.pool))
}

/// **The routes a record write uses**, from the handle's pins: `cluster` to
/// the cluster pool, every type of a user grammar to its pool, and every
/// other type to `ws` (the batch's home).
pub fn routes(handle: &spine::Cauldron) -> BTreeMap<String, PoolName> {
    let mut r = crate::clusters::routes();
    for pool in handle.pools() {
        let Some(g) = handle.grammar(pool) else { continue };
        if ug::is_user_kind(g.kind.as_str()) {
            for t in g.node_types.keys() {
                // Never a built-in type's route (the open refuses such a
                // pin; this holds even without it).
                if !is_built_in_type(t) {
                    r.insert(t.clone(), pool.clone());
                }
            }
        }
    }
    r
}

/// Is `t` a type of a built-in grammar of this release?
pub fn is_built_in_type(t: &str) -> bool {
    ug::built_ins().iter().any(|g| g.node_types.contains_key(t))
}

/// The grammar a record of `node_type` is judged by, through `handle`: a
/// user type's pool's pin, else the built-in one
/// ([`crate::clusters::grammar_of_type`]).
pub fn grammar_of_type(handle: &spine::Cauldron, node_type: &str) -> Option<PoolGrammar> {
    if is_built_in_type(node_type) {
        return crate::clusters::grammar_of_type(node_type);
    }
    for pool in handle.pools() {
        if let Some(g) = handle.grammar(pool) {
            if ug::is_user_kind(g.kind.as_str()) && g.node_types.contains_key(node_type) {
                return Some(g.clone());
            }
        }
    }
    crate::clusters::grammar_of_type(node_type)
}

/// One pool, as listed.
pub fn listed(g: &PoolGrammar, nodes: Option<usize>) -> Value {
    let mut v = json!({
        "pool": g.pool.as_str(),
        "kind": g.kind.as_str(),
        "version": g.version,
        "schema": format!("{}@{}", g.kind, g.version),
        "origin": ug::origin(g),
        "types": g.node_types.keys().collect::<Vec<_>>(),
        "prefixes": g.node_types.iter().filter_map(|(t, d)| d.id_prefix.as_ref().map(|p| (t.clone(), json!(p)))).collect::<serde_json::Map<_, _>>(),
    });
    if ug::is_user_kind(g.kind.as_str()) {
        v["digest"] = json!(ug::digest(g));
    }
    if let Some(n) = nodes {
        v["nodes"] = json!(n);
    }
    v
}

fn node_count(c: &env::Cauldron, pool: &PoolName) -> Option<usize> {
    let p = Pool::open_read_only(&Pool::path_in(&c.soup(), pool)).ok()?;
    let snap = p.snapshot().ok()?;
    let mut n = 0;
    for t in p.grammar().node_types.keys() {
        n += snap.nodes_of(t, None).ok()?.len();
    }
    Some(n)
}

/// **The pools of a cauldron**, built-in and user, with their node counts.
/// A pool file that cannot be read at all is listed with `unreadable` (its
/// error) rather than failing the list; one the reads refuse
/// ([`pins`]) is listed with its `problems` and the whole list carries
/// `refused`, the sentence every read and write of the soup answers.
pub fn list(t: &Target) -> Result<Value> {
    let c = &t.cauldron;
    let soup = c.soup();
    let mut pools = Vec::new();
    let mut found = Vec::new();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&soup).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
    files.sort();
    for f in files {
        if f.extension().and_then(|e| e.to_str()) != Some("db") || f.file_name().and_then(|n| n.to_str()) == Some(spine::spine_db::SPINE_FILE) {
            continue;
        }
        match Pool::open_read_only(&f) {
            Ok(p) => found.push(p.grammar().clone()),
            Err(e) => pools.push(json!({"file": f.file_name().and_then(|n| n.to_str()), "unreadable": e.to_string(),
                "way_out": ug::way_out(&f)})),
        }
    }
    let reg = registry(c)?;
    let spine_conn = spine::offline::read_only_connection(&soup.join(spine::spine_db::SPINE_FILE)).ok();
    for g in &found {
        let mut v = listed(g, node_count(c, &g.pool));
        if let Some(row) = reg.get(g.pool.as_str()) {
            v["versions"] = versions_listed(c, row)?;
        }
        if let Ok(Some(why)) = ug::refusal(&soup, &[g]) {
            v["problems"] = json!([{"rule": "refused", "at": "", "detail": why}]);
        }
        // An id `rebind` recorded as lost that the pool holds again: an older
        // release (0.1.19 and before) knows no such list, and its `soup import
        // --pool` can write one. Named, so the owner knows that id now names
        // a new record (and an edge listed `dangling` then reaches it).
        if let Some(conn) = &spine_conn {
            let lost = spine::user_registry::lost_ids(conn, g.pool.as_str()).unwrap_or_default();
            if !lost.is_empty() {
                if let Ok(p) = Pool::open_read_only(&Pool::path_in(&soup, &g.pool)) {
                    if let Ok(snap) = p.snapshot() {
                        let again: Vec<&String> = lost.iter().filter(|id| snap.node(&spine::pool::NodeId((*id).clone())).ok().flatten().is_some()).collect();
                        if !again.is_empty() {
                            v["lost_ids_written_again"] = json!(again);
                            v["lost_ids_note"] = json!("ids `rebind` recorded as lost that the pool holds again: an older release's `soup import --pool` does not know the list and wrote them; each now names a new record");
                        }
                    }
                }
            }
        }
        pools.push(v);
    }
    for r in reg.values().filter(|r| r.is_live() && !found.iter().any(|g| g.pool.as_str() == r.pool)) {
        let mut v = listed(&r.grammar, None);
        v["missing"] = json!(true);
        v["way_out"] = json!(missing_note(c, &r.grammar));
        pools.push(v);
    }
    let mut doc = json!({"env": t.env.name, "cauldron": c.name, "pools": pools});
    let removed: Vec<&str> = reg.values().filter(|r| !r.is_live()).map(|r| r.pool.as_str()).collect();
    if !removed.is_empty() {
        doc["removed"] = json!(removed);
    }
    if let Err(e) = pins(c) {
        doc["refused"] = json!(e.message);
    }
    Ok(doc)
}

/// A user pool's versions, oldest first: each with its digest, when and by
/// whom it was added, how many records the pool holds that were written
/// under it (by their stamp), and what it retired.
pub fn versions_listed(c: &env::Cauldron, row: &spine::user_registry::Row) -> Result<Value> {
    let history = history_of(c, row)?;
    let file = Pool::path_in(&c.soup(), &PoolName::new(row.pool.clone()));
    // `stamped`: the records the store stamped with each version (what it
    // judged their write by); `records`: the records written under each,
    // which for a copy a merge carried is the version its `merged_from`
    // names (`spine::user_versions::written_under`).
    let stamped = if file.exists() { spine::user_versions::records_by_version(&file).map_err(|e| store(e.to_string()))? } else { BTreeMap::new() };
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    if file.exists() {
        let p = Pool::open_read_only(&file).map_err(store)?;
        let snap = p.snapshot().map_err(store)?;
        let writers = crate::provenance::Writers::of(c)?;
        for t in p.grammar().node_types.keys() {
            for n in snap.nodes_of(t, None).map_err(store)? {
                let created = snap.created_tx(&n.id).map_err(store)?.map(|h| h.to_hex());
                let meta = n.fields.get("meta").map(|f| f.value.clone()).unwrap_or(Value::Null);
                let carried = writers.merge_of(created.as_deref(), &meta).is_some();
                *counts.entry(spine::user_versions::written_under(&row.kind, n.schema_version, carried.then(|| &meta["merged_from"]))).or_default() += 1;
            }
        }
    }
    Ok(json!(history
        .iter()
        .map(|v| {
            let mut x = json!({"version": v.version, "schema": format!("{}@{}", row.kind, v.version), "digest": v.digest, "added_at": v.at, "by": v.by});
            if file.exists() {
                x["records"] = json!(counts.get(&v.version).copied().unwrap_or(0));
                x["stamped"] = json!(stamped.get(&v.version).copied().unwrap_or(0));
            }
            if !v.retired_here.is_empty() {
                x["retired"] = json!(v.retired_here.described());
            }
            x
        })
        .collect::<Vec<_>>()))
}

/// One pool's grammar as a grammar file: for a user pool, the file of its
/// current version (or of `version`), with its `retired` block.
pub fn show(t: &Target, pool: &str, version: Option<u32>) -> Result<Value> {
    let c = &t.cauldron;
    // A registered pool whose file is not in the soup (moved out, or an add
    // cut short) is shown from the spine's record of it.
    let found = pins_as_found(c)?.into_iter().find(|g| g.pool.as_str() == pool);
    let Some(g) = found.or_else(|| registry(c).ok()?.remove(pool).filter(|r| r.is_live()).map(|r| r.grammar)) else {
        refuse!(Code::NotFound, "cauldron `{}` has no pool `{pool}` (`cauldron soup grammar list`)", c.name);
    };
    let row = registry(c)?.remove(pool).filter(|r| r.is_live());
    let Some(row) = row else {
        if let Some(v) = version.filter(|v| *v != g.version) {
            refuse!(Code::NotFound, "pool `{pool}` is `{}@{}`; this cauldron holds no other version of it (asked: {v})", g.kind, g.version);
        }
        let mut doc = json!({"env": t.env.name, "cauldron": c.name, "pool": pool, "origin": ug::origin(&g), "grammar": ug::to_file(&g)});
        if ug::is_user_kind(g.kind.as_str()) {
            doc["digest"] = json!(ug::digest(&g));
        }
        return Ok(doc);
    };
    let history = history_of(c, &row)?;
    let want = version.unwrap_or(row.version);
    let Some(v) = history.iter().find(|v| v.version == want) else {
        refuse!(
            Code::NotFound,
            "pool `{pool}` has no version {want}; its versions are {} (`cauldron soup grammar list`)",
            history.iter().map(|v| v.version.to_string()).collect::<Vec<_>>().join(", ")
        );
    };
    let mut doc = json!({
        "env": t.env.name, "cauldron": c.name, "pool": pool, "origin": ug::origin(&g),
        "version": v.version, "versions": history.iter().map(|v| v.version).collect::<Vec<_>>(),
        "grammar": ug::to_file_of_version(&v.file, &v.retired_here),
        "digest": v.digest,
    });
    if !v.retired_all.is_empty() {
        doc["retired_in_force"] = json!(v.retired_all.described());
        doc["note"] = json!("the pool's pin under this version is this file plus every name in `retired_in_force`, kept so the records that use them stay valid; a new write may not use a retired name");
    }
    Ok(doc)
}

/// What a check answers: `ok`, the grammar's identity, and every problem.
fn verdict(u: Option<&ug::UserGrammar>, problems: &[Problem], against: Option<&str>) -> Value {
    let mut v = json!({"ok": problems.is_empty(), "problems": problems});
    if let Some(u) = u {
        let g = &u.grammar;
        v["kind"] = json!(g.kind.as_str());
        v["version"] = json!(g.version);
        v["schema"] = json!(format!("{}@{}", g.kind, g.version));
        v["pool"] = json!(g.pool.as_str());
        v["types"] = json!(g.node_types.keys().collect::<Vec<_>>());
        v["digest"] = json!(ug::digest(g));
    }
    v["judged_against"] = json!(against.unwrap_or("this release's built-in grammars only (name a cauldron to judge against its pools too)"));
    v
}

/// **Judge a grammar file**, read only: on its own, and against the pools of
/// `t`'s cauldron when one is named.
pub fn check(t: Option<&Target>, bytes: &[u8], pool: Option<&str>) -> Result<Value> {
    // Judged against a soup at rest, or not at all. This read takes no lock
    // (`grammar check` never writes, and `grammar add` judges before it
    // asks for the writer lock): a merge or an undo moving the soup's files
    // under it would be read half done, a temporary file taken for a pool
    // and a file put back taken for "an older copy", and the remedies
    // printed for those states would be false. So the soup's files are read
    // before and after the judgement, and any marker of a merge or an undo
    // at either point, or any change between, answers that instead.
    let Some(tt) = t else { return check_judged(t, bytes, pool) };
    let before = in_flight(&tt.cauldron)?;
    let v = if before.0.is_none() { Some(check_judged(t, bytes, pool)) } else { None };
    let after = in_flight(&tt.cauldron)?;
    match (&before.0, &after.0) {
        (None, None) if before.1 == after.1 => v.expect("judged"),
        _ => {
            let what = before.0.or(after.0).unwrap_or_else(|| "its files changed while this was reading them (a merge or an undo was moving them)".into());
            let c = &tt.cauldron;
            Err(Error::new(
                Code::NotAtRest,
                format!(
                    "REFUSED: cauldron `{}`'s soup is not at rest: {what}. Nothing was judged and nothing was written. Wait for \
                     the merge or the undo to finish and run this again; if none is running, `cauldron soup recover --env {} \
                     --cauldron {}` finishes what was cut short, then run this again",
                    c.name, tt.env.name, c.name
                ),
            ))
        }
    }
}

/// What, if anything, is moving `c`'s soup (a merge or undo marker, a
/// merge's journal, a restore's temporary file), and the soup directory's
/// files as found: each name and its inode, which a write in place keeps
/// (an ordinary write by another process is no reason to refuse) and a
/// file put back by a rename changes.
fn in_flight(c: &env::Cauldron) -> Result<(Option<String>, Vec<(String, u64)>)> {
    use std::os::unix::fs::MetadataExt;
    let d = env::private::data_dir(c);
    let mut what = None;
    if d.join(crate::merge::UNDOING_V2).exists() || d.join(crate::merge::UNDOING).exists() {
        what = Some("a merge's undo is running, or was cut short (its marker is there)".to_string());
    } else if crate::merge::pending(c).ok().flatten().is_some() {
        what = Some("a merge is landing, or was cut short (its journal says `landing`)".to_string());
    }
    let mut files = Vec::new();
    for e in std::fs::read_dir(c.soup()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(".restoring-") && what.is_none() {
            what = Some(format!("an undo is putting its files back (`{name}`)"));
        }
        files.push((name, e.metadata().map(|m| m.ino()).unwrap_or(0)));
    }
    files.sort();
    Ok((what, files))
}

fn check_judged(t: Option<&Target>, bytes: &[u8], pool: Option<&str>) -> Result<Value> {
    let u = match ug::parse_file(bytes, pool) {
        Ok(u) => u,
        Err(ps) => return Ok(verdict(None, &ps, None)),
    };
    let (pins, against) = match t {
        Some(t) => (pins(&t.cauldron)?, Some(format!("the pools of cauldron `{}` (environment `{}`)", t.cauldron.name, t.env.name))),
        None => (vec![], None),
    };
    if let Some(t) = t {
        if let Some(row) = version_target(&t.cauldron, &u)? {
            let (ps, of) = judge_version(&t.cauldron, &row, &u, &pins)?;
            let mut v = verdict(Some(&u), &ps, against.as_deref());
            v["pool"] = json!(row.pool);
            v["version_of"] = of;
            return Ok(v);
        }
    }
    let mut judged = pins.clone();
    if let Some(t) = t {
        judged.extend(missing(&t.cauldron)?);
    }
    let refs: Vec<&PoolGrammar> = judged.iter().collect();
    let mut ps = ug::check_user(&u, &refs);
    // Alone, a file with a `retired` block may name its retired types in an
    // edge's endpoints (a `supersedes` from a new type to a retired one):
    // they are declared by the version before, which only the cauldron
    // holds, so the spine's well-formedness is judged on `add` there.
    if let Some(t) = t {
        let more = spine::user_versions::unwritable_now(&u.grammar, &t.cauldron.soup()).map_err(store)?;
        let fresh: Vec<Problem> = more.into_iter().filter(|m| !ps.iter().any(|p| p.rule == m.rule && p.at == m.at)).collect();
        ps.extend(fresh);
    }
    // A first grammar maps nothing: its `retired` block would be dropped.
    if t.is_some() && !u.retired.is_empty() {
        ps.push(retired_on_first_version(&u));
    }
    let alone_retired = t.is_none() && !u.retired.is_empty();
    if alone_retired {
        ps.retain(|p| p.rule != "wellformed");
    }
    if let Some(t) = t {
        ps.extend(history(&t.cauldron, &u.grammar, &pins)?);
        ps.extend(ug::history_problems(&t.cauldron.soup(), &u.grammar).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", t.cauldron.name)))?);
    }
    let mut v = verdict(Some(&u), &ps, against.as_deref());
    if alone_retired {
        v["note"] = json!(
            "a file with a `retired` block is a new version of a grammar a cauldron holds: its mapping, and the edges that \
             name retired types, are judged against the version before it when a cauldron is named (`--env <e> --cauldron <c>`)"
        );
    }
    if let Some(t) = t {
        if let Some(same) = pins.iter().find(|g| g.pool == u.grammar.pool && **g == u.grammar) {
            v["already"] = json!(format!("cauldron `{}` already holds pool `{}` pinned to exactly this grammar", t.cauldron.name, same.pool));
        }
    }
    Ok(v)
}

/// The live registered user pool of `kind`, if the cauldron holds one.
pub fn registered_kind(c: &env::Cauldron, kind: &str) -> Result<Option<spine::user_registry::Row>> {
    Ok(registry(c)?.into_values().find(|r| r.is_live() && r.kind == kind))
}

/// The registered pool a file is a new version of: the live pool of its
/// kind, when the file names no other pool (a file naming another pool for
/// a held kind is judged as a new pool, and refused `kind_registered`).
fn version_target(c: &env::Cauldron, u: &ug::UserGrammar) -> Result<Option<spine::user_registry::Row>> {
    // A registered pool whose file is not in the soup is not versioned: an
    // add of it cut short (registered, not yet linked) is finished by adding
    // it again, and one moved out is refused by the add as such.
    let soup = c.soup();
    Ok(registered_kind(c, u.grammar.kind.as_str())?
        .filter(|r| !u.pool_named || u.grammar.pool.as_str() == r.pool)
        .filter(|r| Pool::path_in(&soup, &PoolName::new(r.pool.clone())).exists()))
}

/// A pool's versions, read from its spine (`spine::user_versions`): one for
/// a pool that never had a second.
pub fn history_of(c: &env::Cauldron, row: &spine::user_registry::Row) -> Result<Vec<spine::user_versions::VersionRow>> {
    let conn = spine::offline::read_only_connection(&c.soup().join(spine::spine_db::SPINE_FILE))
        .map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    spine::user_versions::history(&conn, row).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))
}

/// **Judge `u` as the next version of the pool `row`** (read only): the
/// version rules (`spine::user_versions::judge`), then the user-grammar
/// rules on the pin it would make, against every other pool. Answers the
/// problems and the `version_of` the check prints.
fn judge_version(c: &env::Cauldron, row: &spine::user_registry::Row, u: &ug::UserGrammar, pins: &[PoolGrammar]) -> Result<(Vec<Problem>, Value)> {
    let history = history_of(c, row)?;
    let prev = history.last().cloned().expect("a history has a version");
    let pool = PoolName::new(row.pool.clone());
    let mut file = u.grammar.clone();
    file.pool = pool.clone();
    let mut ps = Vec::new();
    if u.pool_named && u.grammar.pool != pool {
        ps.push(Problem {
            rule: "pool_disagrees",
            at: "pool".into(),
            detail: format!("kind `{}` is pool `{pool}` in cauldron `{}`; a new version goes to the pool that holds its kind, not `{}`", row.kind, c.name, u.grammar.pool),
            fix: None,
        });
    }
    if let Some(same) = history.iter().find(|v| v.version == file.version && v.file == file && v.retired_here == u.retired) {
        if same.version == prev.version {
            // The same grammar, judged as the soup stands now: another pool's
            // version may have retired what its rules need.
            ps.extend(spine::user_versions::unwritable_now(&same.pin, &c.soup()).map_err(store)?);
            return Ok((ps, json!({"pool": pool.as_str(), "already": format!("pool `{pool}` holds exactly this grammar as its current version, {}", same.version), "digest": same.digest})));
        }
        ps.push(older_version(&pool, &row.kind, same.version, prev.version));
        return Ok((ps, json!({"pool": pool.as_str(), "from": format!("{}@{}", row.kind, prev.version), "older": format!("{}@{}", row.kind, same.version), "digest": same.digest})));
    }
    let j = spine::user_versions::judge(&prev, &file, &u.retired);
    ps.extend(u.file_problems());
    ps.extend(j.problems.clone());
    if j.problems.is_empty() {
        let mut others: Vec<PoolGrammar> = pins.iter().filter(|g| g.pool != pool).cloned().collect();
        others.extend(missing(c)?.into_iter().filter(|g| g.pool != pool));
        let refs: Vec<&PoolGrammar> = others.iter().collect();
        ps.extend(ug::check_user(&ug::UserGrammar::from_pin(&j.pin), &refs).into_iter().filter(|p| p.rule != "type_unwritable"));
        ps.extend(spine::user_versions::unwritable_problems(&j, &c.soup()).map_err(store)?);
        ps.extend(ug::history_problems(&c.soup(), &j.pin).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?);
    }
    Ok((
        ps,
        json!({
            "pool": pool.as_str(),
            "from": format!("{}@{}", row.kind, prev.version),
            "to": format!("{}@{}", row.kind, file.version),
            "added": j.added,
            "retired": j.retired,
            "retired_in_force": j.retired_all.described(),
            "notes": j.notes,
            "digest": ug::digest(&j.pin),
            "note": "a version changes what new writes may use; no record is rewritten. Each record keeps the version it was \
                     written under and moves to a newer one only by being superseded",
        }),
    ))
}

/// The problem of a first grammar carrying a `retired` block.
fn retired_on_first_version(u: &ug::UserGrammar) -> Problem {
    Problem {
        rule: "retired_on_first_version",
        at: "retired".into(),
        detail: format!(
            "this cauldron holds no `{}`, so this is its first version, and a `retired` block maps names of the version before: it \
             would be dropped, and the pin would not be the `{}@{}` another cauldron reaches from version 1. Add the versions from 1, \
             in order (each file: `cauldron soup grammar show <pool> --version <n> --file` in a cauldron that holds them), or drop the \
             block to register this as a grammar of its own",
            u.grammar.kind, u.grammar.kind, u.grammar.version
        ),
        fix: Some(vec![ug::fix_remove(&["retired"]), ug::fix_set(&["format"], json!(ug::FORMAT))]),
    }
}

/// The problem of a file that is an earlier version of its pool, added again.
fn older_version(pool: &PoolName, kind: &str, v: u32, now: u32) -> Problem {
    Problem {
        rule: "older_version",
        at: "version".into(),
        detail: format!(
            "this file is `{kind}@{v}`, a version pool `{pool}` took before; the pool is at `{kind}@{now}`, and new writes are judged by \
             it. A version is never taken back, so nothing changed. To undo what a later version did, add `{kind}@{}` with it undone",
            now + 1
        ),
        fix: None,
    }
}

/// The [`ug::POOL_HAS_HISTORY`] problem, when `g`'s pool is not in the soup
/// but its spine records writes to a pool of that name.
fn history(c: &env::Cauldron, g: &PoolGrammar, pins: &[PoolGrammar]) -> Result<Vec<Problem>> {
    if pins.iter().any(|p| p.pool == g.pool) {
        return Ok(vec![]);
    }
    let had = spine::offline::pool_has_history(&c.soup(), g.pool.as_str()).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    Ok(if had {
        vec![Problem {
            rule: ug::POOL_HAS_HISTORY,
            at: "pool".into(),
            detail: format!(
                "this soup's spine records writes to a pool `{}` whose file is no longer in the soup, so it is not made again as \
                 a new, empty pool (its ids would be minted again, and edges other pools hold into its old records would point \
                 at new ones). Put back the pool file this cauldron wrote: a copy older than its last write is taken by `cauldron soup grammar rebind {}`, which records the records it lacks as lost (after which, if it holds no record, it can be removed and added again)",
                g.pool,
                g.pool
            ),
            fix: None,
        }]
    } else {
        vec![]
    })
}

/// **Add a user grammar to the cauldron as a new pool.** The caller (the
/// command line) has asked the owner-acts gate first; `by` is who acted.
/// Taken under the soup's writer lock, with no soup daemon running; refused
/// `Locked` when another writer, the `mcp` service included, holds the soup
/// (the command line then sends it to the service, which adds it through
/// its own handle: [`add_on`]). Answers the pool as listed and whether it
/// was added (`false`: already there, pinned to exactly this grammar).
pub fn add(t: &Target, bytes: &[u8], pool: Option<&str>, by: &str) -> Result<Value> {
    let (e, c) = (&t.env, &t.cauldron);
    if let Err(ps) = ug::parse_file(bytes, pool) {
        return Ok(refused(t, verdict(None, &ps, None)));
    }
    crate::lock::refuse_live_soup(e)?;
    let _lock = crate::lock::take_writer_lock(c, "soup grammar add")?;
    let mut handle = spine::Cauldron::open(&c.soup(), spine::config::SpineConfig::default())
        .map_err(|err| store(format!("opening cauldron `{}`'s soup: {err}", c.name)))?;
    add_on(&mut handle, t, bytes, pool, by)
}

/// **The add itself, through `handle`**: the command line's own handle
/// ([`add`]), or the `mcp` service's writer handle when the service holds
/// the soup (its `GRAMMAR` seam verb), so the pool and its routes are the
/// handle's at once and no grant is touched. The file is judged again here,
/// against the pools the handle holds.
pub fn add_on(handle: &mut spine::Cauldron, t: &Target, bytes: &[u8], pool: Option<&str>, by: &str) -> Result<Value> {
    let (e, c) = (&t.env, &t.cauldron);
    let u = match ug::parse_file(bytes, pool) {
        Ok(u) => u,
        Err(ps) => return Ok(refused(t, verdict(None, &ps, None))),
    };
    if let Some(row) = version_target(c, &u)? {
        let pins: Vec<PoolGrammar> = handle.pools().filter_map(|p| handle.grammar(p)).cloned().collect();
        let (ps, of) = judge_version(c, &row, &u, &pins)?;
        if !ps.is_empty() {
            let against = format!("the pools of cauldron `{}` (environment `{}`)", c.name, e.name);
            let mut v = refused(t, verdict(Some(&u), &ps, Some(&against)));
            v["version_of"] = of;
            return Ok(v);
        }
        let mut v = handle.add_version(&u, by).map_err(|err| {
            Error::new(Code::Usage, format!("REFUSED: adding `{}@{}` to cauldron `{}`'s soup: {err}. Nothing was written", u.grammar.kind, u.grammar.version, c.name))
        })?;
        v["env"] = json!(e.name);
        v["cauldron"] = json!(c.name);
        if v["outcome"] == "version-added" {
            let pin = handle.grammar(&PoolName::new(row.pool.clone())).cloned();
            if let Some(pin) = pin {
                v["pool_now"] = listed(&pin, None);
            }
            v["note"] = json!(format!(
                "new writes of pool `{}` are judged by `{}@{}` from now on. No record was rewritten: each keeps the version it \
                 was written under (reads show it as `schema_version`), and moves to the new one only by being superseded. A \
                 retired name stays readable on the records that have it, and a new write that uses it is refused, naming the \
                 new name. Releases before this one refuse to open this soup for writing.",
                row.pool, u.grammar.kind, u.grammar.version
            ));
        }
        return Ok(v);
    }
    if !u.retired.is_empty() {
        let against = format!("the pools of cauldron `{}` (environment `{}`)", c.name, e.name);
        return Ok(refused(t, verdict(Some(&u), &[retired_on_first_version(&u)], Some(&against))));
    }
    let owned: Vec<PoolGrammar> = handle.pools().filter_map(|p| handle.grammar(p)).cloned().collect();
    let judged = handle.held_and_registered().map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    let refs: Vec<&PoolGrammar> = judged.iter().collect();
    let mut ps = ug::check_user(&u, &refs);
    ps.extend(history(c, &u.grammar, &owned)?);
    ps.extend(ug::history_problems(&c.soup(), &u.grammar).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?);
    if !ps.is_empty() {
        let against = format!("the pools of cauldron `{}` (environment `{}`)", c.name, e.name);
        return Ok(refused(t, verdict(Some(&u), &ps, Some(&against))));
    }
    let added = handle
        .add_pool(&u.grammar)
        .map_err(|err| store(format!("adding pool `{}` to cauldron `{}`'s soup: {err}", u.grammar.pool, c.name)))?;
    if added {
        env::private::tighten_tree(&c.soup())
            .map_err(|err| Error::caused(Code::Store, format!("making cauldron `{}`'s soup private to its owner", c.name), &err))?;
    }
    Ok(json!({
        "outcome": if added { "added" } else { "already-added" },
        "by": by,
        "env": e.name,
        "cauldron": c.name,
        "pool": listed(&u.grammar, None),
        "note": format!(
            "records of {} now go to pool `{}` by type, from `cauldron soup import` and from `soup_put`; a session's \
             `soup_get`, `soup_nodes` and `soup_search` find them by id and by type. A release before this one opens the \
             soup and reads its other pools as before, and refuses a record of these types as a type it does not know.",
            u.grammar.node_types.keys().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", "),
            u.grammar.pool
        ),
    }))
}

fn refused(t: &Target, mut verdict: Value) -> Value {
    verdict["outcome"] = json!("refused");
    verdict["env"] = json!(t.env.name);
    verdict["cauldron"] = json!(t.cauldron.name);
    verdict["note"] = json!("Nothing was written. Each problem names its rule and where in the file; `cauldron soup grammar check` judges a file without writing.");
    verdict
}

/// **`cauldron soup grammar remove <pool>`**, through `handle` (the
/// command line's, or the `mcp` service's writer handle): a user pool with
/// no record that nothing reaches, its file moved to `<soup>/.removed/`
/// (`spine::Cauldron::remove_user_pool`). `apply` false judges only.
pub fn remove_on(handle: &mut spine::Cauldron, t: &Target, pool: &str, apply: bool, by: &str) -> Result<Value> {
    let c = &t.cauldron;
    let mut v = handle
        .remove_user_pool(&PoolName::new(pool), apply)
        .map_err(|e| Error::new(if matches!(e, spine::error::SpineError::NotFound { .. }) { Code::NotFound } else { Code::Usage }, format!("REFUSED: {e}. Nothing was removed")))?;
    v["env"] = json!(t.env.name);
    v["cauldron"] = json!(c.name);
    v["by"] = json!(by);
    if !apply {
        v["note"] = json!("Nothing was moved: run it again with --yes to remove the pool.");
    }
    Ok(v)
}

/// [`remove_on`] on a handle of its own: under the writer lock, with no
/// soup daemon (refused `Locked` when the `mcp` service holds the soup).
pub fn remove(t: &Target, pool: &str, apply: bool, by: &str) -> Result<Value> {
    let c = &t.cauldron;
    crate::lock::refuse_live_soup(&t.env)?;
    let _lock = crate::lock::take_writer_lock(c, "soup grammar remove")?;
    let mut handle = spine::Cauldron::open(&c.soup(), spine::config::SpineConfig::default())
        .map_err(|err| store(format!("opening cauldron `{}`'s soup: {err}", c.name)))?;
    remove_on(&mut handle, t, pool, apply, by)
}

/// **`cauldron soup grammar rebind <pool>`**: take the pool file now in the
/// soup as the pool's own when it is safe to (`spine::user_registry::rebind`:
/// the registered grammar, sound, nothing foreign, nothing in flight),
/// accepting as lost the writes an older copy lacks. Under the writer lock,
/// with no soup daemon and no `mcp` service holding the soup (which opened
/// it before the copy was put back). `apply` false judges only.
pub fn rebind(t: &Target, pool: &str, apply: bool, by: &str) -> Result<Value> {
    let c = &t.cauldron;
    crate::lock::refuse_live_soup(&t.env)?;
    let _lock = crate::lock::take_writer_lock(c, "soup grammar rebind")?;
    let mut v = spine::user_registry::rebind(&c.soup(), pool, apply, by).map_err(|e| {
        Error::new(if matches!(e, spine::error::SpineError::NotFound { .. }) { Code::NotFound } else { Code::Usage }, format!("REFUSED: {e}. Nothing was written"))
    })?;
    v["env"] = json!(t.env.name);
    v["cauldron"] = json!(c.name);
    v["by"] = json!(by);
    if !apply {
        v["note"] = json!(
            "Nothing was written. With --yes, the writes above are recorded as lost (their records are gone from the soup, \
             their ids are never minted or written again, and the edges listed in `dangling` point at nothing), and the pool \
             file is taken as the pool's own."
        );
    }
    Ok(v)
}

/// **Before a record write, through `handle`**: a record of a type of a
/// registered user pool whose file is out is refused by name (its pool
/// cannot be written), and so is a record whose explicit id (no remint) is
/// one a `rebind` recorded as lost (a lost id is never written again).
pub fn refuse_missing_or_lost(handle: &spine::Cauldron, c: &env::Cauldron, records: &[Value], remint: bool) -> Result<()> {
    let missing = handle.missing_user_pools().map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    for r in records {
        let Some(ty) = r.get("type").and_then(Value::as_str) else { continue };
        if let Some(g) = missing.iter().find(|g| g.node_types.contains_key(ty)) {
            return Err(Error::new(Code::NotFound, format!("REFUSED: a record of type `{ty}`, whose pool's file is out: {}. Nothing was written", missing_note(c, g)))
                .with_detail(json!({"reason": "pool-file-missing", "pool": g.pool.as_str(), "type": ty})));
        }
    }
    if remint {
        return Ok(());
    }
    let reg = registry(c)?;
    if reg.is_empty() {
        return Ok(());
    }
    let spine_file = c.soup().join(spine::spine_db::SPINE_FILE);
    let conn = spine::offline::read_only_connection(&spine_file).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    for row in reg.values() {
        let lost = spine::user_registry::lost_ids(&conn, &row.pool).map_err(|e| store(e.to_string()))?;
        if lost.is_empty() {
            continue;
        }
        for r in records {
            let (Some(ty), Some(id)) = (r.get("type").and_then(Value::as_str), r.get("id").and_then(Value::as_str)) else { continue };
            if row.grammar.node_types.contains_key(ty) && lost.contains(id) {
                return Err(Error::new(
                    Code::Usage,
                    format!(
                        "REFUSED: `{id}` was a record of user pool `{}` lost when an older copy of its file was taken \
                         (`grammar rebind`); this release never writes a lost id again. Give the record a label and remint. Nothing was written",
                        row.pool
                    ),
                )
                .with_detail(json!({"reason": "id-lost", "pool": row.pool, "id": id})));
            }
        }
    }
    Ok(())
}

/// The recorded versions of the live user pool `pool` holds, when it has
/// more than one (no retired name exists before a second version).
pub fn versioned(c: &env::Cauldron, pool: &str) -> Result<Vec<spine::user_versions::VersionRow>> {
    let spine_file = c.soup().join(spine::spine_db::SPINE_FILE);
    if !spine_file.exists() {
        return Ok(vec![]);
    }
    let conn = spine::offline::read_only_connection(&spine_file).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))?;
    spine::user_versions::versions(&conn, pool).map_err(|e| store(format!("reading cauldron `{}`'s spine: {e}", c.name)))
}

/// The keys of a record write that are not fields of its type.
const NOT_FIELDS: [&str; 4] = ["id", "type", "state", "edges"];

/// **Before a record write, through `handle`: no new write uses a name a
/// version of its grammar retired** (`spine::user_versions`): a retired
/// type, a field or state retired from its type, or a retired edge kind on
/// an edge it holds. Records already written keep them; the refusal names
/// the version that retired it and the name to use instead. `pool` is the
/// batch's pool (`--pool`), for a batch aimed at a user pool by name.
pub fn refuse_retired(handle: &spine::Cauldron, c: &env::Cauldron, records: &[Value], pool: &PoolName) -> Result<()> {
    let routes = routes(handle);
    let mut seen: BTreeMap<String, Vec<spine::user_versions::VersionRow>> = BTreeMap::new();
    for r in records {
        let Some(ty) = r.get("type").and_then(Value::as_str) else { continue };
        let target = routes.get(ty).cloned().or_else(|| ug::is_user_kind(handle.grammar(pool).map(|g| g.kind.as_str()).unwrap_or("")).then(|| pool.clone()));
        let Some(target) = target else { continue };
        if !seen.contains_key(target.as_str()) {
            seen.insert(target.as_str().to_string(), versioned(c, target.as_str())?);
        }
        let history = &seen[target.as_str()];
        if history.len() < 2 {
            continue;
        }
        let ignored: Vec<&str> = crate::writeback::IGNORED.iter().map(|k| k.key).collect();
        let fields: Vec<&str> = r.as_object().map(|m| m.keys().map(String::as_str).filter(|k| !NOT_FIELDS.contains(k) && !ignored.contains(k)).collect()).unwrap_or_default();
        let edges: Vec<&str> = r.get("edges").and_then(Value::as_array).map(|a| a.iter().filter_map(|e| e.get("kind").and_then(Value::as_str)).collect()).unwrap_or_default();
        let state = r.get("state").and_then(Value::as_str);
        if let Some((reason, why)) = spine::user_versions::retired_use(history, ty, &fields, state, &edges) {
            let id = r.get("id").and_then(Value::as_str).unwrap_or("?");
            let why = filled(c, &why);
            return Err(Error::new(Code::Usage, format!("REFUSED: record `{id}` (type `{ty}`): {why}. Nothing was written"))
                .with_detail(json!({"reason": reason, "pool": target.as_str(), "type": ty, "id": id})));
        }
    }
    Ok(())
}

/// A spine sentence's `--env <env> --cauldron <name>` filled with `c`'s, so
/// the command it prints runs as printed.
pub(crate) fn filled(c: &env::Cauldron, text: &str) -> String {
    text.replace("--env <env> --cauldron <name>", &format!("--env {} --cauldron {}", c.env, c.name))
}

/// The refusal of a new edge of kind `kind` from a record of `pool`, when a
/// version of the pool's grammar retired that kind.
pub fn retired_edge(c: &env::Cauldron, pool: &PoolName, node_type: &str, kind: &str) -> Result<Option<Value>> {
    let history = versioned(c, pool.as_str())?;
    if history.len() < 2 {
        return Ok(None);
    }
    Ok(spine::user_versions::retired_use(&history, node_type, &[], None, &[kind]).map(|(reason, why)| json!({"reason": reason, "detail": filled(c, &why)})))
}
