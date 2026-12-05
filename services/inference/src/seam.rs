//! **The service's cauldron seam** (the `CAULDRON_BIND` line protocol, on
//! loopback), registered with the warnings attestation as every cauldron
//! service does. Its verbs, each answering one JSON line:
//!
//! - `STATUS <key> {}`: the state (`idle`, `loading`, `ready`, or `unloading`
//!   while an unload waits for its child to exit), the loaded
//!   model (name, sha256, context, memory estimate, child pid, port, when it
//!   was loaded, how long it has been idle and when it unloads), the
//!   runtime (path, version, build), the settings, the registered names,
//!   the request in flight, crashes and the backoff, the last unload;
//! - `COMPLETE <key> {model?, system?, user, schema?, max_output_tokens?,
//!   timeout_s?, temperature?, request_id?}`: one completion
//!   ([`crate::complete`]), loading the model first if needed; the line
//!   is answered when the completion is. One at a time: another meanwhile
//!   is answered `busy`;
//! - `CANCEL <key> {request_id}`: stop that request if it is in flight;
//! - `UNLOAD <key> {force?}`: unload the model now; a leased model only with
//!   `force: true`;
//! - `LEASE <key> {model, holder, ttl_s?, context?}`: the model loaded for the
//!   holder's own requests (the threads daemon's local turns), answered with
//!   `{lease_id, addr, api_key, alias, context, sha256, gen, ttl_s}`: the
//!   child's loopback address and per-load key. While a lease lives the model
//!   is not unloaded for idleness and not swapped; see
//!   [`crate::supervisor`];
//! - `RENEW <key> {lease_id, holder}`: keep it for another `ttl_s`;
//!   `lease_lost`, with why, once it has ended; `release_requested` when
//!   someone is waiting;
//! - `RELEASE <key> {lease_id, holder}`: end it;
//! - `WITHDRAW <key> {holder}`: the holder no longer wants what it was
//!   refused (a cancelled or failed turn): its request is forgotten, so no
//!   holder is told to give its lease up for a requester that is gone;
//! - `PING`.
//!
//! Every verb but `PING` answers only a line carrying a key ([`crate::key`]):
//! `LEASE`, `RENEW`, `RELEASE` and `WITHDRAW` the LEASE key (`lease.secret`,
//! which only the threads daemon reads), every other verb the door key. A
//! lease is renewed or released only by the holder that took it. A refusal is
//! `{"ok": false, code, message, detail?}`.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{bail, Result};
use env::seams::ServiceEnv;
use env::warnings::{Conn, Export, Service, ServesWarnings, Verb};
use serde_json::{json, Map, Value};

use crate::key::Key;
use crate::supervisor::{Refusal, Supervisor};

/// What the verbs share.
pub struct State {
    pub sup: Arc<Supervisor>,
    pub key: Key,
    /// The lease key ([`crate::key::LEASE_FILE`]).
    pub lease_key: Key,
}

impl State {
    fn args(&self, rest: &str) -> Result<Map<String, Value>, Value> {
        let (given, _) = rest.split_once(' ').unwrap_or((rest, ""));
        if given.is_empty() || !self.key.is(given) {
            return Err(Refusal::new("unauthorized", "this verb answers only a line carrying the inference door key (door.secret)").json());
        }
        Self::body(rest)
    }

    /// The arguments of a lease verb: the line must carry the LEASE key.
    fn lease_args(&self, rest: &str) -> Result<Map<String, Value>, Value> {
        let (given, _) = rest.split_once(' ').unwrap_or((rest, ""));
        if given.is_empty() || !self.lease_key.is(given) {
            return Err(Refusal::new(
                "unauthorized",
                "lease verbs answer only a line carrying the lease key (lease.secret), which only the threads daemon reads",
            )
            .json());
        }
        Self::body(rest)
    }

    fn body(rest: &str) -> Result<Map<String, Value>, Value> {
        let (_, body) = rest.split_once(' ').unwrap_or((rest, ""));
        let body = body.trim();
        if body.is_empty() {
            return Ok(Map::new());
        }
        match serde_json::from_str::<Value>(body) {
            Ok(Value::Object(m)) => Ok(m),
            _ => Err(Refusal::new("usage", "one JSON object follows the key").json()),
        }
    }

    pub fn status(&self, rest: &str) -> Value {
        match self.args(rest) {
            Ok(_) => self.sup.status(),
            Err(v) => v,
        }
    }

    pub fn complete(&self, rest: &str) -> Value {
        let a = match self.args(rest) {
            Ok(a) => a,
            Err(v) => return v,
        };
        let data_root = self.sup.data_root.clone();
        let ask = match crate::complete::parse(&a, || {
            let r = inference_registry::Registry::load(&data_root).map_err(|e| Refusal::new("settings", format!("{e:#}")))?;
            r.default_model().map(|m| m.name.clone()).map_err(|e| Refusal::new("unknown_model", format!("{e:#}")))
        }) {
            Ok(x) => x,
            Err(r) => return r.json(),
        };
        match self.sup.complete(&ask) {
            Ok(v) => v,
            Err(r) => {
                let mut v = r.json();
                v["request_id"] = json!(ask.request_id);
                v
            }
        }
    }

    pub fn cancel(&self, rest: &str) -> Value {
        let a = match self.args(rest) {
            Ok(a) => a,
            Err(v) => return v,
        };
        match a.get("request_id").and_then(Value::as_str) {
            Some(id) => self.sup.cancel(id),
            None => Refusal::new("usage", "CANCEL needs `request_id`").json(),
        }
    }

    pub fn unload(&self, rest: &str) -> Value {
        let a = match self.args(rest) {
            Ok(a) => a,
            Err(v) => return v,
        };
        let force = a.get("force").and_then(Value::as_bool).unwrap_or(false);
        match self.sup.unload_asked(force) {
            Ok(Some(v)) => json!({"ok": true, "unloaded": v}),
            Ok(None) => json!({"ok": true, "unloaded": null, "detail": "no model was loaded"}),
            Err(r) => r.json(),
        }
    }

    /// The keys a `LEASE` may carry.
    pub const LEASE_KEYS: &'static [&'static str] = &["model", "holder", "ttl_s", "context"];

    pub fn lease(&self, rest: &str) -> Value {
        let a = match self.lease_args(rest) {
            Ok(a) => a,
            Err(v) => return v,
        };
        if let Some(k) = a.keys().find(|k| !Self::LEASE_KEYS.contains(&k.as_str())) {
            return Refusal::new("usage", format!("`{k}` is not a key of a lease request ({})", Self::LEASE_KEYS.join(", "))).json();
        }
        let Some(model) = a.get("model").and_then(Value::as_str).filter(|m| inference_registry::name_ok(m)) else {
            return Refusal::new("usage", "LEASE needs `model`, a registered model name").json();
        };
        let Some(holder) = a.get("holder").and_then(Value::as_str).filter(|h| crate::complete::plain(h)) else {
            return Refusal::new("usage", "LEASE needs `holder`, who holds it (letters, digits, `.`, `_`, `:`, `-`)").json();
        };
        let ttl = match a.get("ttl_s") {
            None => crate::supervisor::LEASE_TTL_DEFAULT,
            Some(v) => match v.as_u64() {
                Some(n) => std::time::Duration::from_secs(n),
                None => return Refusal::new("usage", "`ttl_s` is a whole number of seconds").json(),
            },
        };
        let context = match a.get("context") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                Some(n) => Some(n),
                None => return Refusal::new("usage", "`context` is a whole number of tokens").json(),
            },
        };
        match self.sup.lease(model, holder, ttl, context) {
            Ok(v) => v,
            Err(r) => r.json(),
        }
    }

    /// `lease_id` and `holder` of a `RENEW` or `RELEASE`.
    fn lease_id(&self, rest: &str, verb: &str) -> Result<(String, String), Value> {
        let a = self.lease_args(rest)?;
        let id = a.get("lease_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let holder = a.get("holder").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        match (id, holder) {
            (Some(i), Some(h)) => Ok((i, h)),
            _ => Err(Refusal::new("usage", format!("{verb} needs `lease_id` and `holder` (the holder that took it)")).json()),
        }
    }

    pub fn renew(&self, rest: &str) -> Value {
        match self.lease_id(rest, "RENEW") {
            Ok((id, holder)) => self.sup.renew(&id, &holder).unwrap_or_else(|r| r.json()),
            Err(v) => v,
        }
    }

    pub fn release(&self, rest: &str) -> Value {
        match self.lease_id(rest, "RELEASE") {
            Ok((id, holder)) => self.sup.release(&id, &holder),
            Err(v) => v,
        }
    }

    pub fn withdraw(&self, rest: &str) -> Value {
        let a = match self.lease_args(rest) {
            Ok(a) => a,
            Err(v) => return v,
        };
        match a.get("holder").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            Some(h) => self.sup.withdraw(h),
            None => Refusal::new("usage", "WITHDRAW needs `holder`").json(),
        }
    }
}

/// One running instance, as cauldron's line protocol sees it.
pub struct InferenceSeam {
    pub se: ServiceEnv,
    pub addr: SocketAddr,
    pub started_at: String,
    pub state: Arc<State>,
}

impl ServesWarnings for InferenceSeam {
    const SHAPE: &'static str = env::warnings::SHAPE;

    fn warnings(&self, asked: &str) -> Result<Export> {
        if !asked.is_empty() && asked != Self::SHAPE {
            bail!("this service serves the `{}` shape, not `{asked}`", Self::SHAPE);
        }
        Ok(shapewire::warnings::COUNTER.export(&self.se.service, Self::SHAPE, &self.started_at))
    }
}

impl Service for InferenceSeam {
    const VERBS: &'static [Verb<InferenceSeam>] = &[
        Verb::new("STATUS", InferenceSeam::v_status),
        Verb::new("COMPLETE", InferenceSeam::v_complete),
        Verb::new("CANCEL", InferenceSeam::v_cancel),
        Verb::new("UNLOAD", InferenceSeam::v_unload),
        Verb::new("LEASE", InferenceSeam::v_lease),
        Verb::new("RENEW", InferenceSeam::v_renew),
        Verb::new("RELEASE", InferenceSeam::v_release),
        Verb::new("WITHDRAW", InferenceSeam::v_withdraw),
        Verb::new("PING", InferenceSeam::v_ping),
    ];

    fn service_env(&self) -> &ServiceEnv {
        &self.se
    }

    fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl InferenceSeam {
    fn v_status(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.status(rest).to_string())?;
        Ok(())
    }

    fn v_complete(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.complete(rest).to_string())?;
        Ok(())
    }

    fn v_cancel(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.cancel(rest).to_string())?;
        Ok(())
    }

    fn v_unload(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.unload(rest).to_string())?;
        Ok(())
    }

    fn v_lease(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        let v = self.state.lease(rest);
        // **A REQUESTER THAT IS GONE HOLDS NOTHING.** A lease whose answer
        // cannot be delivered (the turn was cancelled and hung up while the
        // model loaded) is released at once, so it neither pins the model
        // nor keeps another holder waiting.
        if let Err(e) = c.line(&v.to_string()) {
            if let (Some(id), Some(h)) = (v["lease_id"].as_str(), v["holder"].as_str()) {
                self.state.sup.release(id, h);
                tracing::info!(holder = h, "the lease's requester hung up before its answer; released");
            }
            return Err(e.into());
        }
        Ok(())
    }

    fn v_withdraw(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.withdraw(rest).to_string())?;
        Ok(())
    }

    fn v_renew(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.renew(rest).to_string())?;
        Ok(())
    }

    fn v_release(&self, c: &mut Conn<'_>, rest: &str) -> Result<()> {
        c.line(&self.state.release(rest).to_string())?;
        Ok(())
    }

    fn v_ping(&self, c: &mut Conn<'_>, _rest: &str) -> Result<()> {
        c.line("PONG")?;
        Ok(())
    }
}

/// The `tracing` layer that counts every WARN and ERROR by call site.
pub struct WarningsLayer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarningsLayer {
    fn on_event(&self, e: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        shapewire::warnings::COUNTER.record_event(e);
    }
}
