//! **THE ENVIRONMENT'S REAL SOUPS, ON THE CAULDRON TAB, READ-ONLY.**
//!
//! The tab's clusters (the SURFACE: `store::load_soup`) are this face's own
//! files. A cauldron's soup is not: `cauldron soup`, the MCP door and the
//! ripples write it, under `<env>/cauldrons/<name>/soup`. This module shows
//! those soups beside the surface, in their own section of the sidebar
//! (`Soups, read-only`), and never mixes the two.
//!
//! - **Reads go through the soup's own read library**, `soup_door`: the same
//!   calls `cauldron soup regions | nodes | get` print and the `mcp` service
//!   answers its reads with. They open the soup with connections that cannot
//!   write. While a writer (the `mcp` service) holds a soup, they read
//!   through its log under SQLite's own locking, so they see exactly what it
//!   committed; with no writer, they read a private, checked copy (0.1.16).
//!   This is the owner's own local read, as `cauldron soup nodes` at a shell
//!   is: it does not go through the MCP door, it is not subject to MCP grants,
//!   and it neither reads nor changes any grant.
//! - **Nothing here runs on the render thread.** Every read runs on one
//!   worker thread this module owns. The face sends it an [`Ask`] (a
//!   non-blocking send) and takes what it answers with `try_recv` on the
//!   face's tick ([`Soups::drain`]); it never waits.
//! - **The face holds no copy of a soup's truth.** It holds the names of the
//!   environment's cauldrons, the clusters of the cauldrons opened in the
//!   sidebar, and ONE window of the selected list: the rows it draws, and a
//!   few either side ([`soup_door::reads::span`]). Moving past the window
//!   asks for the next one.
//! - **Refreshes come from the change feed or on demand.** While a soup is
//!   selected, the worker reads its change cursor
//!   ([`soup_door::cursor::now`]: two counters, not the soup) every
//!   [`WATCH_EVERY`]; when it moves, the shown window and the cluster list
//!   are asked again. `r` asks again at once. Nothing reads a whole soup on a
//!   timer.
//! - **Ids are the soup's own**: a record is `D-12`, a cluster `CL-3`, keyed
//!   in the face by its cauldron's NAME (`kb/CL-3`), never by a position, so
//!   adding or removing a cauldron moves no other cauldron's ids.
//! - **Read-only.** No `+`, rename, move, delete, seeding or bucket quote acts
//!   on a soup row; they say why instead ([`READ_ONLY`]).
//! - **Review state is shown.** A record a ripple wrote that nobody reviewed
//!   is marked `unreviewed`, one the owner rejected `rejected`, one approved
//!   `approved`; a record no ripple wrote carries no mark (nobody had to
//!   review it). Dumps are not records and are not listed.

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;
use tui_render::palette;

use crate::cauldron::app::{App, Focus, Hit};
use crate::cauldron::look;
use crate::cauldron::view::{crop, display_width, wrap_plain};

/// How often the worker reads the selected soup's change cursor, and the
/// environment's list of cauldrons (a directory listing).
pub const WATCH_EVERY: Duration = Duration::from_secs(2);

/// What a write on a soup row says.
pub const READ_ONLY: &str = "the soups are read-only here: they are written through `cauldron soup`, the MCP tools and the ripples, and reviewed with `cauldron ripples review`";

/// What the bucket says on a soup's page, where it is not offered.
pub const NO_BUCKET: &str = "the bucket is not used on a soup's page: what it dumps goes to the surface's clusters, never to a soup; select a cluster under Clusters to write in it";

/// The longest text field a listing carries (the rest is cut, and `Enter`
/// reads the whole record).
const LIST_CHARS: usize = 200;
/// The longest text field an opened record carries.
const RECORD_CHARS: usize = 8000;

/// A row of the sidebar's soups section, by stable key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Sel {
    /// A cauldron of the environment, by name.
    Cauldron(String),
    /// A cluster of a cauldron's soup: the cauldron's name, the cluster's id.
    Cluster(String, String),
}

impl Sel {
    pub fn cauldron(&self) -> &str {
        match self {
            Sel::Cauldron(c) | Sel::Cluster(c, _) => c,
        }
    }
    /// The key the face shows and keeps: `kb`, `kb/CL-3`.
    pub fn key(&self) -> String {
        match self {
            Sel::Cauldron(c) => c.clone(),
            Sel::Cluster(c, id) => format!("{c}/{id}"),
        }
    }
}

/// One cauldron of the environment, as the list read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CauldronRow {
    pub name: String,
    /// Its soup exists (`<soup>/spine.db`).
    pub has_soup: bool,
}

/// One cluster of a soup (`soup_door::clusters::listed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoupCluster {
    pub id: String,
    pub handle: String,
    pub boundary: String,
    pub regions: Vec<String>,
}

/// A record's review state, as the reads mark it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    /// No ripple wrote it: nothing to review.
    None,
    /// A ripple wrote it and nobody approved or rejected it yet.
    Unreviewed,
    /// The owner (or an agent the owner allowed) approved it.
    Approved,
    /// The owner rejected it: kept, never deleted.
    Rejected,
}

impl Review {
    fn of(v: &Value) -> Review {
        if v["rejected"] == Value::Bool(true) {
            Review::Rejected
        } else if v["unreviewed"] == Value::Bool(true) {
            Review::Unreviewed
        } else if v.get("decided_by").is_some() {
            Review::Approved
        } else {
            Review::None
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Review::None => "",
            Review::Unreviewed => "unreviewed",
            Review::Approved => "approved",
            Review::Rejected => "rejected",
        }
    }
    fn style(self) -> Style {
        match self {
            Review::None => palette::muted(),
            Review::Unreviewed => palette::amber(),
            Review::Approved => palette::green(),
            Review::Rejected => palette::red(),
        }
    }
}

/// One listed record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRow {
    pub id: String,
    pub ty: String,
    pub state: Option<String>,
    pub handle: String,
    pub review: Review,
}

/// One window of a list, as [`soup_door::reads::span`] answered it.
#[derive(Debug, Clone)]
pub struct Window {
    pub offset: usize,
    pub total: usize,
    pub unreviewed: usize,
    pub rejected: usize,
    pub superseded_hidden: usize,
    pub rows: Vec<RecordRow>,
    /// How long the worker took to read it.
    pub took: Duration,
    /// Asked again (`r`, or the soup moved): still drawn (marked) until the
    /// new one comes, but it no longer covers anything.
    pub stale: bool,
    /// Where the record the face asked to keep (its selection, by id) is in
    /// the list now; `None` when it is no longer listed or none was asked.
    pub focus: Option<usize>,
    /// The id that was asked to keep.
    pub kept: Option<String>,
}

impl Window {
    fn from(doc: &Value, took: Duration) -> Window {
        let n = |k: &str| doc[k].as_u64().unwrap_or(0) as usize;
        let rows = doc["nodes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| RecordRow {
                        id: v["id"].as_str().unwrap_or("").to_string(),
                        ty: v["type"].as_str().unwrap_or("").to_string(),
                        state: v["state"].as_str().map(str::to_string),
                        handle: v["handle"].as_str().unwrap_or("").replace('\n', " "),
                        review: Review::of(v),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Window { offset: n("offset"), total: n("total"), unreviewed: n("unreviewed"), rejected: n("rejected"), superseded_hidden: n("superseded_hidden"), rows, took, stale: false, focus: None, kept: None }
    }
    fn covers(&self, from: usize, to: usize) -> bool {
        if self.stale {
            return false;
        }
        let end = self.offset + self.rows.len();
        from >= self.offset && (to <= end || end >= self.total)
    }
    /// Whether row `i` of the list is in this window.
    pub fn covers_row(&self, i: usize) -> bool {
        self.row(i).is_some()
    }
    fn row(&self, i: usize) -> Option<&RecordRow> {
        i.checked_sub(self.offset).and_then(|j| self.rows.get(j))
    }
}

/// What the face asks the worker.
#[derive(Debug, Clone)]
pub enum Ask {
    /// The environment's cauldrons.
    List,
    /// One cauldron's clusters.
    Clusters(String),
    /// A window of a cauldron's records (in `regions`, when any). `fresh`:
    /// the list's order is built again first (the soup moved, or `r`);
    /// `keep`: the selected record, whose place the answer says.
    Span { seq: u64, cauldron: String, regions: Vec<String>, offset: usize, limit: usize, fresh: bool, keep: Option<String> },
    /// One record, whole.
    Get { seq: u64, cauldron: String, id: String },
    /// The cauldron whose change cursor to watch (none: only the list).
    Watch(Option<String>),
}

/// What the worker answers.
#[derive(Debug)]
pub enum Got {
    /// The cauldrons; `asked` false when the worker saw them change.
    List { asked: bool, list: Result<Vec<CauldronRow>, String> },
    Clusters(String, Result<Vec<SoupCluster>, String>),
    Span(u64, Result<Window, String>),
    Get(u64, Result<Value, String>),
    /// The watched cauldron's soup moved (a write landed).
    Moved(String),
}

/// The selected row's page.
#[derive(Debug, Default)]
pub struct Page {
    /// The window held, if any.
    pub window: Option<Window>,
    /// The window asked for and not yet answered: `(seq, offset, limit)`.
    pub asked: Option<(u64, usize, usize)>,
    pub error: Option<String>,
    /// The selected record's position in the list, and (once its row was
    /// read) its id: the id is what the selection IS. When the list moves
    /// (a write landed above it), the next window says where that id is
    /// now and `item` follows it.
    pub item: usize,
    pub selected_id: Option<String>,
    /// Said on the page when the selected record is no longer listed.
    pub lost: Option<String>,
    /// The first record row drawn.
    pub top: usize,
    /// The opened record: asked (`seq`), then read.
    pub open: Option<(u64, String, Option<Result<Value, String>>)>,
    pub open_scroll: usize,
    /// When the window shown was read.
    pub read_at: Option<chrono::DateTime<chrono::Local>>,
    /// How many record rows the last draw had room for.
    pub drawn_h: usize,
}

/// The soups section's whole state.
#[derive(Default)]
pub struct Soups {
    tx: Option<mpsc::Sender<Ask>>,
    rx: Option<mpsc::Receiver<Got>>,
    /// The environment's cauldrons: none until the first list is read.
    pub cauldrons: Option<Result<Vec<CauldronRow>, String>>,
    /// Each opened cauldron's clusters, by its name.
    pub clusters: HashMap<String, Result<Vec<SoupCluster>, String>>,
    /// The cauldrons opened in the sidebar, by name.
    pub expanded: BTreeSet<String>,
    /// The selected soup row; none while a surface row is selected.
    pub at: Option<Sel>,
    pub page: Page,
    seq: u64,
    /// Asks sent and not yet answered.
    pending: usize,
    /// Every read the worker answered, how long it took (newest last, at
    /// most 64): what `soup:` measurements report.
    pub took: Vec<Duration>,
    watching: Option<String>,
    /// The newest window asked: the worker stops building an older one.
    latest: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The next window asked rebuilds the list's order (the soup moved).
    fresh: bool,
    /// What the face should say once (a selected cauldron went away).
    pub notice: Option<String>,
}

impl std::fmt::Debug for Soups {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Soups").field("cauldrons", &self.cauldrons).field("at", &self.at).field("pending", &self.pending).finish()
    }
}

impl Soups {
    /// The worker, started once, for environment `env`.
    pub fn start(&mut self, env: &env::Environment) {
        if self.tx.is_some() {
            return;
        }
        let (atx, arx) = mpsc::channel::<Ask>();
        let (gtx, grx) = mpsc::channel::<Got>();
        let env = env.clone();
        let latest = self.latest.clone();
        let spawned = std::thread::Builder::new().name("soup-reads".into()).spawn(move || worker(env, arx, gtx, latest));
        match spawned {
            Ok(_) => {
                self.tx = Some(atx);
                self.rx = Some(grx);
                self.send(Ask::List);
            }
            Err(e) => self.cauldrons = Some(Err(format!("the soups' reader did not start: {e}"))),
        }
    }

    pub fn is_started(&self) -> bool {
        self.tx.is_some()
    }

    /// Whether a read is still outstanding.
    pub fn busy(&self) -> bool {
        self.pending > 0
    }

    fn send(&mut self, ask: Ask) {
        if let Some(tx) = &self.tx {
            let counts = !matches!(ask, Ask::Watch(_));
            if tx.send(ask).is_ok() && counts {
                self.pending += 1;
            }
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// The sidebar's soup rows, in order.
    pub fn rows(&self) -> Vec<Sel> {
        let mut out = Vec::new();
        if let Some(Ok(list)) = &self.cauldrons {
            for c in list {
                out.push(Sel::Cauldron(c.name.clone()));
                if self.expanded.contains(&c.name) {
                    if let Some(Ok(cl)) = self.clusters.get(&c.name) {
                        out.extend(cl.iter().map(|k| Sel::Cluster(c.name.clone(), k.id.clone())));
                    }
                }
            }
        }
        out
    }

    pub fn cluster(&self, c: &str, id: &str) -> Option<&SoupCluster> {
        self.clusters.get(c).and_then(|r| r.as_ref().ok()).and_then(|l| l.iter().find(|k| k.id == id))
    }

    /// Select `sel`: a new page, and the worker watches its cauldron.
    pub fn select(&mut self, sel: Sel) {
        if self.at.as_ref() == Some(&sel) {
            return;
        }
        let c = sel.cauldron().to_string();
        self.at = Some(sel);
        self.page = Page::default();
        if self.watching.as_deref() != Some(&c) {
            self.watching = Some(c.clone());
            self.send(Ask::Watch(Some(c)));
        }
    }

    /// Leave the soups (a surface row is selected): nothing is watched.
    pub fn leave(&mut self) {
        self.at = None;
        self.page = Page::default();
        if self.watching.take().is_some() {
            self.send(Ask::Watch(None));
        }
    }

    pub fn toggle(&mut self, c: &str) {
        if !self.expanded.remove(c) {
            self.expanded.insert(c.to_string());
            if !self.clusters.contains_key(c) {
                self.send(Ask::Clusters(c.to_string()));
            }
        }
    }

    /// The regions the selected row's records are kept to: a cluster's
    /// claims, none for a whole cauldron.
    fn regions(&self) -> Vec<String> {
        match &self.at {
            Some(Sel::Cluster(c, id)) => self.cluster(c, id).map(|k| k.regions.clone()).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Ask for the window that holds rows `top .. top + h`, unless it is held
    /// or asked already. Called from the draw: a send, never a wait.
    pub fn want(&mut self, top: usize, h: usize) {
        let Some(sel) = self.at.clone() else { return };
        if let Sel::Cluster(c, id) = &sel {
            // A cluster's records are asked once its claims are known.
            if self.cluster(c, id).is_none() {
                return;
            }
        }
        let h = h.max(1);
        let to = top + h;
        if self.page.window.as_ref().is_some_and(|w| w.covers(top, to)) {
            return;
        }
        if let Some((_, o, l)) = self.page.asked {
            if top >= o && to <= o + l {
                return;
            }
        }
        // Rows either side, so a small move needs no read.
        let offset = top.saturating_sub(h);
        let limit = h * 3;
        let seq = self.next_seq();
        self.page.asked = Some((seq, offset, limit));
        self.latest.store(seq, std::sync::atomic::Ordering::SeqCst);
        let regions = self.regions();
        let fresh = std::mem::take(&mut self.fresh);
        let keep = self.page.selected_id.clone();
        self.send(Ask::Span { seq, cauldron: sel.cauldron().to_string(), regions, offset, limit, fresh, keep });
    }

    /// Read the selected page again (`r`, or the soup moved).
    pub fn reread(&mut self) {
        let Some(sel) = self.at.clone() else { return };
        self.page.asked = None;
        self.fresh = true;
        if let Some(w) = &mut self.page.window {
            w.stale = true;
        }
        self.send(Ask::Clusters(sel.cauldron().to_string()));
        // The window drawn last is asked again now, not at the next draw.
        if self.page.drawn_h > 0 {
            let (top, h) = (self.page.top, self.page.drawn_h);
            self.want(top, h);
        }
        if let Some((_, id, _)) = self.page.open.clone() {
            self.open_record(&id);
        }
    }

    /// The cauldron's list again (the soups section's header, `r` on it).
    pub fn relist(&mut self) {
        self.send(Ask::List);
    }

    pub fn open_record(&mut self, id: &str) {
        let Some(sel) = self.at.clone() else { return };
        let seq = self.next_seq();
        self.page.open = Some((seq, id.to_string(), None));
        self.page.open_scroll = 0;
        self.send(Ask::Get { seq, cauldron: sel.cauldron().to_string(), id: id.to_string() });
    }

    pub fn selected_record(&self) -> Option<&RecordRow> {
        self.page.window.as_ref().and_then(|w| w.row(self.page.item))
    }

    /// Move the selected record; false at an edge.
    pub fn item_move(&mut self, d: isize) -> bool {
        let total = self.page.window.as_ref().map_or(0, |w| w.total);
        if total == 0 {
            return false;
        }
        let to = (self.page.item as isize + d).clamp(0, total as isize - 1) as usize;
        let moved = to != self.page.item;
        self.select_item(to);
        moved
    }

    /// Select the record at position `i` (its id, once its row is read).
    pub fn select_item(&mut self, i: usize) {
        self.page.item = i;
        self.page.lost = None;
        self.page.selected_id = self.page.window.as_ref().filter(|w| !w.stale).and_then(|w| w.row(i)).map(|r| r.id.clone());
    }

    /// Take what the worker answered. Never waits. The number taken.
    pub fn drain(&mut self) -> usize {
        let Some(rx) = &self.rx else { return 0 };
        let mut got = Vec::new();
        while let Ok(g) = rx.try_recv() {
            got.push(g);
        }
        let n = got.len();
        for g in got {
            self.take(g);
        }
        n
    }

    fn take(&mut self, g: Got) {
        if !matches!(g, Got::Moved(_) | Got::List { asked: false, .. }) {
            self.pending = self.pending.saturating_sub(1);
        }
        match g {
            Got::List { list: r, .. } => {
                if let Ok(list) = &r {
                    // A cauldron removed: its rows go, and so does a
                    // selection on it.
                    let names: BTreeSet<&str> = list.iter().map(|c| c.name.as_str()).collect();
                    self.clusters.retain(|k, _| names.contains(k.as_str()));
                    self.expanded.retain(|k| names.contains(k.as_str()));
                    if let Some(gone) = self.at.as_ref().map(|s| s.cauldron().to_string()).filter(|c| !names.contains(c.as_str())) {
                        self.at = None;
                        self.page = Page::default();
                        self.notice = Some(format!("cauldron `{gone}` is no longer in this environment (renamed or removed): its soup's page is closed"));
                    }
                }
                self.cauldrons = Some(r);
            }
            Got::Clusters(c, r) => {
                self.clusters.insert(c, r);
            }
            Got::Span(seq, r) => {
                if self.page.asked.is_some_and(|(s, _, _)| s == seq) {
                    self.page.asked = None;
                    match r {
                        Ok(w) => {
                            self.took_one(w.took);
                            let kept = w.kept.clone();
                            let focus = w.focus;
                            self.page.window = Some(w);
                            self.page.error = None;
                            self.page.read_at = Some(chrono::Local::now());
                            self.follow(kept, focus);
                        }
                        Err(e) => self.page.error = Some(e),
                    }
                }
            }
            Got::Get(seq, r) => {
                if let Some((s, _, slot)) = &mut self.page.open {
                    if *s == seq {
                        *slot = Some(r);
                    }
                }
            }
            Got::Moved(c) => {
                if self.at.as_ref().is_some_and(|s| s.cauldron() == c) {
                    self.reread();
                } else if self.expanded.contains(&c) {
                    self.send(Ask::Clusters(c));
                }
            }
        }
    }

    /// After a window: the selection follows its record's id (the list
    /// moved under it), or says it is gone; a selection not yet read takes
    /// its row's id.
    fn follow(&mut self, kept: Option<String>, focus: Option<usize>) {
        let Some(w) = &self.page.window else { return };
        let total = w.total;
        match (kept, focus) {
            (Some(id), Some(pos)) if self.page.selected_id.as_deref() == Some(id.as_str()) => {
                if pos != self.page.item {
                    // The view stays where it was (new records above come
                    // into it); the draw scrolls only if the record would
                    // leave the screen.
                    self.page.item = pos;
                    // Its window may not hold it yet.
                    if self.page.drawn_h > 0 {
                        let (top, h) = (self.page.top, self.page.drawn_h);
                        self.want(top, h);
                    }
                }
            }
            (Some(id), None) if self.page.selected_id.as_deref() == Some(id.as_str()) => {
                self.page.lost = Some(format!("{id} is no longer listed (superseded or gone); the selection stays at its place"));
                self.page.selected_id = None;
            }
            _ => {}
        }
        if self.page.item >= total {
            self.page.item = total.saturating_sub(1);
        }
        if self.page.selected_id.is_none() && self.page.lost.is_none() {
            self.page.selected_id = self.page.window.as_ref().and_then(|w| w.row(self.page.item)).map(|r| r.id.clone());
        }
    }

    fn took_one(&mut self, d: Duration) {
        self.took.push(d);
        if self.took.len() > 64 {
            self.took.remove(0);
        }
    }
}

// ── the worker ────────────────────────────────────────────────────────────

/// The target `cauldron` of `env`, if it has a soup.
fn target(env: &env::Environment, cauldron: &str) -> Result<soup_door::Target, String> {
    let c = env.find_cauldron(cauldron).map_err(|e| format!("{e:#}"))?.ok_or_else(|| format!("there is no cauldron `{cauldron}` in environment `{}` now", env.name))?;
    if !c.soup().join(spine::spine_db::SPINE_FILE).is_file() {
        return Err(format!("cauldron `{cauldron}` has no soup yet"));
    }
    Ok(soup_door::Target { env: env.clone(), cauldron: c, resolved_from: None })
}

fn list(env: &env::Environment) -> Result<Vec<CauldronRow>, String> {
    let mut out: Vec<CauldronRow> = env
        .cauldrons()
        .map_err(|e| format!("{e:#}"))?
        .into_iter()
        .map(|c| (c.soup().join(spine::spine_db::SPINE_FILE).is_file(), c))
        // The implicit legacy cauldron is listed only when it has a soup:
        // this face's own directory (`tui/soup/`) is one of the marks the
        // environment reads it by, and a row for it would be a soup that
        // is not there.
        .filter(|(has, c)| *has || !c.is_legacy())
        .map(|(has_soup, c)| CauldronRow { has_soup, name: c.name })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn said(e: soup_door::Error) -> String {
    shown(&e.message)
}

/// Soup text as the face may lay it out: what `look::shown_char` allows
/// (newlines kept for a record's body, tabs as spaces). Applied once, where
/// a soup's answer enters the face, so widths and crops measure what will
/// be drawn; the frame's own scrub (`view::draw`) is the guard behind it.
fn shown(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    ").chars().filter(|&c| c == '\n' || crate::cauldron::look::shown_char(c)).collect()
}

/// Every string in `v`, [`shown`].
fn shown_json(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(shown(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(shown_json).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (shown(&k), shown_json(v))).collect()),
        other => other,
    }
}

/// The reads, one at a time, newest first: of several windows (or records)
/// asked while one was read, only the last is read.
fn worker(env: env::Environment, rx: mpsc::Receiver<Ask>, tx: mpsc::Sender<Got>, latest: std::sync::Arc<std::sync::atomic::AtomicU64>) {
    // The list's order, built once per (cauldron, regions) and soup state:
    // a window reads its own rows only (`soup_door::reads::span_window`).
    let mut index: Option<(String, Vec<String>, soup_door::reads::SpanIndex)> = None;
    let mut watching: Option<String> = None;
    let mut cursor: Option<String> = None;
    let mut listed: Option<Vec<CauldronRow>> = None;
    let mut looked = Instant::now();
    loop {
        let first = match rx.recv_timeout(WATCH_EVERY.saturating_sub(looked.elapsed())) {
            Ok(a) => Some(a),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let mut asks: Vec<Ask> = first.into_iter().collect();
        while let Ok(a) = rx.try_recv() {
            asks.push(a);
        }
        // Coalesce: the last window and the last record win; the others are
        // answered as superseded (so the face's count of asks stays true).
        let last_span = asks.iter().rposition(|a| matches!(a, Ask::Span { .. }));
        let last_get = asks.iter().rposition(|a| matches!(a, Ask::Get { .. }));
        let mut lists = 0usize;
        // One read per cauldron's clusters per batch; a repeat is answered
        // with the same.
        let mut read_clusters: HashMap<String, Result<Vec<SoupCluster>, String>> = HashMap::new();
        for (i, a) in asks.into_iter().enumerate() {
            let got = match a {
                Ask::Watch(w) => {
                    if w != watching {
                        // The baseline is read NOW, before any window this
                        // batch reads: a write that lands after it is seen as
                        // a move (at worst one extra read), and one before it
                        // is in the window.
                        cursor = w.as_ref().and_then(|c| target(&env, c).ok()).and_then(|t| soup_door::cursor::now(&t.cauldron).ok());
                        watching = w;
                    }
                    continue;
                }
                Ask::List => {
                    lists += 1;
                    let r = list(&env);
                    listed = r.as_ref().ok().cloned();
                    Got::List { asked: true, list: r }
                }
                Ask::Clusters(c) => {
                    let r = read_clusters
                        .entry(c.clone())
                        .or_insert_with(|| {
                            target(&env, &c).and_then(|t| soup_door::clusters::listed(&t.cauldron).map_err(said)).map(|l| {
                                l.into_iter().map(|k| SoupCluster { id: shown(&k.id), handle: shown(&k.handle).replace('\n', " "), boundary: shown(&k.boundary), regions: k.regions.iter().map(|r| shown(r)).collect() }).collect()
                            })
                        })
                        .clone();
                    Got::Clusters(c, r)
                }
                Ask::Span { seq, .. } if Some(i) != last_span => Got::Span(seq, Err("superseded".into())),
                Ask::Span { seq, cauldron, regions, offset, limit, fresh, keep } => {
                    let t0 = Instant::now();
                    let o = soup_door::reads::ReadOpts { include_rejected: true, ..Default::default() };
                    // A newer window was asked meanwhile: this one is
                    // cancelled, between the index's queries too.
                    let cancelled = || latest.load(std::sync::atomic::Ordering::SeqCst) != seq;
                    let r = target(&env, &cauldron).and_then(|t| {
                        let held = index.as_ref().is_some_and(|(c, rs, _)| c == &cauldron && rs == &regions) && !fresh;
                        if !held {
                            index = None;
                            let i = soup_door::reads::span_index(&t, &o, &regions, &cancelled).map_err(said)?;
                            index = Some((cauldron.clone(), regions.clone(), i));
                        }
                        let (_, _, i) = index.as_ref().expect("just built");
                        let doc = shown_json(soup_door::reads::span_window(&t, i, offset, limit, Some(LIST_CHARS)).map_err(said)?);
                        let mut w = Window::from(&doc, t0.elapsed());
                        w.focus = keep.as_deref().and_then(|k| i.position(k));
                        w.kept = keep.clone();
                        Ok(w)
                    });
                    Got::Span(seq, r)
                }
                Ask::Get { seq, .. } if Some(i) != last_get => Got::Get(seq, Err("superseded".into())),
                Ask::Get { seq, cauldron, id } => {
                    let o = soup_door::reads::ReadOpts { max_chars: Some(RECORD_CHARS), ..Default::default() };
                    let r = target(&env, &cauldron).and_then(|t| soup_door::reads::get(&t, std::slice::from_ref(&id), &o).map_err(said));
                    Got::Get(seq, r.map(shown_json))
                }
            };
            if tx.send(got).is_err() {
                return;
            }
        }
        if looked.elapsed() >= WATCH_EVERY {
            looked = Instant::now();
            // The environment's cauldrons, when they changed.
            if lists == 0 {
                if let Ok(now) = list(&env) {
                    if listed.as_ref() != Some(&now) {
                        listed = Some(now.clone());
                        if tx.send(Got::List { asked: false, list: Ok(now) }).is_err() {
                            return;
                        }
                    }
                }
            }
            // The watched soup's change cursor.
            if let Some(c) = &watching {
                if let Ok(t) = target(&env, c) {
                    if let Ok(now) = soup_door::cursor::now(&t.cauldron) {
                        if cursor.as_ref() != Some(&now) {
                            // The order is the old soup's: built again on the next ask.
                            index = None;
                            if tx.send(Got::Moved(c.clone())).is_err() {
                                return;
                            }
                        }
                        cursor = Some(now);
                    }
                }
            }
        }
    }
}

// ── the sidebar's section ─────────────────────────────────────────────────

/// The header of the soups section in the sidebar.
pub const HEADER: &str = " Soups, read-only";

/// The sidebar's soups section, `rows` lines of it from line `first` of the
/// section (its line, its header, then its rows), drawn into `out` with
/// their hits from `y`. Returns the selected row's y, if drawn.
pub fn sidebar_lines(app: &mut App, area: Rect, y0: u16, first: usize, room: usize, out: &mut Vec<Line<'static>>) -> Option<u16> {
    let w = area.width.saturating_sub(1) as usize;
    let rows = app.soups.rows();
    let mut sel_y = None;
    let mut lines: Vec<(Line<'static>, Option<Hit>)> = Vec::new();
    lines.push((Line::from(Span::styled("─".repeat(w), palette::muted())), None));
    let state = match &app.soups.cauldrons {
        None => "reading…".to_string(),
        Some(Err(_)) => "unreadable".to_string(),
        Some(Ok(l)) if l.is_empty() => "none".to_string(),
        Some(Ok(_)) => String::new(),
    };
    let head = crop(HEADER, w.saturating_sub(display_width(&state) + 1));
    let pad = w.saturating_sub(display_width(&head) + display_width(&state) + 1);
    lines.push((Line::from(vec![Span::styled(head, palette::header()), Span::raw(" ".repeat(pad)), Span::styled(state, palette::muted())]), Some(Hit::SoupHead)));
    for (i, r) in rows.iter().enumerate() {
        let (left, bold, note) = match r {
            Sel::Cauldron(c) => {
                let marker = if app.soups.expanded.contains(c) { "▾" } else { "▸" };
                let soupless = app.soups.cauldrons.as_ref().and_then(|x| x.as_ref().ok()).and_then(|l| l.iter().find(|x| &x.name == c)).is_some_and(|x| !x.has_soup);
                (format!(" {marker} {c}"), true, if soupless { "no soup" } else { "" })
            }
            Sel::Cluster(c, id) => {
                let name = app.soups.cluster(c, id).map(|k| k.handle.clone()).unwrap_or_default();
                (format!("   · {name}"), false, "")
            }
        };
        let left = crop(&left, w.saturating_sub(display_width(note) + 2));
        let pad = w.saturating_sub(display_width(&left) + display_width(note) + 1);
        let base = if bold { palette::ink().add_modifier(Modifier::BOLD) } else { palette::ink2() };
        lines.push((Line::from(vec![Span::styled(left, base), Span::raw(" ".repeat(pad)), Span::styled(note.to_string(), palette::muted()), Span::raw(" ")]), Some(Hit::SoupRow(i))));
    }
    let mut y = y0;
    for (line, hit) in lines.into_iter().skip(first).take(room) {
        if let Some(h) = hit {
            app.hits.push((Rect { x: area.x, y, width: w as u16, height: 1 }, h));
            if let Hit::SoupRow(i) = h {
                if app.soups.at.as_ref() == rows.get(i) && app.soups.at.is_some() {
                    sel_y = Some(y);
                }
            }
        }
        out.push(line);
        y += 1;
    }
    sel_y
}

/// How many sidebar lines the soups section takes: its line, its header
/// and its rows.
pub fn sidebar_len(app: &App) -> usize {
    2 + app.soups.rows().len()
}

// ── the page ──────────────────────────────────────────────────────────────

/// The selected soup row's page, read-only: what it is, its counts, then its
/// records, one window of them asked for as it is drawn.
pub fn draw_page(frame: &mut Frame, app: &mut App, area: Rect) {
    let Some(sel) = app.soups.at.clone() else { return };
    let w = area.width.saturating_sub(2) as usize;
    let x = area.x + 1;
    let mut head: Vec<Line<'static>> = Vec::new();
    let title = match &sel {
        Sel::Cauldron(c) => c.clone(),
        Sel::Cluster(c, id) => {
            let h = app.soups.cluster(c, id).map(|k| k.handle.clone()).unwrap_or_default();
            format!("{c} / {id} · {h}")
        }
    };
    head.push(Line::from(vec![
        Span::styled(crop(&title, w.saturating_sub(12)), palette::ink().add_modifier(Modifier::BOLD)),
        Span::styled("  read-only", palette::muted()),
    ]));
    if let Sel::Cluster(c, id) = &sel {
        if let Some(k) = app.soups.cluster(c, id).cloned() {
            for l in wrap_plain(&k.boundary, w.max(1)).into_iter().take(2) {
                head.push(Line::from(Span::styled(l, palette::ink2())));
            }
            let claims = if k.regions.is_empty() { "claims no region".to_string() } else { format!("claims {}", k.regions.join(" · ")) };
            head.push(Line::from(Span::styled(crop(&claims, w), palette::muted())));
        }
    }
    let counts = match (&app.soups.page.window, &app.soups.page.error) {
        (_, Some(e)) => Line::from(Span::styled(crop(&format!("not read: {e}"), w), palette::red())),
        (None, None) => Line::from(Span::styled("reading…", palette::muted())),
        (Some(win), None) => {
            // The count `cauldron soup nodes` prints (`total`, without the
            // rejected records), then the rejected ones, which are listed
            // here too.
            let n = win.total.saturating_sub(win.rejected);
            let mut s = vec![Span::styled(format!("{n} record{}", if n == 1 { "" } else { "s" }), palette::ink())];
            if win.unreviewed > 0 {
                s.push(Span::styled(format!(" · {} unreviewed", win.unreviewed), Review::Unreviewed.style()));
            }
            if win.rejected > 0 {
                s.push(Span::styled(format!(" · {} rejected, listed too", win.rejected), Review::Rejected.style()));
            }
            if app.soups.page.asked.is_some() {
                s.push(Span::styled(" · reading…", palette::amber()));
            }
            if win.superseded_hidden > 0 {
                s.push(Span::styled(format!(" · {} superseded, not listed", win.superseded_hidden), palette::muted()));
            }
            Line::from(s)
        }
    };
    head.push(counts);
    if let Some(l) = &app.soups.page.lost {
        head.push(Line::from(Span::styled(crop(l, w), palette::amber())));
    }
    if matches!(sel, Sel::Cauldron(_)) {
        head.push(Line::from(Span::styled(crop("dumps are kept apart and are not records: `cauldron soup dumps` lists them", w), palette::muted())));
    }
    head.push(Line::default());
    let head_h = head.len() as u16;
    frame.render_widget(Paragraph::new(head).style(palette::base()), Rect { x, y: area.y, width: w as u16, height: head_h.min(area.height) });
    // The foot: where it was read from, and the keys.
    let foot_h = 1u16;
    let body = Rect { x, y: area.y + head_h, width: w as u16, height: area.height.saturating_sub(head_h + foot_h) };
    let foot_y = area.bottom().saturating_sub(1);
    let read = app.soups.page.read_at.map(|t| format!("read {}", t.format("%H:%M:%S"))).unwrap_or_default();
    // When it was read; the keys are the palette's (`?`), not a legend.
    let foot = read;
    frame.render_widget(Paragraph::new(Line::from(Span::styled(crop(&foot, w), palette::muted()))).style(palette::base()), Rect { x, y: foot_y, width: w as u16, height: 1 });
    if app.soups.page.open.is_some() {
        return draw_record(frame, app, body);
    }
    let h = body.height as usize;
    // Keep the selected record in view.
    let item = app.soups.page.item;
    if item < app.soups.page.top {
        app.soups.page.top = item;
    } else if h > 0 && item >= app.soups.page.top + h {
        app.soups.page.top = item + 1 - h;
    }
    let top = app.soups.page.top;
    app.soups.page.drawn_h = h;
    app.soups.want(top, h);
    let mut lines = Vec::new();
    let total = app.soups.page.window.as_ref().map_or(0, |w| w.total);
    let focused = app.focus == Focus::Content;
    let mut sel_y = None;
    for i in top..(top + h).min(total) {
        let y = body.y + (i - top) as u16;
        let row = app.soups.page.window.as_ref().and_then(|win| win.row(i)).cloned();
        // A row of a window asked again is drawn dim until the new one comes.
        let stale = app.soups.page.window.as_ref().is_some_and(|w| w.stale);
        let line = match row {
            Some(r) => {
                // An idea's state vocabulary starts with `idea`: said once.
                let ty = match &r.state {
                    Some(s) if s != &r.ty => format!("{} {s}", r.ty),
                    _ => r.ty.clone(),
                };
                let review = r.review.word();
                let left = format!("{:<8} {:<18} ", crop(&r.id, 8), crop(&ty, 18));
                let rw = format!("{review:<11}");
                let rest = w.saturating_sub(display_width(&left) + display_width(&rw));
                let handle_style = if r.review == Review::Rejected { palette::muted().add_modifier(Modifier::CROSSED_OUT) } else { palette::ink() };
                if stale {
                    Line::from(Span::styled(format!("{left}{rw}{}", crop(&r.handle, rest)), palette::muted()))
                } else {
                    Line::from(vec![Span::styled(left, palette::ink2()), Span::styled(rw, r.review.style()), Span::styled(crop(&r.handle, rest), handle_style)])
                }
            }
            None => Line::from(Span::styled("… loading", palette::muted())),
        };
        if i == item {
            sel_y = Some(y);
        }
        app.hits.push((Rect { x, y, width: w as u16, height: 1 }, Hit::SoupItem(i)));
        lines.push(line);
    }
    if total == 0 && app.soups.page.window.is_some() {
        lines.push(Line::from(Span::styled("no records", palette::muted())));
    }
    frame.render_widget(Paragraph::new(lines).style(palette::base()), body);
    if let Some(y) = sel_y {
        look::paint(frame.buffer_mut(), Rect { x, y, width: w as u16, height: 1 }, look::sel_bg(focused));
    }
}

/// The opened record, whole: what it is, its review state in words, its
/// text and its edges.
fn draw_record(frame: &mut Frame, app: &mut App, body: Rect) {
    let w = body.width as usize;
    let Some((_, id, got)) = &app.soups.page.open else { return };
    let mut lines: Vec<Line<'static>> = Vec::new();
    match got {
        None => lines.push(Line::from(Span::styled(format!("reading {id}…"), palette::muted()))),
        Some(Err(e)) => lines.push(Line::from(Span::styled(crop(&format!("{id} not read: {e}"), w), palette::red()))),
        Some(Ok(doc)) => {
            let r = doc["records"].get(0).cloned().unwrap_or(Value::Null);
            if r.is_null() {
                lines.push(Line::from(Span::styled(format!("{id}: not in the soup now"), palette::muted())));
            } else {
                let ty = r["type"].as_str().unwrap_or("");
                let state = r["state"].as_str().filter(|s| *s != ty).map(|s| format!(" · {s}")).unwrap_or_default();
                lines.push(Line::from(vec![Span::styled(id.clone(), palette::ink().add_modifier(Modifier::BOLD)), Span::styled(format!(" · {ty}{state}"), palette::ink2())]));
                let review = Review::of(&r);
                let said = match review {
                    Review::Unreviewed => "unreviewed: a ripple wrote it and nobody has approved or rejected it (`cauldron ripples review`)".to_string(),
                    Review::Rejected => {
                        let why = r["meta"]["rejected"]["reason"].as_str().map(|x| format!(": {x}")).unwrap_or_default();
                        format!("rejected by the owner{why}; kept, not deleted")
                    }
                    Review::Approved => "approved".to_string(),
                    Review::None => String::new(),
                };
                if !said.is_empty() {
                    for l in wrap_plain(&said, w.max(1)) {
                        lines.push(Line::from(Span::styled(l, review.style())));
                    }
                }
                if let Some(h) = r["handle"].as_str() {
                    lines.push(Line::default());
                    for l in wrap_plain(h, w.max(1)) {
                        lines.push(Line::from(Span::styled(l, palette::ink())));
                    }
                }
                for k in ["boundary", "body"] {
                    if let Some(t) = r[k].as_str() {
                        lines.push(Line::default());
                        for l in wrap_plain(t, w.max(1)) {
                            lines.push(Line::from(Span::styled(l, palette::ink2())));
                        }
                    }
                }
                if let Some(edges) = r["edges"].as_array() {
                    lines.push(Line::default());
                    for e in edges {
                        let note = e["note"].as_str().map(|n| format!(" — {}", n.replace('\n', " "))).unwrap_or_default();
                        let t = format!("{} → {}{note}", e["kind"].as_str().unwrap_or(""), e["to"].as_str().unwrap_or(""));
                        lines.push(Line::from(Span::styled(crop(&t, w), palette::muted())));
                    }
                }
                if let Some(by) = r["superseded_by"].as_array() {
                    let ids: Vec<&str> = by.iter().filter_map(Value::as_str).collect();
                    lines.push(Line::from(Span::styled(crop(&format!("superseded by {}", ids.join(", ")), w), palette::muted())));
                }
                if doc.get("truncated").is_some() {
                    lines.push(Line::from(Span::styled(format!("cut to {RECORD_CHARS} characters: `cauldron soup get {id}` prints it whole"), palette::muted())));
                }
            }
        }
    }
    let max = lines.len().saturating_sub(body.height as usize);
    if app.soups.page.open_scroll > max {
        app.soups.page.open_scroll = max;
    }
    let s = app.soups.page.open_scroll;
    let shown: Vec<Line<'static>> = lines.into_iter().skip(s).collect();
    frame.render_widget(Paragraph::new(shown).style(palette::base()), body);
}

/// **WAIT FOR THE SOUPS' READS, FOR A HEADLESS FRAME ONLY** (`--dump`, a
/// test): draw (which asks for what it shows), take the answers, until a
/// draw asks for nothing more, at most `most`. The live face never waits:
/// it draws `reading…` and fills it in.
pub fn settle(app: &mut App, width: u16, height: u16, most: Duration) {
    let t0 = Instant::now();
    loop {
        let _ = crate::cauldron::render_to_text(app, width, height);
        app.soups.drain();
        if !app.soups.busy() {
            let _ = crate::cauldron::render_to_text(app, width, height);
            app.soups.drain();
            if !app.soups.busy() {
                return;
            }
        }
        if t0.elapsed() >= most {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
