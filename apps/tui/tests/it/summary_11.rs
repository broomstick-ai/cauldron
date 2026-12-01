//! Issue #11: the Summary tab. *"a recap page in the TUI that gives an
//! executive summary ... brief, high level, readable without opening other
//! views"*. Each test builds a REAL soup in a scratch environment (a
//! cauldron as `cauldron create` makes one, records landed through the soup's
//! own import) and reads the tab as it is drawn.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use env::paths::Source;
use env::Environment;
use serde_json::{json, Value};
use tui::cauldron::app::{App, CTab};
use tui::cauldron::render_to_text;
use tui::cauldron::store::seed_dir;

fn scratch_root(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "summary-11-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn env_in(root: &Path) -> Environment {
    Environment { root: root.to_path_buf(), root_source: Source::CauldronHome, name: "prod".into(), name_source: Source::Default, data_root: root.join("data").join("prod") }
}

/// A cauldron as `cauldron create` makes one: its `cauldron.toml` and a soup
/// with one `ws` pool on grammar v6.
fn create(e: &Environment, name: &str) {
    let dir = e.data_root.join("cauldrons").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cauldron.toml"), format!("name = \"{name}\"\ncreated_at = \"{}\"\nenabled = true\n", chrono::Utc::now().to_rfc3339())).unwrap();
    drop(spine::Cauldron::create(&dir.join("soup"), &[spine::grammar_v6::workspace_v6("ws")], spine::config::SpineConfig::default()).unwrap());
}

fn import(e: &Environment, name: &str, records: Value) {
    let cauldron = e.find_cauldron(name).unwrap().unwrap();
    let t = soup_door::Target { env: e.clone(), cauldron, resolved_from: None };
    let o = soup_door::import::ImportOptions { remint: true, agent: "fixture".into(), dispatch: "fixture".into(), ..Default::default() };
    match soup_door::import::import(&t, records.as_array().unwrap(), &o).unwrap() {
        soup_door::import::ImportOutcome::Judged { doc, ok } => assert!(ok, "fixture refused: {doc}"),
        other => panic!("{other:?}"),
    }
}

fn records() -> Value {
    json!([
        {"id": "r1", "type": "region", "handle": "The build", "boundary": "Inside: how the build runs. Outside: everything else."},
        {"id": "q1", "type": "question", "state": "open", "handle": "should we pin the cache?\u{1b}[2J", "edges": [{"kind": "in_region", "to": "r1"}]},
        {"id": "q2", "type": "question", "state": "closed", "handle": "is the cache shared?", "edges": [{"kind": "in_region", "to": "r1"}]},
        {"id": "i1", "type": "issue", "state": "open", "handle": "the build cache is flaky", "edges": [{"kind": "in_region", "to": "r1"}]},
    ])
}

/// Drain the tab's reads (as the face's tick does) until `done`, at most 15 s.
fn until(a: &mut App, done: impl Fn(&App) -> bool) {
    let t0 = Instant::now();
    while !done(a) {
        assert!(t0.elapsed() < Duration::from_secs(15), "the Summary tab's reads never answered");
        a.summary.drain();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open(root: &Path) -> App {
    std::env::set_var("CAULDRON_TYPE_ONE", "off");
    App::open(env_in(root), seed_dir(), false).expect("opens")
}

fn spine_counter(e: &Environment, name: &str) -> u64 {
    soup_door::cursor::counter_offline(&e.find_cauldron(name).unwrap().unwrap().soup()).unwrap()
}

/// S1: the tab draws where the cauldron stands, from its real soup: what
/// waits on him (the open question, named), the soup by type and state, and
/// the recent changes. The frame holds no control character (the handle's
/// escape is drawn escaped). Opposition: the closed question is counted, not
/// named among what waits.
#[test]
fn s1_the_summary_draws_the_soup_as_it_stands() {
    let root = scratch_root("s1");
    let e = env_in(&root);
    create(&e, "kb");
    import(&e, "kb", records());
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    // Before the worker answers, the tab draws at once (the reads are not on
    // the render thread) and says it is reading.
    let first = render_to_text(&mut a, 120, 40).unwrap().join("\n");
    assert!(first.contains("reading the soups") || a.summary.shown.is_some(), "{first}");
    until(&mut a, |a| a.summary.shown.is_some());
    let s = render_to_text(&mut a, 120, 40).unwrap().join("\n");
    assert!(!s.chars().any(|c| c.is_control() && c != '\n'), "a control character reached the frame:\n{s}");
    assert!(s.contains("kb") && s.contains("4 records") && s.contains("1 region"), "{s}");
    assert!(s.contains("Waiting on you") && s.contains("0 to review") && s.contains("1 open question"), "{s}");
    assert!(s.contains("Q-1") && s.contains("should we pin the cache?\\u{1B}[2J"), "the open question, scrubbed:\n{s}");
    assert!(!s.contains("is the cache shared?"), "a closed question is not named among what waits:\n{s}");
    assert!(s.contains("In the soup"), "{s}");
    let qrow = s.lines().find(|l| l.trim_start_matches(['│', ' ']).starts_with("question ")).unwrap_or_else(|| panic!("a question row:\n{s}"));
    assert!(qrow.contains("1 open") && qrow.contains("1 closed"), "{qrow}");
    assert!(s.contains("Recent changes") && s.contains("create"), "{s}");
    assert!(s.contains("by fixture"), "the write's writer, from the change feed's detail:\n{s}");
}

/// S2: read-only and on the change feed: drawing the tab writes nothing to
/// the soup (its counter does not move), and a write that lands afterwards
/// is shown without a key (the worker reads the cursor every 2 s).
#[test]
fn s2_it_writes_nothing_and_follows_the_change_feed() {
    let root = scratch_root("s2");
    let e = env_in(&root);
    create(&e, "kb");
    import(&e, "kb", records());
    let before = spine_counter(&e, "kb");
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    until(&mut a, |a| a.summary.shown.is_some());
    render_to_text(&mut a, 120, 40).unwrap();
    assert_eq!(spine_counter(&e, "kb"), before, "the tab wrote to the soup");
    import(&e, "kb", json!([
        {"id": "q3", "type": "question", "state": "open", "handle": "who owns the cache?", "edges": [{"kind": "in_region", "to": "R-1"}]},
    ]));
    until(&mut a, |a| a.summary.shown.as_ref().is_some_and(|s| s.cauldrons.first().is_some_and(|c| c.open_questions == 2)));
    let s = render_to_text(&mut a, 120, 40).unwrap().join("\n");
    assert!(s.contains("2 open questions") && s.contains("who owns the cache?"), "{s}");
}

/// S3: a cauldron with no soup yet says so on its band and nothing else; an
/// environment with none draws one muted line.
#[test]
fn s3_no_soup_and_no_cauldron() {
    let root = scratch_root("s3");
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    until(&mut a, |a| a.summary.shown.is_some());
    let s = render_to_text(&mut a, 120, 30).unwrap().join("\n");
    assert!(s.contains("has no cauldron"), "{s}");
    let root = scratch_root("s3b");
    let e = env_in(&root);
    std::fs::create_dir_all(e.data_root.join("cauldrons").join("empty")).unwrap();
    std::fs::write(e.data_root.join("cauldrons/empty/cauldron.toml"), "name = \"empty\"\ncreated_at = \"2026-11-24T00:00:00Z\"\nenabled = true\n").unwrap();
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    until(&mut a, |a| a.summary.shown.is_some());
    let s = render_to_text(&mut a, 120, 30).unwrap().join("\n");
    assert!(s.contains("empty") && s.contains("no soup yet") && !s.contains("Waiting on you"), "{s}");
}

/// Take a write lock on `region` for `run`, for `ttl_ms`, as the `mcp`
/// service's ripple seam does (no soup write).
fn lock(e: &Environment, name: &str, region: &str, run: &str, ttl_ms: i64) {
    let c = e.find_cauldron(name).unwrap().unwrap();
    let mut t = env::region_locks::load(&c).unwrap();
    let h = env::region_locks::Holder { kind: "ripple".into(), run: run.into(), dump: Some("DM-9".into()) };
    t.acquire(&h, "a test ripple", "ws", &[region.to_string()], &[], env::region_locks::now_ms(), ttl_ms).unwrap();
    env::region_locks::save(&c, &t).unwrap();
}

/// A ripples-journal line for `run`, as the ripples service writes one when
/// a run starts, with this test's own (running) pid.
fn journal(e: &Environment, name: &str, run: &str) {
    use std::io::Write;
    let c = e.find_cauldron(name).unwrap().unwrap();
    let p = c.data_root.join("ripples").join("runs.jsonl");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let line = json!({"at": chrono::Utc::now().to_rfc3339(), "cauldron": name, "run": run, "dump": "DM-9", "event": "model", "attempt": 1, "pid": std::process::id()});
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
    writeln!(f, "{line}").unwrap();
}

fn first(a: &App) -> Option<&tui::cauldron::summary::Recap> {
    a.summary.shown.as_ref().and_then(|s| s.cauldrons.first())
}

/// S4: a region lock
/// or a ripple run that starts while none is shown is drawn with no key
/// press, and a lock that runs out goes the same way. Until a soup shape
/// exists the page reads every 2 s; that read covers everything it shows.
#[test]
fn s4_a_new_lock_or_run_is_drawn_without_a_key() {
    let root = scratch_root("s4");
    let e = env_in(&root);
    create(&e, "kb");
    import(&e, "kb", records());
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    until(&mut a, |a| first(a).is_some());
    assert!(first(&a).unwrap().locks.is_empty() && first(&a).unwrap().runs.is_empty());
    lock(&e, "kb", "R-1", "run-x", 6_000);
    until(&mut a, |a| first(a).is_some_and(|r| r.locks.len() == 1));
    let s = render_to_text(&mut a, 120, 40).unwrap().join("\n");
    assert!(s.contains("1 region lock") && s.contains("run run-x"), "{s}");
    journal(&e, "kb", "run-y");
    until(&mut a, |a| first(a).is_some_and(|r| r.runs.len() == 1));
    // The lock runs out with no write and no key: it goes.
    until(&mut a, |a| first(a).is_some_and(|r| r.locks.is_empty()));
}

/// S5: while a run or lock is shown and nothing changes,
/// the page does not read the soup again: only the lock table and the
/// ripples journal are looked at. A soup write is still read at once.
#[test]
fn s5_a_shown_lock_does_not_make_the_page_reread_the_soup() {
    let root = scratch_root("s5");
    let e = env_in(&root);
    create(&e, "kb");
    import(&e, "kb", records());
    let mut a = open(&root);
    a.set_ctab(CTab::Summary);
    // A second region, for the lock: the write below goes to the first.
    import(&e, "kb", json!([{"id": "r2", "type": "region", "handle": "The cache", "boundary": "Inside: the build cache. Outside: everything else."}]));
    until(&mut a, |a| first(a).is_some_and(|r| r.regions == 2));
    lock(&e, "kb", "R-2", "run-x", 60_000);
    until(&mut a, |a| first(a).is_some_and(|r| r.locks.len() == 1));
    let reads = first(&a).unwrap().soup_reads;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(7) {
        a.summary.drain();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(first(&a).unwrap().soup_reads, reads, "the soup was read again with nothing changed");
    import(&e, "kb", json!([{"id": "q9", "type": "question", "state": "open", "handle": "a later question", "edges": [{"kind": "in_region", "to": "R-1"}]}]));
    until(&mut a, |a| first(a).is_some_and(|r| r.open_questions == 2));
    assert_eq!(first(&a).unwrap().soup_reads, reads + 1, "one write, one read");
}
