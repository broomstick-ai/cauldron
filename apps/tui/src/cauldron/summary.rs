//! **The Summary tab: where each cauldron of the environment stands, read-only**
//! (issue #11: *"a recap page in the TUI that gives an executive summary ...
//! there is no single place in the TUI to see the overall picture at a
//! glance ... A short, top-level recap would let someone opening a Cauldron
//! see where things stand before going into detail"*).
//!
//! It is ASSEMBLED FROM DATA THAT EXISTS, nothing generated and no metric
//! made up. Per cauldron, from its own soup and stores:
//!
//! - **Waiting on you**: the records a ripple wrote that nobody reviewed yet
//!   (`soup_door::review`, what `cauldron ripples review` lists), grouped by
//!   the dump they came from, and the open questions (`question` records in
//!   state `open`, superseded and rejected ones left out, as
//!   `cauldron soup nodes --type question --state open` lists them).
//! - **Dumps**: the dumps store's counts by state (`soup_door::dumps::counts`);
//!   `received` is a dump no ripple has processed yet.
//! - **Ripples**: the ripple runs that may be live (the ripples journal, as
//!   `cauldron soup recover` reads it) and the region locks held now (the
//!   soup's region-lock table).
//! - **In the soup**: its records by type and state, its regions and clusters.
//! - **Recent changes**: the last writes and dumps, newest first, from the
//!   change feed (`soup_door::changes`, what `soup_changes` answers).
//!
//! The rules it is built to:
//!
//! - **Nothing here runs on the render thread.** Every read runs on ONE worker
//!   thread this module owns, started the first time the tab is shown. The
//!   face sends it the environment (a non-blocking send) and takes what it
//!   answers with `try_recv` on the face's tick ([`Summary::drain`]).
//! - **The face holds no copy of a soup's truth**: only the recap it draws
//!   (counts, and a few ids and handles per band). The worker reads every
//!   cauldron's change cursor ([`soup_door::cursor::now`]: two counters, not
//!   the soup) every [`WATCH_EVERY`], and reads the recap again only when one
//!   moved, a cauldron came or went, or a ripple run or lock may have ended.
//! - **Read-only.** Every read opens the soup with connections that cannot
//!   write (the owner's own local read, as `cauldron soup nodes` is at a
//!   shell): no writer, no lock, no grant read or changed.
//! - **Every text from a store is scrubbed** for the terminal
//!   ([`soup_door::review::one_line`]): a control or invisible character in a
//!   handle is shown escaped, never sent to the terminal.
//! - The text is drawn, so it is selected and copied as every surface's is
//!   (`select`, #34).

use std::ops::Range;
use std::sync::mpsc;
use std::time::Duration;

use ratatui::text::{Line, Span};
use serde_json::Value;
use tui_render::palette;

use crate::cauldron::look::{self, Tone};
use crate::cauldron::view::crop;

/// The Summary tab's slot in `App::rows` (its selected row).
pub const SUMMARY_ROW: usize = 2;
/// How often the worker looks at the cauldrons' change cursors.
pub const WATCH_EVERY: Duration = Duration::from_secs(2);
/// How many recent changes the tab lists per cauldron.
pub const RECENT: usize = 8;
/// How many open questions it names per cauldron (the band says how many there are).
pub const QUESTIONS: usize = 5;
/// The longest handle it shows (the line crops to the pane as well).
const HANDLE_CHARS: usize = 120;

/// Text from a store, as the terminal may show it: on one line, every
/// control or invisible character escaped.
fn shown(s: &str) -> String {
    soup_door::review::one_line(s)
}

/// One region lock held now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    pub region: String,
    pub mode: String,
    pub run: String,
    pub dump: Option<String>,
    pub until: String,
    /// `until`, in milliseconds since the epoch: when it runs out by itself.
    pub until_ms: i64,
}

/// One ripple run that may be live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub run: String,
    pub dump: String,
    pub last_event: String,
    pub last_at: String,
}

/// One recent change: a soup write or a dump received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// RFC 3339, as the feed says it.
    pub at: String,
    pub op: String,
    /// The ids it touched, with the first one's handle.
    pub what: String,
    pub by: Option<String>,
}

/// Where one cauldron stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recap {
    pub name: String,
    /// Why it could not be read (no soup yet, a store that would not open).
    pub problem: Option<String>,
    pub records: usize,
    pub regions: usize,
    pub clusters: usize,
    /// `(type, [(state, n)])`, types by name, empty types left out.
    pub by_type: Vec<(String, Vec<(String, usize)>)>,
    /// Records a ripple wrote that nobody reviewed.
    pub review: usize,
    /// The same, by the dump they came from (`None`: they cite none).
    pub review_by_dump: Vec<(Option<String>, usize)>,
    pub open_questions: usize,
    /// The first [`QUESTIONS`] of them: `(id, handle)`.
    pub questions: Vec<(String, String)>,
    /// The dumps store: total, and `(state, n)`. `None` when it has none.
    pub dumps: Option<(usize, Vec<(String, usize)>)>,
    pub runs: Vec<Run>,
    pub locks: Vec<Lock>,
    /// Newest first.
    pub recent: Vec<Change>,
    /// The change cursor it was read at.
    pub cursor: String,
    /// Why the region locks could not be read.
    pub ripples_problem: Option<String>,
    /// How many times the worker has read this cauldron's soup: once at
    /// first, then once each time its change cursor moved (or on `r`).
    pub soup_reads: u64,
}

/// What the worker answers: every cauldron of the environment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    pub env: String,
    pub cauldrons: Vec<Recap>,
    /// Why the environment's cauldrons could not be listed.
    pub problem: Option<String>,
}

enum Ask {
    Read(env::Environment),
    Again,
}

/// The tab's state: the worker's two ends and the last answer.
#[derive(Default)]
pub struct Summary {
    tx: Option<mpsc::Sender<Ask>>,
    rx: Option<mpsc::Receiver<Answer>>,
    env: Option<String>,
    /// What the tab draws; `None` until the first answer.
    pub shown: Option<Answer>,
}

impl Summary {
    /// Start the worker (once) and point it at `e`. Called when the tab is
    /// shown; a second call for the same environment does nothing.
    pub fn start(&mut self, e: &env::Environment) {
        if self.tx.is_none() {
            let (ask_tx, ask_rx) = mpsc::channel::<Ask>();
            let (ans_tx, ans_rx) = mpsc::channel::<Answer>();
            let spawned = std::thread::Builder::new().name("summary-reads".into()).spawn(move || worker(ask_rx, ans_tx));
            if spawned.is_err() {
                self.shown = Some(Answer { env: e.name.clone(), cauldrons: vec![], problem: Some("could not start the thread that reads the soups".into()) });
                return;
            }
            self.tx = Some(ask_tx);
            self.rx = Some(ans_rx);
        }
        if self.env.as_deref() != Some(e.name.as_str()) {
            self.env = Some(e.name.clone());
            self.shown = None;
            if let Some(tx) = &self.tx {
                let _ = tx.send(Ask::Read(e.clone()));
            }
        }
    }

    /// Whether the worker runs.
    pub fn is_started(&self) -> bool {
        self.tx.is_some()
    }

    /// Read everything again now (`r`).
    pub fn again(&mut self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Ask::Again);
        }
    }

    /// Take what the worker answered, never waiting. How many answers came.
    pub fn drain(&mut self) -> usize {
        let Some(rx) = &self.rx else { return 0 };
        let mut n = 0;
        while let Ok(a) = rx.try_recv() {
            if self.env.as_deref() == Some(a.env.as_str()) {
                self.shown = Some(a);
                n += 1;
            }
        }
        n
    }
}

// ── the worker ────────────────────────────────────────────────────────────
//
// **It is a poll, every [`WATCH_EVERY`], until a soup shape exists to
// subscribe to** (issue #7's streaming half). Each look is cheap: the
// environment's cauldron directory is listed and, per cauldron, six files
// are looked at (their size and modification time; nothing is read): the
// soup's and the dumps store's spine files and their logs, the region-lock
// table and the ripples journal. Only what moved is read:
//
// - a spine file moved: the change cursor (two counters and the writes they
//   name); only when the cursor moved is the SOUP read again (its records,
//   the review queue, the questions, the dumps, the recent changes);
// - the lock table or the journal moved, a shown lock passed its `until`,
//   or a run is shown (its process can end with no file moving): the RIPPLE
//   part alone is read again (the lock table, and the journal's live runs).
//
// So everything the page shows is followed within a look, with no key; a
// page with nothing changing costs a directory listing and a few file
// looks every 2 s, and a shown run adds a journal read, never a soup read.
// An answer goes to the face only when what it shows changed (or on `r`).

/// A file as a look sees it, without reading it: its size and modification
/// time; `None` when it is absent.
type Seen = Option<(u64, u128)>;

fn seen(p: &std::path::Path) -> Seen {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((m.len(), t))
}

/// A spine file and its write-ahead log.
fn with_log(p: std::path::PathBuf) -> [std::path::PathBuf; 2] {
    let mut w = p.clone().into_os_string();
    w.push("-wal");
    [p, std::path::PathBuf::from(w)]
}

/// The files a write to the soup or the dumps store moves.
fn soup_files(c: &env::Cauldron) -> Vec<Seen> {
    let [a, b] = with_log(c.soup().join(spine::spine_db::SPINE_FILE));
    let [d, e] = with_log(soup_door::dumps::dir(c).join(spine::spine_db::SPINE_FILE));
    [a, b, d, e].iter().map(|p| seen(p)).collect()
}

/// The files a lock taken or released, or a ripple run's line, moves.
fn ripple_files(c: &env::Cauldron) -> Vec<Seen> {
    [env::region_locks::path(c), soup_door::region_lock::journal_path(c)].iter().map(|p| seen(p)).collect()
}

/// The change cursor, or why it cannot be read: what says the soup moved.
fn cursor_of(c: &env::Cauldron) -> String {
    soup_door::cursor::now(c).unwrap_or_else(|e| format!("unreadable: {e}"))
}

/// What the worker last read of one cauldron, and the files it read it at.
struct Kept {
    files: Vec<Seen>,
    cursor: String,
    ripples: Vec<Seen>,
    recap: Recap,
}

impl Kept {
    fn read(e: &env::Environment, c: &env::Cauldron) -> Kept {
        let (files, ripples) = (soup_files(c), ripple_files(c));
        let cursor = cursor_of(c);
        let mut recap = Recap { name: shown(&c.name), ..Recap::default() };
        read_soup(e, c, &mut recap);
        read_ripples(c, &mut recap);
        Kept { files, cursor, ripples, recap }
    }

    /// Look again, and read again only what moved (everything when `force`).
    fn look(&mut self, e: &env::Environment, c: &env::Cauldron, force: bool) {
        let files = soup_files(c);
        if force || files != self.files {
            self.files = files;
            let cursor = cursor_of(c);
            if force || cursor != self.cursor {
                self.cursor = cursor;
                read_soup(e, c, &mut self.recap);
            }
        }
        let ripples = ripple_files(c);
        let now = env::region_locks::now_ms();
        let ran_out = self.recap.locks.iter().any(|l| l.until_ms <= now);
        if force || ripples != self.ripples || ran_out || !self.recap.runs.is_empty() {
            self.ripples = ripples;
            read_ripples(c, &mut self.recap);
        }
    }
}

fn worker(asks: mpsc::Receiver<Ask>, out: mpsc::Sender<Answer>) {
    let mut env: Option<env::Environment> = None;
    let mut kept: Vec<(String, Kept)> = Vec::new();
    let mut sent: Option<Answer> = None;
    loop {
        let force = match asks.recv_timeout(WATCH_EVERY) {
            Ok(Ask::Read(e)) => {
                if env.as_ref().map(|x| &x.name) != Some(&e.name) {
                    kept.clear();
                    sent = None;
                }
                env = Some(e);
                true
            }
            Ok(Ask::Again) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let Some(e) = &env else { continue };
        let answer = match e.cauldrons() {
            Ok(cs) => {
                let mut next: Vec<(String, Kept)> = Vec::new();
                for c in &cs {
                    let k = match kept.iter().position(|(n, _)| *n == c.name) {
                        Some(i) => {
                            let (_, mut k) = kept.swap_remove(i);
                            k.look(e, c, force);
                            k
                        }
                        None => Kept::read(e, c),
                    };
                    next.push((c.name.clone(), k));
                }
                kept = next;
                Answer { env: e.name.clone(), cauldrons: kept.iter().map(|(_, k)| k.recap.clone()).collect(), problem: None }
            }
            Err(err) => Answer { env: e.name.clone(), cauldrons: vec![], problem: Some(shown(&format!("{err:#}"))) },
        };
        if force || sent.as_ref() != Some(&answer) {
            if out.send(answer.clone()).is_err() {
                return;
            }
            sent = Some(answer);
        }
    }
}

/// Where cauldron `c` stands, read through connections that cannot write.
pub fn recap(e: &env::Environment, c: &env::Cauldron) -> Recap {
    Kept::read(e, c).recap
}

/// Read the soup part of `r` again (everything but the locks and the runs).
fn read_soup(e: &env::Environment, c: &env::Cauldron, r: &mut Recap) {
    let fresh = Recap {
        name: shown(&c.name),
        soup_reads: r.soup_reads + 1,
        locks: std::mem::take(&mut r.locks),
        runs: std::mem::take(&mut r.runs),
        ripples_problem: r.ripples_problem.take(),
        ..Recap::default()
    };
    *r = fresh;
    if !c.soup().join(spine::spine_db::SPINE_FILE).is_file() {
        r.problem = Some("no soup yet".into());
        return;
    }
    let t = soup_door::Target { env: e.clone(), cauldron: c.clone(), resolved_from: None };
    if let Err(why) = read_into(&t, r) {
        r.problem = Some(shown(&why));
    }
}

/// Read the ripple part of `r` again: the runs that may be live and the
/// region locks held now.
fn read_ripples(c: &env::Cauldron, r: &mut Recap) {
    r.ripples_problem = None;
    r.runs = soup_door::region_lock::live_ripple_runs(c)
        .into_iter()
        .map(|v| Run { run: s(&v["run"]), dump: s(&v["dump"]), last_event: s(&v["last_event"]), last_at: s(&v["last_at"]) })
        .collect();
    let now = env::region_locks::now_ms();
    match soup_door::region_lock::load(c) {
        Ok(t) => {
            r.locks = t
                .rows
                .into_iter()
                .filter(|l| l.live(now))
                .map(|l| Lock { region: shown(&l.region), mode: shown(&l.mode), run: shown(&l.holder.run), dump: l.holder.dump.as_deref().map(shown), until: shown(&l.until), until_ms: l.until_ms })
                .collect();
        }
        Err(e) => {
            r.locks.clear();
            r.ripples_problem = Some(shown(&e.message));
        }
    }
}

fn read_into(t: &soup_door::Target, r: &mut Recap) -> Result<(), String> {
    let c = &t.cauldron;
    r.cursor = soup_door::cursor::now(c)?;
    // The soup by type and state: the workspace pool, as `soup_status`
    // counts it, then every user grammar's pool (0.1.20), whose records are
    // the soup's too (a type is unique across a cauldron).
    let mut pools = vec![spine::schema_def::PoolName::new(soup_door::reads::DEFAULT_POOL)];
    pools.extend(soup_door::grammars::user_pins(c).map_err(|e| e.to_string())?.into_iter().map(|g| g.pool));
    for pool in &pools {
        let handle = spine::pool::Pool::open_read_only(&spine::pool::Pool::path_in(&c.soup(), pool)).map_err(|e| e.to_string())?;
        let snap = handle.snapshot().map_err(|e| e.to_string())?;
        for (ty, def) in &handle.grammar().node_types {
            let nodes = snap.nodes_of(ty, None).map_err(|e| e.to_string())?;
            if nodes.is_empty() {
                continue;
            }
            r.records += nodes.len();
            if ty == "region" {
                r.regions = nodes.len();
            }
            let mut states: Vec<(String, usize)> = def.states.iter().map(|s| (s.clone(), 0)).collect();
            for n in &nodes {
                let s = n.state.clone().unwrap_or_default();
                match states.iter_mut().find(|(k, _)| *k == s) {
                    Some((_, k)) => *k += 1,
                    None => states.push((s, 1)),
                }
            }
            states.retain(|(_, n)| *n > 0);
            r.by_type.push((ty.clone(), states));
        }
    }
    r.clusters = soup_door::clusters::count(c).map_err(|e| e.to_string())?;
    // Waiting on him: the review queue, and the open questions.
    let groups = soup_door::review::pending_groups(t, &soup_door::review::QueueOpts::default()).map_err(|e| e.to_string())?;
    let mut by_dump: Vec<(Option<String>, usize)> = Vec::new();
    for ((dump, _run), recs) in &groups {
        let d = dump.as_deref().map(shown);
        match by_dump.iter_mut().find(|(k, _)| *k == d) {
            Some((_, n)) => *n += recs.len(),
            None => by_dump.push((d, recs.len())),
        }
        r.review += recs.len();
    }
    r.review_by_dump = by_dump;
    let o = soup_door::reads::ReadOpts { node_type: Some("question".into()), state: Some("open".into()), limit: Some(QUESTIONS), max_chars: Some(HANDLE_CHARS), ..Default::default() };
    let q = soup_door::reads::nodes(t, &o).map_err(|e| e.to_string())?;
    r.open_questions = q["total"].as_u64().unwrap_or(0) as usize;
    r.questions = q["nodes"].as_array().into_iter().flatten().map(|n| (shown(n["id"].as_str().unwrap_or("")), shown(n["handle"].as_str().unwrap_or("")))).collect();
    // The dumps store.
    if soup_door::dumps::exists(c) {
        let d = soup_door::dumps::counts(c).map_err(|e| e.to_string())?;
        let mut states: Vec<(String, usize)> = d["by_state"].as_object().into_iter().flatten().map(|(k, v)| (shown(k), v.as_u64().unwrap_or(0) as usize)).collect();
        states.sort_by_key(|(k, _)| state_order(k));
        r.dumps = Some((d["total"].as_u64().unwrap_or(0) as usize, states));
    }
    // The last writes and dumps, from the change feed.
    let (head, dumps_head) = counters(&r.cursor);
    let since = soup_door::cursor::cursor(c, head.saturating_sub(RECENT as u64), dumps_head.saturating_sub(RECENT as u64));
    let feed = soup_door::changes::changes_detailed(t, Some(&since), Some(RECENT), true).map_err(|e| e.to_string())?;
    let mut recent: Vec<Change> = Vec::new();
    for ch in feed["changes"].as_array().into_iter().flatten() {
        let ids = ch["ids"].as_array().cloned().unwrap_or_default();
        let count = ch["count"].as_u64().unwrap_or(ids.len() as u64) as usize;
        let first = ids.first().map(|i| {
            let h = i["handle"].as_str().map(|h| format!(" {}", crop(&shown(h), 60))).unwrap_or_default();
            format!("{}{h}", shown(i["id"].as_str().unwrap_or("")))
        });
        let what = match (first, count) {
            (None, _) => String::new(),
            (Some(f), n) if n > 1 => format!("{f} (+{} more)", n - 1),
            (Some(f), _) => f,
        };
        recent.push(Change { at: s(&ch["at"]), op: s(&ch["op"]), what, by: writer(&ch["writer"]).or_else(|| ch["by"].as_str().map(shown)) });
    }
    recent.extend(dump_rows(feed["dumps"].as_array().map(Vec::as_slice).unwrap_or(&[])));
    recent.sort_by(|a, b| b.at.cmp(&a.at));
    recent.truncate(RECENT);
    r.recent = recent;
    Ok(())
}

/// Who made a write, from the feed's `writer` (`detail`): a thread, a
/// ripple's run, or the machinery's operation.
fn writer(w: &Value) -> Option<String> {
    match w["class"].as_str()? {
        "agent" => w["thread"].as_str().map(shown),
        "ripple" => Some(format!("ripple run {}", s(&w["run_id"]))),
        "core_mechanical" => Some(s(&w["operation"])),
        other => Some(shown(other)),
    }
}

/// The change feed's dump entries as rows: a receipt (`op: dump`) is
/// `received`, a later write to a dump (`op: update`) is `changed`. The feed
/// gives a dump's CURRENT state on each entry, so the state is drawn only on
/// a dump's newest entry when that is a change (the state it changed to),
/// never on an older one.
pub fn dump_rows(feed: &[Value]) -> Vec<Change> {
    let newest = |id: &str| feed.iter().filter(|d| d["id"].as_str() == Some(id)).filter_map(|d| d["seq"].as_u64()).max();
    feed.iter()
        .map(|d| {
            let id = d["id"].as_str().unwrap_or("");
            let receipt = d["op"].as_str() == Some("dump");
            let mut what = format!("{} {}", s(&d["id"]), s(&d["kind"]));
            if !receipt && d["seq"].as_u64() == newest(id) && d["state"].is_string() {
                what.push_str(&format!(", now {}", s(&d["state"])));
            }
            Change { at: s(&d["at"]), op: if receipt { "received".into() } else { "changed".into() }, what, by: None }
        })
        .collect()
}

/// A JSON string field, scrubbed (empty when absent).
fn s(v: &Value) -> String {
    v.as_str().map(shown).unwrap_or_default()
}

/// The two counters of a cursor `v1.<instance>.<soup>.<dumps>`.
fn counters(cursor: &str) -> (u64, u64) {
    let p: Vec<&str> = cursor.split('.').collect();
    let n = |i: usize| p.get(i).and_then(|x| x.parse().ok()).unwrap_or(0);
    (n(2), n(3))
}

/// A dump's states in the order a dump goes through them.
fn state_order(s: &str) -> usize {
    ["received", "processing", "processed", "failed", "removed"].iter().position(|x| *x == s).unwrap_or(99)
}

// ── the page ──────────────────────────────────────────────────────────────

/// What the tab draws: its lines, the line range of each selectable row,
/// and the rows that are band heads (⌥↑ ⌥↓ go between them).
pub struct SView {
    pub lines: Vec<Line<'static>>,
    pub items: Vec<Range<usize>>,
    pub heads: Vec<usize>,
}

/// A time from a store, in local time: `2026-11-24 20:31`.
fn when(at: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(at) {
        Ok(t) => t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
        Err(_) => at.to_string(),
    }
}

struct Page {
    lines: Vec<Line<'static>>,
    items: Vec<Range<usize>>,
    heads: Vec<usize>,
    width: usize,
}

impl Page {
    fn head(&mut self, depth: usize, name: &str, meta: Vec<Span<'static>>) {
        self.heads.push(self.items.len());
        let line = look::fixed_band_line(depth, vec![look::name(name.to_string())], look::meta(meta), self.width);
        self.push(line);
    }
    fn row(&mut self, depth: usize, spans: Vec<Span<'static>>) {
        let mut v = vec![Span::raw("  ".repeat(depth + 1))];
        v.extend(spans);
        let line = Line::from(look::fit_spans(v, self.width));
        self.push(line);
    }
    fn push(&mut self, line: Line<'static>) {
        let at = self.lines.len();
        self.lines.push(line);
        self.items.push(at..at + 1);
    }
    fn blank(&mut self) {
        self.lines.push(Line::default());
    }
}

fn plain(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), palette::base())
}

fn muted(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), palette::muted())
}

/// The tab as it is drawn `width` columns wide.
pub fn view(sum: &Summary, width: usize) -> SView {
    let mut p = Page { lines: Vec::new(), items: Vec::new(), heads: Vec::new(), width };
    match &sum.shown {
        None => p.row(0, vec![muted("reading the soups…")]),
        Some(a) => {
            if let Some(why) = &a.problem {
                p.row(0, vec![Span::styled(why.clone(), palette::red())]);
            }
            if a.cauldrons.is_empty() && a.problem.is_none() {
                p.row(0, vec![muted(format!("environment `{}` has no cauldron", shown(&a.env)))]);
            }
            for (i, r) in a.cauldrons.iter().enumerate() {
                if i > 0 {
                    p.blank();
                }
                cauldron(&mut p, r);
            }
        }
    }
    SView { lines: p.lines, items: p.items, heads: p.heads }
}

fn cauldron(p: &mut Page, r: &Recap) {
    let meta = if let Some(why) = &r.problem {
        vec![look::word(why.clone(), Tone::Bad)]
    } else {
        vec![
            look::seg("", look::noun(r.records, "record"), "", Tone::Plain),
            look::seg("", look::noun(r.regions, "region"), "", Tone::Plain),
            look::seg("", look::noun(r.clusters, "cluster"), "", Tone::Plain),
        ]
    };
    p.head(0, &r.name, meta);
    if r.problem.is_some() {
        return;
    }
    // Waiting on you.
    let tone = |n: usize| if n > 0 { Tone::Warn } else { Tone::Plain };
    p.head(1, "Waiting on you", vec![
        look::seg("", r.review, "to review", tone(r.review)),
        look::seg("", r.open_questions, if r.open_questions == 1 { "open question" } else { "open questions" }, tone(r.open_questions)),
    ]);
    if r.review > 0 {
        let from: Vec<String> = r.review_by_dump.iter().map(|(d, n)| format!("{} {n}", d.as_deref().unwrap_or("no dump"))).collect();
        p.row(1, vec![plain(format!("{} to review", look::noun(r.review, "record"))), muted(format!("  {}", from.join(" · ")))]);
    }
    for (id, h) in &r.questions {
        p.row(1, vec![Span::styled(format!("{id:<8}"), palette::code()), plain(crop(h, HANDLE_CHARS))]);
    }
    if r.open_questions > r.questions.len() {
        p.row(1, vec![muted(format!("{} more", r.open_questions - r.questions.len()))]);
    }
    // Dumps.
    let dmeta = match &r.dumps {
        None => vec![look::seg("", "0", "dumps", Tone::Plain)],
        Some((total, states)) => {
            let mut v = vec![look::seg("", look::noun(*total, "dump"), "", Tone::Plain)];
            v.extend(states.iter().map(|(s, n)| look::seg("", n, s, if s == "received" || s == "failed" { if s == "failed" { Tone::Bad } else { Tone::Warn } } else { Tone::Plain })));
            v
        }
    };
    p.head(1, "Dumps", dmeta);
    // Ripples.
    p.head(1, "Ripples", vec![
        look::seg("", r.runs.len(), if r.runs.len() == 1 { "run live" } else { "runs live" }, if r.runs.is_empty() { Tone::Plain } else { Tone::Good }),
        look::seg("", look::noun(r.locks.len(), "region lock"), "", Tone::Plain),
    ]);
    if let Some(why) = &r.ripples_problem {
        p.row(1, vec![Span::styled(why.clone(), palette::red())]);
    }
    for run in &r.runs {
        p.row(1, vec![plain(format!("run {}", run.run)), muted(format!("  {}  {} at {}", run.dump, run.last_event, when(&run.last_at)))]);
    }
    for l in &r.locks {
        let by = match &l.dump {
            Some(d) => format!("run {} ({d})", l.run),
            None => format!("run {}", l.run),
        };
        p.row(1, vec![Span::styled(format!("{:<8}", l.region), palette::code()), plain(format!("{} lock, {by}", l.mode)), muted(format!("  until {}", when(&l.until)))]);
    }
    // In the soup.
    p.head(1, "In the soup", vec![look::seg("", look::noun(r.by_type.len(), "type"), "", Tone::Plain)]);
    let tw = r.by_type.iter().map(|(t, _)| t.chars().count()).max().unwrap_or(0);
    for (ty, states) in &r.by_type {
        let total: usize = states.iter().map(|(_, n)| n).sum();
        let parts: Vec<String> = states.iter().filter(|(s, _)| !s.is_empty()).map(|(s, n)| format!("{n} {s}")).collect();
        let tail = if parts.is_empty() { String::new() } else { format!("  {}", parts.join(" · ")) };
        p.row(1, vec![plain(format!("{ty:<tw$}  {total:>5}")), muted(tail)]);
    }
    // Recent changes.
    p.head(1, "Recent changes", vec![look::word(r.cursor.clone(), Tone::Plain)]);
    for c in &r.recent {
        let by = c.by.as_deref().map(|b| format!("  by {b}")).unwrap_or_default();
        p.row(1, vec![muted(format!("{}  ", when(&c.at))), plain(format!("{:<8} {}", c.op, c.what)), muted(by)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_read_both_parts_of_a_cursor() {
        assert_eq!(counters("v1.inst.12.3"), (12, 3));
        assert_eq!(counters("v1.inst.12"), (12, 0));
        assert_eq!(counters("junk"), (0, 0));
    }

    #[test]
    fn a_handle_with_controls_is_drawn_escaped() {
        let r = Recap {
            name: "kb".into(),
            questions: vec![("Q-1".into(), shown("evil\u{1b}[2Jtext\u{202e}"))],
            open_questions: 1,
            cursor: "v1.x.1.0".into(),
            ..Recap::default()
        };
        let sum = Summary { shown: Some(Answer { env: "e".into(), cauldrons: vec![r], problem: None }), ..Summary::default() };
        let v = view(&sum, 100);
        let text: String = v.lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.to_string())).collect();
        assert!(!text.chars().any(|c| c.is_control()), "no control character reaches the frame: {text:?}");
        assert!(text.contains("\\u{1B}[2Jtext\\u{202E}"), "{text}");
        assert_eq!(v.items.len(), v.lines.iter().filter(|l| !l.spans.is_empty()).count());
    }

    /// A dump's receipt is drawn as a receipt, a later write
    /// to it as a change, and its state (the feed gives only the current
    /// one) only on its newest row, never on an older one.
    #[test]
    fn dump_rows_say_what_the_feed_says_and_date_no_state_back() {
        let feed = vec![
            serde_json::json!({"seq": 3, "at": "2026-11-24T21:30:00Z", "op": "dump", "id": "DM-3", "kind": "text", "state": "processed"}),
            serde_json::json!({"seq": 4, "at": "2026-11-24T21:31:00Z", "op": "update", "id": "DM-3", "kind": "text", "state": "processed"}),
            serde_json::json!({"seq": 5, "at": "2026-11-24T21:32:00Z", "op": "dump", "id": "DM-4", "kind": "session", "state": "received"}),
        ];
        let rows = dump_rows(&feed);
        assert_eq!(rows.iter().map(|r| (r.op.as_str(), r.what.as_str())).collect::<Vec<_>>(), [
            ("received", "DM-3 text"),
            ("changed", "DM-3 text, now processed"),
            ("received", "DM-4 session"),
        ]);
    }

    #[test]
    fn nothing_is_drawn_before_the_first_answer_but_the_reading_row() {
        let v = view(&Summary::default(), 80);
        assert_eq!(v.items.len(), 1);
    }
}
