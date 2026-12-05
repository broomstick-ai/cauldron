//! User grammars, versions (issue #28, "version it, … a documented way to
//! move to a new version"): a registered grammar takes its next version;
//! every record keeps the version it was written under and is read as
//! that; a retired name is refused to a new write, naming the version and
//! the new name; a record moves to the new version by being superseded;
//! and a published release reading the soup reads it truthfully or refuses.

use super::u2::*;
use super::*;

const K: [&str; 4] = ["--env", "dev", "--cauldron", "kb"];

fn run_k(s: &Scratch, args: &[&str]) -> Out {
    s.run(&[args, &K[..]].concat(), &[])
}

fn owner(s: &Scratch, args: &[&str]) -> Out {
    s.run_with(&[args, &K[..]].concat(), &[], &[("CAULDRON_OWNER_ACTS", "grammar")])
}

/// Version 2 of the example: `isbn` and a `series` type added; `year`
/// renamed `published`, and `written_by` renamed `by` (both mapped).
pub(super) fn reading_list_v2() -> Value {
    let mut g: Value = serde_json::from_str(READING_LIST).unwrap();
    g["format"] = json!("cauldron-grammar/2");
    g["version"] = json!(2);
    let book = &mut g["node_types"]["book"]["fields"];
    book.as_object_mut().unwrap().remove("year");
    book["published"] = json!({"required": false, "kind": "integer"});
    book["isbn"] = json!({"required": false, "kind": "text", "max_chars": 20});
    g["node_types"]["series"] = json!({"id_prefix": "SR", "fields": {"handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235}}});
    g["edge_kinds"].as_object_mut().unwrap().remove("written_by");
    g["edge_kinds"]["by"] = json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "local", "node_type": "author"}]});
    g["edge_kinds"]["in_series"] = json!({"from": [{"at": "local", "node_type": "book"}], "to": [{"at": "local", "node_type": "series"}]});
    g["retired"] = json!({"fields": {"book.year": {"renamed_to": "book.published"}}, "edge_kinds": {"written_by": {"renamed_to": "by"}}});
    g
}

/// [`books`] with version 2 added and BK-1 superseded by a version-2 book:
/// BK-1 (version 1, `year`) and BK-2 (version 2, `published`).
pub(super) fn two_versions(tag: &str) -> Scratch {
    let s = books(tag);
    let v2 = s.write("reading-list.v2.grammar.json", &reading_list_v2());
    let o = owner(&s, &["soup", "grammar", "add", "--yes", v2.to_str().unwrap()]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
    let mut next = by_id(&run_k(&s, &["soup", "get", "BK-1"]).json(), "BK-1");
    let m = next.as_object_mut().unwrap();
    m.insert("id".into(), json!("v2"));
    let year = m.remove("year").unwrap();
    m.insert("published".into(), year);
    m.insert(
        "edges".into(),
        json!([{"kind": "by", "to": "AU-1"}, {"kind": "about", "to": "R-1@ws"}, {"kind": "supersedes", "to": "BK-1", "note": "under version 2"}]),
    );
    let o = s.import("kb", &s.write("bk2.json", &json!([next])), &["--remint"], &[]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
    assert_eq!(o.json()["id_map"]["v2"], "BK-2", "{}", o.out);
    s
}

/// **A grammar takes its next version, and every record keeps its own.**
/// `check` against the cauldron judges the file as the next version and
/// says what it adds and retires; `add` is the owner's act; `list`, `show`
/// and `show --version` tell the versions apart; each record is read with
/// the version it was written under; a retired field or edge kind is
/// refused to a new write, naming the version and the new name; a record
/// moves to version 2 by being superseded, and the version-1 record is
/// unchanged. Through the service: `soup_get` and `soup_nodes` name each
/// record's version, `soup_status` lists the pool's versions, and
/// `soup_put` refuses a retired name.
// RED: before versions, `grammar add` of `reading-list@2` was refused
// `kind_registered` ("moving to a new version is a later step").
#[test]
fn u7_a_grammar_takes_its_next_version_and_every_record_keeps_its_own() {
    let s = books("u7v");
    let file = s.write("reading-list.v2.grammar.json", &reading_list_v2());
    let f = file.to_str().unwrap();

    // check: alone, then against the cauldron, as the next version.
    let alone = s.run(&["soup", "grammar", "check", f], &[]);
    assert_eq!(alone.rc, 0, "{}{}", alone.out, alone.err);
    let judged = run_k(&s, &["soup", "grammar", "check", f]);
    assert_eq!(judged.rc, 0, "{}{}", judged.out, judged.err);
    let v = judged.json();
    assert_eq!(v["version_of"]["from"], "reading-list@1", "{v}");
    assert_eq!(v["version_of"]["to"], "reading-list@2", "{v}");
    let retired: Vec<String> = v["version_of"]["retired"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    assert_eq!(retired, vec!["edge kind `written_by` (renamed `by`)", "field `book.year` (renamed `book.published`)"], "{v}");
    assert!(v["version_of"]["added"].as_array().unwrap().iter().any(|a| a == "node type `series`"), "{v}");

    // Without a mapping, the same change is refused, naming what it drops.
    let mut bare = reading_list_v2();
    bare.as_object_mut().unwrap().remove("retired");
    bare["format"] = json!("cauldron-grammar/1");
    let o = run_k(&s, &["soup", "grammar", "check", s.write("bare.json", &bare).to_str().unwrap()]);
    assert_eq!(o.rc, 1, "{}{}", o.out, o.err);
    let rules: Vec<String> = o.json()["problems"].as_array().unwrap().iter().map(|p| p["rule"].as_str().unwrap().to_string()).collect();
    assert_eq!(rules, vec!["removed_without_mapping", "removed_without_mapping"], "{}", o.out);

    // add: the owner's act; then the pool is at version 2.
    let o = run_k(&s, &["soup", "grammar", "add", "--yes", f]);
    assert_ne!(o.rc, 0, "without a terminal or the owner's opening, refused: {}{}", o.out, o.err);
    let o = owner(&s, &["soup", "grammar", "add", "--yes", f]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
    assert_eq!(o.json()["outcome"], "version-added", "{}", o.out);
    let again = owner(&s, &["soup", "grammar", "add", "--yes", f]);
    assert_eq!(again.json()["outcome"], "already-added", "{}", again.out);

    let list = run_k(&s, &["soup", "grammar", "list"]).json();
    let pool = list["pools"].as_array().unwrap().iter().find(|p| p["pool"] == "reading-list").unwrap().clone();
    assert_eq!(pool["schema"], "reading-list@2", "{pool}");
    let versions = pool["versions"].as_array().unwrap();
    assert_eq!(versions.iter().map(|v| v["version"].as_u64().unwrap()).collect::<Vec<_>>(), vec![1, 2], "{pool}");
    assert_eq!(versions[0]["records"], 2, "BK-1 and AU-1 were written under version 1: {pool}");
    assert_eq!(versions[1]["records"], 0, "{pool}");
    assert_eq!(versions[1]["retired"].as_array().unwrap().len(), 2, "{pool}");

    let shown = run_k(&s, &["soup", "grammar", "show", "reading-list"]).json();
    assert_eq!(shown["grammar"]["version"], 2, "{shown}");
    assert_eq!(shown["grammar"]["format"], "cauldron-grammar/2", "{shown}");
    assert!(shown["grammar"]["node_types"]["book"]["fields"].get("year").is_none(), "show prints the version's own file: {shown}");
    assert_eq!(shown["grammar"]["retired"]["fields"]["book.year"]["renamed_to"], "book.published", "{shown}");
    let first = run_k(&s, &["soup", "grammar", "show", "reading-list", "--version", "1"]).json();
    assert_eq!(first["grammar"]["version"], 1, "{first}");
    assert!(first["grammar"]["node_types"]["book"]["fields"].get("year").is_some(), "{first}");
    assert_eq!(first["grammar"]["format"], "cauldron-grammar/1", "{first}");

    // Reads: BK-1 is a version-1 record, as stored.
    let bk1 = by_id(&run_k(&s, &["soup", "get", "BK-1"]).json(), "BK-1");
    assert_eq!((bk1["schema_version"].clone(), bk1["year"].clone()), (json!(1), json!(1999)), "{bk1}");

    // A new write may not use a retired name.
    let o = s.import("kb", &s.write("old-field.json", &json!([{"id": "b", "type": "book", "handle": "Old habits", "year": 2001}])), &["--remint"], &[]);
    assert_ne!(o.rc, 0, "{}{}", o.out, o.err);
    assert!(o.err.contains("retired") && o.err.contains("`book.year`") && o.err.contains("renamed `published`") && o.err.contains("reading-list@2"), "{}{}", o.out, o.err);
    let o = s.import("kb", &s.write("au2.json", &json!([{"id": "a", "type": "author", "handle": "B. Writer"}])), &["--remint"], &[]);
    assert_eq!(o.json()["id_map"]["a"], "AU-2", "{}{}", o.out, o.err);
    let o = run_k(&s, &["soup", "link", "BK-1", "written_by", "AU-2"]);
    assert_ne!(o.rc, 0, "{}{}", o.out, o.err);
    assert!(format!("{}{}", o.out, o.err).contains("retired-edge-kind"), "{}{}", o.out, o.err);
    let o = run_k(&s, &["soup", "link", "BK-1", "by", "AU-2"]);
    assert_eq!(o.rc, 0, "the new name links a version-1 record too: {}{}", o.out, o.err);

    // A record moves to version 2 by being superseded; BK-1 is unchanged.
    let before = by_id(&run_k(&s, &["soup", "get", "BK-1"]).json(), "BK-1");
    let mut next = before.clone();
    let m = next.as_object_mut().unwrap();
    m.remove("schema_version");
    m.insert("id".into(), json!("v2"));
    let year = m.remove("year").unwrap();
    m.insert("published".into(), year);
    m.insert("edges".into(), json!([{"kind": "by", "to": "AU-1"}, {"kind": "supersedes", "to": "BK-1", "note": "under version 2"}]));
    let o = s.import("kb", &s.write("bk2.json", &json!([next])), &["--remint"], &[]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
    let got = run_k(&s, &["soup", "get", "BK-1", "BK-2"]).json();
    let (old, new) = (by_id(&got, "BK-1"), by_id(&got, "BK-2"));
    assert_eq!((new["schema_version"].clone(), new["published"].clone()), (json!(2), json!(1999)), "{new}");
    assert_eq!(old["superseded_by"], json!(["BK-2"]), "{old}");
    let mut unchanged = old.clone();
    unchanged.as_object_mut().unwrap().remove("superseded_by");
    assert_eq!(unchanged, before, "the version-1 record is as it was");
    let nodes = run_k(&s, &["soup", "nodes", "--type", "book", "--include-superseded"]).json();
    let mut stamps: Vec<(String, u64)> = nodes["nodes"].as_array().unwrap().iter().map(|n| (n["id"].as_str().unwrap().to_string(), n["schema_version"].as_u64().unwrap())).collect();
    stamps.sort();
    assert_eq!(stamps, vec![("BK-1".to_string(), 1), ("BK-2".to_string(), 2)], "{nodes}");

    // Through the service.
    s.grant("kb");
    let svc = Service::start(&s);
    let r = text(&svc.call(&s, "soup_get", json!({"cauldron": "kb", "ids": ["BK-1", "BK-2"]})));
    assert_eq!((by_id(&r, "BK-1")["schema_version"].clone(), by_id(&r, "BK-2")["schema_version"].clone()), (json!(1), json!(2)), "{r}");
    let st = text(&svc.call(&s, "soup_status", json!({"cauldron": "kb"})));
    let p = st["pools"].as_array().unwrap().iter().find(|p| p["pool"] == "reading-list").unwrap().clone();
    assert_eq!((p["schema"].clone(), p["versions"].as_array().map(Vec::len)), (json!("reading-list@2"), Some(2)), "{p}");
    let refused = svc.call(&s, "soup_put", json!({"cauldron": "kb", "records": [{"id": "b", "type": "book", "handle": "Old habits", "year": 2001}], "remint": true}));
    assert!(refused.to_string().contains("retired-field"), "{refused}");
    let landed = text(&svc.call(&s, "soup_put", json!({"cauldron": "kb", "records": [{"id": "s", "type": "series", "handle": "A trilogy"}], "remint": true})));
    assert_eq!(landed["outcome"], "landed", "{landed}");
    svc.stop();
}

/// **A published release on a soup with two versions reads it truthfully or
/// refuses**, when `CAULDRON_OLD_CLI` names one (0.1.19, 0.1.20). Its reads
/// show each record exactly as this build stores it (it names no version);
/// its writes are refused by the spine fence, by name, with nothing written.
// RED: a soup left at spine schema 1 after a version — the published
// release's import lands a write under rules it cannot see.
#[test]
fn u7_a_published_release_reads_a_two_version_soup_truthfully_or_refuses() {
    let Some(old) = std::env::var_os("CAULDRON_OLD_CLI") else {
        eprintln!("u7-published: CAULDRON_OLD_CLI names no published `cauldron`; skipped");
        return;
    };
    let old = PathBuf::from(old);
    let s = two_versions("u7pub");
    let ours = run_k(&s, &["soup", "get", "BK-1", "BK-2"]).json();
    let soup = s.soup("kb");
    let fingerprint = || -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&soup)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("db"))
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
            .collect();
        out.sort();
        out
    };
    let before = fingerprint();
    for args in [vec!["soup", "get", "BK-1", "BK-2", "--pool", "reading-list"], vec!["soup", "get", "BK-1", "BK-2"], vec!["soup", "nodes", "--pool", "reading-list"]] {
        let o = run_old(&s, &old, &[&args[..], &K[..]].concat());
        // A refusal says why; an answer (0.1.19 answers a user id it does not
        // route `missing`, exiting 1) holds only records as stored.
        let Ok(v) = serde_json::from_str::<Value>(&o.out) else {
            assert!(o.rc != 0 && !o.err.trim().is_empty(), "{args:?}: neither an answer nor a refusal that says why: {}{}", o.out, o.err);
            continue;
        };
        for r in v["records"].as_array().into_iter().flatten() {
            let mut mine = by_id(&ours, r["id"].as_str().unwrap());
            mine.as_object_mut().unwrap().remove("schema_version");
            mine.as_object_mut().unwrap().remove("retired_names");
            let mut theirs = r.clone();
            theirs.as_object_mut().unwrap().remove("pool");
            mine.as_object_mut().unwrap().remove("pool");
            assert_eq!(theirs, mine, "{args:?}: the published release reads the record as stored");
        }
    }
    let o = run_old(&s, &old, &["soup", "import", s.write("t.json", &json!([task("t", "Written by the published release")])).to_str().unwrap(), "--remint", "--env", "dev", "--cauldron", "kb"]);
    assert_ne!(o.rc, 0, "a published release does not write a versioned soup: {}{}", o.out, o.err);
    assert!(o.err.contains("schema") || o.out.contains("schema"), "refused by the fence, by name: {}{}", o.out, o.err);
    assert_eq!(fingerprint(), before, "nothing was written");
    // This build still reads and writes it.
    let o = s.import("kb", &s.write("t2.json", &json!([task("t", "Written by this build")])), &["--remint"], &[]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
}

/// `cauldron` of a published release, run as [`Scratch::run`] runs this
/// build.
fn run_old(s: &Scratch, old: &Path, args: &[&str]) -> Out {
    let model = s.command(&[], &[]);
    let mut c = Command::new(old);
    c.args(args).current_dir(s.0.join("work"));
    for (k, v) in model.get_envs() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    let o = c.stdin(Stdio::null()).output().expect("spawn the published cauldron");
    Out { rc: o.status.code().unwrap_or(-1), out: String::from_utf8_lossy(&o.stdout).into_owned(), err: String::from_utf8_lossy(&o.stderr).into_owned() }
}

/// **A published release's `mcp` service on a soup with two versions**
/// (`CAULDRON_OLD_MCP`). Which answer is right depends on the release, and
/// the test asks it first, reading only: a service whose `soup_get` reports
/// `schema_version` knows grammar versions (0.1.24 and later).
/// - **Before grammar versions** (0.1.19 to 0.1.23): a write through it is
///   refused, and nothing in the soup changes; a read through it answers each
///   record exactly as this build stores it (less the `schema_version` it
///   does not know), or refuses.
/// - **From 0.1.24** (it knows versions): a write is judged by the current
///   version, so a workspace task lands and a book holding the retired
///   `year` is refused `retired-field`; a read answers each record exactly as
///   this build reads it, `schema_version` included.
///
/// In both cases this build then reads and writes everything. (Until 0.1.25
/// the test expected the refusal from every older service, so it went red
/// whenever the previous release was 0.1.24 or later, which behaves
/// correctly.)
// RED: a soup left at spine schema 1 after a version — the older service
// lands the task under rules it cannot see.
#[test]
fn u7_the_real_older_service_on_a_two_version_soup_writes_nothing_and_reads_truthfully() {
    let Some(old) = std::env::var_os("CAULDRON_OLD_MCP") else {
        eprintln!("u7-old-mcp: CAULDRON_OLD_MCP names no binary; skipped");
        return;
    };
    let s = two_versions("u7oldmcp");
    let ours = run_k(&s, &["soup", "get", "BK-1", "BK-2"]).json();
    let soup = s.soup("kb");
    let fingerprint = || -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&soup)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("db"))
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
            .collect();
        out.sort();
        out
    };
    let before = fingerprint();
    s.grant("kb");
    let svc = Service::start_bin(&s, Path::new(&old));
    let g = svc.call(&s, "soup_get", json!({"cauldron": "kb", "ids": ["BK-1", "BK-2"]}));
    let read: Option<Value> = (g["isError"] != json!(true)).then(|| serde_json::from_str(g["content"][0]["text"].as_str().unwrap()).unwrap());
    let knows_versions = read.as_ref().is_some_and(|g| g["records"].as_array().into_iter().flatten().any(|r| r.get("schema_version").is_some()));
    let r = svc.call(&s, "soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("t", "A task through the old door")]}));
    if knows_versions {
        assert_ne!(r["isError"], json!(true), "a service that knows versions judges the write by the current one: {r}");
        let retired = svc.call(&s, "soup_put", json!({"cauldron": "kb", "remint": true, "records": [{"id": "b", "type": "book", "handle": "Old habits", "year": 2001}]}));
        assert!(retired.to_string().contains("retired-field"), "a retired field is refused, naming it: {retired}");
        for r in read.as_ref().unwrap()["records"].as_array().into_iter().flatten() {
            assert_eq!(*r, by_id(&ours, r["id"].as_str().unwrap()), "the service reads the record as this build does");
        }
    } else {
        assert_eq!(r["isError"], json!(true), "an older service, without grammar versions, writes nothing to a versioned soup: {r}");
        for r in read.as_ref().map(|g| g["records"].as_array().cloned().unwrap_or_default()).unwrap_or_default() {
            let mut mine = by_id(&ours, r["id"].as_str().unwrap());
            mine.as_object_mut().unwrap().remove("schema_version");
            mine.as_object_mut().unwrap().remove("retired_names");
            assert_eq!(r, mine, "the older service reads the record as stored");
        }
    }
    svc.stop();
    if !knows_versions {
        assert_eq!(fingerprint(), before, "nothing was written");
    }
    let o = s.import("kb", &s.write("t2.json", &json!([task("t", "Written by this build")])), &["--remint"], &[]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
}

/// **A version added while the `mcp` service holds the soup** is sent to the
/// service and made through its own handle: no grant changes, and the
/// service judges its very next write by the new version (a retired field
/// refused, a new type taken) without a restart.
// RED: a handle that kept the old pin — the service's next `soup_put` of a
// `series` refused as a type it does not know, or its write refused
// `version_mismatch`.
#[test]
fn u7_a_version_added_while_the_service_holds_the_soup_is_made_through_it() {
    let s = books("u7svc");
    s.grant("kb");
    let grants = || std::fs::read(s.mcp_dir().join("grants.json")).unwrap();
    let before = grants();
    let svc = Service::start(&s);
    let pids = [svc.pid()];
    let r = svc.call(&s, "soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("t", "Opens the writer")]}));
    assert_ne!(r["isError"], json!(true), "{r}");
    let v2 = s.write("reading-list.v2.grammar.json", &reading_list_v2());
    let o = s.on_tty(&["soup", "grammar", "add", "--yes", v2.to_str().unwrap(), "--env", "dev", "--cauldron", "kb"], &pids, &[], None);
    assert_eq!(o.rc, 0, "{}", o.out);
    let v = printed(&o);
    assert_eq!((v["outcome"].clone(), v["to"].clone()), (json!("version-added"), json!("reading-list@2")), "{v}");
    assert!(v.get("forwarded_to").is_some(), "{v}");
    let refused = svc.call(&s, "soup_put", json!({"cauldron": "kb", "records": [{"id": "b", "type": "book", "handle": "Old habits", "year": 2001}], "remint": true}));
    assert!(refused.to_string().contains("retired-field"), "{refused}");
    let landed = text(&svc.call(&s, "soup_put", json!({"cauldron": "kb", "records": [{"id": "s", "type": "series", "handle": "A trilogy"}, {"id": "b", "type": "book", "handle": "New", "published": 2024, "edges": [{"kind": "in_series", "to": "s"}]}], "remint": true})));
    assert_eq!(landed["outcome"], "landed", "{landed}");
    let got = text(&svc.call(&s, "soup_get", json!({"cauldron": "kb", "ids": ["BK-1", "BK-2"]})));
    assert_eq!((by_id(&got, "BK-1")["schema_version"].clone(), by_id(&got, "BK-2")["schema_version"].clone()), (json!(1), json!(2)), "{got}");
    svc.stop();
    assert_eq!(grants(), before, "the grants file is byte-identical");
}

/// **re-adding an older version says the pool is at a later one.**
/// On a pool at version 2, `check` and `add` of the version-1 file answer
/// that it is version 1, the pool is at 2, and nothing changes (no version
/// is taken back); `add` exits 1. Re-adding the current version is still
/// `already-added`.
// RED: `add` of v1 answered `already-added`, rc 0, `schema: reading-list@1`,
// and `check` answered `ok: true`.
#[test]
fn u7_re_adding_an_older_version_says_the_pool_is_at_a_later_one() {
    let s = two_versions("u7f4");
    let v1 = s.0.join("reading-list.grammar.json");
    std::fs::write(&v1, READING_LIST).unwrap();
    let c = run_k(&s, &["soup", "grammar", "check", v1.to_str().unwrap()]);
    assert_eq!(c.rc, 1, "{}{}", c.out, c.err);
    let v = c.json();
    assert_eq!(v["problems"][0]["rule"], "older_version", "{v}");
    assert!(v["problems"][0]["detail"].as_str().unwrap().contains("reading-list@2"), "{v}");
    let o = owner(&s, &["soup", "grammar", "add", "--yes", v1.to_str().unwrap()]);
    assert_eq!(o.rc, 1, "{}{}", o.out, o.err);
    assert_eq!(o.json()["outcome"], "refused", "{}", o.out);
    assert!(o.out.contains("older_version"), "{}", o.out);
    let v2 = s.0.join("reading-list.v2.grammar.json");
    let again = owner(&s, &["soup", "grammar", "add", "--yes", v2.to_str().unwrap()]);
    assert_eq!((again.rc, again.json()["outcome"].clone()), (0, json!("already-added")), "{}", again.out);
}

/// Every change a version could make to the example, one at a time: each
/// type, field, state and edge kind removed or renamed without a mapping;
/// each kept field narrowed; each edge kind narrowed; mint rules added; a
/// name the code gives a fixed meaning retired; count cells; a wrong
/// version number; bad `retired` entries. Generated from the file, not
/// from a list of rules.
fn version_mutations() -> Vec<(String, Value)> {
    let base: Value = serde_json::from_str(READING_LIST).unwrap();
    let mut v2 = base.clone();
    v2["version"] = json!(2);
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut add = |name: String, edit: &dyn Fn(&mut Value)| {
        let mut g = v2.clone();
        edit(&mut g);
        out.push((name, g));
    };
    let types: Vec<String> = base["node_types"].as_object().unwrap().keys().cloned().collect();
    let edges: Vec<String> = base["edge_kinds"].as_object().unwrap().keys().cloned().collect();
    for t in &types {
        add(format!("remove type {t}"), &|g| { g["node_types"].as_object_mut().unwrap().remove(t); });
        add(format!("rename type {t}"), &|g| {
            let mut d = g["node_types"][t].clone();
            d["id_prefix"] = json!("ZZ");
            g["node_types"].as_object_mut().unwrap().remove(t);
            g["node_types"][format!("{t}_2")] = d;
        });
        add(format!("change prefix of {t}"), &|g| g["node_types"][t]["id_prefix"] = json!("ZQ"));
        add(format!("all-of mint rule on {t}"), &|g| {
            let k = if t == "book" { "written_by" } else { "supersedes" };
            g["node_types"][t]["required_edges_at_mint"] = json!({k: 1});
        });
        add(format!("one-of mint rule on {t}"), &|g| g["node_types"][t]["required_at_mint_any_of"] = json!([{"fields": ["handle"]}]));
        add(format!("count cells on {t}"), &|g| g["node_types"][t]["count_cells"] = json!({"n": {"edge_kind": "written_by", "direction": "out"}}));
        add(format!("new required field on {t}"), &|g| g["node_types"][t]["fields"]["extra"] = json!({"required": true, "kind": "text"}));
        let fields: Vec<String> = base["node_types"][t]["fields"].as_object().unwrap().keys().cloned().collect();
        for f in &fields {
            add(format!("remove field {t}.{f}"), &|g| { g["node_types"][t]["fields"].as_object_mut().unwrap().remove(f); });
            add(format!("rename field {t}.{f}"), &|g| {
                let mut d = g["node_types"][t]["fields"][f].clone();
                d["required"] = json!(false);
                g["node_types"][t]["fields"].as_object_mut().unwrap().remove(f);
                g["node_types"][t]["fields"][format!("{f}_2")] = d;
            });
            add(format!("require field {t}.{f}"), &|g| g["node_types"][t]["fields"][f]["required"] = json!(true));
            add(format!("narrow kind of {t}.{f}"), &|g| {
                let k = if g["node_types"][t]["fields"][f]["kind"] == "integer" { "text" } else { "integer" };
                g["node_types"][t]["fields"][f]["kind"] = json!(k);
            });
            add(format!("lower cap of {t}.{f}"), &|g| g["node_types"][t]["fields"][f]["max_chars"] = json!(5));
            add(format!("raise floor of {t}.{f}"), &|g| g["node_types"][t]["fields"][f]["min_chars"] = json!(3));
            add(format!("retire field {t}.{f} (mapped)"), &|g| {
                g["format"] = json!("cauldron-grammar/2");
                g["node_types"][t]["fields"].as_object_mut().unwrap().remove(f);
                g["retired"] = json!({"fields": {format!("{t}.{f}"): {}}});
            });
        }
        let states: Vec<String> = base["node_types"][t]["states"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
        for s in &states {
            add(format!("remove state {t}.{s}"), &|g| {
                let left: Vec<Value> = g["node_types"][t]["states"].as_array().unwrap().iter().filter(|x| x.as_str() != Some(s)).cloned().collect();
                g["node_types"][t]["states"] = json!(left);
            });
        }
    }
    for k in &edges {
        add(format!("remove edge {k}"), &|g| { g["edge_kinds"].as_object_mut().unwrap().remove(k); });
        add(format!("retire edge {k} (mapped, renamed)"), &|g| {
            g["format"] = json!("cauldron-grammar/2");
            let e = g["edge_kinds"][k].clone();
            g["edge_kinds"].as_object_mut().unwrap().remove(k);
            g["edge_kinds"][format!("{k}_2")] = e;
            g["retired"] = json!({"edge_kinds": {k: {"renamed_to": format!("{k}_2")}}});
        });
        add(format!("at most one on {k}"), &|g| { g["edge_kinds"][k]["at_most_one_per_from"] = json!(true); g["edge_kinds"][k]["at_most_one_per_to"] = json!(true); });
        add(format!("drop an endpoint of {k}"), &|g| {
            let to = g["edge_kinds"][k]["to"].as_array().unwrap().clone();
            if to.len() > 1 {
                g["edge_kinds"][k]["to"] = json!(to[..1]);
            } else {
                g["edge_kinds"][k]["from"] = json!([{"at": "local", "node_type": "author"}]);
            }
        });
        add(format!("required edge field on {k}"), &|g| g["edge_kinds"][k]["fields"]["extra"] = json!({"required": true, "kind": "text"}));
    }
    add("two supersedes needed with at most one".into(), &|g| g["node_types"]["book"]["required_edges_at_mint"] = json!({"supersedes": 2}));
    add("version 3".into(), &|g| g["version"] = json!(3));
    add("retire a name v1 never had".into(), &|g| { g["format"] = json!("cauldron-grammar/2"); g["retired"] = json!({"fields": {"book.nothing": {}}}); });
    add("retire a name still declared".into(), &|g| { g["format"] = json!("cauldron-grammar/2"); g["retired"] = json!({"fields": {"book.year": {}}}); });
    add("rename onto a name that is not new".into(), &|g| {
        g["format"] = json!("cauldron-grammar/2");
        g["node_types"]["book"]["fields"].as_object_mut().unwrap().remove("year");
        g["retired"] = json!({"fields": {"book.year": {"renamed_to": "book.body"}}});
    });
    out
}

/// **Every remedy the tool prints is followed as the tool prints it.** For
/// each generated change, `grammar check` is run against a cauldron at
/// version 1; while it refuses, every problem it prints must carry its
/// remedy as an edit (`fix`), which is applied exactly, and the check run
/// again. The file must end taken. The remedies are discovered by running
/// the tool, not listed here.
// RED (before `fix` existed): no problem carried one.
#[test]
fn u7_every_remedy_the_tool_prints_is_followed_as_printed_until_the_version_is_taken() {
    let s = books("u7fix");
    let mut rules_seen: std::collections::BTreeMap<String, usize> = Default::default();
    let mut failures = Vec::new();
    for (i, (name, start)) in version_mutations().into_iter().enumerate() {
        let mut g = start;
        let mut ok = false;
        for round in 0..8 {
            let f = s.write(&format!("mut-{i}-{round}.json"), &g);
            let o = run_k(&s, &["soup", "grammar", "check", f.to_str().unwrap()]);
            let v: Value = serde_json::from_str(&o.out).unwrap_or_else(|e| panic!("{name}: {e}: {}{}", o.out, o.err));
            if v["ok"] == json!(true) {
                ok = true;
                break;
            }
            let problems = v["problems"].as_array().cloned().unwrap_or_default();
            let mut no_fix = Vec::new();
            for p in &problems {
                *rules_seen.entry(p["rule"].as_str().unwrap_or("").to_string()).or_default() += 1;
                match p["fix"].as_array() {
                    Some(ops) => spine::user_grammar::apply_fix(&mut g, ops),
                    None => no_fix.push(format!("{} at {}: {}", p["rule"], p["at"], p["detail"])),
                }
            }
            if !no_fix.is_empty() {
                failures.push(format!("{name}: a problem printed without its remedy as an edit: {}", no_fix.join(" | ")));
                break;
            }
        }
        if !ok && !failures.iter().any(|f| f.starts_with(&format!("{name}:"))) {
            failures.push(format!("{name}: still refused after following every printed remedy: {g}"));
        }
    }
    // Stage 2: changes a third version could make after version 2 retired
    // `year` and `written_by` (a retired name declared again, a rule naming
    // one, an edge field removed), judged against a cauldron at version 2.
    let v2 = s.write("stage2-v2.json", &reading_list_v2());
    let o = s.run_with(&["soup", "grammar", "add", "--yes", v2.to_str().unwrap(), "--env", "dev", "--cauldron", "kb"], &[], &[("CAULDRON_OWNER_ACTS", "grammar")]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
    let mut v3 = reading_list_v2();
    v3["version"] = json!(3);
    v3.as_object_mut().unwrap().remove("retired");
    let stage2: Vec<(String, Value)> = vec![
        ("v3 declares retired year again".into(), { let mut g = v3.clone(); g["node_types"]["book"]["fields"]["year"] = json!({"required": false, "kind": "integer"}); g }),
        ("v3 declares retired written_by again".into(), { let mut g = v3.clone(); g["edge_kinds"]["written_by"] = g["edge_kinds"]["by"].clone(); g }),
        ("v3 removes edge field about.why".into(), { let mut g = v3.clone(); g["edge_kinds"]["about"].as_object_mut().unwrap().remove("fields"); g }),
        ("v3 one-of rule naming retired year".into(), { let mut g = v3.clone(); g["node_types"]["book"]["required_at_mint_any_of"] = json!([{"fields": ["year"]}]); g }),
    ];
    for (name, start) in stage2 {
        let mut g = start;
        let mut ok = false;
        for round in 0..8 {
            let f = s.write(&format!("mut2-{round}.json"), &g);
            let o = run_k(&s, &["soup", "grammar", "check", f.to_str().unwrap()]);
            let v: Value = serde_json::from_str(&o.out).unwrap_or_else(|e| panic!("{name}: {e}: {}{}", o.out, o.err));
            if v["ok"] == json!(true) {
                ok = true;
                break;
            }
            let mut no_fix = Vec::new();
            for p in v["problems"].as_array().cloned().unwrap_or_default() {
                *rules_seen.entry(p["rule"].as_str().unwrap_or("").to_string()).or_default() += 1;
                match p["fix"].as_array() {
                    Some(ops) => spine::user_grammar::apply_fix(&mut g, ops),
                    None => no_fix.push(format!("{} at {}: {}", p["rule"], p["at"], p["detail"])),
                }
            }
            if !no_fix.is_empty() {
                failures.push(format!("{name}: a problem printed without its remedy as an edit: {}", no_fix.join(" | ")));
                break;
            }
        }
        if !ok && !failures.iter().any(|f| f.starts_with(&format!("{name}:"))) {
            failures.push(format!("{name}: still refused after following every printed remedy: {g}"));
        }
    }
    eprintln!("remedies followed, by rule: {rules_seen:?}");
    assert!(failures.is_empty(), "{} of the generated changes:\n{}", failures.len(), failures.join("\n"));
    assert!(rules_seen.len() >= 12, "the corpus reaches many rules: {rules_seen:?}");
}

/// **A first grammar with a `retired` block is refused, not dropped.** The
/// block maps names of the version before; a cauldron that never held the
/// grammar has none, so the mapping would be lost and the pin would differ
/// from the same version reached from 1. Refused `retired_on_first_version`,
/// saying to add the versions from 1.
// RED: `check` and `add` of the published v2 example into a cauldron with
// no reading-list answered ok / added, and the block was gone.
#[test]
fn u7_a_first_grammar_with_a_retired_block_is_refused_not_dropped() {
    let s = Scratch::new("u7first2", &["kb"]);
    let f = s.write("v2.json", &reading_list_v2());
    let o = run_k(&s, &["soup", "grammar", "check", f.to_str().unwrap()]);
    assert_eq!(o.rc, 1, "{}{}", o.out, o.err);
    assert!(o.out.contains("retired_on_first_version"), "{}", o.out);
    let o = owner(&s, &["soup", "grammar", "add", "--yes", f.to_str().unwrap()]);
    assert_ne!(o.rc, 0, "{}{}", o.out, o.err);
    assert!(run_k(&s, &["soup", "grammar", "list"]).json()["pools"].as_array().unwrap().iter().all(|p| p["pool"] != "reading-list"));
}

/// **A citation is written only onto a record whose own version declares
/// `meta`.** v1's `author` has no `meta`; v2 adds it. `soup cite` of an
/// author written under v1 is refused, naming the version it was written
/// under and the way (supersede it under v2, then cite the new record); an
/// author written under v2 is cited.
// RED: the v1 author was `cited`, and then read as `schema_version: 1`
// holding `meta.cites`, which version 1's `author` does not declare.
#[test]
fn u7_a_citation_is_written_only_onto_a_record_whose_version_declares_meta() {
    let s = Scratch::new("u7cite", &["kb"]);
    let mut v1: Value = serde_json::from_str(READING_LIST).unwrap();
    v1["node_types"]["author"]["fields"].as_object_mut().unwrap().remove("meta");
    let mut v2 = v1.clone();
    v2["version"] = json!(2);
    v2["node_types"]["author"]["fields"]["meta"] = json!({"required": false, "kind": "object"});
    let f1 = s.write("c-v1.json", &v1);
    assert_eq!(owner(&s, &["soup", "grammar", "add", "--yes", f1.to_str().unwrap()]).rc, 0);
    assert_eq!(s.import("kb", &s.write("a1.json", &json!([{"id": "a", "type": "author", "handle": "Old"}])), &["--remint"], &[]).rc, 0);
    let f2 = s.write("c-v2.json", &v2);
    assert_eq!(owner(&s, &["soup", "grammar", "add", "--yes", f2.to_str().unwrap()]).rc, 0);
    let cite = r#"{"kind": "url", "url": "https://example.com/a"}"#;
    let o = run_k(&s, &["soup", "cite", "AU-1", "--add", cite]);
    assert_ne!(o.rc, 0, "{}{}", o.out, o.err);
    let text = format!("{}{}", o.out, o.err);
    assert!(text.contains("reading-list@1") && text.contains("supersede"), "{text}");
    assert!(by_id(&run_k(&s, &["soup", "get", "AU-1"]).json(), "AU-1").get("meta").is_none(), "nothing was written");
    assert_eq!(s.import("kb", &s.write("a2.json", &json!([{"id": "a", "type": "author", "handle": "New"}])), &["--remint"], &[]).rc, 0);
    let o = run_k(&s, &["soup", "cite", "AU-2", "--add", cite]);
    assert_eq!(o.rc, 0, "{}{}", o.out, o.err);
}
