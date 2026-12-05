//! **The Cauldron tab reads the environment's real soups, read-only.**
//!
//! Every test makes real soups in a scratch cauldron root (never
//! `~/.cauldron`): cauldrons as `cauldron create` makes them, records landed
//! through `soup_door::import` (what `cauldron soup import` runs), records a
//! RIPPLE wrote (ripple provenance, straight through the spine, as the `mcp`
//! door's ripple seam writes them) and the owner's decisions on them. Then
//! the face is opened on that root and what it draws is asserted.
//!
//! - R1 the soups section lists each cauldron and its soup's clusters; a
//!   cauldron's page lists its records, a cluster's page the records of the
//!   regions it claims (`--keys` driver and in-process).
//! - R2 nothing runs on the render thread: with a 50,000-record soup every
//!   frame drawn while a read is in flight is drawn at once (frame times
//!   printed), and the read itself is far slower than a frame.
//! - R3 ids are the soup's own and do not shift when a cauldron is added or
//!   removed.
//! - R4 read-only: `+`, `i` and the other writes are refused on soup rows,
//!   and nothing is written to the face's surface or to the soup.
//! - R5 a soup the environment's writer holds is read; a write that lands is
//!   picked up from the change feed with no key pressed; `r` reads again.
//! - R6 unreviewed, approved and rejected records are shown as what they
//!   are, and a dump is not listed as a record.
//! - R7 the reads are a window: the face never holds more rows than it draws
//!   (and a few either side).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use env::paths::Source;
use env::Environment;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{json, Value};
use spine::envelope::{Envelope, Initiator, Instrument, Mode, Provenance, RippleKind, ENVELOPE_FORMAT_VERSION};
use tui::cauldron::app::{App, Focus};
use tui::cauldron::render_to_text;
use tui::cauldron::soups::{self, Sel};

use crate::face::Face;

const W: u16 = 110;
const H: u16 = 40;

// ── the fixture ─────────────────────────────────────────────────────────────

/// A scratch directory holding a cauldron root (`<dir>/cauldron`, which is
/// what [`Face::new`] points `CAULDRON_HOME` at) with environment `dev`.
struct Fx(PathBuf);

impl Drop for Fx {
    fn drop(&mut self) {
        if std::env::var_os("KEEP_SCRATCH").is_none() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

impl Fx {
    fn new(tag: &str) -> Fx {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "tui-soups-{tag}-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(p.join("cauldron/data/dev")).unwrap();
        let fx = Fx(p.canonicalize().unwrap());
        if let Some(h) = std::env::var_os("HOME") {
            assert!(!fx.0.starts_with(Path::new(&h).join(".cauldron")), "scratch under the real root");
        }
        fx
    }

    fn root(&self) -> PathBuf {
        self.0.join("cauldron")
    }

    fn env(&self) -> Environment {
        Environment {
            root: self.root(),
            root_source: Source::CauldronHome,
            name: "dev".into(),
            name_source: Source::CauldronEnv,
            data_root: self.root().join("data/dev"),
        }
    }

    fn soup(&self, c: &str) -> PathBuf {
        self.root().join("data/dev/cauldrons").join(c).join("soup")
    }

    /// A cauldron as `cauldron create` makes one: its `cauldron.toml` and a
    /// soup with one `ws` pool on grammar v6.
    fn create(&self, name: &str) {
        let dir = self.root().join("data/dev/cauldrons").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cauldron.toml"), format!("name = \"{name}\"\ncreated_at = \"{}\"\nenabled = true\n", chrono::Utc::now().to_rfc3339())).unwrap();
        drop(spine::Cauldron::create(&dir.join("soup"), &[spine::grammar_v6::workspace_v6("ws")], spine::config::SpineConfig::default()).unwrap());
    }

    fn target(&self, c: &str) -> soup_door::Target {
        let e = self.env();
        let cauldron = e.find_cauldron(c).unwrap().expect("the cauldron exists");
        soup_door::Target { env: e, cauldron, resolved_from: None }
    }

    /// Land `records` as `cauldron soup import --remint` does.
    fn import(&self, c: &str, records: &[Value]) {
        let o = soup_door::import::ImportOptions { remint: true, agent: "fixture".into(), dispatch: "fixture".into(), ..Default::default() };
        match soup_door::import::import(&self.target(c), records, &o).unwrap() {
            soup_door::import::ImportOutcome::Judged { doc, ok } => assert!(ok, "fixture refused: {doc}"),
            soup_door::import::ImportOutcome::AlreadyLanded { why, .. } => panic!("{why}"),
        }
    }

    fn submit(&self, c: &str, statement: String, bindings: Vec<(&str, Value)>, initiator: Initiator, nonce: String) -> Value {
        let h = spine::Cauldron::open(&self.soup(c), spine::config::SpineConfig::default()).unwrap();
        let env = Envelope {
            statement,
            bindings: bindings.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            format_version: ENVELOPE_FORMAT_VERSION,
            provenance: Provenance { initiator, instrument: Instrument { name: "test".into(), version: "0".into() } },
            mode: Mode::Commit,
            idempotency_nonce: Some(nonce),
        };
        match h.submit(env).unwrap() {
            spine::Outcome::Committed { returned, .. } => serde_json::to_value(&returned.0).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// An idea in region `r` that a RIPPLE wrote: unreviewed until decided.
    fn ripple_idea(&self, c: &str, r: &str, handle: &str) -> String {
        let st = "MATCH (r: ws/region { id: $r }) CREATE (i: ws/idea { state: \"idea\", handle: $h, meta: $m }) CREATE (i) -[in_region]-> (r) RETURN i.id";
        let m = json!({"cites": [{"kind": "dump", "id": "DM-1"}]});
        let init = Initiator::Ripple { kind: RippleKind::TypeTwo, run_id: format!("run-{handle}"), step_id: "put".into(), scope: vec![] };
        let got = self.submit(c, st.into(), vec![("r", json!(r)), ("h", json!(handle)), ("m", m)], init, format!("ripple-{handle}"));
        got[0]["i.id"].as_str().unwrap().to_string()
    }

    /// The owner's decision on `id` (`approved` or `rejected`), as the `mcp`
    /// service's `DECIDE` writes it.
    fn decide(&self, c: &str, id: &str, flag: &str) {
        let st = format!("MATCH (n: ws/idea {{ id: $id }})\nEXPECT COUNT(n) = 1\nSET n.meta.{flag} = $v");
        let v = json!({"at": "2026-11-23T00:00:00Z", "by": "tty", "reason": "a duplicate"});
        let init = Initiator::Agent { thread: "owner".into(), dispatch: format!("cauldron ripples {flag}") };
        self.submit(c, st, vec![("id", json!(id)), ("v", v)], init, format!("decide-{id}-{flag}"));
    }

    /// A text dump in the cauldron's dumps store, as `cauldron soup dump`
    /// keeps one. Its id.
    fn dump(&self, c: &str, text: &str) -> String {
        use std::io::Write;
        let t = self.target(c);
        let store = soup_door::dumps::Store::open(&t.cauldron, "test").unwrap();
        let mut w = store.blob(soup_door::dumps::Kind::Text).unwrap();
        w.write_all(text.as_bytes()).unwrap();
        let by = soup_door::dumps::By { thread: "test".into(), dispatch: "test".into(), instrument: "test".into(), version: "0".into() };
        let make = |blob: &soup_door::dumps::Blob| {
            Ok(soup_door::dumps::NewDump {
                env: "dev".into(),
                content: soup_door::dumps::Content::Text { text: text.to_string(), from: None },
                blob: blob.clone(),
                title: Some("planning".into()),
                cite: None,
                refs: vec![],
                client: "test".into(),
                session: None,
            })
        };
        let (_, landed) = store.commit(w, || Ok(()), make, &by, |e| e).unwrap();
        landed.id
    }

    /// `n` tasks in region `R-1`, written in chunks straight through the
    /// spine (an import judges every record and is far slower; this is only
    /// a fixture of size).
    fn bulk(&self, c: &str, n: usize) {
        let h = spine::Cauldron::open(&self.soup(c), spine::config::SpineConfig::default()).unwrap();
        let mut done = 0;
        while done < n {
            let m = 500.min(n - done);
            let mut st = vec!["MATCH (r: ws/region { id: $r })".to_string()];
            let mut b = std::collections::BTreeMap::new();
            b.insert("r".to_string(), json!("R-1"));
            for i in 0..m {
                st.push(format!("CREATE (n{i}: ws/task {{ state: \"ready\", handle: $h{i} }})"));
                st.push(format!("CREATE (n{i}) -[in_region]-> (r)"));
                b.insert(format!("h{i}"), json!(format!("Synthetic task {}", done + i + 1)));
            }
            let env = Envelope {
                statement: st.join("\n"),
                bindings: b,
                format_version: ENVELOPE_FORMAT_VERSION,
                provenance: Provenance { initiator: Initiator::Agent { thread: "fixture".into(), dispatch: "bulk".into() }, instrument: Instrument { name: "test".into(), version: "0".into() } },
                mode: Mode::Commit,
                idempotency_nonce: Some(format!("bulk-{done}")),
            };
            assert!(matches!(h.submit(env).unwrap(), spine::Outcome::Committed { .. }));
            done += m;
        }
    }

    /// `n` more tasks in region `R-1` (a write the change feed sees).
    fn bulk_more(&self, c: &str, n: usize) {
        let h = spine::Cauldron::open(&self.soup(c), spine::config::SpineConfig::default()).unwrap();
        for i in 0..n {
            let st = "MATCH (r: ws/region { id: $r }) CREATE (t: ws/task { state: \"ready\", handle: $h }) CREATE (t) -[in_region]-> (r)";
            let env = Envelope {
                statement: st.into(),
                bindings: [("r".to_string(), json!("R-1")), ("h".to_string(), json!(format!("One more task {i}")))].into_iter().collect(),
                format_version: ENVELOPE_FORMAT_VERSION,
                provenance: Provenance { initiator: Initiator::Agent { thread: "fixture".into(), dispatch: "more".into() }, instrument: Instrument { name: "test".into(), version: "0".into() } },
                mode: Mode::Commit,
                idempotency_nonce: Some(format!("more-{i}-{}", std::process::id())),
            };
            assert!(matches!(h.submit(env).unwrap(), spine::Outcome::Committed { .. }));
        }
    }

    /// The face on this root, as `cauldron` opens it (nothing
    /// persisted).
    fn app(&self) -> App {
        std::env::set_var("CAULDRON_TYPE_ONE", "off");
        let env = self.env();
        let seeds = tui::cauldron::store::no_seeds(&env);
        App::open(env, seeds, false).expect("the face opens")
    }
}

/// Two regions, `n` tasks across them, and a cluster claiming the second.
fn batch(tag: &str, n: usize) -> Vec<Value> {
    let mut v = vec![
        json!({"id": "r1", "type": "region", "handle": format!("{tag} first region"), "boundary": "Inside: the first half of the fixture's tasks. Outside: the second half."}),
        json!({"id": "r2", "type": "region", "handle": format!("{tag} second region"), "boundary": "Inside: the second half of the fixture's tasks. Outside: the first half."}),
    ];
    v.extend((1..=n).map(|i| {
        let r = if i % 2 == 0 { "r2" } else { "r1" };
        json!({"id": format!("t{i}"), "type": "task", "state": "ready", "handle": format!("{tag} task {i}"), "edges": [{"kind": "in_region", "to": r}]})
    }));
    v.push(json!({"id": "cl", "type": "cluster", "handle": format!("{tag} cluster"), "boundary": "Inside: the work of the second region. Outside: the first region's work.", "edges": [{"kind": "claims", "to": "r2"}]}));
    v
}

fn key(c: KeyCode) -> Event {
    Event::Key(KeyEvent::new(c, KeyModifiers::NONE))
}

fn ch(c: char) -> Event {
    key(KeyCode::Char(c))
}

fn settle(a: &mut App) {
    soups::settle(a, W, H, Duration::from_secs(60));
}

fn frame(a: &mut App) -> String {
    render_to_text(a, W, H).unwrap().join("\n")
}

/// Wait (ticking the face as its loop does) until `done`, at most `most`.
fn until(a: &mut App, most: Duration, done: impl Fn(&mut App) -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < most {
        let _ = render_to_text(a, W, H);
        tui::cauldron::threads::tick(a);
        if done(a) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// The face with a soup row selected.
fn on(a: &mut App, sel: Sel) {
    if let Sel::Cluster(c, _) = &sel {
        if !a.soups.expanded.contains(c) {
            a.soups.toggle(c);
        }
        settle(a);
    }
    a.select_soup(sel);
    settle(a);
}

// ── R1 ──────────────────────────────────────────────────────────────────────

/// R1, in process: the section, a cauldron's page, a cluster's page.
#[test]
fn r1_the_tab_lists_each_cauldron_its_clusters_and_their_records() {
    let fx = Fx::new("r1");
    fx.create("kb");
    fx.create("notes");
    fx.import("kb", &batch("kb", 12));
    fx.import("notes", &batch("notes", 4));
    let mut a = fx.app();
    settle(&mut a);
    let f = frame(&mut a);
    assert!(f.contains("Soups, read-only"), "{f}");
    assert!(f.contains("▸ kb") && f.contains("▸ notes"), "{f}");
    // The surface's own clusters are still there, above, as before.
    assert!(f.contains("Clusters") && f.contains("· dev"), "{f}");

    on(&mut a, Sel::Cauldron("kb".into()));
    let f = frame(&mut a);
    assert!(f.contains(" soup ╮") && f.contains("kb  read-only"), "the box says what it shows: {f}");
    // 12 tasks and 2 regions.
    assert!(f.contains("14 records"), "{f}");
    assert!(f.contains("kb task 12") && f.contains("T-12"), "{f}");
    assert!(!f.contains("Questions 0"), "a soup's page has no cluster tabs: {f}");

    let cl = a.soups.clusters.get("kb").and_then(|r| r.as_ref().ok()).map(|l| l[0].id.clone());
    assert!(cl.is_none(), "a cauldron's clusters are read when it is opened, not before");
    a.soups.toggle("kb");
    settle(&mut a);
    let cl = a.soups.clusters["kb"].as_ref().unwrap()[0].clone();
    assert_eq!((cl.id.as_str(), cl.handle.as_str()), ("CL-1", "kb cluster"));
    on(&mut a, Sel::Cluster("kb".into(), "CL-1".into()));
    let f = frame(&mut a);
    assert!(f.contains("kb / CL-1 · kb cluster"), "{f}");
    assert!(f.contains("claims R-2"), "{f}");
    // Its records: the 6 tasks of R-2 (the even ones), none of R-1's.
    assert!(f.contains("6 records"), "{f}");
    assert!(f.contains("kb task 12") && !f.contains("kb task 11"), "{f}");
}

/// R1, through the `--keys` driver: the built face, headless, on a real
/// root: ↓ to the soups, → opens a cauldron, Enter on a record reads it.
#[test]
fn r1_keys_driver_walks_into_a_soup_and_opens_a_record() {
    let fx = Fx::new("r1k");
    fx.create("kb");
    fx.import("kb", &batch("kb", 3));
    let o = Face::new(&fx.0)
        .args(["--cauldron", "--dump", "--env", "dev", "--size", "110x30", "--keys", "down down frame right down right frame enter frame"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}\n{}", String::from_utf8_lossy(&o.stderr));
    let frames: Vec<&str> = out.split("--- frame ").skip(1).collect();
    assert_eq!(frames.len(), 3, "{out}");
    assert!(frames[0].contains("kb  read-only") && frames[0].contains("5 records"), "{}", frames[0]);
    assert!(frames[1].contains("kb / CL-1 · kb cluster") && frames[1].contains("kb task 2"), "{}", frames[1]);
    // Enter: the record, whole, with its edge.
    assert!(frames[2].contains("T-2 · task · ready") && frames[2].contains("in_region → R-2"), "{}", frames[2]);
}

// ── R2 ──────────────────────────────────────────────────────────────────────

/// R2: a 50,000-record soup. Each frame drawn while its read is in flight
/// takes what a frame takes; the read, on the worker, takes far longer.
#[test]
fn r2_a_fifty_thousand_record_soup_never_holds_a_frame() {
    let fx = Fx::new("r2");
    fx.create("big");
    fx.import("big", &[json!({"id": "r", "type": "region", "handle": "Synthetic", "boundary": "Inside: the synthetic tasks of the large-soup check. Outside: everything else."})]);
    let t0 = Instant::now();
    fx.bulk("big", 50_000);
    eprintln!("R2 fixture: 50,000 tasks written in {:?}", t0.elapsed());
    let mut a = fx.app();
    settle(&mut a);
    a.select_soup(Sel::Cauldron("big".into()));
    a.focus = Focus::Content;
    // The frames while the first window is read.
    let mut frames: Vec<Duration> = Vec::new();
    let mut waited = Instant::now();
    while a.soups.page.window.is_none() {
        let t = Instant::now();
        let f = render_to_text(&mut a, W, H).unwrap();
        frames.push(t.elapsed());
        if frames.len() == 1 {
            assert!(f.join("\n").contains("reading…"), "the first frame is drawn before the read: {f:?}");
        }
        tui::cauldron::threads::tick(&mut a);
        std::thread::sleep(Duration::from_millis(16));
        assert!(waited.elapsed() < Duration::from_secs(120), "the read never came");
    }
    let first_read = a.soups.took.last().copied().unwrap();
    // End: the last window. The list's order is held (built with the first
    // window), so this reads the window's own rows only.
    let windows = |a: &App| a.soups.took.len();
    let before = windows(&a);
    a.handle(key(KeyCode::End));
    waited = Instant::now();
    let mut during = Vec::new();
    while a.soups.busy() || a.soups.page.window.as_ref().is_some_and(|w| w.offset < 49_000) {
        let t = Instant::now();
        let _ = render_to_text(&mut a, W, H).unwrap();
        during.push(t.elapsed());
        tui::cauldron::threads::tick(&mut a);
        std::thread::sleep(Duration::from_millis(2));
        assert!(waited.elapsed() < Duration::from_secs(120), "the last window never came");
    }
    let end_read = a.soups.took.last().copied().unwrap();
    assert!(windows(&a) > before, "End read a window");
    let f = frame(&mut a);
    assert!(f.contains("50001 records"), "{f}");
    let last = a.soups.selected_record().expect("End selected the last record").id.clone();
    assert!(a.soups.page.item == 50_000 && f.contains(&last), "End: the last record, drawn: {f}");
    // A scroll storm: 60 pages up, drawn as they are pressed; the windows
    // asked meanwhile are cancelled or coalesced, and the last one lands.
    let storm = Instant::now();
    for _ in 0..60 {
        a.handle(key(KeyCode::PageUp));
        let t = Instant::now();
        let _ = render_to_text(&mut a, W, H).unwrap();
        during.push(t.elapsed());
        tui::cauldron::threads::tick(&mut a);
    }
    settle(&mut a);
    let storm_took = storm.elapsed();
    let sel = a.soups.selected_record().expect("the storm's last window landed").id.clone();
    assert!(frame(&mut a).contains(&sel));
    let mut win: Vec<Duration> = a.soups.took.iter().skip(1).copied().collect();
    win.sort();
    // The soup moves (one more record): the order is built again once.
    fx.bulk_more("big", 1);
    let t1 = Instant::now();
    assert!(until(&mut a, Duration::from_secs(30), |a| a.soups.page.window.as_ref().is_some_and(|w| w.total == 50_002 && !w.stale)), "the feed's re-read never came");
    let rebuilt = t1.elapsed();
    frames.extend(during.iter().copied());
    frames.sort();
    let p = |q: f64| frames[((frames.len() - 1) as f64 * q) as usize];
    let wp = |q: f64| win[((win.len() - 1) as f64 * q) as usize];
    eprintln!(
        "R2 frames while reading: n={} median={:?} p95={:?} max={:?}; reads on the worker: first window (order built + window) {:?}, End (window only) {:?}, windows with the order held: n={} median={:?} max={:?}; 60 PgUp drawn and settled in {:?}; a write landed → re-read (order rebuilt) within {:?} of it",
        frames.len(),
        p(0.5),
        p(0.95),
        frames[frames.len() - 1],
        first_read,
        end_read,
        win.len(),
        wp(0.5),
        win[win.len() - 1],
        storm_took,
        rebuilt,
    );
    assert!(frames.len() >= 3, "frames were drawn while the reads ran ({} frames)", frames.len());
    // A debug build's frame of this size is a few milliseconds; the bound is
    // the face's own frame grammar, with room for a loaded machine.
    assert!(p(0.95) < Duration::from_millis(100), "a frame waited on a read: p95 {:?}", p(0.95));
    // A window with the order held costs its rows, not the soup.
    assert!(end_read < Duration::from_millis(250) && wp(0.5) < Duration::from_millis(250), "a window read is not proportional to the window: End {end_read:?}, median {:?}", wp(0.5));
}

// ── R3 ──────────────────────────────────────────────────────────────────────

/// R3: what is shown and selected is keyed by the cauldron's name and the
/// soup's own ids; a cauldron added before it, or removed, moves nothing.
#[test]
fn r3_ids_do_not_shift_when_a_cauldron_is_added_or_removed() {
    let fx = Fx::new("r3");
    fx.create("notes");
    fx.import("notes", &batch("notes", 4));
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cluster("notes".into(), "CL-1".into()));
    let before = frame(&mut a);
    assert!(before.contains("notes / CL-1 · notes cluster") && before.contains("T-4"), "{before}");
    // A cauldron that sorts first.
    fx.create("alpha");
    fx.import("alpha", &batch("alpha", 2));
    assert!(until(&mut a, Duration::from_secs(10), |a| a.soups.rows().contains(&Sel::Cauldron("alpha".into()))), "the new cauldron is listed");
    assert_eq!(a.soups.at, Some(Sel::Cluster("notes".into(), "CL-1".into())));
    let rows = a.soups.rows();
    assert_eq!(rows[0], Sel::Cauldron("alpha".into()), "{rows:?}");
    // alpha's own cluster is CL-1 too, and is alpha's: keyed by name.
    a.soups.toggle("alpha");
    settle(&mut a);
    assert_eq!(a.soups.cluster("alpha", "CL-1").unwrap().handle, "alpha cluster");
    assert_eq!(a.soups.cluster("notes", "CL-1").unwrap().handle, "notes cluster");
    let after = frame(&mut a);
    assert!(after.contains("notes / CL-1 · notes cluster") && after.contains("T-4"), "{after}");
    // Removed (as `cauldron remove` puts it away): notes is untouched.
    let removed = fx.root().join("data/dev/cauldrons/.removed");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::rename(fx.root().join("data/dev/cauldrons/alpha"), removed.join("alpha-1")).unwrap();
    assert!(until(&mut a, Duration::from_secs(10), |a| !a.soups.rows().contains(&Sel::Cauldron("alpha".into()))), "the removed cauldron goes");
    assert_eq!(a.soups.at, Some(Sel::Cluster("notes".into(), "CL-1".into())));
    let f = frame(&mut a);
    assert!(f.contains("notes / CL-1 · notes cluster") && f.contains("T-4"), "{f}");
}

// ── R4 ──────────────────────────────────────────────────────────────────────

/// R4: on a soup's rows nothing writes: no cluster is made on top of a soup
/// cluster, nothing is quoted, the surface's files and the soup are as they
/// were.
#[test]
fn r4_soup_rows_are_read_only() {
    let fx = Fx::new("r4");
    fx.create("kb");
    fx.import("kb", &batch("kb", 4));
    let soup_before = std::fs::read(fx.soup("kb").join("ws.db")).unwrap();
    let mut a = fx.app();
    settle(&mut a);
    let forest = a.forest.clusters.len();
    for sel in [Sel::Cauldron("kb".into()), Sel::Cluster("kb".into(), "CL-1".into())] {
        on(&mut a, sel.clone());
        for focus in [Focus::Tree, Focus::Content] {
            a.focus = focus;
            a.notice = None;
            a.handle(ch('+'));
            assert!(a.modal.is_none(), "{sel:?} {focus:?}: `+` opened {:?}", a.modal);
            assert_eq!(a.notice.as_deref(), Some(soups::READ_ONLY), "{sel:?} {focus:?}");
            a.notice = None;
            a.handle(ch('i'));
            assert_eq!(a.notice.as_deref(), Some(soups::READ_ONLY), "{sel:?} {focus:?}: `i`");
            assert!(a.composer.is_blank(), "nothing was quoted into the bucket");
            a.handle(key(KeyCode::Tab));
            assert_eq!(a.soups.at.as_ref(), Some(&sel), "Tab leaves no soup page for a cluster tab");
        }
    }
    let f = frame(&mut a);
    assert!(!f.contains("kb task 1 +") && !f.lines().any(|l| l.contains("· kb cluster") && l.trim_end_matches('│').trim_end().ends_with('+')), "no `+` beside a soup row: {f}");
    assert_eq!(a.forest.clusters.len(), forest, "no cluster was made");
    let dir = tui::cauldron::store::soup_dir(&a.env).unwrap();
    assert!(!dir.join("clusters.json").exists(), "nothing was written to the surface");
    drop(a);
    assert_eq!(std::fs::read(fx.soup("kb").join("ws.db")).unwrap(), soup_before, "the soup is byte for byte as it was");
}

// ── R5 ──────────────────────────────────────────────────────────────────────

/// R5: the soup is read while a writer holds it open (the `mcp` service
/// holds a granted soup's writer), a write that lands is picked up from the
/// change feed with no key pressed, and `r` reads again at once.
#[test]
fn r5_reads_beside_a_writer_and_follows_the_change_feed() {
    let fx = Fx::new("r5");
    fx.create("kb");
    fx.import("kb", &batch("kb", 4));
    // A writer holds the soup open for the whole test.
    let writer = spine::Cauldron::open(&fx.soup("kb"), spine::config::SpineConfig::default()).unwrap();
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cauldron("kb".into()));
    assert!(frame(&mut a).contains("6 records"));
    // A ripple's write lands: the page follows within the watch interval,
    // and no key is pressed.
    let id = fx.ripple_idea("kb", "R-1", "a ripple's idea about caching");
    assert!(
        until(&mut a, soups::WATCH_EVERY * 4, |a| a.soups.page.window.as_ref().is_some_and(|w| w.total == 7)),
        "the change feed was not followed: {:?}",
        a.soups.page.window.as_ref().map(|w| w.total)
    );
    let f = frame(&mut a);
    assert!(f.contains(&id) && f.contains("1 unreviewed"), "{f}");
    // `r`: asked again at once.
    a.focus = Focus::Content;
    let took = a.soups.took.len();
    a.handle(ch('r'));
    assert!(a.soups.busy(), "`r` asks");
    settle(&mut a);
    assert!(a.soups.took.len() > took, "`r` read the window again");
    drop(writer);
}

// ── R6 ──────────────────────────────────────────────────────────────────────

/// R6: an unreviewed record says so, an approved one says so, a rejected
/// one is listed and marked (never as approved, never as a plain record),
/// a record no ripple wrote carries no mark, and a dump is not a record.
#[test]
fn r6_review_state_is_shown_and_dumps_are_not_records() {
    let fx = Fx::new("r6");
    fx.create("kb");
    fx.import("kb", &batch("kb", 2));
    let pending = fx.ripple_idea("kb", "R-1", "pending idea");
    let yes = fx.ripple_idea("kb", "R-1", "approved idea");
    let no = fx.ripple_idea("kb", "R-1", "rejected idea");
    fx.decide("kb", &yes, "approved");
    fx.decide("kb", &no, "rejected");
    // A dump in the cauldron's dumps store (what `cauldron soup dump` keeps).
    let dump_id = fx.dump("kb", "raw text of a planning session");
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cauldron("kb".into()));
    let f = frame(&mut a);
    let line = |id: &str| f.lines().find(|l| l.contains(&format!("│ {id} "))).unwrap_or_else(|| panic!("no row for {id}: {f}")).to_string();
    assert!(line(&pending).contains("unreviewed"), "{}", line(&pending));
    assert!(line(&yes).contains("approved"), "{}", line(&yes));
    assert!(line(&no).contains("rejected") && !line(&no).contains("approved"), "{}", line(&no));
    assert!(!line("T-1").contains("unreviewed") && !line("T-1").contains("approved") && !line("T-1").contains("rejected"), "{}", line("T-1"));
    assert!(f.contains("1 unreviewed") && f.contains("1 rejected"), "{f}");
    assert!(f.contains("dumps are kept apart and are not records"), "{f}");
    assert!(dump_id.starts_with("DM-") && !f.contains(&dump_id), "the dump {dump_id} is listed as a record: {f}");
    // Opened, the rejected record says who rejected it and why.
    let pos = a.soups.page.window.as_ref().unwrap().rows.iter().position(|r| r.id == no).unwrap();
    a.focus = Focus::Content;
    let at = a.soups.page.window.as_ref().unwrap().offset + pos;
    a.soups.select_item(at);
    a.handle(key(KeyCode::Enter));
    settle(&mut a);
    let f = frame(&mut a);
    assert!(f.contains("rejected by the owner: a duplicate; kept, not deleted"), "{f}");
    a.handle(key(KeyCode::Left));
    let pos = a.soups.page.window.as_ref().unwrap().rows.iter().position(|r| r.id == pending).unwrap();
    let at = a.soups.page.window.as_ref().unwrap().offset + pos;
    a.soups.select_item(at);
    a.handle(key(KeyCode::Enter));
    settle(&mut a);
    let f = frame(&mut a);
    assert!(f.contains("unreviewed: a ripple wrote it and nobody has approved or rejected it"), "{f}");
}

// ── R7 ──────────────────────────────────────────────────────────────────────

/// R7: the face holds a window, never the soup: a few hundred records are
/// read a window at a time, and ↓ past it asks for the next.
#[test]
fn r7_the_face_holds_one_window_not_the_soup() {
    let fx = Fx::new("r7");
    fx.create("kb");
    fx.import("kb", &batch("kb", 300));
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cauldron("kb".into()));
    let w = a.soups.page.window.as_ref().unwrap();
    assert_eq!(w.total, 302);
    assert!(w.rows.len() < 120, "the window holds {} rows of 302", w.rows.len());
    let first = (w.offset, w.rows.len());
    a.focus = Focus::Content;
    for _ in 0..150 {
        a.handle(key(KeyCode::Down));
    }
    settle(&mut a);
    let w = a.soups.page.window.as_ref().unwrap();
    assert!(w.offset > first.0 && w.rows.len() < 120, "moved: {first:?} → ({}, {})", w.offset, w.rows.len());
    assert!(w.covers_row(150), "the selected record's window was read");
    let f = frame(&mut a);
    let sel = a.soups.selected_record().unwrap().id.clone();
    assert!(f.contains(&sel), "{f}");
}

// ── N3i round 2 ─────────────────────────────────────────────────────────────

/// Every C0 control, DEL, every C1 control, a CSI clear-screen and colour,
/// an OSC window title, an OSC 52 clipboard write, a DCS (sixel) with its
/// string terminator, every bidi override, embedding, isolate and mark, a
/// byte order mark, and invalid UTF-8 as a reader decodes it (U+FFFD).
fn evil(tag: &str) -> String {
    let mut s = format!("{tag}:");
    s.extend((0u32..0x20).filter_map(char::from_u32));
    s.push('\u{7f}');
    s.extend((0x80u32..=0x9f).filter_map(char::from_u32));
    s.push_str("\u{1b}[2J\u{1b}[H\u{1b}[31mCLEAR\u{1b}[0m");
    s.push_str("\u{1b}]0;TITLE\u{7}");
    s.push_str("\u{1b}]52;c;ZXZpbA==\u{7}");
    s.push_str("\u{1b}Pq#0;2;0;0;0\u{1b}\\");
    s.push_str("\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{200e}\u{200f}\u{061c}\u{feff}");
    s.push_str(&String::from_utf8_lossy(&[0xff, 0xfe, 0xc3, 0x28]));
    s.push_str(":end");
    s
}

/// The bytes a real terminal would be sent for one frame: ratatui's
/// crossterm backend writing into memory.
fn terminal_bytes(a: &mut App) -> Vec<u8> {
    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};
    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let out = Shared::default();
    let mut t = Terminal::with_options(CrosstermBackend::new(out.clone()), TerminalOptions { viewport: Viewport::Fixed(Rect::new(0, 0, W, H)) }).unwrap();
    t.draw(|f| tui::cauldron::view::draw(f, a)).unwrap();
    drop(t);
    let bytes = out.0.lock().unwrap().clone();
    bytes
}

/// What may be in a frame's bytes: text the face drew, and the backend's
/// own CSI sequences (cursor moves, colours, cursor show/hide). Nothing
/// else: no OSC, DCS, other ESC sequence, no CSI that clears or scrolls, no
/// other C0 byte, no C1, no bidi formatting character.
fn assert_clean_bytes(bytes: &[u8], what: &str) {
    let text = String::from_utf8(bytes.to_vec()).unwrap_or_else(|e| panic!("{what}: the frame is not UTF-8: {e}"));
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c == '\u{1b}' {
            assert_eq!(it.next().map(|(_, c)| c), Some('['), "{what}: an ESC that is not a CSI at byte {i}: {:?}", &text[i..(i + 20).min(text.len())]);
            let mut fin = None;
            for (_, d) in it.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&d) {
                    fin = Some(d);
                    break;
                }
                assert!(d.is_ascii_digit() || d == ';' || d == '?' || d == ':', "{what}: an odd CSI parameter {d:?} at byte {i}");
            }
            let fin = fin.unwrap_or_else(|| panic!("{what}: an unterminated CSI at byte {i}"));
            assert!(matches!(fin, 'm' | 'H' | 'l' | 'h'), "{what}: a CSI ending `{fin}` (only colour, cursor move and cursor show/hide are the backend's) at byte {i}: {:?}", &text[i..(i + 20).min(text.len())]);
            continue;
        }
        let u = c as u32;
        assert!(!(u < 0x20 || u == 0x7f || (0x80..=0x9f).contains(&u)), "{what}: control U+{u:04X} at byte {i}");
        assert!(!matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{feff}'), "{what}: bidi/BOM U+{u:04X} at byte {i}");
    }
}

/// **N3i B2.** Soup text full of controls and escape sequences, written by
/// an import (as an MCP agent or a ripple could), reaches no byte of any
/// frame: the sidebar's cluster, a cauldron's list, a cluster's page (its
/// boundary), an opened record (handle, body, edge note); and the copy
/// path keeps none of it. The text is still shown (its printable part).
#[test]
fn n3i_b2_soup_text_never_reaches_the_terminal_raw() {
    let fx = Fx::new("b2");
    fx.create("evil");
    let long = |t: &str| format!("{} — padded so the boundary rule (40 to 1000 characters) holds.", evil(t));
    fx.import(
        "evil",
        &[
            json!({"id": "r", "type": "region", "handle": evil("REGION"), "boundary": long("RBOUND")}),
            json!({"id": "t", "type": "task", "state": "ready", "handle": evil("HANDLE"), "body": evil("BODY"), "edges": [{"kind": "in_region", "to": "r", "note": evil("NOTE")}]}),
            json!({"id": "cl", "type": "cluster", "handle": evil("CLUSTER"), "boundary": long("CBOUND"), "edges": [{"kind": "claims", "to": "r"}]}),
        ],
    );
    let mut a = fx.app();
    settle(&mut a);
    let mut screens = Vec::new();
    // The sidebar, opened, and a cauldron's list.
    a.soups.toggle("evil");
    on(&mut a, Sel::Cauldron("evil".into()));
    screens.push(("a cauldron's page and the sidebar", terminal_bytes(&mut a), frame(&mut a)));
    // A cluster's page.
    on(&mut a, Sel::Cluster("evil".into(), "CL-1".into()));
    screens.push(("a cluster's page", terminal_bytes(&mut a), frame(&mut a)));
    // The opened record.
    a.focus = Focus::Content;
    let task = a.soups.page.window.as_ref().unwrap().rows.iter().position(|r| r.id == "T-1").unwrap();
    let at = a.soups.page.window.as_ref().unwrap().offset + task;
    a.soups.select_item(at);
    a.handle(key(KeyCode::Enter));
    settle(&mut a);
    screens.push(("an opened record", terminal_bytes(&mut a), frame(&mut a)));
    // Any other source of text: a notice and an error (the daemon's words,
    // a file's), drawn by the same frame.
    a.notice = Some(evil("NOTICE"));
    a.error = Some(evil("ERROR"));
    screens.push(("a notice and an error", terminal_bytes(&mut a), frame(&mut a)));
    for (what, bytes, text) in &screens {
        assert_clean_bytes(bytes, what);
        // Still shown: the printable part of each text reached the screen.
        assert!(text.contains("CLEAR") || text.contains("TITLE") || text.contains(":end"), "{what}: the text was dropped, not cleaned:\n{text}");
    }
    let opened = &screens[2].2;
    for part in ["HANDLE:", "BODY:", "NOTE:"] {
        assert!(opened.contains(part), "the opened record lost `{part}`:\n{opened}");
    }
    // The copy path (the bucket's copy button, a path's `c`): what is handed to the
    // clipboard keeps newlines and tabs and nothing else of that.
    let copied = tui::cauldron::look::safe_text(&evil("COPY"));
    assert!(copied.chars().all(|c| c == '\n' || c == '\t' || tui::cauldron::look::shown_char(c)), "{copied:?}");
    assert!(!copied.contains('\u{1b}') && !copied.contains('\u{7}') && copied.contains("]52;c;"), "{copied:?}");
}

/// **N3i M1.** The selection is the record's id: a write that lands above it
/// (newest first) moves its place in the list, and the selection follows,
/// so Enter opens the record that was picked, not the one now at its place.
#[test]
fn n3i_m1_the_selection_follows_its_record_when_the_list_moves() {
    let fx = Fx::new("m1");
    fx.create("kb");
    fx.import("kb", &batch("kb", 40));
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cauldron("kb".into()));
    a.focus = Focus::Content;
    for _ in 0..10 {
        a.handle(key(KeyCode::Down));
    }
    settle(&mut a);
    let picked = a.soups.selected_record().unwrap().id.clone();
    assert_eq!(a.soups.page.selected_id.as_deref(), Some(picked.as_str()));
    // Three records land, newest first: above the selection.
    fx.import("kb", &batch("more", 1));
    assert!(until(&mut a, soups::WATCH_EVERY * 5, |a| a.soups.page.window.as_ref().is_some_and(|w| w.total == 45 && !w.stale)), "the feed did not re-read");
    settle(&mut a);
    assert_eq!(a.soups.selected_record().map(|r| r.id.clone()), Some(picked.clone()), "the selection moved to another record");
    assert_eq!(a.soups.page.item, 13, "it is three rows lower now (a task and two regions landed above it)");
    a.handle(key(KeyCode::Enter));
    settle(&mut a);
    let f = frame(&mut a);
    assert!(f.contains(&format!("{picked} · task")), "Enter opened another record:\n{f}");
    // A cauldron removed under the page says so.
    let removed = fx.root().join("data/dev/cauldrons/.removed");
    std::fs::create_dir_all(&removed).unwrap();
    std::fs::rename(fx.root().join("data/dev/cauldrons/kb"), removed.join("kb-1")).unwrap();
    assert!(until(&mut a, Duration::from_secs(10), |a| a.soups.at.is_none()), "the page stayed on a cauldron that is gone");
    assert!(a.notice.as_deref().is_some_and(|n| n.contains("`kb` is no longer in this environment")), "{:?}", a.notice);
}

/// **N3i M3.** On a soup's page the bucket is not offered: ↓ past the last
/// record stays, `a`, Esc and a click into the bucket say why, a send is
/// refused, and no dump is written anywhere.
#[test]
fn n3i_m3_the_bucket_is_not_offered_under_a_soup_page() {
    let fx = Fx::new("m3");
    fx.create("kb");
    fx.import("kb", &batch("kb", 2));
    let mut a = fx.app();
    settle(&mut a);
    on(&mut a, Sel::Cauldron("kb".into()));
    a.focus = Focus::Content;
    a.handle(key(KeyCode::End));
    a.handle(key(KeyCode::Down));
    assert_eq!(a.focus, Focus::Content, "↓ past the last record went into the bucket");
    for k in [ch('a'), key(KeyCode::Esc)] {
        a.notice = None;
        a.handle(k);
        assert_ne!(a.focus, Focus::Input, "the bucket took the keys");
        assert_eq!(a.notice.as_deref(), Some(soups::NO_BUCKET));
    }
    // A click on the bucket.
    let _ = frame(&mut a);
    let at = a.hits.iter().find(|(_, h)| matches!(h, tui::cauldron::app::Hit::Input)).map(|(r, _)| *r).expect("the bucket is drawn");
    // A click is a press AND its release: a press alone is held until it is
    // known to be a click or a drag, and acts on nothing.
    for kind in [ratatui::crossterm::event::MouseEventKind::Down(ratatui::crossterm::event::MouseButton::Left), ratatui::crossterm::event::MouseEventKind::Up(ratatui::crossterm::event::MouseButton::Left)] {
        a.handle(Event::Mouse(ratatui::crossterm::event::MouseEvent { kind, column: at.x + 2, row: at.y + 1, modifiers: KeyModifiers::NONE }));
    }
    assert_ne!(a.focus, Focus::Input, "a click put the keys in the bucket");
    assert!(!a.send_text("hello from the soup page"), "a send was taken");
    let dir = tui::cauldron::store::soup_dir(&a.env).unwrap();
    assert!(!dir.join("dumps.jsonl").exists() && !dir.join("sends.jsonl").exists(), "a dump was written");
    // `c` and `o` act on nothing here.
    a.handle(ch('c'));
    a.handle(ch('o'));
    assert!(a.outbox.is_empty(), "{:?}", a.outbox.len());
}

// ── 0.1.18's rules on the soups section ────────────────────────────────────

fn mouse_at(a: &mut App, kind: ratatui::crossterm::event::MouseEventKind, x: u16, y: u16) {
    // The live face draws a frame before every event.
    let _ = frame(a);
    a.handle(Event::Mouse(ratatui::crossterm::event::MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }));
}

fn drag_row(a: &mut App, y: u16, x0: u16, x1: u16) {
    use ratatui::crossterm::event::{MouseButton as B, MouseEventKind as K};
    mouse_at(a, K::Down(B::Left), x0, y);
    mouse_at(a, K::Drag(B::Left), (x0 + x1) / 2, y);
    mouse_at(a, K::Drag(B::Left), x1, y);
    mouse_at(a, K::Up(B::Left), x1, y);
}

fn click_at(a: &mut App, x: u16, y: u16) {
    use ratatui::crossterm::event::{MouseButton as B, MouseEventKind as K};
    mouse_at(a, K::Down(B::Left), x, y);
    mouse_at(a, K::Up(B::Left), x, y);
}

fn copies(a: &App) -> Vec<String> {
    a.outbox.iter().filter_map(|o| if let tui::cauldron::app::Outbox::Copy(t) = o { Some(t.clone()) } else { None }).collect()
}

/// **Dragging over the soups section selects and never acts** (0.1.18, #34).
/// Dragged across a cauldron's row in the sidebar, the press selects that
/// text (0.1.18's notice) and neither selects nor opens the cauldron; a
/// click selects it. On its page, a drag across a record neither moves the
/// selection nor reads the record; a click selects it.
#[test]
fn a_drag_over_the_soups_section_selects_and_never_acts() {
    use tui::cauldron::app::Hit;
    let fx = Fx::new("drag");
    fx.create("kb");
    fx.create("notes");
    fx.import("kb", &batch("kb", 6));
    let mut a = fx.app();
    settle(&mut a);
    let _ = frame(&mut a);
    let rows = a.soups.rows();
    let i = rows.iter().position(|s| *s == Sel::Cauldron("notes".into())).expect("notes is listed");
    let r = a.hits.iter().find(|(_, h)| *h == Hit::SoupRow(i)).map(|(r, _)| *r).expect("notes' row is drawn");
    let before = a.soups.at.clone();
    drag_row(&mut a, r.y, r.x, r.x + r.width.saturating_sub(2));
    settle(&mut a);
    assert_eq!(a.soups.at, before, "a drag over a cauldron's row selected it");
    assert!(!a.soups.expanded.contains("notes"), "a drag opened it");
    let c = copies(&a);
    assert_eq!(c.len(), 1, "{:?}", a.outbox);
    assert!(c[0].contains("notes"), "{:?}", c[0]);
    assert_eq!(a.notice.as_deref(), Some(format!("sending {} characters to the terminal's clipboard (OSC 52)", c[0].chars().count()).as_str()));
    a.outbox.clear();
    click_at(&mut a, r.x + 2, r.y);
    settle(&mut a);
    assert_eq!(a.soups.at, Some(Sel::Cauldron("notes".into())), "a click did not select it");

    // A record on kb's page.
    on(&mut a, Sel::Cauldron("kb".into()));
    let _ = frame(&mut a);
    let item = a.soups.page.item;
    let (ri, rr) = a.hits.iter().find_map(|(r, h)| match h { Hit::SoupItem(j) if *j != item => Some((*j, *r)), _ => None }).expect("another record is drawn");
    drag_row(&mut a, rr.y, rr.x + 1, rr.x + rr.width.saturating_sub(2));
    settle(&mut a);
    assert_eq!(a.soups.page.item, item, "a drag over a record moved the selection");
    assert!(a.modal.is_none(), "a drag opened {:?}", a.modal);
    assert_eq!(copies(&a).len(), 1, "{:?}", a.outbox);
    a.outbox.clear();
    click_at(&mut a, rr.x + 2, rr.y);
    settle(&mut a);
    assert_eq!(a.soups.page.item, ri, "a click did not select the record");
}
