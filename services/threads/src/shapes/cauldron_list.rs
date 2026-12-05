//! # `threads/cauldron-list` — ONE CAULDRON'S ROOT THREADS, A PAGE AT A TIME
//!
//! The `threads` pool can say which thread ids exist (`detail: keys`), but at
//! most 10,000 of them, counted over every row (subagents included), in id
//! order — so on a store of 15,000 threads a third of any cauldron's quiet
//! threads cannot be listed by any consumer, and listing the rest means
//! reading every row. This shape is the read a list needs and nothing more:
//! the ROOT threads of one scope (a cauldron's directory, or everything
//! outside every cauldron's directory), newest activity first, one page per
//! key, with the scope's count on every page and the page kept live.
//!
//! ## A key is a page of a scope
//!
//! The key is a compact JSON object the consumer writes ([`ListKey`]):
//! `{"v":1,"under":"/…/data/alpha/workspace","apps":["tui"],"from":0,"count":100}`
//! or, for the threads of no cauldron, `"outside":[…every cauldron's
//! directory…]` with `"except_under":[…scratch roots…]`. An `under` key may
//! name more directories of the same scope in `"also_under":[…]` (a
//! cauldron's threads on local inference, when its own directory is inside
//! `~/.cauldron`, which a local turn may never read). A key that does not
//! parse, or names neither `under` nor `outside`, is refused (`hydrates_key`
//! answers `false`). The consumer owns its span: it holds the pages it draws
//! and lets go of the rest.
//!
//! ## What a page carries, and what it does not
//!
//! `total` (the scope's root threads now), `from` (echo) and `threads` (at
//! most `count` entries: id, the stamp it is ordered by, and whether he has
//! spoken in it). NO name and NO status: the consumer holds the `threads` keys
//! of the rows it draws, and those cells — already live — carry both. So a
//! rename, a status change or a new turn shows in place through the pool,
//! and this shape moves only what it owns: membership and order.
//!
//! ## The order
//!
//! `last_user_input_at` descending (the recents' own clock, "last user input,
//! nothing else"); a thread never spoken in after every spoken one, newest
//! created first; ties on id. Published as `order` on `shared`.
//!
//! ## Live
//!
//! Four inputs move it, and each re-exports only the held pages whose
//! `total` or entries changed: a `user_message` (the thread moves to the
//! front), `Fact::ThreadHeader` (a new thread, or its `cwd` moved),
//! `Fact::ThreadSettings` (`app_id` / `agent` / the spawn tag), `Fact::ThreadChildren` (a
//! managed child leaves every scope; only root threads are listed).
//!
//! ## Cost
//!
//! The first page of the first scope reads `id, cwd, created_at,
//! last_user_input_at` and three text fields of the settings (`app_id`,
//! `agent`, `metadata.agent`, extracted by SQLite) of every row ONCE — one
//! statement — and keeps a small entry per root thread. A managed child is
//! known from that row (`metadata.agent = "agents_spawn:<parent>"`, which
//! every spawn writes into the settings the child is created with), and so
//! is the parent the tag names. The ledgers directory is listed once and
//! only a ledger no row accounts for (a child from before the tag) is opened,
//! for its first line. One case this does not see: a child from before the
//! tag that later spawned tagged children is taken for a root.
//! Each scope a consumer holds keeps a sorted list of its ids. Nothing is
//! written: no column, no index, no stored format.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::event::{Fact, Push};
use crate::shape::{
    Handles, Hydrate, HydrateRequest, Hydration, Input, Map, Register, Root, Shape, Stamped, Timestamp, Tracking, Tx,
};
use shapewire::cell::Cells;
use shapewire::declare_cells;
use shapewire::operation::{
    DType::{List, Ref, Scalar as Sc, Struct, Timestamp as Ts},
    Presence::Required,
    Scalar::{Bool, Int, Str},
    TimeEncoding::Rfc3339,
};

/// The most positions one page may cover.
pub const MAX_PAGE: usize = 200;

/// **ONE PAGE OF ONE SCOPE** — the key, as the consumer writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListKey {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except_under: Vec<String>,
    /// More directories of an `under` scope (LM4 R5, L18i B5): a cauldron
    /// whose own directory is inside `~/.cauldron` runs its threads on local
    /// inference in a directory outside it, and they are still its threads.
    /// Only with `under`. A daemon that does not know it ignores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_under: Vec<String>,
    #[serde(default)]
    pub apps: Vec<String>,
    pub from: usize,
    pub count: usize,
}

impl ListKey {
    /// Parse a key; `None` refuses it.
    pub fn parse(key: &str) -> Option<ListKey> {
        let k: ListKey = serde_json::from_str(key).ok()?;
        let one = k.under.is_some() != k.outside.is_some();
        let also = k.also_under.is_empty() || k.under.is_some();
        (k.v == 1 && one && also && k.count >= 1 && k.count <= MAX_PAGE).then_some(k)
    }

    /// The scope the page is of — the key without its span — as the string
    /// its sorted list is kept under.
    pub fn scope(&self) -> String {
        let mut s = self.clone();
        s.from = 0;
        s.count = 1;
        serde_json::to_string(&s).unwrap_or_default()
    }

    /// Is a thread working in `cwd`, started by `app` with `agent`, in it?
    pub fn holds(&self, l: &Listed) -> bool {
        if l.agent.as_deref().is_some_and(|a| !a.is_empty()) {
            return false;
        }
        if !self.apps.is_empty() && !l.app_id.as_deref().is_some_and(|a| self.apps.iter().any(|x| x == a)) {
            return false;
        }
        let Some(cwd) = l.cwd.as_deref().filter(|c| !c.is_empty()) else {
            // No working directory: in no cauldron, and under no scratch root
            // either, so Unassigned (DF3i F7: `except_under` used to drop it
            // from every band).
            return self.outside.is_some();
        };
        let p = Path::new(cwd);
        if self.except_under.iter().any(|d| p.starts_with(d)) {
            return false;
        }
        match (&self.under, &self.outside) {
            (Some(d), _) => p.starts_with(d) || self.also_under.iter().any(|x| p.starts_with(x)),
            (None, Some(ds)) => !ds.iter().any(|d| p.starts_with(d)),
            (None, None) => false,
        }
    }
}

/// One root thread, as the index keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub cwd: Option<String>,
    pub app_id: Option<String>,
    pub agent: Option<String>,
    pub last_input: Option<Timestamp>,
    pub created: Option<Timestamp>,
}

impl Listed {
    /// The stamp it is ordered by, and whether he has spoken in it.
    fn at(&self) -> (bool, Option<Timestamp>) {
        match self.last_input {
            Some(t) => (true, Some(t)),
            None => (false, self.created),
        }
    }
}

/// `a` before `b` in the order.
fn before(a: (&str, &Listed), b: (&str, &Listed)) -> std::cmp::Ordering {
    let (sa, ta) = a.1.at();
    let (sb, tb) = b.1.at();
    sb.cmp(&sa).then_with(|| tb.cmp(&ta)).then_with(|| a.0.cmp(b.0))
}

/// One entry of a page.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ListedThread {
    pub id: String,
    pub at: Option<Timestamp>,
    pub spoken: bool,
}

/// One page's cells.
#[derive(Default)]
pub struct PageRow {
    pub total: Register<u64>,
    pub from: Register<u64>,
    pub threads: Register<Vec<ListedThread>>,
}

#[derive(Default)]
pub struct ListRoot {
    pub pages: Map<String, PageRow>,
    pub shape_version: Register<u32>,
    /// The order every page is in, said once ([`ORDER`]).
    pub order: Register<String>,
    /// The largest `count` a key may ask for ([`MAX_PAGE`]).
    pub max_page: Register<u64>,
    shared_dirty: bool,
    /// Every root thread, once read.
    all: HashMap<String, Listed>,
    loaded: bool,
    /// Managed children: never listed.
    children: BTreeSet<String>,
    /// Each held scope's ids, in order.
    scopes: HashMap<String, Vec<String>>,
    /// Each held key, parsed.
    keys: HashMap<String, ListKey>,
}

impl ListRoot {
    fn sorted(&self, k: &ListKey) -> Vec<String> {
        let mut ids: Vec<&String> = self.all.iter().filter(|(id, l)| !self.children.contains(*id) && k.holds(l)).map(|(id, _)| id).collect();
        ids.sort_by(|a, b| before((a.as_str(), &self.all[*a]), (b.as_str(), &self.all[*b])));
        ids.into_iter().cloned().collect()
    }

    fn page_of(&self, k: &ListKey) -> (u64, Vec<ListedThread>) {
        let Some(ids) = self.scopes.get(&k.scope()) else { return (0, Vec::new()) };
        let page = ids
            .iter()
            .skip(k.from)
            .take(k.count)
            .filter_map(|id| {
                let l = self.all.get(id)?;
                let (spoken, at) = l.at();
                Some(ListedThread { id: id.clone(), at, spoken })
            })
            .collect();
        (ids.len() as u64, page)
    }

    /// Thread `id` changed: re-place it in every held scope, then re-export
    /// the pages whose content moved. Answers nothing; dirties what changed.
    fn moved(&mut self, id: &str, at: Timestamp) {
        let scope_keys: Vec<(String, ListKey)> = {
            let mut seen = BTreeSet::new();
            self.keys.values().filter(|k| seen.insert(k.scope())).map(|k| (k.scope(), k.clone())).collect()
        };
        let mut changed: BTreeSet<String> = BTreeSet::new();
        for (scope, k) in scope_keys {
            let wants = !self.children.contains(id) && self.all.get(id).is_some_and(|l| k.holds(l));
            let Some(mut ids) = self.scopes.remove(&scope) else { continue };
            let was = ids.iter().position(|x| x == id);
            if let Some(i) = was {
                ids.remove(i);
            }
            if wants {
                let l = self.all[id].clone();
                let pos = ids.partition_point(|x| before((x.as_str(), &self.all[x]), (id, &l)) == std::cmp::Ordering::Less);
                ids.insert(pos, id.to_string());
                if was != Some(pos) {
                    changed.insert(scope.clone());
                }
            } else if was.is_some() {
                changed.insert(scope.clone());
            }
            self.scopes.insert(scope, ids);
        }
        if changed.is_empty() {
            return;
        }
        let held: Vec<(String, ListKey)> = self.keys.iter().filter(|(_, k)| changed.contains(&k.scope())).map(|(s, k)| (s.clone(), k.clone())).collect();
        for (key, k) in held {
            let (total, page) = self.page_of(&k);
            let same = self.pages.get(&key).is_some_and(|r| r.total.now() == Some(&total) && r.threads.now() == Some(&page));
            if !same {
                let row = self.pages.key(key);
                row.total.emit(at, total);
                row.threads.emit(at, page);
            }
        }
    }
}

impl Root for ListRoot {
    fn keys(&self) -> Vec<String> {
        self.pages.keys().cloned().collect()
    }

    fn row(&self, key: &str) -> Option<Value> {
        self.pages.get(&key.to_string()).map(|p| {
            json!({
                "total": p.total.now(),
                "from": p.from.now(),
                "threads": p.threads.now(),
            })
        })
    }

    fn cells(&self, key: &str) -> Option<Value> {
        self.pages.get(&key.to_string()).map(|p| {
            json!({
                "total": p.total.state(),
                "from": p.from.state(),
                "threads": p.threads.state(),
            })
        })
    }

    fn shared(&self) -> Value {
        json!({
            "shape_version": self.shape_version.now(),
            "order": self.order.now(),
            "max_page": self.max_page.now(),
        })
    }

    fn shared_cells(&self) -> Value {
        json!({
            "shape_version": self.shape_version.state(),
            "order": self.order.state(),
            "max_page": self.max_page.state(),
        })
    }

    fn drain(&mut self) -> crate::shape::Outbox {
        let mut rows: BTreeSet<String> = self.pages.take_dirty_keys();
        for (k, p) in self.pages.entries_mut() {
            let a = p.total.take_dirty();
            let b = p.from.take_dirty();
            let c = p.threads.take_dirty();
            if a || b || c {
                rows.insert(k.clone());
            }
        }
        crate::shape::Outbox {
            rows: rows.into_iter().collect(),
            gone: self.pages.take_removed(),
            added: self.pages.take_added(),
            transitions: Vec::new(),
            shared: std::mem::take(&mut self.shared_dirty),
        }
    }

    fn mark_dead(&mut self, reason: &str) {
        self.shape_version.mark_dead(reason);
        self.order.mark_dead(reason);
        self.max_page.mark_dead(reason);
        self.pages.mark_dead(reason);
        for (_, p) in self.pages.entries_mut() {
            p.total.mark_dead(reason);
            p.from.mark_dead(reason);
            p.threads.mark_dead(reason);
        }
    }
}

/// What the order is, on the wire.
pub const ORDER: &str = "last user input, most recent first; never spoken last, newest created first";

/// One row of the one read: every thread's id and the columns the index needs.
#[derive(Debug, Clone)]
pub struct IndexRow {
    pub id: String,
    pub listed: Listed,
    /// Its row says a spawn created it (`metadata.agent = "agents_spawn:…"`,
    /// written into the settings the child is created with): a managed child.
    pub spawned: bool,
    /// The parent its tag names.
    pub parent: Option<String>,
}

/// The tag `managed::materialize` writes into a spawned child's settings.
pub const SPAWN_TAG: &str = "agents_spawn:";

/// Does a thread's settings say a spawn created it? `managed::materialize`
/// tags every child it creates `metadata.agent = "agents_spawn:<parent>"`.
pub fn spawned_by_settings(settings: &Value) -> bool {
    settings.pointer("/metadata/agent").and_then(Value::as_str).is_some_and(|a| a.starts_with(SPAWN_TAG))
}

/// **THE LEDGER LINEAGE OF THE THREADS THE INDEX DID NOT ALREADY MARK** —
/// children made before the spawn tag, read from their ledgers. One
/// directory listing, then a ledger read only for an id not in `skip`.
#[derive(Default)]
pub struct UntaggedLineage {
    pub skip: std::collections::HashSet<String>,
}
impl HydrateRequest for UntaggedLineage {
    const NAME: &'static str = "thread_list_untagged_lineage";
    type Response = (String, String);
}
impl Handles<UntaggedLineage> for crate::runtime::ThreadManager {
    fn hydrate(&self, r: UntaggedLineage) -> Hydration<(String, String)> {
        Hydration::Complete(self.managed().lineage_except(&r.skip))
    }
}

/// **EVERY THREAD'S LISTING COLUMNS, ONCE** — one statement.
#[derive(Default)]
pub struct ListIndex;
impl HydrateRequest for ListIndex {
    const NAME: &'static str = "thread_list_index";
    type Response = IndexRow;
}

pub struct CauldronList;

impl CauldronList {
    pub const VERSION: u32 = 1;
}

declare_cells! {
    /// Per-key cells of `threads/cauldron-list` — one page of one scope.
    pub LIST_CELLS = [
        ("total", Sc(Int), Required, []),
        ("from", Sc(Int), Required, []),
        ("threads", List(&Struct("ListedThread")), Required, [
            ("id", Ref("thread"), Required),
            ("at", Ts(Rfc3339), Required),
            ("spoken", Sc(Bool), Required),
        ]),
    ]
}

declare_cells! {
    /// Shape-level cells of `threads/cauldron-list`. `order` and `max_page`
    /// ride `shared` as constants.
    pub LIST_SHARED = [
        ("shape_version", Sc(Int), Required, []),
        ("order", Sc(Str), Required, []),
        ("max_page", Sc(Int), Required, []),
    ]
}

fn ts(s: &str) -> Option<Timestamp> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&chrono::Utc))
}

impl Shape<Input> for CauldronList {
    const NAME: &'static str = "threads/cauldron-list";
    const CELLS: Cells = LIST_CELLS;
    const SHARED: Cells = LIST_SHARED;
    const REFERS: &'static [(&'static str, &'static str)] = &[("thread", "threads")];
    const PARENT: Option<&'static str> = Some("threads");
    const TRACKING: Tracking = Tracking::Lazy;
    const HYDRATE: Hydrate = Hydrate::PerKey;
    /// One input can move every page a consumer holds of the scopes it is in.
    const BURST: usize = 64;

    type Producer = crate::runtime::ThreadManager;
    type Root = ListRoot;

    fn root(&self) -> ListRoot {
        ListRoot::default()
    }

    fn hydrates(&mut self, _p: &crate::runtime::ThreadManager, root: &mut ListRoot, as_of: Timestamp) {
        if root.shape_version.now() != Some(&CauldronList::VERSION) {
            root.shape_version.emit(as_of, CauldronList::VERSION);
            root.shared_dirty = true;
        }
        if root.order.now().map(String::as_str) != Some(ORDER) {
            root.order.emit(as_of, ORDER.to_string());
            root.max_page.emit(as_of, MAX_PAGE as u64);
            root.shared_dirty = true;
        }
        root.pages.mark_read(as_of, true);
        let _ = root.drain();
    }

    fn hydrates_key(&mut self, p: &crate::runtime::ThreadManager, root: &mut ListRoot, key: &str, as_of: Timestamp) -> bool {
        let Some(k) = ListKey::parse(key) else { return false };
        if !root.loaded {
            let t0 = std::time::Instant::now();
            let got = p.hydrate(ListIndex);
            if !got.is_complete() && got.rows().is_empty() {
                return false;
            }
            // A tagged child is known, and so is the parent its tag names:
            // neither ledger needs opening.
            let mut skip: std::collections::HashSet<String> = std::collections::HashSet::new();
            for r in got.into_rows() {
                if r.spawned {
                    root.children.insert(r.id.clone());
                    skip.insert(r.id.clone());
                }
                if let Some(p) = r.parent {
                    skip.insert(p);
                }
                root.all.insert(r.id, r.listed);
            }
            let t1 = std::time::Instant::now();
            for (child, _parent) in p.hydrate(UntaggedLineage { skip }).into_rows() {
                root.children.insert(child);
            }
            root.loaded = true;
            tracing::info!(
                threads = root.all.len(),
                children = root.children.len(),
                index_ms = (t1 - t0).as_millis() as u64,
                lineage_ms = t1.elapsed().as_millis() as u64,
                "threads/cauldron-list: the index, read once"
            );
        }
        let scope = k.scope();
        if !root.scopes.contains_key(&scope) {
            let ids = root.sorted(&k);
            root.scopes.insert(scope, ids);
        }
        root.keys.insert(key.to_string(), k.clone());
        let (total, page) = root.page_of(&k);
        let row = root.pages.key(key.to_string());
        row.total.read(as_of, total);
        row.from.read(as_of, k.from as u64);
        row.threads.read(as_of, page);
        let _ = root.drain();
        true
    }

    /// **EXHAUSTIVE, WITH NO `_` ARM.** Four inputs move the list; every other
    /// one says where it lives.
    fn folds(&mut self, input: &Stamped<Input>, tx: &mut Tx<'_, ListRoot>) {
        let at = tx.at();
        if !tx.loaded {
            // Nothing held yet: the first page reads the store as it is then.
            return;
        }
        match &input.value {
            // His activity: the thread moves to the front of its scopes.
            Input::Push(Push::Event(se)) => {
                if !se.event.is_user_message() || tx.children.contains(&se.thread_id) {
                    return;
                }
                let Some(l) = tx.all.get_mut(&se.thread_id) else { return };
                if l.last_input.is_some_and(|t| t >= at) {
                    return;
                }
                l.last_input = Some(at);
                let id = se.thread_id.clone();
                tx.moved(&id, at);
            }
            // A new thread, or its working directory moved.
            Input::Fact(Fact::ThreadHeader { thread_id, row }) => {
                let created = ts(&row.created_at);
                let entry = tx.all.entry(thread_id.clone()).or_insert(Listed { cwd: None, app_id: None, agent: None, last_input: None, created });
                if entry.cwd == row.cwd && entry.created == created {
                    return;
                }
                entry.cwd = row.cwd.clone();
                entry.created = created;
                let id = thread_id.clone();
                tx.moved(&id, at);
            }
            // Which face started it, and whether an agent did.
            Input::Fact(Fact::ThreadSettings { thread_id, settings }) => {
                let app = settings.get("app_id").and_then(Value::as_str).map(str::to_string);
                let agent = settings.get("agent").and_then(Value::as_str).map(str::to_string);
                if spawned_by_settings(settings) && tx.children.insert(thread_id.clone()) {
                    let id = thread_id.clone();
                    tx.moved(&id, at);
                }
                let Some(l) = tx.all.get_mut(thread_id) else { return };
                if l.app_id == app && l.agent == agent {
                    return;
                }
                l.app_id = app;
                l.agent = agent;
                let id = thread_id.clone();
                tx.moved(&id, at);
            }
            // A managed child: never a root thread.
            Input::Fact(Fact::ThreadChildren { row, .. }) => {
                let fresh: Vec<String> = row.runs.iter().map(|r| r.id.clone()).filter(|c| !tx.children.contains(c)).collect();
                for c in fresh {
                    tx.children.insert(c.clone());
                    tx.moved(&c, at);
                }
            }
            Input::Push(Push::Status { .. })
            | Input::Push(Push::Liveness { .. })
            | Input::Push(Push::Progress { .. })
            | Input::Push(Push::Lifecycle(_))
            | Input::Push(Push::Info { .. })
            | Input::Fact(Fact::ThreadSeen { .. })
            | Input::Fact(Fact::ThreadPlacement { .. })
            | Input::Fact(Fact::ThreadCompaction { .. })
            | Input::Fact(Fact::ThreadQueue { .. })
            | Input::Fact(Fact::ThreadRolled { .. })
            | Input::Fact(Fact::ThreadSubagents { .. })
            | Input::Fact(Fact::ThreadChildActivity { .. })
            | Input::Fact(Fact::Beat { .. })
            | Input::Fact(Fact::WarningsSampled { .. })
            | Input::Fact(Fact::GaugeObserved { .. })
            | Input::Fact(Fact::LimitRecorded { .. })
            | Input::Fact(Fact::LimitCleared { .. })
            | Input::Fact(Fact::PoolShare { .. })
            | Input::Fact(Fact::AccountDisabled { .. })
            | Input::Fact(Fact::LoginHealth { .. })
            | Input::Fact(Fact::CredentialChanged { .. })
            | Input::Fact(Fact::AccountRegistered { .. })
            | Input::Fact(Fact::AccountRemoved { .. })
            | Input::Fact(Fact::Pressure { .. }) => {}
        }
    }
}

impl Handles<ListIndex> for crate::runtime::ThreadManager {
    /// ONE statement over `threads`. A store error is `Partial{got: []}`.
    fn hydrate(&self, _r: ListIndex) -> Hydration<IndexRow> {
        let t0 = std::time::Instant::now();
        let read = self.store.list_index();
        let sql_ms = t0.elapsed().as_millis() as u64;
        let t1 = std::time::Instant::now();
        let out = match read {
            Ok(rows) => Hydration::Complete(
                rows.into_iter()
                    .map(|r| {
                        let spawned = r.metadata_agent.as_deref().is_some_and(|a| a.starts_with(SPAWN_TAG));
                        IndexRow {
                            listed: Listed {
                                cwd: r.cwd.filter(|c| !c.is_empty()),
                                app_id: r.app_id,
                                agent: r.agent,
                                last_input: r.last_user_input_at.as_deref().and_then(ts),
                                created: ts(&r.created_at),
                            },
                            parent: if spawned { r.metadata_agent.as_deref().and_then(|a| a.strip_prefix(SPAWN_TAG)).map(str::to_string) } else { None },
                            spawned,
                            id: r.id,
                        }
                    })
                    .collect(),
            ),
            Err(e) => Hydration::Partial { got: Vec::new(), reason: format!("{e}") },
        };
        tracing::info!(sql_ms, convert_ms = t1.elapsed().as_millis() as u64, "threads/cauldron-list: the index statement");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(cwd: &str, app: &str, last: Option<&str>, created: &str) -> Listed {
        Listed { cwd: Some(cwd.into()), app_id: Some(app.into()), agent: None, last_input: last.and_then(ts), created: ts(created) }
    }

    #[test]
    fn a_key_parses_only_with_one_scope_and_a_bounded_page() {
        assert!(ListKey::parse(r#"{"v":1,"under":"/w","apps":["tui"],"from":0,"count":100}"#).is_some());
        assert!(ListKey::parse(r#"{"v":1,"outside":["/w"],"from":0,"count":100}"#).is_some());
        assert!(ListKey::parse(r#"{"v":1,"under":"/w","outside":["/w"],"from":0,"count":100}"#).is_none());
        assert!(ListKey::parse(r#"{"v":1,"from":0,"count":100}"#).is_none());
        assert!(ListKey::parse(r#"{"v":1,"under":"/w","from":0,"count":201}"#).is_none());
        assert!(ListKey::parse("not json").is_none());
    }

    #[test]
    fn a_scope_holds_its_directory_its_apps_and_no_agent() {
        let k = ListKey::parse(r#"{"v":1,"under":"/r/data/a/workspace","apps":["tui"],"from":0,"count":10}"#).unwrap();
        assert!(k.holds(&l("/r/data/a/workspace", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(k.holds(&l("/r/data/a/workspace/x", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(!k.holds(&l("/r/data/a/workspace2", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(!k.holds(&l("/r/data/a/workspace", "agents-fixture", None, "2026-01-01T00:00:00Z")));
        let mut agent = l("/r/data/a/workspace", "tui", None, "2026-01-01T00:00:00Z");
        agent.agent = Some("worker".into());
        assert!(!k.holds(&agent));
        let u = ListKey::parse(r#"{"v":1,"outside":["/r/data/a/workspace","/r/data/b/workspace"],"except_under":["/tmp"],"apps":["tui"],"from":0,"count":10}"#).unwrap();
        assert!(u.holds(&l("/Users/x/repo", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(!u.holds(&l("/r/data/b/workspace", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(!u.holds(&l("/tmp/proof", "tui", None, "2026-01-01T00:00:00Z")));
    }

    /// **LM4 R5 (L18i B5): A CAULDRON'S LOCAL THREADS ARE ITS OWN.** On a
    /// default root (`~/.cauldron`), a thread on local inference started from
    /// a cauldron works outside `~/.cauldron` (a local turn may never read
    /// it); the cauldron's key names that directory in `also_under`, and the
    /// thread is listed in the cauldron, not in Unassigned.
    #[test]
    fn lm4_r5_b5_a_scope_also_holds_its_local_threads_directory() {
        let k = ListKey::parse(r#"{"v":1,"under":"/h/.cauldron/data/a/workspace","also_under":["/h/cauldron-local-threads/a"],"apps":["tui"],"from":0,"count":10}"#).unwrap();
        assert!(k.holds(&l("/h/.cauldron/data/a/workspace", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(k.holds(&l("/h/cauldron-local-threads/a", "tui", None, "2026-01-01T00:00:00Z")), "a local thread of the cauldron is not listed in it");
        assert!(!k.holds(&l("/h/cauldron-local-threads/b", "tui", None, "2026-01-01T00:00:00Z")));
        assert!(ListKey::parse(r#"{"v":1,"also_under":["/w"],"from":0,"count":10}"#).is_none(), "also_under alone is no scope");
        assert!(ListKey::parse(r#"{"v":1,"outside":["/w"],"also_under":["/w"],"from":0,"count":10}"#).is_none(), "also_under goes with under only");
    }

    #[test]
    fn the_order_is_last_input_then_never_spoken_by_creation() {
        let a = l("/w", "tui", Some("2026-01-03T00:00:00Z"), "2026-01-01T00:00:00Z");
        let b = l("/w", "tui", Some("2026-01-02T00:00:00Z"), "2026-01-09T00:00:00Z");
        let c = l("/w", "tui", None, "2026-01-08T00:00:00Z");
        let d = l("/w", "tui", None, "2026-01-07T00:00:00Z");
        let mut v = vec![("d", &d), ("b", &b), ("c", &c), ("a", &a)];
        v.sort_by(|x, y| before(*x, *y));
        assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
    }
}
