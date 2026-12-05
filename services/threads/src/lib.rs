//! # threads — the thread system-of-record daemon
//!
//! **Supersedes `lib/ccw` (substrate-ccw)** per the operator's decisions in
//! the CCW-migration design doc §10–§12 (harness workspace `aui-tweaks`,
//! artifact `ccw-migration-design-input`): "the application is named
//! `threads`" (Q13); "it's the ledger of record for our thread… store
//! everything about our threads" (§11). Clients — AUI today, the operating
//! system tomorrow — reach Claude Code exclusively through this daemon's WS
//! contract ([`protocol`]).
//!
//! ## Module map
//!
//! - **[`server`]** — the method table the chassis serves (default port
//!   [`config::DEFAULT_CHASSIS_PORT`], the only port the daemon binds):
//!   threads (create/send/update/history/messages/cancel/queue/event),
//!   accounts, the spend ledger. [`chassis`] is the door; the envelope, the
//!   boot-id welcome and the optional secret auth are `shapewire`'s.
//! - **[`runtime`]** — the [`runtime::ThreadManager`]: queue dispatch with two
//!   send intents, the durable-output turn runner with pid re-adoption,
//!   persisted retries with account failover, transient liveness, compaction
//!   bookkeeping, boot recovery.
//! - **[`store`]** — SQLite (WAL): the event ledger (dense `seq` + spoken
//!   `message_id` + `ts`), queue, retries, running turns, accounts, usage
//!   ledger, import watermarks.
//! - **[`event`]** / **[`protocol`]** — the persisted taxonomy, and the
//!   transport proto version (the legacy frames went with `:3651`, R2.S4).
//! - **[`settings`]** — the live per-thread settings blob (model, cwd, plugin
//!   attachments, retry policy) — changeable mid-thread.
//! - **[`spawn`]** / **[`stream`]** — the canonical claude recipe and the
//!   stream-json → event mapping (ported from CCW).
//! - **[`retry`]** / **[`reset`]** — CCW+AUI merged failure classification and
//!   reset-prose parsing.
//! - **[`plugins`]** / **[`context`]** — plugin rollup + hot reload, and the
//!   agent-facing context injection (message-id headers, post-compaction
//!   restatement).
//! - **[`import`]** — full import + delta reconciliation of AUI's existing
//!   `.mind/threads` stores.
//! - **[`update`]** — THE DAEMON'S OWN UPDATE PROTOCOL (intent item 64): it
//!   watches its own binary by code identity, queues a restart durably, and
//!   `execv`s the new build at the first instant with no turn executing, no WS
//!   request in flight and admission provably closed. Nothing else can deploy
//!   this daemon: every agent that could is hosted BY it.
//! - **[`accounts`]** — the account registry + tracked limit state
//!   (multi-account scaffolding).
//! - **[`scrub`]** — THE TRANSCRIPT SCRUB: before every spawn, the details of
//!   every API error on the transcript the child is about to `--resume` from
//!   (and on its sidecar subagent transcripts) are replaced with the literal
//!   `<scrubbed>`. A model that reads a usage limit off its own history plans
//!   against a resource it does not control; on 2026-08-14 one silently
//!   downgraded itself to conserve the operator's quota. Per-thread flag
//!   `scrub_api_error_details`, default true.
//! - **[`budgets`]** / **[`gauge`]** — the budgets module (§15): keyed,
//!   account-SCOPED budgets with a meter on every axis (session, weekly
//!   all-model and weekly fable in percent; cash in pooled dollars),
//!   per-thread threshold gates on the same four gauges, an admission gate
//!   that PARKS rather than drops and FAILS CLOSED on an internal error
//!   (bypassable per thread with `budgeting_off`), and the layered gauge
//!   (`rate_limit_event` push + `/usage` poll + 429 backstop) feeding a
//!   continuously re-estimated per-account per-axis token limit.
//!
//! ## Binaries
//!
//! - `threads` — the daemon (plus `import` / `reconcile` / `accounts`).
//! - `threads-stress` — the stress-test driver: one exclusive execution with a
//!   threshold or budget value set under it, reported as `gated` / `parked` /
//!   `tripped` / `killed` / `finished`. Wrapper: `scripts/stress-test.sh`.

pub mod accounts;
/// **THE `agents` FAÇADE** — `docs/managed-subagents.md` §2 on the MCP door:
/// one act has one method path, and the tool binds the subject into it.
pub mod agents;
pub mod budgets;
/// `threads` as a `shapewire::server::Producer` — the API's producer half.
pub mod chassis;
/// **The wall-clock seam** — the one door to an instant this crate later
/// COMPARES, and the rule for which side a new call site belongs on.
pub mod clock;
pub mod commands;
pub mod config;
pub mod consumers;
pub mod context;
/// **THE THROWAWAY DEV DAEMON** — its ports, its production guard, and the
/// synthetic scenarios it seeds. Nothing in [`run_daemon`] or [`build_manager`]
/// calls into this; it is reached only by the `threads-dev` binary and by
/// `tests/dev_daemon.rs`.
pub mod dev;
pub mod error;
pub mod event;
pub mod gauge;
pub mod image;
pub mod import;
/// **`/health` ANSWERED OFF THE RUNTIME** (R9.C7i): a std listener on its own
/// OS thread that answers from a lag stamp and the last cached verdict.
pub mod health_door;
pub mod helpers;
/// **THE PERIODIC SUBAGENT HEALTH INVARIANT** (R10.H2, HEALTH F3): I1–I5,
/// every 5 min, warned on the `warnings` shape with the ids named.
pub mod health_check;
/// **`/health` THAT CAN SAY NO** (R9.C6): a store-liveness heartbeat and the
/// layer that answers `/health` 503 when it goes stale.
pub mod liveness;
pub mod daemon_link;
pub mod door_key;
pub mod local;
pub mod local_fs;
pub mod local_sandbox;
/// **KC2: the ONE place that decides which `security` and which `claude` a
/// process runs** — the real ones in production, never under test.
pub mod keychain_program;
mod keychain_ancestry;
// `keychain_program` asks its parent module for the ancestry walk, so another
// crate's tests can include that file with an ancestry stub of their own.
use keychain_ancestry::{account_home, ancestors_hold_a_test_harness};
pub mod ledger;
pub mod login;
pub mod managed;
/// R5.S2 (DEC-34): the `/mcp` façade routes supervisor-declared tools through
/// the cauldron supervisor, which owns every MCP tool process.
pub mod mcp_route;
/// **MESSAGING NETWORKS** — `docs/agent-networks.md`: home networks derived
/// from `parent_id`, created networks with per-member flags, mail through the
/// daemon's durable queue. The rules; `store::networks` is the rows.
pub mod networks;
pub mod operations;
/// **The protoledger adapter** (PL-1): `PlStore` and the writers for what
/// cauldron itself records. The only module that may `use protoledger::…`.
pub mod pl;
pub mod plugins;
pub mod pool;
pub mod protocol;
pub mod recovery;
pub mod reset;
pub mod retry;
pub mod runtime;
pub mod scrub;
pub mod server;
pub mod shape;
pub mod shapes;
pub mod settings;
pub mod spawn;
pub mod startup;
pub mod store;
pub mod stream;
pub mod update;
/// The daemon's count of its OWN warnings, the `tracing` layer that keeps it,
/// and the warnings-only disk record under `~/.cauldron/threads.warnings/`.
pub mod warnings;

use std::net::SocketAddr;

pub use budgets::{BudgetConfig, Budgets, Thresholds, TripAction};
pub use config::Config;
pub use error::{Error, Result};
pub use event::{SendIntent, StoredEvent, ThreadEvent};
pub use runtime::ThreadManager;
pub use settings::ThreadSettings;
pub use store::Store;

/// Build a [`ThreadManager`] from a config: open the store + account registry
/// at the config's data dir, merge inline account seeds, apply `claude_bin`.
pub fn build_manager(config: Config) -> Result<ThreadManager> {
    build_manager_noticing(config, &|_| {})
}

/// **SEAL EVERY THREAD ON LOCAL INFERENCE BEFORE SERVING** (LM4 R5, L18i
/// B2): a row an earlier build of this line stored with `account: "auto"` is
/// rewritten with [`settings::ThreadSettings::stored_json`]'s seal, so no
/// published daemon this store is taken back to can run it on a Claude
/// account. Idempotent; never fails the boot.
fn seal_local_threads(store: &Store) {
    let rows = match store.list_threads(usize::MAX >> 1) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "sealing local threads: the thread list could not be read");
            return;
        }
    };
    let mut sealed = 0usize;
    for r in rows {
        let Ok(s) = settings::ThreadSettings::from_stored(&r.settings_json) else { continue };
        let Ok(json) = s.stored_json() else { continue };
        if json == r.settings_json || s.placement().resource != local::Resource::LocalInference {
            continue;
        }
        match store.update_thread_settings(&r.id, &json, r.account.as_deref(), r.cwd.as_deref().unwrap_or(&s.cwd), r.model.as_deref().unwrap_or(&s.model)) {
            Ok(()) => sealed += 1,
            Err(e) => tracing::warn!(thread = %r.id, error = %e, "sealing a local thread failed"),
        }
    }
    if sealed > 0 {
        tracing::info!(sealed, "sealed threads on local inference so no older release can run them on a Claude account");
    }
}

/// Boot-time WAL fold. Never fails the boot: a fold that
/// cannot complete is logged and the daemon carries on exactly as before.
fn boot_checkpoint(store: &Store) {
    let before = store.wal_bytes();
    if before < WAL_CHECKPOINT_FLOOR_BYTES {
        return;
    }
    let t = std::time::Instant::now();
    match store.checkpoint() {
        // No frame counts here: `wal_checkpoint(TRUNCATE)` answers (0, 0, 0)
        // once it has folded and reset the log, whatever it folded, so they
        // would always read zero. The bytes before and after say what it did.
        Ok(r) => tracing::warn!(
            wal_bytes_before = before,
            wal_bytes_after = r.wal_bytes_after,
            busy = r.busy,
            elapsed_ms = t.elapsed().as_millis() as u64,
            "boot checkpoint: folded an oversized WAL before serving"
        ),
        Err(e) => tracing::warn!(error = %e, "boot checkpoint failed; continuing"),
    }
}

/// [`build_manager`], telling `notice` before each store migration that has
/// real work to do (R9.C7h; see `Store::open_noticing` and `crate::startup`).
pub fn build_manager_noticing(config: Config, notice: &dyn Fn(&'static str)) -> Result<ThreadManager> {
    config.apply_claude_bin();
    let data_dir = config.resolved_data_dir()?;
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| Error::Config(format!("creating {}: {e}", data_dir.display())))?;
    let store = Store::open_noticing(data_dir.join("threads.db"), notice)?;
    // **FOLD AN OVERSIZED WAL BEFORE ANYTHING READS.**
    // A WAL that survived a killed process (955 MB, once) makes every
    // page read walk the WAL index, so budget metering, recovery and turn
    // re-adoption hold the store for seconds each, every worker queues behind
    // them, the runtime stalls, the supervisor kills the daemon at ~3 min, and
    // the keeper (first tick at 300 s) never runs. Fold it here, off the
    // reactor, while nothing else holds a connection.
    boot_checkpoint(&store);
    seal_local_threads(&store);
    let accounts_path = data_dir.join("accounts.toml");
    let mut registry = accounts::Registry::load(&accounts_path)?;
    // `registry.ensure_default()` USED TO RUN HERE, writing an `[accounts.default]`
    // row into `accounts.toml` on every boot. It is gone — 2026-08-27, on the
    // operator's ruling that the machine default is *"a completely separate
    // system, not even visible to placement"*. The daemon does not create that
    // slot, does not need it to exist, and no longer holds the concept; the
    // `claude-accounts` CLI owns the slot and creates it when he uses it. An
    // `accounts.toml` that already carries the row (his does) is left exactly
    // as it stands — nothing here reads it, so nothing has to remove it.
    let mut changed = false;
    for (name, dir) in &config.accounts {
        let cd = if dir.is_empty() { None } else { Some(dir.clone()) };
        // **A CONFIG SEED CANNOT REINTRODUCE THE MACHINE DEFAULT.**
        //
        // `config.toml` has shipped an inline `default = ""` seed since before
        // any of this — an empty string is exactly how that file spells "the
        // machine default" — and this loop would faithfully `add` it, flip
        // `changed`, and save the row back into `accounts.toml` on the next
        // boot after anyone removed it. That is the reappearance path the
        // sibling's state migration would have lost to, arriving from a
        // direction no call site audit would have found, because no call site
        // is wrong.
        //
        // `Registry::save` refuses to persist it anyway. This is the second
        // lock, not a substitute for the first: without it the daemon would
        // still hold the row in memory for the rest of the process, and the
        // pool derivation would be reasoning about a slot the operator has
        // said is not the daemon's to know.
        if name == accounts::DEFAULT_ACCOUNT && cd.is_none() {
            tracing::debug!(
                "ignoring the `default` account seed in config.toml — the machine default is \
                 not a registered account and the daemon holds no concept of one"
            );
            continue;
        }
        if registry.get(name).map(|a| a.config_dir.clone()) != Some(cd.clone()) {
            registry.add(name, cd);
            changed = true;
        }
    }
    if changed {
        let _ = registry.save(&accounts_path);
    }
    // THE POOL — `pool.json` when it exists, else derived from the registry,
    // which is today's behaviour exactly. See `pool.rs` for why an absent file
    // is not materialised.
    let pool = pool::Pool::load(&data_dir.join("pool.json"), &registry)?;
    tracing::info!(
        entries = pool.entries.len(),
        names = ?pool.names(),
        "pool"
    );
    Ok(ThreadManager::new(store, registry, pool, config, data_dir))
}

/// Run the daemon to completion (until Ctrl-C): TAKE THE PORT, then build,
/// SERVE, and RECOVER behind the served port (re-adopt turns, re-arm retries,
/// re-dispatch queues — the boot half of G1/G10/Q4; R9.C7g moved it behind
/// the serve, see `crate::recovery`).
pub async fn run_daemon(config: Config) -> Result<()> {
    // Where the account helper scripts are installed (`helpers`): read from
    // the supervisor's CAULDRON_HOME once, here, and never in a library use.
    crate::helpers::adopt_cauldron_home_from_env();
    let host = config.host.clone();
    // **ONE PORT, THE CHASSIS PORT (R2.S4).** The daemon used to bind the
    // legacy door (`config.port`, 3651) here and stand the chassis up beside it
    // on a second port that was "never allowed to fail the boot". The legacy
    // door is gone, so the chassis port is THE port: it is taken first, it is
    // the singleton, and failing to take it fails the boot exactly as the
    // legacy bind did. `?`: a `THREADS_CHASSIS_PORT` that is not a port fails
    // the boot rather than quietly taking the file value — see
    // `Config::effective_chassis_port`.
    let port = config.effective_chassis_port()?;
    if port == 0 {
        return Err(Error::Config(
            "chassis_port = 0 asks this daemon to serve nothing: the chassis door is the \
             only door it has (the legacy :3651 listener was retired at R2.S4). Set \
             `chassis_port` (default 3653) or THREADS_CHASSIS_PORT to a real port."
                .into(),
        ));
    }
    // ── THE PORT, BEFORE EVERYTHING ──────────────────────────────────────
    //
    // The bind is this crate's ONLY mutual exclusion between two daemon
    // processes — no pidfile, no advisory lock on `threads.db`, no `daemons`
    // table. So it has to be the first thing a daemon does, ahead of every
    // write a second daemon would also make.
    //
    // It has been moved up twice. The first move put it ahead of `recover()`,
    // because the loser of a two-daemon race was consuming the operator's
    // messages and marking real queue rows delivered before discovering it was
    // not supposed to exist. But `build_manager` and `update.on_boot()` were
    // still above it, and those are not passive either: `build_manager` opens
    // the LIVE `threads.db` read-write and runs `apply_schema()` and may
    // rewrite `accounts.toml`, and `on_boot()` clears the durable
    // queued-restart record, promotes `threads.last-good` and appends to
    // `restarts.jsonl`.
    //
    // That is not hypothetical. The daemon's own self-update `execv`s, leaving
    // the port unheld for ~25 ms; AUI's health probe lands in that gap and
    // spawns a second daemon, which loses. It has fired on 12 of the last 13
    // self-updates, and on 2026-08-20 the loser (pid 79138) and the incumbent
    // (pid 2082) appended their `boot` lines to `restarts.jsonl` at the same
    // instant and destroyed both of them.
    //
    // With the bind first, a losing daemon exits having touched nothing — no
    // store, no registry, no pending record, no last-good, no ledger line. The
    // race becomes harmless rather than merely rare.
    //
    // R9.C7g: serving NO LONGER waits for recovery. It used to — the listener
    // was HELD and not accepted on until `recover()` returned — and on
    // 2026-10-20 that was ~60 s of 252 children resuming with `/health`
    // unreachable. Recovery now runs behind a served port; see `crate::recovery`.
    //
    // Nothing that writes, anywhere, may move above this line.
    // `tests/daemon_race.rs::a_daemon_that_loses_the_port_race_writes_nothing`
    // is what says so.
    let addr: SocketAddr = format!("{host}:{port}")
        .parse()
        .map_err(|e| Error::Config(format!("invalid bind addr {host}:{port}: {e}")))?;
    let listener = server::bind(addr).await?;
    let bound = listener
        .local_addr()
        .map_err(|e| Error::Config(format!("serving on {host}:{port}: {e}")))?;

    // ── R9.C7i: THE OFF-RUNTIME HEALTH DOOR, BOUND BEFORE ANYTHING SLOW ────
    //
    // AFTER the chassis bind (a daemon that loses the port race must not hold
    // the door either) and BEFORE the store opens, so the holder's probe gets
    // an answer from the first moment. A set `THREADS_HEALTH_ADDR` that cannot
    // be bound fails the boot. See `crate::health_door`.
    let door = match health_door::addr_from_env().map_err(Error::Config)? {
        Some(a) => {
            let d = health_door::Door::start(a, health_door::stall_from_env()).map_err(|e| {
                Error::Config(format!("binding the health door {a} ({}): {e}", health_door::ADDR_ENV))
            })?;
            tracing::info!(
                addr = %d.addr(),
                stall_after_secs = d.stall_after().as_secs(),
                "health door: /health answered off the runtime; 503 `stalled` once the runtime lag is past this"
            );
            Some(d)
        }
        None => None,
    };

    // ── R9.C7h: SERVE THE PORT NOW; OPEN (AND MIGRATE) THE STORE BEHIND IT ──
    //
    // C7g bound first and then ran `build_manager` before anything accepted
    // on the listener, so a store migration (R10.M1's queue backfill: ~72 s on
    // the 4.3 GB prod store, DEPLOY-9h) was 72 s of a bound port answering
    // nothing. The listener is served from HERE, by `crate::startup`'s router:
    // 503 `migrating` while a migration announced by `Store::open_noticing`
    // runs (bounded: `recovery_stuck` past `recovery::STUCK_ENV`), and
    // otherwise each request waits for the chassis and is handed to it. The
    // serve writes nothing, so the port-race invariant below still holds.
    let startup = std::sync::Arc::new(startup::Startup::new());
    // R9.C7i: the door's answer is computed on the runtime, every stamp:
    // `Startup`'s until the chassis is ready, then the chassis verdict.
    let door_ready: std::sync::Arc<std::sync::OnceLock<(liveness::Heartbeat, liveness::Extras)>> =
        std::sync::Arc::new(std::sync::OnceLock::new());
    let door_stamp = door.as_ref().map(|d| {
        let (st, ready) = (std::sync::Arc::clone(&startup), std::sync::Arc::clone(&door_ready));
        d.spawn_stamp(move || match ready.get() {
            Some((hb, extras)) => health_door::ready_answer(hb, extras()),
            None => st.health_answer(),
        })
    });
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let pre_chassis = startup.router();
    let handle = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, pre_chassis)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
        {
            tracing::error!(error = %e, daemon = server::DAEMON_NAME, "chassis server error");
        }
    });
    // ── THE DOOR KEY: THE CHASSIS DOOR IS CLOSED BY DEFAULT ──────────────
    //
    // After the bind (a daemon that loses the port race writes nothing) and
    // before the chassis exists (it reads the secret once). With no secret
    // configured, the key file is read or minted and every client presents
    // it; a key that cannot be made fails the boot rather than opening the
    // door. See `crate::door_key`.
    let mut config = config;
    // This crate's own tests only (`test-seams`, never in a production
    // build): `THREADS_DOOR_OPEN=1` serves the open door the tests were
    // written against. A release binary has no way to open it.
    let open_for_tests = cfg!(feature = "test-seams") && std::env::var("THREADS_DOOR_OPEN").as_deref() == Ok("1");
    if config.configured_secret().is_none() && !open_for_tests {
        let p = config.door_key_path()?;
        let key = door_key::ensure(&p)
            .map_err(|e| Error::Config(format!("the door key {}: {e}; refusing to serve an open door", p.display())))?;
        tracing::info!(path = %p.display(), "door key: every client must present it");
        config.door_key = Some(key);
    }
    // Off the reactor: `Store::open` is synchronous SQLite and a migration can
    // hold it for a minute.
    let manager = {
        let st = std::sync::Arc::clone(&startup);
        tokio::task::spawn_blocking(move || build_manager_noticing(config, &|step| st.notice(step)))
            .await
            .map_err(|e| Error::Internal(format!("opening the store: {e}")))??
    };
    startup.opened();
    // ── THE CONSUMER LEDGER (2026-09-22) ─────────────────────────────────
    //
    // *"By default all chassis should do this"* — so it is wired here, with no
    // configuration and nothing to switch on, for every daemon that is going to
    // serve consumers.
    //
    // **HERE and not in `ThreadManager::new`.** A manager built by a CLI verb
    // or by a test serves nobody, and a producer with no consumers has no
    // consumer history to record; wiring it in the constructor would have every
    // `cargo test` in the crate appending to the operator's real ledger and
    // interleaving with every other test binary. `run_daemon` is the chassis.
    //
    // **AFTER the bind, like everything else that writes.** A daemon that loses
    // the port race must exit having touched nothing, and
    // `tests/daemon_race.rs::a_daemon_that_loses_the_port_race_writes_nothing`
    // says so. (In fact nothing is written even here: the file half is lazy and
    // creates neither directory nor file until a consumer actually subscribes.)
    if let Some(path) = consumers::producer_ledger_path(server::DAEMON_NAME) {
        manager.hub.consumers().attach(
            path,
            server::DAEMON_NAME,
            &manager.boot_id,
            env!("CARGO_PKG_VERSION"),
        );
    } else {
        tracing::warn!(
            "neither CAULDRON_HOME nor HOME is set; the consumer ledger has no file \
             half. `shapes/list` still reports who is subscribed — only the history \
             is not recorded"
        );
    }
    // THE UPDATE PROTOCOL, next (intent item 64). Before anything is served:
    // reconcile the durable pending-restart record against the image we just
    // booted from, and promote that image to last-good. `start_watchers` (from
    // `recover`/`serve`) arms the binary watch.
    manager.update.on_boot().await;
    // ── R9.C7g: RECOVERY IS MARKED, NOT AWAITED ───────────────────────────
    //
    // `begin` BEFORE the server is built, so the very first `/health` already
    // reads `recovering` and the very first request that needs recovery state
    // already waits for it. The recovery itself is spawned below, after the
    // serve task, so the port is answering before the first child resumes.
    manager.update.recovery().begin_after(startup.migrated_for());
    // Cheap handles kept back for the shutdown path: `Store` wraps an `Arc` and
    // `update` already IS one. `manager` itself moves into the server below.
    let store = manager.store.clone();
    let gate = std::sync::Arc::clone(&manager.update);
    // The drain door (R9.C7c) needs the manager after it moves into the server.
    let drain_door = spawn_drain_signals(manager.clone());
    let recovery_manager = manager.clone();
    // the rollback marker says `running` from now until a clean stop.
    let marker_manager = manager.clone();
    marker_manager.write_local_stop_marker(false);
    let mut local_sweep_store = manager.local_lane().map(|l| l.store().to_path_buf());
    // #30: logins a previous run prepared and never settled are held
    // again, so each is still judged and its parked copy never orphaned.
    {
        let logins = manager.logins.clone();
        tokio::spawn(async move { logins.recover().await });
    }
    // SH-A4: the attached-session pid reaper (`liveness::spawn_attach_reaper`).
    if let Some(period) = liveness::attach_reap_period_from_env() {
        let _reaper = liveness::spawn_attach_reaper(manager.clone(), period);
    }
    // R10.H2 (HEALTH F3): the subagent health invariant, every
    // `health_check::PERIOD`. Read-only over the store, the ledgers and the
    // process table; never the managed close lock.
    let health_task = health_check::spawn(manager.clone(), health_check::Health::new());

    // ── THE SERVER ────────────────────────────────────────────────────────
    //
    // The chassis over the manager, on the listener taken first. `ThreadManager`
    // is `Clone` over `Arc` fields — `hub`, `store`, `update` — so this is the
    // same hub, store and update gate everything else in this function holds.
    // ── R9.C6: `/health` REFLECTS STORE LIVENESS ──────────────────────────
    //
    // Shapewire's own `/health` answers from identity alone, so it stays 200
    // while every store-bound task is stuck behind the write mutex — the wedge
    // that has actually happened. The heartbeat pings the store off the
    // reactor; the layer answers 503 once the last good ping is older than its
    // bound. See `liveness`. Served here (rather than through
    // `Chassis::serve_on_with_shutdown`) only so the layer can wrap the router;
    // the serve itself is the same `axum::serve` with the same graceful stop.
    let heartbeat = liveness::Heartbeat::from_env();
    let pinged = store.clone();
    let heartbeat_task = liveness::spawn(heartbeat.clone(), liveness::HEARTBEAT_PERIOD, move || {
        pinged.ping().map_err(|e| e.to_string())
    });
    tracing::info!(
        stale_after_secs = heartbeat.stale_after().as_secs(),
        "liveness: /health answers 503 once the store heartbeat is older than this"
    );
    // R9.C7d: a stale `/health` still says whether turns are running and
    // whether a drain is under way, so the supervisor can drain before it
    // relaunches a wedged daemon.
    let gate_503 = manager.update.clone();
    // #32: and where the account helpers are, and whether each would run.
    let helpers_home = manager.data_dir().to_path_buf();
    let extras: liveness::Extras = std::sync::Arc::new(move || {
        let mut m = gate_503.health_extras();
        m.insert("helpers".into(), crate::helpers::report(&helpers_home));
        m
    });
    let _ = door_ready.set((heartbeat.clone(), std::sync::Arc::clone(&extras)));
    let app = liveness::layer(chassis::chassis(std::sync::Arc::new(manager)).into_router(), heartbeat, extras);
    // R9.C7h: the port has been served since the bind; from here the chassis
    // answers every request.
    startup.ready(app);
    tracing::info!("threads daemon listening on ws://{bound}/ws (the chassis door)");

    // ── R9.C7g: BOOT RECOVERY, BEHIND THE SERVED PORT ─────────────────────
    //
    // The same `recover()` as before, in the same order relative to everything
    // that writes (after the bind, after `on_boot`) — only no longer ahead of
    // the serve. It holds a REQUEST PERMIT for its whole run, so the update
    // gate's quiet condition (and cauldron's quiet re-pin, which reads
    // `restart_gate` off `/health`) treats a recovering daemon as busy: a
    // self-update or a re-pin never lands in the middle of a resume.
    let recovery_task = {
        let mgr = recovery_manager;
        // r37 (doctrine 10): the recovery runs in its OWN task so its panic
        // is seen here — a panicked recovery used to leave `/health` at 200
        // `recovering` forever. Now the process exits non-zero and the holder
        // relaunches it. A recovery that never returns is bounded on the
        // `/health` side instead (`recovery::STUCK_ENV` → 503).
        let work = {
            let mgr = mgr.clone();
            tokio::spawn(async move {
                let _busy = mgr.update.enter_request();
                crate::recovery::fault_seam().await;
                mgr.recover().await;
            })
        };
        let abort = work.abort_handle();
        let watcher = tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            match work.await {
                Ok(()) => {
                    mgr.update.recovery().finish();
                    tracing::info!(
                        elapsed_ms = t0.elapsed().as_millis() as u64,
                        "boot recovery done; /health reports ok"
                    );
                }
                Err(e) if e.is_panic() => {
                    tracing::error!(
                        exit = crate::recovery::PANIC_EXIT_CODE,
                        "boot recovery PANICKED; exiting so the supervisor relaunches this daemon \
                         (recovery re-derives from durable state on the next boot)"
                    );
                    std::process::exit(crate::recovery::PANIC_EXIT_CODE);
                }
                Err(_) => {} // cancelled: the stop path aborted it
            }
        });
        (watcher, abort)
    };

    // Bound the WAL's high-water mark while we run, rather than only on the way
    // out. Started AFTER the port is held (and, since R9.C7g, while boot
    // recovery may still be running behind the served port), so it can never
    // be the thing a losing daemon does to a store it does not own.
    let wal_keeper = spawn_wal_keeper(store.clone());

    let first = wait_for_stop_signal(|| {
        if let Some(d) = &door {
            d.watch_sigterm();
        }
    })
    .await;
    if let Some(d) = &door {
        d.stop_heard();
    }
    tracing::info!(signal = %first, "stop requested — draining before exit");
    drain_door.abort();

    // Stop ACCEPTING. Connections already in flight are left to finish; this is
    // the whole difference between asking and killing.
    let _ = shutdown_tx.send(());

    let outcome = drain(&gate, SHUTDOWN_DRAIN_SECS).await;
    tracing::info!(outcome = %outcome, "drain complete");
    // what a rollback to a daemon without local support would mistreat,
    // recorded at the stop it would follow (one read, off the reactor).
    let _ = tokio::task::spawn_blocking(move || marker_manager.write_local_stop_marker(true)).await;
    // No local turn's process outlives the daemon: whatever the drain did not
    // see end (a `nohup`, a double fork) is killed by its sandbox mark.
    if let Some(store) = local_sweep_store.take() {
        let _ = tokio::task::spawn_blocking(move || crate::local_sandbox::sweep_lane(&store)).await;
    }

    // The serve task resolves once the last in-flight connection is done. Bound
    // it: a wedged connection must not hold the port open forever, because the
    // supervisor's next rung is a signal and the one after that is a kill.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;

    // Stop the interval keeper before the shutdown checkpoint, so the two are
    // not both trying to fold the WAL as we exit. NOTE what this does and does
    // not do: `abort()` cancels the TASK, not the `spawn_blocking` closure
    // inside it, so a keeper checkpoint already in flight keeps running and
    // keeps holding the store mutex. That is one of the ways the shutdown
    // checkpoint below can find the primary connection busy, and it is why that
    // call has a SECOND DOOR rather than a longer wait.
    wal_keeper.abort();
    heartbeat_task.abort();
    health_task.abort();
    if let Some(t) = door_stamp {
        t.abort();
    }
    // A stop that lands mid-recovery: recovery is idempotent by design (every
    // pass re-derives from durable state), so the next boot finishes it.
    recovery_task.1.abort();
    recovery_task.0.abort();

    // BOUNDED, and off the reactor. The old call was `store.checkpoint()`,
    // which waits for the store mutex with no ceiling at all — so a wedged
    // store did not degrade the clean shutdown, it DEFEATED it, and the
    // supervisor's ladder ran all the way to SIGKILL with the WAL unfolded.
    // See `Store::checkpoint_for_shutdown` for the ladder, and for why the
    // bound is on WAITING rather than on the fold.
    let closing = store.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        closing.checkpoint_for_shutdown(std::time::Duration::from_secs(
            SHUTDOWN_CHECKPOINT_BUDGET_SECS,
        ))
    })
    .await;
    match outcome {
        Ok(store::ShutdownCheckpoint::Refused { waited, error }) => tracing::error!(
            waited_ms = waited.as_millis() as u64,
            %error,
            "store checkpoint found NO way in before its budget ran out; exiting anyway. \
             The next boot recovers the WAL, which is what WAL recovery is for — but a \
             store that could not be reached at shutdown is a store that was WEDGED at \
             shutdown, and that is the news here."
        ),
        Ok(ref o) if o.report().is_some_and(|r| r.fully_reclaimed()) => {
            let r = o.report().expect("matched on Some");
            tracing::info!(
                door = o.door(),
                waited_ms = o.waited().as_millis() as u64,
                log_frames = r.log_frames,
                wal_bytes_before = r.wal_bytes_before,
                "store checkpointed; WAL folded back and truncated"
            )
        }
        // A shutdown checkpoint that did NOT fully reclaim is the exact state
        // that used to leave an 87 MB WAL for the next boot to recover from.
        // It is not fatal — we still exit — but it is never again silent.
        Ok(ref o) => {
            let r = o.report().expect("Refused is handled above");
            tracing::warn!(
                door = o.door(),
                waited_ms = o.waited().as_millis() as u64,
                busy = r.busy,
                log_frames = r.log_frames,
                checkpointed_frames = r.checkpointed_frames,
                wal_bytes_after = r.wal_bytes_after,
                "store checkpoint did NOT fully reclaim the WAL; the next boot will \
                 recover from what is left"
            )
        }
        // The blocking pool is gone, which happens during shutdown. Nothing to
        // report and nothing to fix — and never a reason to refuse to exit: a
        // daemon that will not exit is a held port, which is the actual outage.
        Err(e) => tracing::error!(error = %e, "store checkpoint could not be run; exiting anyway"),
    }

    tracing::info!("threads daemon shut down cleanly");
    Ok(())
}

/// How long a clean shutdown will wait for in-flight work before giving up on
/// it. Must stay comfortably below the supervisor's own rung-2 wait, or the
/// supervisor escalates to a signal while the daemon is still draining and the
/// two mechanisms fight. `~/.threads-supervisor/supervise-service.sh` waits 60s.
const SHUTDOWN_DRAIN_SECS: u64 = 45;

/// How long the shutdown checkpoint will WAIT FOR A WAY IN before giving up.
///
/// It has to fit inside what is left of the supervisor's rung-2 wait after the
/// drain: `supervise-service.sh` waits 60s, [`SHUTDOWN_DRAIN_SECS`] takes up to
/// 45 of them and the bounded wait on the serve task takes up to 5 more, so 5s
/// here leaves 5s of margin. A larger number would not buy a better outcome —
/// the store either comes free in a moment or is genuinely wedged, and the
/// SECOND DOOR (a connection of the checkpoint's own) is the answer to the
/// second case, not a longer wait.
///
/// Half of it is spent on the write mutex and the rest becomes the second
/// connection's `busy_timeout`. It bounds WAITING, never the fold itself — see
/// [`Store::checkpoint_for_shutdown`].
const SHUTDOWN_CHECKPOINT_BUDGET_SECS: u64 = 5;

/// How often the WAL keeper runs a PASSIVE checkpoint (WAL-1).
///
/// PASSIVE never waits on a reader and folds back only what no reader pins, so
/// running it often costs one short hold of the write mutex and keeps the
/// unfolded tail small for the TRUNCATE that follows it. It is also the keeper's
/// tick: every other interval below is a multiple of this one.
const WAL_PASSIVE_INTERVAL_SECS: u64 = 30;

/// How often the WAL keeper attempts a drained TRUNCATE when the last one
/// reclaimed the file.
///
/// Five minutes is chosen against the cost of the operation, not against a
/// growth rate: at the steady-state size (~4 MB, which is `wal_autocheckpoint`
/// at 1000 pages) a TRUNCATE is milliseconds, and the drain in front of it
/// parks readers for at most [`store::WAL_DRAIN_BOUND`].
const WAL_CHECKPOINT_INTERVAL_SECS: u64 = 300;

/// How often it tries again while the last attempt did NOT reclaim: a WAL
/// that is not being reset grows for as long as nothing resets it, and 300 s
/// of growth under load was measured at 70 MB on a large store.
const WAL_RETRY_INTERVAL_SECS: u64 = 60;

/// Below this, there is nothing worth draining the read pool for.
///
/// Auto-checkpoint already holds the steady state near 4 MB. The truncate
/// exists for the file that has grown PAST that and would otherwise stay grown,
/// so it skips the ordinary case entirely.
const WAL_CHECKPOINT_FLOOR_BYTES: u64 = 8 * 1024 * 1024;

/// How many drained truncates in a row may fail to reclaim before the keeper
/// says so at WARN. One is weather (a long read happened to be in flight);
/// three in a row, at the retry interval, is a reader or a load that will not
/// let the WAL go, and that is how the file grows without bound.
const WAL_BUSY_WARN_STREAK: u32 = 3;

/// The keeper's schedule and memory, separated from the loop so the decisions
/// can be tested without a 30 s clock.
#[derive(Debug, Default)]
pub struct WalKeeperState {
    /// Seconds since the last TRUNCATE attempt; `None` before the first.
    since_truncate: Option<u64>,
    /// Consecutive TRUNCATE attempts that did not reclaim.
    busy_streak: u32,
}

impl WalKeeperState {
    /// Advance by one tick and say whether a TRUNCATE is due, given the
    /// current `-wal` size.
    pub fn truncate_due(&mut self, tick_secs: u64, wal_bytes: u64) -> bool {
        let since = self.since_truncate.map_or(u64::MAX, |s| s.saturating_add(tick_secs));
        self.since_truncate = Some(since);
        if wal_bytes < WAL_CHECKPOINT_FLOOR_BYTES {
            return false;
        }
        let every = if self.busy_streak > 0 {
            WAL_RETRY_INTERVAL_SECS
        } else {
            WAL_CHECKPOINT_INTERVAL_SECS
        };
        since >= every
    }

    /// Record an attempt. Returns the busy streak when it has reached
    /// [`WAL_BUSY_WARN_STREAK`] — the caller's cue to WARN — else `None`.
    pub fn attempted(&mut self, reclaimed: bool) -> Option<u32> {
        self.since_truncate = Some(0);
        if reclaimed {
            self.busy_streak = 0;
            return None;
        }
        self.busy_streak += 1;
        (self.busy_streak >= WAL_BUSY_WARN_STREAK).then_some(self.busy_streak)
    }

    pub fn busy_streak(&self) -> u32 {
        self.busy_streak
    }
}

/// Keep the WAL bounded while the daemon runs, and say so when it cannot.
///
/// **Why this exists.** `Store::checkpoint` ran only on the way out of
/// [`run_daemon`], so the `-wal` file's high-water mark was permanent for the
/// daemon's uptime. That once cost three days of growth to 87 MB, a health
/// endpoint at 2.1s against tts's 0.03s, and finally a daemon too wedged to
/// answer the SIGTERM whose checkpoint would have fixed it.
///
/// **Why it changed.** The first keeper ran a bare TRUNCATE every 300 s
/// with the read pool still lending. Under load the pool's own readers overlap,
/// so SQLite never got a moment with no read marks: the writer could not wrap
/// the WAL and the TRUNCATE waited its 5 s holding the write mutex and returned
/// `busy=1`. A large store reached 160 MB that way. Now:
///
/// * every [`WAL_PASSIVE_INTERVAL_SECS`], a PASSIVE checkpoint — never waits;
/// * when the file is past the floor and a TRUNCATE is due, one behind a
///   bounded reader drain ([`Store::truncate_drained`]) — the moment with no
///   readers is made rather than waited for, and a drain that cannot finish in
///   [`store::WAL_DRAIN_BOUND`] skips instead of blocking;
/// * `journal_size_limit` on the writer ([`store::JOURNAL_SIZE_LIMIT_BYTES`]).
///
/// Every result is logged at DEBUG; [`WAL_BUSY_WARN_STREAK`] attempts in a row
/// that did not reclaim are logged at WARN.
pub fn spawn_wal_keeper(store: Store) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // The first fold comes at 30 s, not 300 s, so an incarnation that
        // dies young still gets one: the first tick is
        // WAL_PASSIVE_INTERVAL_SECS = 30 s, and a fresh state makes a
        // TRUNCATE due on that first tick whenever the file is past the floor.
        let period = std::time::Duration::from_secs(WAL_PASSIVE_INTERVAL_SECS);
        let mut state = WalKeeperState::default();
        loop {
            tokio::time::sleep(period).await;

            // Both checkpoints are blocking; keep them off the async workers
            // so a large fold cannot stall the reactor.
            let s = store.clone();
            let passive = match tokio::task::spawn_blocking(move || s.checkpoint_passive()).await
            {
                Ok(r) => r,
                // The blocking pool is gone, which happens during shutdown.
                Err(_) => return,
            };
            match passive {
                Ok(r) => tracing::debug!(
                    mode = "PASSIVE",
                    busy = r.busy,
                    log_frames = r.log_frames,
                    checkpointed_frames = r.checkpointed_frames,
                    wal_bytes = r.wal_bytes_after,
                    "wal keeper: checkpoint"
                ),
                Err(e) => tracing::warn!(error = %e, "wal keeper: PASSIVE checkpoint failed"),
            }

            if !state.truncate_due(WAL_PASSIVE_INTERVAL_SECS, store.wal_bytes()) {
                continue;
            }
            let s = store.clone();
            let truncated = match tokio::task::spawn_blocking(move || {
                s.truncate_drained(store::WAL_DRAIN_BOUND)
            })
            .await
            {
                Ok(r) => r,
                Err(_) => return,
            };
            let t = match truncated {
                Ok(t) => t,
                Err(e) => {
                    state.attempted(false);
                    tracing::warn!(error = %e, "wal keeper: TRUNCATE failed");
                    continue;
                }
            };
            let r = t.report();
            tracing::debug!(
                mode = "TRUNCATE",
                outcome = t.outcome(),
                busy = r.map(|r| r.busy),
                log_frames = r.map(|r| r.log_frames),
                checkpointed_frames = r.map(|r| r.checkpointed_frames),
                wal_bytes_before = r.map(|r| r.wal_bytes_before),
                wal_bytes_after = r.map(|r| r.wal_bytes_after),
                detail = ?t,
                "wal keeper: checkpoint"
            );
            if let Some(streak) = state.attempted(t.reclaimed()) {
                tracing::warn!(
                    streak,
                    outcome = t.outcome(),
                    wal_bytes = store.wal_bytes(),
                    detail = ?t,
                    "wal keeper: the WAL has not been truncated for {streak} attempts in a \
                     row — something is holding reads (or the write mutex) past the drain \
                     bound every time. This is how the file grows without bound."
                );
            }
        }
    })
}

/// **THE DRAIN DOOR** (R9.C7c, gap C-7): `SIGUSR1` begins a drain, `SIGUSR2`
/// cancels it. See [`ThreadManager::set_draining`].
///
/// A signal rather than a WS method, because the asker is the supervisor that
/// launched this process and already signals it by pid to stop it; it holds no
/// socket client and needs no answer — what the drain is doing is read back off
/// `/health` (`restart_gate.draining_since`, `restart_gate.turns`). Both are
/// idempotent, so the supervisor may repeat one every pass.
///
/// **The danger, and why it cannot be reached:** the default disposition of
/// `SIGUSR1` is to TERMINATE. A build without this door would die of the
/// request instead of draining. The supervisor therefore sends it only when the
/// RUNNING build's declaration declares `[quiet.drain]` AND that process's own
/// `/health` carries `restart_gate.draining_since` — two witnesses that this
/// door exists (`cli/src/daemon.rs`, `read_gate`).
fn spawn_drain_signals(manager: ThreadManager) -> tokio::task::JoinHandle<()> {
    use tokio::signal::unix::{signal, SignalKind};
    tokio::spawn(async move {
        let (mut on, mut off) = match (
            signal(SignalKind::user_defined1()),
            signal(SignalKind::user_defined2()),
        ) {
            (Ok(a), Ok(b)) => (a, b),
            (a, b) => {
                tracing::error!(
                    usr1 = a.is_ok(),
                    usr2 = b.is_ok(),
                    "could not install the drain door's signal handlers; a re-pin cannot drain \
                     this process"
                );
                return;
            }
        };
        loop {
            tokio::select! {
                Some(()) = on.recv() => { manager.set_draining(true); }
                Some(()) = off.recv() => { manager.set_draining(false); }
                else => return,
            }
        }
    })
}

/// Block until someone asks this process to stop.
///
/// **Before 2026-09-02 this was `ctrl_c()` alone, which on Unix is SIGINT and
/// ONLY SIGINT.** Nothing sends this daemon a SIGINT — it runs under launchd,
/// supervised by a bash script, and every stop that has ever actually happened
/// to it arrived as SIGTERM. So the one shutdown path the daemon had was
/// unreachable in production, and SIGTERM fell through to its default
/// disposition: immediate termination, no unwinding, no `Drop`, no checkpoint.
/// The supervisor's "terminate it politely" rung was therefore identical in
/// effect to its "kill it" rung, and the ladder between them was decorative.
///
/// R9.C7i: `after_install` runs once tokio's SIGTERM handler is installed, so
/// a second watcher (the health door's) never replaces the default disposition
/// while nothing on the runtime is listening.
async fn wait_for_stop_signal(after_install: impl FnOnce()) -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            after_install();
            tokio::select! {
                _ = term.recv() => "SIGTERM",
                _ = tokio::signal::ctrl_c() => "SIGINT",
            }
        }
        Err(e) => {
            // Registration can only fail on a broken runtime. Degrade to the
            // old behaviour rather than refusing to serve.
            tracing::error!(error = %e, "could not install a SIGTERM handler; SIGINT only");
            let _ = tokio::signal::ctrl_c().await;
            "SIGINT"
        }
    }
}

/// Wait for the daemon to reach the same quiet condition the self-update path
/// requires, or for a second stop signal, or for the deadline.
///
/// The predicate is deliberately [`update::Blockers::quiet`] and not "no turns
/// running". A turn SURVIVES this exit — it has its own process group, its own
/// stdout file, a durable `running_turns` row, and `recover()` adopts it on the
/// far side. Waiting for turns to reach zero is waiting for a fleet-wide idle
/// that measured 266 minutes on this daemon, so it would convert every clean
/// shutdown into a timeout and hand the decision to the supervisor's kill rung.
/// `spawning` is the state that genuinely cannot survive, and it is the state
/// this waits on.
///
/// A SECOND signal abandons the wait. That is what makes the supervisor's rung 3
/// distinct from its rung 2 without a second mechanism: the same signal, sent
/// twice, means "stop waiting for the work and close the database now".
async fn drain(gate: &update::UpdateGate, secs: u64) -> String {
    use tokio::signal::unix::{signal, SignalKind};
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut second = signal(SignalKind::terminate()).ok();

    loop {
        let blockers = gate.peek();
        if blockers.quiet() {
            return format!("quiet ({})", blockers.describe());
        }
        if tokio::time::Instant::now() >= deadline {
            return format!("TIMED OUT after {secs}s still busy ({})", blockers.describe());
        }
        let tick = tokio::time::sleep(std::time::Duration::from_millis(100));
        match second.as_mut() {
            Some(sig) => {
                tokio::select! {
                    _ = tick => {}
                    _ = sig.recv() => {
                        return format!(
                            "ABANDONED on a second signal, still busy ({})",
                            blockers.describe()
                        );
                    }
                }
            }
            None => tick.await,
        }
    }
}
