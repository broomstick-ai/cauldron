//! **A new version of a user grammar** (issue #28, "version it"): what a
//! version may change without a mapping, what it must map or is refused,
//! and that nothing stored is rewritten.
//!
//! Records are immutable. A record keeps the version it was written under
//! (its `schema_version` stamp) forever; a new version changes what NEW
//! writes may use, and a record moves to it only by being superseded. The
//! pool's pin becomes the new version's grammar plus every name an earlier
//! version retired, so every record ever written stays valid under it.

use spine::config::SpineConfig;
use spine::envelope::{Bindings, Envelope, Initiator, Instrument, Mode, Provenance, ENVELOPE_FORMAT_VERSION};
use spine::error::SpineError;
use spine::schema_def::{PoolGrammar, PoolName};
use spine::{Cauldron, Outcome};
use std::path::{Path, PathBuf};

test_scratch::install!();

const V1: &str = include_str!("../../../schema/soup/examples/reading-list.grammar.json");

fn v1() -> serde_json::Value {
    serde_json::from_str(V1).unwrap()
}

/// `edit` applied to the example grammar, as version `version`.
fn version(version: u32, edit: impl FnOnce(&mut serde_json::Value)) -> spine::user_grammar::UserGrammar {
    let mut g = v1();
    g["version"] = serde_json::json!(version);
    edit(&mut g);
    match spine::user_grammar::parse_file(g.to_string().as_bytes(), None) {
        Ok(u) => u,
        Err(ps) => panic!("the test's file does not parse: {ps:?}"),
    }
}

fn root(name: &str) -> PathBuf {
    test_scratch::tmp_path(format!("spine-user-versions-{name}-{}", std::process::id()))
}

fn soup(name: &str) -> (PathBuf, Cauldron) {
    let dir = root(name);
    let _ = std::fs::remove_dir_all(&dir);
    let c = Cauldron::create(
        &dir,
        &[spine::grammar_v6::workspace_v6("ws"), spine::grammar_cauldron::cauldron_v1("cauldron")],
        SpineConfig::default(),
    )
    .unwrap();
    (dir, c)
}

fn commit(statement: &str) -> Envelope {
    Envelope {
        statement: statement.to_string(),
        bindings: Bindings::new(),
        format_version: ENVELOPE_FORMAT_VERSION,
        provenance: Provenance {
            initiator: Initiator::Agent { thread: "user-versions".into(), dispatch: "user-versions".into() },
            instrument: Instrument::door(),
        },
        mode: Mode::Commit,
        idempotency_nonce: None,
    }
}

fn mint(c: &Cauldron, statement: &str) -> Result<String, SpineError> {
    match c.submit(commit(statement))? {
        Outcome::Committed { returned, .. } => Ok(returned.0[0].values().next().and_then(|v| v.as_str()).unwrap_or("").to_string()),
        other => panic!("expected Committed, got {other:?}"),
    }
}

/// Every row of a pool file's `nodes`, `node_fields` and `edges`, as text:
/// what "nothing stored is rewritten" compares.
fn stored(file: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(file).unwrap();
    let mut out = Vec::new();
    for sql in [
        "SELECT id || '|' || node_type || '|' || coalesce(state,'') || '|' || rev || '|' || schema_version || '|' || created_tx || '|' || updated_tx || '|' || updated FROM nodes ORDER BY id",
        "SELECT node_id || '|' || field || '|' || value || '|' || rev || '|' || updated_tx FROM node_fields ORDER BY node_id, field",
        "SELECT src || '|' || kind || '|' || dst_pool || '|' || dst || '|' || created_tx FROM edges ORDER BY src, kind, dst",
    ] {
        let mut q = conn.prepare(sql).unwrap();
        out.extend(q.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap));
    }
    out
}

fn stamp(file: &Path, id: &str) -> i64 {
    let conn = rusqlite::Connection::open(file).unwrap();
    conn.query_row("SELECT schema_version FROM nodes WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

fn spine_version(dir: &Path) -> i64 {
    let conn = rusqlite::Connection::open(dir.join("spine.db")).unwrap();
    conn.query_row("SELECT spine_schema_version FROM spine_state", [], |r| r.get(0)).unwrap()
}

fn book(h: &str) -> String {
    format!(r#"CREATE (b: reading-list/book {{ handle: "{h}", state: "reading" }}) RETURN b.id"#)
}

/// **An additive version needs no mapping.** v2 adds a type, an optional
/// field, a state and an edge kind. The v1 record keeps its stamp and every
/// stored row; a new record is stamped 2; the history lists both versions;
/// and a release that knows no versions (spine schema 1) refuses the soup
/// by name rather than writing under rules it cannot see.
// RED: no `add_version` (the test does not compile); then, with a repin
// that rewrote the stamps, `stamp(BK-1)` reads 2.
#[test]
fn an_additive_version_keeps_every_stored_row_and_new_records_carry_it() {
    let g1 = version(1, |_| {}).grammar;
    let (dir, mut c) = soup("additive");
    assert!(c.add_pool(&g1).unwrap());
    let bk1 = mint(&c, &book("one")).unwrap();
    assert_eq!(bk1, "BK-1");
    let file = dir.join("reading-list.db");
    let before = stored(&file);
    assert_eq!(spine_version(&dir), 1, "a soup with one version of each grammar stays at spine schema 1");

    let v2 = version(2, |g| {
        g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"required": false, "kind": "text", "max_chars": 20});
        g["node_types"]["book"]["states"] = serde_json::json!(["to-read", "reading", "read", "abandoned"]);
        g["node_types"]["series"] = serde_json::json!({"id_prefix": "SR", "fields": {"handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235}}});
        g["edge_kinds"]["in_series"] = serde_json::json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "local", "node_type": "series"}]});
    });
    let done = c.add_version(&v2, "test").unwrap();
    assert_eq!(done["outcome"], "version-added", "{done}");
    assert_eq!((done["from"].clone(), done["to"].clone()), (serde_json::json!("reading-list@1"), serde_json::json!("reading-list@2")));
    assert_eq!(done["retired"], serde_json::json!([]), "{done}");
    assert!(done["added"].as_array().unwrap().iter().any(|a| a == "node type `series`"), "{done}");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 2, "the handle holds the new pin at once");
    assert_eq!(stored(&file), before, "nothing stored was rewritten");
    assert_eq!(stamp(&file, "BK-1"), 1, "the v1 record keeps its version");

    let bk2 = mint(&c, r#"CREATE (b: reading-list/book { handle: "two", state: "abandoned", isbn: "123" }) RETURN b.id"#).unwrap();
    assert_eq!(stamp(&file, &bk2), 2, "a new record is written under the new version");
    let sr = mint(&c, r#"CREATE (s: reading-list/series { handle: "trilogy" }) RETURN s.id"#).unwrap();
    assert_eq!(sr, "SR-1");

    // The history, oldest first; both pins kept whole.
    let conn = spine::offline::read_only_connection(&dir.join("spine.db")).unwrap();
    let vs = spine::user_versions::versions(&conn, "reading-list").unwrap();
    assert_eq!(vs.iter().map(|v| v.version).collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(vs[0].pin, g1, "version 1's pin is kept as it was");
    assert_eq!(vs[1].by, "test");
    drop(conn);
    assert_eq!(spine_version(&dir), 2, "a versioned pool fences the soup from releases that know no versions");
    drop(c);

    // The soup opens again; an older binary (spine schema 1) is refused by
    // name and writes nothing.
    let c = Cauldron::open(&dir, SpineConfig::default()).expect("this release opens it");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 2);
    drop(c);
    let before_old = stored(&file);
    match Cauldron::open_as_older_binary(&dir, SpineConfig::default(), 1) {
        Err(SpineError::SpineSchemaNewer { spine_version: 2, binary_version: 1 }) => {}
        Err(e) => panic!("expected SpineSchemaNewer, got {e}"),
        Ok(_) => panic!("a release that knows no versions opened a versioned soup"),
    }
    assert_eq!(stored(&file), before_old);
    assert!(spine::offline::rest_check(&dir).unwrap().is_empty(), "spine schema 2 is at rest for this release");
}

/// **A removal or rename needs an explicit, recorded mapping.** Without one
/// v2 is refused, naming each thing it drops; with `retired` (format 2) it
/// is taken, the retired names stay in the pin so every v1 record stays
/// valid, and the mapping is recorded with the version.
// RED: a version that dropped `year` taken silently (no
// `removed_without_mapping`), or the retired field dropped from the pin
// (the v1 record would no longer be valid under it).
#[test]
fn a_removal_or_rename_is_refused_without_a_mapping_and_recorded_with_one() {
    let (dir, mut c) = soup("retire");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    mint(&c, r#"CREATE (b: reading-list/book { handle: "one", state: "reading", year: 1999 }) RETURN b.id"#).unwrap();
    mint(&c, r#"CREATE (a: reading-list/author { handle: "ann" }) RETURN a.id"#).unwrap();

    let drop_things = |g: &mut serde_json::Value| {
        g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year");
        g["node_types"]["book"]["fields"]["published"] = serde_json::json!({"required": false, "kind": "integer"});
        g["node_types"].as_object_mut().unwrap().remove("author");
        g["node_types"]["writer"] = serde_json::json!({"id_prefix": "WR", "fields": {"handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235}}});
        g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
        g["edge_kinds"]["by"] = serde_json::json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "local", "node_type": "writer"}]});
    };
    let err = format!("{}", c.add_version(&version(2, drop_things), "test").unwrap_err());
    for want in ["removed_without_mapping", "field `book.year`", "node type `author`", "edge kind `written_by`"] {
        assert!(err.contains(want), "{want} not named in: {err}");
    }
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 1, "refused: nothing changed");
    assert_eq!(spine_version(&dir), 1);

    let mapped = version(2, |g| {
        drop_things(g);
        g["format"] = serde_json::json!("cauldron-grammar/2");
        g["retired"] = serde_json::json!({
            "node_types": {"author": {"renamed_to": "writer"}},
            "fields": {"book.year": {"renamed_to": "book.published"}},
            "edge_kinds": {"written_by": {"renamed_to": "by"}}
        });
    });
    let done = c.add_version(&mapped, "test").unwrap();
    assert_eq!(
        done["retired"],
        serde_json::json!(["edge kind `written_by` (renamed `by`)", "field `book.year` (renamed `book.published`)", "node type `author` (renamed `writer`)"]),
        "{done}"
    );
    let pin = c.grammar(&PoolName::new("reading-list")).unwrap().clone();
    assert!(pin.node_types.contains_key("author") && pin.edge_kinds.contains_key("written_by"), "retired names stay in the pin");
    assert!(!pin.node_types["book"].fields["year"].required, "a retired field is optional in the pin");
    let conn = spine::offline::read_only_connection(&dir.join("spine.db")).unwrap();
    let vs = spine::user_versions::versions(&conn, "reading-list").unwrap();
    assert_eq!(vs[1].retired_here.node_types["author"].renamed_to.as_deref(), Some("writer"), "the mapping is recorded with the version");
    assert!(vs[1].retired_all.is_retired_type("author"));
    drop(conn);

    // v3 may not declare a retired name again, nor rename into a name that is not new.
    let reuse = version(3, |g| {
        drop_things(g);
        g["node_types"]["author"] = serde_json::json!({"id_prefix": "AX", "fields": {"handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235}}});
    });
    let err = format!("{}", c.add_version(&reuse, "test").unwrap_err());
    assert!(err.contains("retired_name_reused"), "{err}");
}

/// **What no mapping makes safe is refused**: a kept thing narrowed (a cap
/// lowered, a field made required, a new required field), an id prefix
/// changed, an endpoint removed; and a version that is not the next number.
// RED: `judge` treating every kept name as unchanged — the narrowed v2 is
// taken and the v1 record (year 1999 > cap) would no longer be valid.
#[test]
fn narrowing_a_kept_name_or_skipping_a_number_is_refused() {
    let (_dir, mut c) = soup("narrow");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let cases: Vec<(&str, Box<dyn Fn(&mut serde_json::Value)>)> = vec![
        ("field_now_required", Box::new(|g| g["node_types"]["book"]["fields"]["year"]["required"] = serde_json::json!(true))),
        ("cap_lowered", Box::new(|g| g["node_types"]["book"]["fields"]["body"]["max_chars"] = serde_json::json!(500))),
        ("field_kind_changed", Box::new(|g| g["node_types"]["book"]["fields"]["year"]["kind"] = serde_json::json!("text"))),
        ("new_field_required", Box::new(|g| g["node_types"]["author"]["fields"]["born"] = serde_json::json!({"required": true, "kind": "integer"}))),
        ("prefix_changed", Box::new(|g| g["node_types"]["author"]["id_prefix"] = serde_json::json!("AT"))),
        ("endpoint_removed", Box::new(|g| g["edge_kinds"]["about"]["to"] = serde_json::json!([{"at": "reach", "kind": "workspace", "node_type": "region"}]))),
        ("at_most_one_added", Box::new(|g| g["edge_kinds"]["written_by"]["at_most_one_per_from"] = serde_json::json!(true))),
        ("mint_rule_tightened", Box::new(|g| g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1}))),
    ];
    for (rule, edit) in cases {
        let err = format!("{}", c.add_version(&version(2, |g| edit(g)), "test").unwrap_err());
        assert!(err.contains(rule), "{rule} not named in: {err}");
    }
    let err = format!("{}", c.add_version(&version(3, |_| {}), "test").unwrap_err());
    assert!(err.contains("version_not_next"), "{err}");
    let err = format!("{}", c.add_version(&version(1, |g| g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"kind": "text"})), "test").unwrap_err());
    assert!(err.contains("version_not_next"), "{err}");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 1);
}

/// **A version cut short is finished at the next open.** The registry moves
/// first, then the pool's pin; an add that died between the two leaves a pin
/// one version behind the registry, which the next open for writing moves
/// forward (and a read in the meantime reads under the older pin, which the
/// newer one only adds to).
// RED: the open refusing the pool as "not the grammar this soup recorded".
#[test]
fn a_version_cut_short_between_the_registry_and_the_pin_is_finished_at_open() {
    let g1 = version(1, |_| {}).grammar;
    let (dir, mut c) = soup("cut-short");
    assert!(c.add_pool(&g1).unwrap());
    mint(&c, &book("one")).unwrap();
    let v2 = version(2, |g| g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"required": false, "kind": "text"}));
    c.add_version(&v2, "test").unwrap();
    drop(c);
    // Take the v2 pin row out, as if the add died after the registry's commit.
    let file = dir.join("reading-list.db");
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute("DELETE FROM pool_pins WHERE version = 2", []).unwrap();
    drop(conn);
    assert_eq!(spine::user_grammar::refusal(&dir, &[&g1]).unwrap(), None, "a pin one version behind is not a refusal");
    let c = Cauldron::open(&dir, SpineConfig::default()).expect("the open finishes the version");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 2);
    let pin: String = rusqlite::Connection::open(&file).unwrap().query_row("SELECT max(version) FROM pool_pins", [], |r| r.get::<_, i64>(0).map(|v| v.to_string())).unwrap();
    assert_eq!(pin, "2", "the v2 pin was appended again");
    // A pin from no registered version is still refused.
    drop(c);
    let mut other: PoolGrammar = c_pin(&file);
    other.node_types.get_mut("book").unwrap().states.push("lent".into());
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute("UPDATE pool_pins SET grammar = ?1 WHERE version = 2", [serde_json::to_string(&other).unwrap()]).unwrap();
    drop(conn);
    assert!(Cauldron::open(&dir, SpineConfig::default()).is_err(), "an edited pin is refused as before");
}

/// **The published version-2 example is the next version of the published
/// example** (`schema/soup/examples/reading-list.v2.grammar.json`): it adds,
/// and retires `book.year` and `written_by` with their new names.
#[test]
fn the_published_version_2_example_follows_the_published_example() {
    let (_dir, mut c) = soup("example-v2");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let text = include_str!("../../../schema/soup/examples/reading-list.v2.grammar.json");
    let v2 = spine::user_grammar::parse_file(text.as_bytes(), None).unwrap();
    assert_eq!(v2.format, spine::user_grammar::FORMAT_2);
    let done = c.add_version(&v2, "test").unwrap();
    assert_eq!(
        done["retired"],
        serde_json::json!(["edge kind `written_by` (renamed `by`)", "field `book.year` (renamed `book.published`)"]),
        "{done}"
    );
    // A format-1 file may not carry a mapping.
    let mut g: serde_json::Value = serde_json::from_str(text).unwrap();
    g["format"] = serde_json::json!("cauldron-grammar/1");
    let ps = spine::user_grammar::parse_file(g.to_string().as_bytes(), None).unwrap_err();
    assert_eq!(ps[0].rule, "retired_needs_format_2", "{ps:?}");
}

/// **a one-of mint rule added to a type that had none narrows** (a
/// new record must now meet it), so it is refused like an AND rule; adding
/// an alternative to an existing one-of rule loosens it and is taken.
// RED: `judge` compared only the alternatives the old type had, so an
// empty old list passed (`all()` on nothing) and the version was taken,
// reporting nothing.
#[test]
fn a_one_of_mint_rule_added_to_a_type_without_one_is_refused() {
    let (_dir, mut c) = soup("anyof-added");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let err = format!(
        "{}",
        c.add_version(&version(2, |g| g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"written_by": 1}}])), "test").unwrap_err()
    );
    assert!(err.contains("mint_rule_tightened") && err.contains("required_at_mint_any_of"), "{err}");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 1, "refused: nothing changed");
    // A pool whose v1 had a one-of rule: an added alternative is taken.
    let (_dir, mut c) = soup("anyof-loosened");
    let one = |g: &mut serde_json::Value| g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"written_by": 1}}]);
    assert!(c.add_pool(&version(1, one).grammar).unwrap());
    let done = c
        .add_version(
            &version(2, |g| {
                one(g);
                g["node_types"]["book"]["required_at_mint_any_of"].as_array_mut().unwrap().push(serde_json::json!({"fields": ["year"]}));
            }),
            "test",
        )
        .unwrap();
    assert_eq!(done["outcome"], "version-added", "{done}");
}

/// **a version may not retire what a kept mint rule requires.** v1's
/// `book` needs a `written_by` edge at mint; v2 retiring `written_by` while
/// keeping the rule would leave no book writable, and no stored book could
/// move to v2 by being superseded. Refused, naming the rule; the same for a
/// one-of alternative naming a retired field. Dropping the rule with the
/// retirement is taken.
// RED: v2 taken (`version-added`); then every book refused
// `required_edge_missing` or `retired-edge-kind`.
#[test]
fn a_version_may_not_retire_what_a_kept_mint_rule_requires() {
    let rule = |g: &mut serde_json::Value| g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1});
    let retire = |g: &mut serde_json::Value| {
        g["format"] = serde_json::json!("cauldron-grammar/2");
        g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
        g["edge_kinds"]["by"] = serde_json::json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "local", "node_type": "author"}]});
        g["retired"] = serde_json::json!({"edge_kinds": {"written_by": {"renamed_to": "by"}}});
    };
    let (_dir, mut c) = soup("mint-retired");
    assert!(c.add_pool(&version(1, rule).grammar).unwrap());
    let err = format!("{}", c.add_version(&version(2, |g| { rule(g); retire(g); }), "test").unwrap_err());
    assert!(err.contains("mint_rule_names_retired") && err.contains("required_edges_at_mint/written_by"), "{err}");
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 1);
    // A one-of alternative naming a retired field.
    let (_dir, mut c2) = soup("mint-retired-anyof");
    let any = |g: &mut serde_json::Value| g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"fields": ["year"]}, {"edges": {"written_by": 1}}]);
    assert!(c2.add_pool(&version(1, any).grammar).unwrap());
    let err = format!(
        "{}",
        c2.add_version(
            &version(2, |g| {
                any(g);
                g["format"] = serde_json::json!("cauldron-grammar/2");
                g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year");
                g["retired"] = serde_json::json!({"fields": {"book.year": {}}});
            }),
            "test"
        )
        .unwrap_err()
    );
    assert!(err.contains("mint_rule_names_retired") && err.contains("`year`"), "{err}");
    // A higher count on the new name is a tightening.
    let err = format!(
        "{}",
        c.add_version(&version(2, |g| { retire(g); g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"by": 2}); }), "test").unwrap_err()
    );
    assert!(err.contains("mint_rule_tightened"), "{err}");
    // The rule moved to the new name with the retirement: taken, and a book is writable.
    let done = c
        .add_version(&version(2, |g| { retire(g); g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"by": 1}); }), "test")
        .unwrap();
    assert_eq!(done["outcome"], "version-added", "{done}");
    let au = mint(&c, r#"CREATE (a: reading-list/author { handle: "ann" }) RETURN a.id"#).unwrap();
    mint_ok(&c, &format!(r#"MATCH (a: reading-list/author {{ id: "{au}" }}) CREATE (b: reading-list/book {{ handle: "two", state: "reading" }}) CREATE (b) -[by]-> (a) RETURN b.id"#));
}

fn mint_ok(c: &Cauldron, statement: &str) {
    mint(c, statement).unwrap_or_else(|e| panic!("{statement}: {e}"));
}

/// **At the spine:** `add_version` of an earlier version's file is
/// refused `older_version`, naming the version the pool is at.
#[test]
fn adding_an_earlier_version_again_is_refused_naming_the_current_one() {
    let (_dir, mut c) = soup("older-again");
    let v1 = version(1, |_| {});
    assert!(c.add_pool(&v1.grammar).unwrap());
    c.add_version(&version(2, |g| g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"kind": "text"})), "test").unwrap();
    let err = format!("{}", c.add_version(&v1, "test").unwrap_err());
    assert!(err.contains("older_version") && err.contains("reading-list@2"), "{err}");
}

/// **A version adds pins,
/// it overwrites none.** After v2 and v3, the pool file's first pin row
/// (`pool_meta`) and the spine's registry row (`user_pools`) are exactly as
/// `grammar add` wrote them; the pool file holds every pin, insert-only, in
/// `pool_pins` (1, 2, 3), the newest of which is the pool's pin; each is
/// readable as history.
// RED: `pool_meta` held v2's pin after the add (overwritten in place), and
// the `user_pools` row's version and grammar were updated.
#[test]
fn a_version_appends_its_pin_and_overwrites_no_pin_row() {
    let g1 = version(1, |_| {}).grammar;
    let (dir, mut c) = soup("append-pins");
    assert!(c.add_pool(&g1).unwrap());
    let file = dir.join("reading-list.db");
    let row = |sql: &str, f: &Path| -> String { rusqlite::Connection::open(f).unwrap().query_row(sql, [], |r| r.get::<_, String>(0)).unwrap() };
    let meta_sql = "SELECT pool || '|' || grammar_version || '|' || grammar || '|' || created FROM pool_meta";
    let reg_sql = "SELECT pool || '|' || version || '|' || digest || '|' || grammar || '|' || state || '|' || added_at || '|' || changed_at FROM user_pools";
    let meta0 = row(meta_sql, &file);
    let reg0 = row(reg_sql, &dir.join("spine.db"));
    c.add_version(&version(2, |g| g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"kind": "text"})), "test").unwrap();
    c.add_version(
        &version(3, |g| {
            g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"kind": "text"});
            g["node_types"]["book"]["fields"]["pages"] = serde_json::json!({"kind": "integer"});
        }),
        "test",
    )
    .unwrap();
    assert_eq!(row(meta_sql, &file), meta0, "the pool file's first pin row is as it was written");
    assert_eq!(row(reg_sql, &dir.join("spine.db")), reg0, "the spine's registry row is as it was written");
    let conn = rusqlite::Connection::open(&file).unwrap();
    let pins: Vec<(i64, String)> =
        conn.prepare("SELECT version, grammar FROM pool_pins ORDER BY version").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    assert_eq!(pins.iter().map(|p| p.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    let first: PoolGrammar = serde_json::from_str(&pins[0].1).unwrap();
    assert_eq!(first, g1, "version 1's pin is readable as history");
    drop(conn);
    drop(c);
    let c = Cauldron::open(&dir, SpineConfig::default()).unwrap();
    assert_eq!(c.grammar(&PoolName::new("reading-list")).unwrap().version, 3, "the newest pin is the pool's pin");
    assert!(c.grammar(&PoolName::new("reading-list")).unwrap().node_types["book"].fields.contains_key("pages"));
    let conn = spine::offline::read_only_connection(&dir.join("spine.db")).unwrap();
    let reg = spine::user_registry::read(&conn).unwrap().unwrap();
    assert_eq!(reg["reading-list"].version, 3, "the registry answers the newest version");
}

fn c_pin(file: &Path) -> PoolGrammar {
    let text: String = rusqlite::Connection::open(file).unwrap().query_row("SELECT grammar FROM pool_pins ORDER BY version DESC LIMIT 1", [], |r| r.get(0)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// **a one-of mint rule follows a rename.** v1's `book` needs one of
/// {a `written_by` edge and `year`} or {`body`}. v2 renames `year` →
/// `published` (or `written_by` → `by`). Naming the new name in the
/// alternative is the same rule; removing the retired name from it is a
/// loosening; dropping an alternative that names a REMOVED name narrows
/// nothing (no new write can meet it). Each is taken. Keeping the retired
/// name is refused, and the refusal's remedy, followed literally, is taken.
// RED: each of the three was refused `mint_rule_tightened` ("drops an
// alternative version 1 had"); only dropping the whole rule was taken.
#[test]
fn a_one_of_mint_rule_follows_a_rename_and_its_printed_remedy_works() {
    let any = |g: &mut serde_json::Value| {
        g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"written_by": 1}, "fields": ["year"]}, {"fields": ["body"]}])
    };
    let rename_year = |g: &mut serde_json::Value| {
        g["format"] = serde_json::json!("cauldron-grammar/2");
        g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year");
        g["node_types"]["book"]["fields"]["published"] = serde_json::json!({"required": false, "kind": "integer"});
        g["retired"] = serde_json::json!({"fields": {"book.year": {"renamed_to": "book.published"}}});
    };
    let fresh = |tag: &str| {
        let (dir, mut c) = soup(tag);
        assert!(c.add_pool(&version(1, any).grammar).unwrap());
        (dir, c)
    };
    for (tag, alts) in [
        ("n2-named", serde_json::json!([{"edges": {"written_by": 1}, "fields": ["published"]}, {"fields": ["body"]}])),
        ("n2-loosened", serde_json::json!([{"edges": {"written_by": 1}}, {"fields": ["body"]}])),
    ] {
        let (_d, mut c) = fresh(tag);
        let done = c.add_version(&version(2, |g| { rename_year(g); g["node_types"]["book"]["required_at_mint_any_of"] = alts.clone(); }), "test");
        assert!(done.is_ok(), "{tag}: {}", done.unwrap_err());
    }
    // Kept as is: refused, and the remedy names the live name.
    let (_d, mut c) = fresh("n2-kept");
    let err = format!("{}", c.add_version(&version(2, |g| { any(g); rename_year(g); }), "test").unwrap_err());
    assert!(err.contains("mint_rule_names_retired") && err.contains("`published`"), "{err}");
    // Edge renamed: the alternative names `by`.
    let (_d, mut c) = fresh("n2-edge");
    let done = c.add_version(
        &version(2, |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            g["edge_kinds"]["by"] = g["edge_kinds"]["written_by"].clone();
            g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
            g["retired"] = serde_json::json!({"edge_kinds": {"written_by": {"renamed_to": "by"}}});
            g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"by": 1}, "fields": ["year"]}, {"fields": ["body"]}]);
        }),
        "test",
    );
    assert!(done.is_ok(), "{}", done.unwrap_err());
    // A REMOVED name: dropping the dead alternative is taken.
    let (_d, mut c) = fresh("n2-removed");
    let done = c.add_version(
        &version(2, |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year");
            g["retired"] = serde_json::json!({"fields": {"book.year": {}}});
            g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"fields": ["body"]}]);
        }),
        "test",
    );
    assert!(done.is_ok(), "{}", done.unwrap_err());
    // Dropping a LIVE alternative still narrows: refused.
    let (_d, mut c) = fresh("n2-live-dropped");
    let err = format!("{}", c.add_version(&version(2, |g| g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"fields": ["body"]}])), "test").unwrap_err());
    assert!(err.contains("mint_rule_tightened"), "{err}");
}

/// **no version may leave a kept type unwritable.** v1's book
/// needs two `written_by` edges; v2 renames it `by`, keeps the rule at 2
/// and declares `by` at most one per record, so no book could be written
/// or superseded again. Refused `type_unwritable`, naming the rule and the
/// limit. The same grammar as a first version is refused too; a one-of
/// rule every alternative of which is unmeetable likewise.
// RED: v2 taken (`version-added`), then a book with one `by` refused
// `required_edge_missing` and one with two refused `at_most_one_violated`.
#[test]
fn no_version_may_leave_a_kept_type_unwritable() {
    let two = |g: &mut serde_json::Value| g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 2});
    let (_dir, mut c) = soup("n3");
    assert!(c.add_pool(&version(1, two).grammar).unwrap());
    let err = format!(
        "{}",
        c.add_version(
            &version(2, |g| {
                g["format"] = serde_json::json!("cauldron-grammar/2");
                g["edge_kinds"]["by"] = g["edge_kinds"]["written_by"].clone();
                g["edge_kinds"]["by"]["at_most_one_per_from"] = serde_json::json!(true);
                g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
                g["retired"] = serde_json::json!({"edge_kinds": {"written_by": {"renamed_to": "by"}}});
                g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"by": 2});
            }),
            "test"
        )
        .unwrap_err()
    );
    assert!(err.contains("type_unwritable") && err.contains("`by`") && err.contains("at most one"), "{err}");
    // As a first grammar.
    let mut g = v1();
    g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 2});
    g["edge_kinds"]["written_by"]["at_most_one_per_from"] = serde_json::json!(true);
    let u = spine::user_grammar::parse_file(g.to_string().as_bytes(), None).unwrap();
    let ps = spine::user_grammar::check_user(&u, &[]);
    assert!(ps.iter().any(|p| p.rule == "type_unwritable"), "{ps:?}");
    // A one-of rule whose every alternative needs two of an at-most-one edge.
    let mut g = v1();
    g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"supersedes": 2}}]);
    let u = spine::user_grammar::parse_file(g.to_string().as_bytes(), None).unwrap();
    let ps = spine::user_grammar::check_user(&u, &[]);
    assert!(ps.iter().any(|p| p.rule == "type_unwritable"), "{ps:?}");
}

/// **through a chain of renames the refusal names the live name.**
/// `written_by` → `by` → `author_of` → `creator` and `year` → `published` →
/// `issued` → `printed` over v2–v4; a new write of any earlier name is
/// refused naming `creator` / `printed`, never a name itself retired.
// RED: `written_by` was refused "… renamed `by` … a new write uses the edge
// kind `by`", and `by` is retired by v3.
#[test]
fn through_a_chain_of_renames_the_refusal_names_the_live_name() {
    let (dir, mut c) = soup("n5");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let edges = ["written_by", "by", "author_of", "creator"];
    let fields = ["year", "published", "issued", "printed"];
    for v in 2..=4u32 {
        let (eo, en) = (edges[v as usize - 2], edges[v as usize - 1]);
        let (fo, fnew) = (fields[v as usize - 2], fields[v as usize - 1]);
        let file = version(v, |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            let wb = g["edge_kinds"]["written_by"].clone();
            g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
            g["edge_kinds"][en] = wb;
            let book = &mut g["node_types"]["book"]["fields"];
            book.as_object_mut().unwrap().remove("year");
            book[fnew] = serde_json::json!({"required": false, "kind": "integer"});
            g["retired"] = serde_json::json!({"edge_kinds": {eo: {"renamed_to": en}}, "fields": {format!("book.{fo}"): {"renamed_to": format!("book.{fnew}")}}});
        });
        c.add_version(&file, "test").unwrap_or_else(|e| panic!("v{v}: {e}"));
    }
    let conn = spine::offline::read_only_connection(&dir.join("spine.db")).unwrap();
    let h = spine::user_versions::versions(&conn, "reading-list").unwrap();
    for old in &edges[..3] {
        let (code, why) = spine::user_versions::retired_use(&h, "book", &[], None, &[old]).unwrap();
        assert_eq!(code, "retired-edge-kind");
        assert!(why.contains("uses the edge kind `creator`"), "{old}: {why}");
    }
    for old in &fields[..3] {
        let (_, why) = spine::user_versions::retired_use(&h, "book", &[old], None, &[]).unwrap();
        assert!(why.contains("uses the field `printed`"), "{old}: {why}");
    }
}

/// The detail of the first problem `add_version` names.
fn refusal(c: &mut Cauldron, u: &spine::user_grammar::UserGrammar) -> String {
    format!("{}", c.add_version(u, "test").expect_err("refused"))
}

/// **Every remedy the version check prints, followed literally, is taken**
/// (a printed way out must work as printed).
/// Each case: a version that is refused, the words of its remedy checked,
/// then the version the remedy describes, taken on a fresh soup.
#[test]
fn every_printed_remedy_followed_literally_is_taken() {
    type Edit = Box<dyn Fn(&mut serde_json::Value)>;
    let wrote = |g: &mut serde_json::Value| { let _ = g; };
    let cases: Vec<(&str, Edit, &str, Edit, Edit)> = vec![
        // M3 removed_without_mapping: the exact `retired` block it prints.
        ("removed_without_mapping",
         Box::new(|g| { g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year"); }),
         r#""retired": {"fields": {"book.year": {}}}"#,
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year"); g["retired"] = serde_json::json!({"fields": {"book.year": {}}}); }),
         Box::new(wrote)),
        // M2 mint_rule_names_retired: "name the edge kind `by` instead of `written_by` … at the same count".
        ("mint_rule_names_retired",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); g["edge_kinds"]["by"] = g["edge_kinds"]["written_by"].clone(); g["edge_kinds"].as_object_mut().unwrap().remove("written_by"); g["retired"] = serde_json::json!({"edge_kinds": {"written_by": {"renamed_to": "by"}}}); g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1}); }),
         "name the edge kind `by` instead of `written_by`",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); g["edge_kinds"]["by"] = g["edge_kinds"]["written_by"].clone(); g["edge_kinds"].as_object_mut().unwrap().remove("written_by"); g["retired"] = serde_json::json!({"edge_kinds": {"written_by": {"renamed_to": "by"}}}); g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"by": 1}); }),
         Box::new(|g| { g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1}); })),
        // M5 new_field_required: "Declare it optional".
        ("new_field_required",
         Box::new(|g| { g["node_types"]["author"]["fields"]["born"] = serde_json::json!({"required": true, "kind": "integer"}); }),
         "Declare it optional",
         Box::new(|g| { g["node_types"]["author"]["fields"]["born"] = serde_json::json!({"required": false, "kind": "integer"}); }),
         Box::new(wrote)),
        // M5 prefix_changed: "A new prefix is a new type (and the old one retired)".
        ("prefix_changed",
         Box::new(|g| { g["node_types"]["author"]["id_prefix"] = serde_json::json!("AT"); }),
         "A new prefix is a new type (and the old one retired)",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); let mut w = g["node_types"]["author"].clone(); w["id_prefix"] = serde_json::json!("AT"); g["node_types"]["writer"] = w; g["node_types"].as_object_mut().unwrap().remove("author"); g["edge_kinds"]["written_by"]["to"] = serde_json::json!([{"at": "local", "node_type": "author"}, {"at": "local", "node_type": "writer"}]); g["retired"] = serde_json::json!({"node_types": {"author": {"renamed_to": "writer"}}}); }),
         Box::new(wrote)),
        // M4 endpoint_removed after a type rename: "keep `author`".
        ("endpoint_removed",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); let mut w = g["node_types"]["author"].clone(); w["id_prefix"] = serde_json::json!("WR"); g["node_types"]["writer"] = w; g["node_types"].as_object_mut().unwrap().remove("author"); g["edge_kinds"]["written_by"]["to"] = serde_json::json!([{"at": "local", "node_type": "writer"}]); g["retired"] = serde_json::json!({"node_types": {"author": {"renamed_to": "writer"}}}); }),
         "keep `author` among its `to` endpoints",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); let mut w = g["node_types"]["author"].clone(); w["id_prefix"] = serde_json::json!("WR"); g["node_types"]["writer"] = w; g["node_types"].as_object_mut().unwrap().remove("author"); g["edge_kinds"]["written_by"]["to"] = serde_json::json!([{"at": "local", "node_type": "author"}, {"at": "local", "node_type": "writer"}]); g["retired"] = serde_json::json!({"node_types": {"author": {"renamed_to": "writer"}}}); }),
         Box::new(wrote)),
        // M4 endpoint_removed, no rename: "A narrower edge is a new edge kind (and this one retired)".
        ("endpoint_removed",
         Box::new(|g| { g["edge_kinds"]["about"]["to"] = serde_json::json!([{"at": "reach", "kind": "workspace", "node_type": "region"}]); }),
         "A narrower edge is a new edge kind (and this one retired)",
         Box::new(|g| { g["format"] = serde_json::json!("cauldron-grammar/2"); let mut a = g["edge_kinds"]["about"].clone(); a["to"] = serde_json::json!([{"at": "reach", "kind": "workspace", "node_type": "region"}]); g["edge_kinds"]["about_region"] = a; g["edge_kinds"].as_object_mut().unwrap().remove("about"); g["retired"] = serde_json::json!({"edge_kinds": {"about": {"renamed_to": "about_region"}}}); }),
         Box::new(wrote)),
        // M5 field_kind_changed: "only a widening to `any` keeps every stored value valid".
        ("field_kind_changed",
         Box::new(|g| { g["node_types"]["book"]["fields"]["year"]["kind"] = serde_json::json!("text"); }),
         "only a widening to `any`",
         Box::new(|g| { g["node_types"]["book"]["fields"]["year"]["kind"] = serde_json::json!("any"); }),
         Box::new(wrote)),
    ];
    for (i, (rule, refused, words, followed, base)) in cases.into_iter().enumerate() {
        let (_d, mut c) = soup(&format!("remedy-{i}"));
        assert!(c.add_pool(&version(1, |g| base(g)).grammar).unwrap());
        let err = refusal(&mut c, &version(2, |g| { base(g); refused(g); }));
        assert!(err.contains(rule) && err.contains(words), "case {i} {rule}: the remedy `{words}` is not printed: {err}");
        let done = c.add_version(&version(2, |g| { base(g); followed(g); }), "test");
        assert!(done.is_ok(), "case {i} {rule}: the remedy followed literally is refused: {}", done.unwrap_err());
    }
    // M6 older_version: "add `reading-list@3` with it undone"; M7 version_not_next: "its next version is 3".
    let (_d, mut c) = soup("remedy-numbers");
    let v1 = version(1, |_| {});
    assert!(c.add_pool(&v1.grammar).unwrap());
    let isbn = |g: &mut serde_json::Value| g["node_types"]["book"]["fields"]["isbn"] = serde_json::json!({"kind": "text"});
    c.add_version(&version(2, isbn), "test").unwrap();
    let err = refusal(&mut c, &version(4, isbn));
    assert!(err.contains("its next version is 3"), "{err}");
    let err = refusal(&mut c, &v1);
    assert!(err.contains("older_version") && err.contains("reading-list@2"), "{err}");
    // "with it undone": v3 drops `isbn` (a removal, mapped).
    let done = c.add_version(&version(3, |g| { g["format"] = serde_json::json!("cauldron-grammar/2"); g["retired"] = serde_json::json!({"fields": {"book.isbn": {}}}); }), "test");
    assert!(done.is_ok(), "{}", done.unwrap_err());
}

/// **Each rule that names a name, through a chain of three renames**: an all-of rule, a one-of rule and a type's
/// endpoints follow `written_by` → `by` → `author_of` → `creator`, `year`
/// → `published` → `issued` → `printed` and `author` → `writer` → `maker` →
/// `creator_type` over v2–v4; a book stays writable at v4; every refusal
/// and every `retired_names` names the live name.
#[test]
fn every_rule_that_names_a_name_follows_a_chain_of_three() {
    let (dir, mut c) = soup("chain3");
    assert!(c.add_pool(&version(1, |g| {
        g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1});
        g["node_types"]["book"]["required_at_mint_any_of"] = serde_json::json!([{"fields": ["year"]}, {"fields": ["body"]}]);
    }).grammar).unwrap());
    let au = mint(&c, r#"CREATE (a: reading-list/author { handle: "ann" }) RETURN a.id"#).unwrap();
    let edges = ["written_by", "by", "author_of", "creator"];
    let fields = ["year", "published", "issued", "printed"];
    let types = ["author", "writer", "maker", "creator_type"];
    let prefixes = ["AU", "WR", "MK", "CT"];
    for v in 2..=4usize {
        let file = version(v as u32, |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            let (e, f, t) = (edges[v - 1], fields[v - 1], types[v - 1]);
            let mut wb = g["edge_kinds"]["written_by"].clone();
            // The endpoint keeps every earlier type (records point at them) and adds the live one.
            wb["to"] = serde_json::json!(types[..v].iter().map(|t| serde_json::json!({"at": "local", "node_type": t})).collect::<Vec<_>>());
            g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
            g["edge_kinds"][e] = wb;
            let mut ty = g["node_types"]["author"].clone();
            ty["id_prefix"] = serde_json::json!(prefixes[v - 1]);
            g["node_types"].as_object_mut().unwrap().remove("author");
            g["node_types"][t] = ty;
            let book = &mut g["node_types"]["book"];
            book["fields"].as_object_mut().unwrap().remove("year");
            book["fields"][f] = serde_json::json!({"required": false, "kind": "integer"});
            book["required_edges_at_mint"] = serde_json::json!({e: 1});
            book["required_at_mint_any_of"] = serde_json::json!([{"fields": [f]}, {"fields": ["body"]}]);
            g["retired"] = serde_json::json!({
                "edge_kinds": {edges[v - 2]: {"renamed_to": e}},
                "fields": {format!("book.{}", fields[v - 2]): {"renamed_to": format!("book.{f}")}},
                "node_types": {types[v - 2]: {"renamed_to": t}},
            });
        });
        c.add_version(&file, "test").unwrap_or_else(|e| panic!("v{v}: {e}"));
    }
    // A book is writable at v4: it needs a `creator` edge and `printed` or `body`.
    mint(&c, &format!(r#"MATCH (a: reading-list/author {{ id: "{au}" }}) CREATE (b: reading-list/book {{ handle: "four", state: "read", printed: 2026 }}) CREATE (b) -[creator]-> (a) RETURN b.id"#)).unwrap();
    let conn = spine::offline::read_only_connection(&dir.join("spine.db")).unwrap();
    let h = spine::user_versions::versions(&conn, "reading-list").unwrap();
    let all = &h.last().unwrap().retired_all;
    for t in &types[..3] {
        let (_, why) = spine::user_versions::retired_use(&h, t, &[], None, &[]).unwrap();
        assert!(why.contains("uses the type `creator_type`"), "{t}: {why}");
    }
    let held = spine::user_versions::retired_held(all, "book", &["year"], None, &["written_by"]);
    assert_eq!(held, vec!["field `book.year` (now `printed`)".to_string(), "edge kind `written_by` (now `creator`)".to_string()]);
}

/// **The edge kinds the code gives a fixed meaning are kept by every
/// version** (`supersedes`: supersession, `superseded_by`, history,
/// at-creation-only, acyclic; `narrows`: acyclic). A version that renames or
/// removes either is refused `name_has_fixed_meaning`, naming why; adding an
/// endpoint to `supersedes` is still taken (a type rename needs it).
// RED: v2 renaming `supersedes` to `replaces` was taken, after which nothing
// in the pool could be superseded, and the merge's way out looped.
#[test]
fn a_version_may_not_rename_or_retire_an_edge_kind_the_code_gives_a_fixed_meaning() {
    let narrows = |g: &mut serde_json::Value| g["edge_kinds"]["narrows"] = serde_json::json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "same_as_source"}]});
    for (k, renamed) in [("supersedes", true), ("supersedes", false), ("narrows", true), ("narrows", false)] {
        let (_d, mut c) = soup(&format!("fixed-{k}-{renamed}"));
        assert!(c.add_pool(&version(1, narrows).grammar).unwrap());
        let err = refusal(
            &mut c,
            &version(2, |g| {
                narrows(g);
                g["format"] = serde_json::json!("cauldron-grammar/2");
                let e = g["edge_kinds"][k].clone();
                g["edge_kinds"].as_object_mut().unwrap().remove(k);
                let map = if renamed {
                    g["edge_kinds"]["replaces"] = e;
                    serde_json::json!({"renamed_to": "replaces"})
                } else {
                    serde_json::json!({})
                };
                g["retired"] = serde_json::json!({"edge_kinds": {k: map}});
            }),
        );
        assert!(err.contains("name_has_fixed_meaning") && err.contains(&format!("`{k}`")), "{k} renamed={renamed}: {err}");
    }
    let (_d, mut c) = soup("fixed-supersedes-endpoint");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let done = c.add_version(&version(2, |g| g["edge_kinds"]["supersedes"]["to"] = serde_json::json!([{"at": "same_as_source"}, {"at": "local", "node_type": "author"}])), "test");
    assert!(done.is_ok(), "{}", done.unwrap_err());
}

/// **The fields the code gives a fixed meaning are kept by every version**
/// (`meta`: citations and merge provenance; `handle`; `body`). Retiring or
/// renaming one on a type is refused `name_has_fixed_meaning`; so `soup
/// cite` and a merge, which write `meta`, can never write a retired field.
// RED: v2 retiring `book.meta` (removed, or renamed `notes`) was taken, and
// `soup cite` then wrote `meta.cites` onto a v2 record holding a name v2
// retired.
#[test]
fn a_version_may_not_rename_or_retire_a_field_the_code_gives_a_fixed_meaning() {
    for (f, renamed) in [("meta", false), ("meta", true), ("body", false), ("body", true), ("handle", true)] {
        let (_d, mut c) = soup(&format!("fixed-field-{f}-{renamed}"));
        assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
        let err = refusal(
            &mut c,
            &version(2, |g| {
                g["format"] = serde_json::json!("cauldron-grammar/2");
                let def = g["node_types"]["book"]["fields"][f].clone();
                g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove(f);
                let map = if renamed {
                    let mut d = def.clone();
                    d["required"] = serde_json::json!(false);
                    g["node_types"]["book"]["fields"]["notes"] = d;
                    serde_json::json!({"renamed_to": "book.notes"})
                } else {
                    serde_json::json!({})
                };
                g["retired"] = serde_json::json!({"fields": {format!("book.{f}"): map}});
            }),
        );
        assert!(err.contains("name_has_fixed_meaning") && err.contains(&format!("`book.{f}`")), "{f} renamed={renamed}: {err}");
    }
}

/// **A mint rule is meetable only through a target a new record can point
/// at.** (a) v1's book needs a `written_by` edge, which goes to `author`
/// only; v2 retires `author` (removed). With no author stored, no book could
/// be written: refused `type_unwritable`, naming `author`. With one stored,
/// a new book can point at it: taken. (b) A first grammar whose book needs a
/// `supersedes` edge (to its own type only) can never mint its first book:
/// refused, all-of and one-of.
// RED: (a) taken with no author stored; (b) both first grammars added.
#[test]
fn a_mint_rule_is_meetable_only_through_a_target_a_new_record_can_point_at() {
    let rule = |g: &mut serde_json::Value| g["node_types"]["book"]["required_edges_at_mint"] = serde_json::json!({"written_by": 1});
    let retire_author = |g: &mut serde_json::Value| {
        rule(g);
        g["format"] = serde_json::json!("cauldron-grammar/2");
        g["node_types"].as_object_mut().unwrap().remove("author");
        g["retired"] = serde_json::json!({"node_types": {"author": {}}});
    };
    let (_d, mut c) = soup("n9-empty");
    assert!(c.add_pool(&version(1, rule).grammar).unwrap());
    let err = refusal(&mut c, &version(2, retire_author));
    assert!(err.contains("type_unwritable") && err.contains("`author`"), "{err}");
    let (_d, mut c) = soup("n9-held");
    assert!(c.add_pool(&version(1, rule).grammar).unwrap());
    mint(&c, r#"CREATE (a: reading-list/author { handle: "ann" }) RETURN a.id"#).unwrap();
    let done = c.add_version(&version(2, retire_author), "test");
    assert!(done.is_ok(), "a stored author can still be pointed at: {}", done.unwrap_err());
    for rule in [serde_json::json!({"required_edges_at_mint": {"supersedes": 1}}), serde_json::json!({"required_at_mint_any_of": [{"edges": {"supersedes": 1}}]})] {
        let mut g = v1();
        for (k, v) in rule.as_object().unwrap() {
            g["node_types"]["book"][k] = v.clone();
        }
        let u = spine::user_grammar::parse_file(g.to_string().as_bytes(), None).unwrap();
        let ps = spine::user_grammar::check_user(&u, &[]);
        assert!(ps.iter().any(|p| p.rule == "type_unwritable"), "{rule}: {ps:?}");
    }
}

/// **The type-rename note works as printed.** v2 renames `author` →
/// `writer` with the example's `supersedes` (from `book`, to
/// `same_as_source`). The note names the endpoint AND that `writer` must be
/// in the edge kind's `from`; v3 following it literally lets a `writer`
/// supersede the stored `author`. A grammar with no `supersedes` at all is
/// told to declare one; no note names an edge kind that is not live.
// RED: the note said only "adds {at: local, node_type: author} to the to of
// edge kind supersedes"; v3 following that was taken, and the writer's
// supersede was then refused `wrong_endpoint_type` (it leaves `book`).
#[test]
fn the_type_rename_note_followed_literally_lets_the_new_type_supersede_the_old() {
    let rename = |g: &mut serde_json::Value| {
        g["format"] = serde_json::json!("cauldron-grammar/2");
        let mut w = g["node_types"]["author"].clone();
        w["id_prefix"] = serde_json::json!("WR");
        g["node_types"]["writer"] = w;
        g["node_types"].as_object_mut().unwrap().remove("author");
        g["edge_kinds"]["written_by"]["to"] = serde_json::json!([{"at": "local", "node_type": "author"}, {"at": "local", "node_type": "writer"}]);
        g["retired"] = serde_json::json!({"node_types": {"author": {"renamed_to": "writer"}}});
    };
    let (_d, mut c) = soup("n10");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let au = mint(&c, r#"CREATE (a: reading-list/author { handle: "ann" }) RETURN a.id"#).unwrap();
    let done = c.add_version(&version(2, rename), "test").unwrap();
    let note = done["notes"][0].as_str().unwrap_or("").to_string();
    assert!(note.contains(r#"{"at": "local", "node_type": "author"} to the `to` of edge kind `supersedes`"#) && note.contains("`writer` to its `from`"), "{note}");
    // v3: exactly what the note says, nothing else.
    c.add_version(
        &version(3, |g| {
            rename(g);
            g.as_object_mut().unwrap().remove("retired");
            g["edge_kinds"]["supersedes"]["to"].as_array_mut().unwrap().push(serde_json::json!({"at": "local", "node_type": "author"}));
            g["edge_kinds"]["supersedes"]["from"].as_array_mut().unwrap().push(serde_json::json!({"at": "local", "node_type": "writer"}));
        }),
        "test",
    )
    .unwrap();
    mint_ok(&c, &format!(r#"MATCH (a: reading-list/author {{ id: "{au}" }}) CREATE (w: reading-list/writer {{ handle: "ann" }}) CREATE (w) -[supersedes]-> (a) RETURN w.id"#));
    // No `supersedes` declared at all: the note says to declare one.
    let (_d, mut c) = soup("n10-none");
    assert!(c.add_pool(&version(1, |g| { g["edge_kinds"].as_object_mut().unwrap().remove("supersedes"); }).grammar).unwrap());
    let done = c.add_version(&version(2, |g| { rename(g); g["edge_kinds"].as_object_mut().unwrap().remove("supersedes"); }), "test").unwrap();
    let note = done["notes"][0].as_str().unwrap_or("").to_string();
    assert!(note.contains("declares no edge kind `supersedes`"), "{note}");
}

/// **A version file is judged as the file it is**: `count_cells` (which no
/// user grammar takes) is refused in a version as in a first grammar, not
/// dropped.
// RED: the version was taken (`added: []`) and `count_cells` dropped.
#[test]
fn a_version_file_with_count_cells_is_refused_not_dropped() {
    let (_d, mut c) = soup("n12");
    assert!(c.add_pool(&version(1, |_| {}).grammar).unwrap());
    let err = refusal(&mut c, &version(2, |g| g["node_types"]["book"]["count_cells"] = serde_json::json!({"n": {"edge_kind": "written_by", "direction": "out"}})));
    assert!(err.contains("count_cells_unsupported"), "{err}");
}

/// **The keys reads add to a user record are reserved field names**: a field
/// named `merged`, `edges_in` or `edges_in_total` would be shown over, and
/// dropped on write-back. Refused `field_reserved`.
// RED: each was taken; reads then showed the read's own key in its place.
#[test]
fn the_keys_reads_add_are_reserved_field_names() {
    for f in ["merged", "edges_in", "edges_in_total", "schema_version", "retired_names", "pool", "superseded_by"] {
        let mut g = v1();
        g["node_types"]["book"]["fields"][f] = serde_json::json!({"required": false, "kind": "any"});
        let u = spine::user_grammar::parse_file(g.to_string().as_bytes(), None).unwrap();
        let ps = spine::user_grammar::check_user(&u, &[]);
        assert!(ps.iter().any(|p| p.rule == "field_reserved"), "{f}: {ps:?}");
    }
}

/// **A reserved name is reserved in both directions** (generated from the
/// code's own lists): renaming an ordinary edge kind *into* each
/// fixed-meaning edge kind or never-declared edge name, an ordinary field
/// *into* each fixed-meaning field or reserved field name, and an ordinary
/// type *into* each built-in type, is refused; none is taken.
// RED: `replaces` → `supersedes`, `refines` → `narrows`, `notes` → `meta` and
// `summary` → `body` were taken (only renames *from* those names were
// refused).
#[test]
fn a_reserved_name_is_reserved_in_both_directions() {
    let base = |g: &mut serde_json::Value| {
        g["edge_kinds"]["refines"] = serde_json::json!({"from": [{"at": "local", "node_type": "author"}], "to": [{"at": "same_as_source"}]});
        g["node_types"]["author"]["fields"]["notes"] = serde_json::json!({"required": false, "kind": "object"});
        g["node_types"]["author"]["fields"]["summary"] = serde_json::json!({"required": false, "kind": "text", "max_chars": 1000});
    };
    let mut taken = Vec::new();
    let mut cases: Vec<(String, Box<dyn Fn(&mut serde_json::Value)>)> = Vec::new();
    let edge_targets: Vec<String> = spine::user_versions::FIXED_EDGE_KINDS.iter().map(|(n, _)| n.to_string())
        .chain(spine::user_grammar::NEVER_EDGE_NAMES.iter().map(|n| n.to_string())).collect();
    for to in edge_targets {
        cases.push((format!("edge refines -> {to}"), Box::new(move |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            let e = g["edge_kinds"]["refines"].clone();
            g["edge_kinds"].as_object_mut().unwrap().remove("refines");
            if g["edge_kinds"].get(&to).is_none() {
                g["edge_kinds"][&to] = e;
            }
            g["retired"] = serde_json::json!({"edge_kinds": {"refines": {"renamed_to": to}}});
        })));
    }
    let field_targets: Vec<String> = spine::user_versions::FIXED_FIELDS.iter().map(|(n, _)| n.to_string())
        .chain(spine::user_grammar::RESERVED_FIELDS.iter().map(|n| n.to_string())).collect();
    for to in field_targets {
        for from in ["notes", "summary"] {
            let to = to.clone();
            cases.push((format!("field author.{from} -> {to}"), Box::new(move |g| {
                g["format"] = serde_json::json!("cauldron-grammar/2");
                let d = g["node_types"]["author"]["fields"][from].clone();
                g["node_types"]["author"]["fields"].as_object_mut().unwrap().remove(from);
                if g["node_types"]["author"]["fields"].get(&to).is_none() {
                    g["node_types"]["author"]["fields"][&to] = d;
                }
                g["retired"] = serde_json::json!({"fields": {format!("author.{from}"): {"renamed_to": format!("author.{to}")}}});
            })));
        }
    }
    for to in spine::user_grammar::built_ins().iter().flat_map(|b| b.node_types.keys().cloned()).collect::<std::collections::BTreeSet<_>>() {
        cases.push((format!("type author -> {to}"), Box::new(move |g| {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            let mut d = g["node_types"]["author"].clone();
            d["id_prefix"] = serde_json::json!("ZX");
            g["node_types"].as_object_mut().unwrap().remove("author");
            g["node_types"][&to] = d;
            g["edge_kinds"]["written_by"]["to"] = serde_json::json!([{"at": "local", "node_type": "author"}, {"at": "local", "node_type": to}]);
            g["edge_kinds"]["refines"]["from"] = serde_json::json!([{"at": "local", "node_type": "author"}]);
            g["retired"] = serde_json::json!({"node_types": {"author": {"renamed_to": to}}});
        })));
    }
    let n = cases.len();
    for (i, (name, edit)) in cases.into_iter().enumerate() {
        let (_d, mut c) = soup(&format!("into-{i}"));
        assert!(c.add_pool(&version(1, base).grammar).unwrap());
        let file = version(2, |g| { base(g); edit(g); });
        if c.add_version(&file, "test").is_ok() {
            taken.push(name);
        }
    }
    assert!(taken.is_empty(), "{} of {n} renames into a reserved name were taken: {taken:?}", taken.len());
}

fn grammar(text: serde_json::Value) -> spine::user_grammar::UserGrammar {
    spine::user_grammar::parse_file(text.to_string().as_bytes(), None).unwrap_or_else(|p| panic!("{p:?}"))
}

fn people(v: u32, retire: Option<&str>) -> spine::user_grammar::UserGrammar {
    let h = serde_json::json!({"required": true, "kind": "text", "min_chars": 1, "max_chars": 235});
    let mut g = serde_json::json!({"format": "cauldron-grammar/1", "kind": "people-list", "version": v,
        "node_types": {"person": {"id_prefix": "PE", "fields": {"handle": h.clone()}}, "group": {"id_prefix": "GR", "fields": {"handle": h.clone()}}}});
    match retire {
        Some("removed") => {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            g["node_types"].as_object_mut().unwrap().remove("person");
            g["retired"] = serde_json::json!({"node_types": {"person": {}}});
        }
        Some(_) => {
            g["format"] = serde_json::json!("cauldron-grammar/2");
            g["node_types"].as_object_mut().unwrap().remove("person");
            g["node_types"]["human"] = serde_json::json!({"id_prefix": "HU", "fields": {"handle": h}});
            g["retired"] = serde_json::json!({"node_types": {"person": {"renamed_to": "human"}}});
        }
        None => {}
    }
    grammar(g)
}

fn shelf() -> spine::user_grammar::UserGrammar {
    let h = serde_json::json!({"required": true, "kind": "text", "min_chars": 1, "max_chars": 235});
    grammar(serde_json::json!({"format": "cauldron-grammar/1", "kind": "shelf-list", "version": 1,
        "node_types": {"volume": {"id_prefix": "VO", "fields": {"handle": h}, "required_edges_at_mint": {"by": 1}}},
        "edge_kinds": {"by": {"from": [{"at": "local", "node_type": "volume"}], "to": [{"at": "reach", "kind": "people-list", "node_type": "person"}]}}}))
}

/// **The unwritable check looks across every pool of the soup.** Pool
/// `shelf-list`'s `volume` needs a `by` edge, which reaches only
/// `people-list:person`. A `people-list@2` that retires `person` (removed or
/// renamed) with no person stored would leave no volume writable: refused
/// `type_unwritable`, naming `shelf-list`'s rule. With a person stored, a new
/// volume can point at it: taken.
// RED: both versions were taken, and no volume could then be written.
#[test]
fn the_unwritable_check_looks_across_every_pool_of_the_soup() {
    for how in ["removed", "renamed"] {
        let (_d, mut c) = soup(&format!("xpool-{how}"));
        assert!(c.add_pool(&people(1, None).grammar).unwrap());
        assert!(c.add_pool(&shelf().grammar).unwrap());
        let err = refusal(&mut c, &people(2, Some(how)));
        assert!(err.contains("type_unwritable") && err.contains("shelf-list") && err.contains("volume"), "{how}: {err}");
    }
    let (_d, mut c) = soup("xpool-held");
    assert!(c.add_pool(&people(1, None).grammar).unwrap());
    assert!(c.add_pool(&shelf().grammar).unwrap());
    mint(&c, r#"CREATE (p: people-list/person { handle: "pat" }) RETURN p.id"#).unwrap();
    let done = c.add_version(&people(2, Some("removed")), "test");
    assert!(done.is_ok(), "a stored person can still be pointed at: {}", done.unwrap_err());
}

/// **Axis "every pool of a soup", generated.** For each type of pool
/// `people-list`, each way another pool can depend on it (an all-of mint
/// rule, a one-of mint rule, a plain endpoint), each retirement (removed,
/// renamed) and each state (a record of it stored or not): a version
/// retiring the type is refused exactly when the other pool's rule needs it
/// and none is stored, naming that pool; taken otherwise.
#[test]
fn generated_every_pool_of_a_soup_is_judged_when_one_pool_retires_a_type() {
    let h = serde_json::json!({"required": true, "kind": "text", "min_chars": 1, "max_chars": 235});
    let people_v1 = serde_json::json!({"format": "cauldron-grammar/1", "kind": "people-list", "version": 1,
        "node_types": {"person": {"id_prefix": "PE", "fields": {"handle": h.clone()}}, "group": {"id_prefix": "GR", "fields": {"handle": h.clone()}}}});
    let mut wrong = Vec::new();
    let mut n = 0;
    for target in ["person", "group"] {
        for form in ["all-of", "one-of", "endpoint"] {
            for how in ["removed", "renamed"] {
                for stored in [false, true] {
                    n += 1;
                    let mut shelf = serde_json::json!({"format": "cauldron-grammar/1", "kind": "shelf-list", "version": 1,
                        "node_types": {"volume": {"id_prefix": "VO", "fields": {"handle": h.clone()}}},
                        "edge_kinds": {"by": {"from": [{"at": "local", "node_type": "volume"}], "to": [{"at": "reach", "kind": "people-list", "node_type": target}]}}});
                    match form {
                        "all-of" => shelf["node_types"]["volume"]["required_edges_at_mint"] = serde_json::json!({"by": 1}),
                        "one-of" => shelf["node_types"]["volume"]["required_at_mint_any_of"] = serde_json::json!([{"edges": {"by": 1}}]),
                        _ => {}
                    }
                    let (_d, mut c) = soup(&format!("gen-xpool-{n}"));
                    assert!(c.add_pool(&grammar(people_v1.clone()).grammar).unwrap());
                    assert!(c.add_pool(&grammar(shelf).grammar).unwrap());
                    if stored {
                        mint(&c, &format!(r#"CREATE (x: people-list/{target} {{ handle: "x" }}) RETURN x.id"#)).unwrap();
                    }
                    let mut v2 = people_v1.clone();
                    v2["version"] = serde_json::json!(2);
                    v2["format"] = serde_json::json!("cauldron-grammar/2");
                    let def = v2["node_types"][target].clone();
                    v2["node_types"].as_object_mut().unwrap().remove(target);
                    v2["retired"] = if how == "removed" {
                        serde_json::json!({"node_types": {target: {}}})
                    } else {
                        let mut d = def;
                        d["id_prefix"] = serde_json::json!("NW");
                        v2["node_types"]["newly"] = d;
                        serde_json::json!({"node_types": {target: {"renamed_to": "newly"}}})
                    };
                    let expect_refused = form != "endpoint" && !stored;
                    match (c.add_version(&grammar(v2), "test"), expect_refused) {
                        (Err(e), true) if format!("{e}").contains("shelf-list") && format!("{e}").contains("type_unwritable") => {}
                        (Ok(_), false) => {}
                        (got, _) => wrong.push(format!("{target} {form} {how} stored={stored}: expected {}, got {:?}", if expect_refused { "refused naming shelf-list" } else { "taken" }, got.map(|_| "taken").map_err(|e| e.to_string()))),
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {n} cases wrong:\n{}", wrong.len(), wrong.join("\n"));
}
