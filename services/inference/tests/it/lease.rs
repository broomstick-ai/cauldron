//! Leases over the fake `llama-server`: a lease loads the model for its
//! holder and hands over the child's loopback address and key; a live lease
//! keeps the model from idle unload and from being swapped or reloaded; the
//! holders are told when someone is waiting; an expired lease frees it; an
//! unload with `force` and the service's stop end it; no child outlives the
//! service.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{json, Value};

use crate::support::*;

/// `POST /v1/chat/completions` to `addr` with `key`, as a leaseholder's
/// client does; the status code.
fn post(addr: &str, key: &str) -> u16 {
    let body = json!({"model": "tiny", "messages": [{"role": "user", "content": "hi"}], "max_tokens": 8}).to_string();
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(c, "POST /v1/chat/completions HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut head = String::new();
    BufReader::new(&c).read_line(&mut head).unwrap();
    let mut rest = Vec::new();
    let _ = c.read_to_end(&mut rest);
    head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn lease(svc: &Service, s: &Scratch, model: &str, holder: &str, ttl: u64) -> Value {
    svc.verb(s, "LEASE", json!({"model": model, "holder": holder, "ttl_s": ttl}))
}

/// i6: a lease, end to end.
#[test]
fn i6_a_lease_holds_the_model_and_hands_over_its_endpoint() {
    let s = Scratch::new("i6");
    s.fake(&Fake { load_ms: Some(200), ..Fake::default() }, "idle_seconds = 2\ncontext = 4096\n");
    let m = s.small("tiny");
    s.small("other");
    s.answers(json!([content(&json!({"ok": 1}))]));
    let svc = Service::start(&s);

    // Bad requests load nothing.
    for bad in [json!({"holder": "threads"}), json!({"model": "tiny"}), json!({"model": "tiny", "holder": "threads", "tools": []}), json!({"model": "tiny", "holder": "a b"})] {
        assert_eq!(svc.verb(&s, "LEASE", bad.clone())["code"], "usage", "{bad}");
    }
    assert_eq!(svc.verb(&s, "LEASE", json!({"model": "nope", "holder": "threads"}))["code"], "unknown_model");
    assert!(s.fake_argv().is_empty(), "a refused lease loads nothing");
    assert_eq!(svc.say("LEASE x {\"model\":\"tiny\",\"holder\":\"t\"}")["code"], "unauthorized");

    // The lease: loaded for it, its endpoint handed over.
    let a = lease(&svc, &s, "tiny", "threads:t1", 30);
    assert_eq!(a["ok"], true, "{a}\n{}", svc.log());
    let addr = a["addr"].as_str().unwrap().to_string();
    assert!(addr.starts_with("127.0.0.1:"), "{a}");
    assert_eq!(a["alias"], "tiny");
    assert_eq!(a["context"], 4096);
    assert_eq!(a["sha256"], m.sha256);
    assert_eq!(a["ttl_s"], 30);
    let key = a["api_key"].as_str().unwrap().to_string();
    assert_eq!(key, std::fs::read_to_string(s.dir().join("llama.key")).unwrap().trim());
    // Loaded for a leaseholder: the server's own defaults, no `--reasoning
    // off`, no `--cache-ram 0`.
    let argv = s.fake_argv();
    assert!(!argv.iter().any(|x| x == "--reasoning" || x == "--cache-ram"), "{argv:?}");
    assert!(argv.iter().any(|x| x == "--jinja") && argv.iter().any(|x| x == "--offline"), "{argv:?}");
    // The holder's own request, over loopback with the key, is answered;
    // without it, refused.
    assert_eq!(post(&addr, &key), 200);
    assert_eq!(post(&addr, "wrong"), 401);

    let st = svc.status(&s);
    assert_eq!(st["leases"].as_array().unwrap().len(), 1, "{st}");
    assert_eq!(st["leases"][0]["holder"], "threads:t1");
    assert_eq!(st["model"]["for"], "lease");
    assert!(st["model"]["unloads_in_s"].is_null(), "a leased model has no idle deadline: {st}");
    assert!(st.to_string().find(&key).is_none(), "STATUS never shows the child's key");
    let child = st["model"]["child_pid"].as_u64().unwrap() as u32;

    // Held past the idle time, renewed: still loaded.
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(1000));
        let r = svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(r["release_requested"].is_null(), "{r}");
    }
    assert_eq!(svc.status(&s)["state"], "ready");
    assert!(alive(child));

    // A second holder of the same model: granted at once, no reload.
    let loads = |s: &Scratch| std::fs::read_to_string(s.dir().join("llama-server.log")).unwrap_or_default().matches("=== ").count();
    let before = loads(&s);
    let b = lease(&svc, &s, "tiny", "threads:t2", 30);
    assert_eq!(b["ok"], true, "{b}");
    assert_eq!(b["addr"], a["addr"]);
    assert_eq!(loads(&s), before, "the second lease reloaded the model");

    // Another model, or a completion (the other purpose), is refused while
    // it is leased, naming the holders; the holders hear someone waits.
    let r = lease(&svc, &s, "other", "ripples", 30);
    assert_eq!(r["code"], "busy", "{r}");
    assert!(r["message"].as_str().unwrap().contains("threads:t1"), "{r}");
    let c = svc.verb(&s, "COMPLETE", json!({"model": "tiny", "user": "x", "schema": {"type": "object"}, "timeout_s": 5}));
    assert_eq!(c["code"], "busy", "{c}");
    let r = svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}));
    assert_eq!(r["release_requested"]["for"], "complete", "{r}");
    assert_eq!(svc.status(&s)["release_requested"]["model"], "tiny");
    // The door key (what ripples and `cauldron inference` hold) takes no
    // lease, and another holder neither renews nor releases this one.
    assert_eq!(svc.say(&format!("LEASE {} {}", Service::key(&s), json!({"model": "tiny", "holder": "threads:x"})))["code"], "unauthorized");
    assert_eq!(svc.say(&format!("RELEASE {} {}", Service::key(&s), json!({"lease_id": a["lease_id"], "holder": a["holder"]})))["code"], "unauthorized");
    assert_eq!(svc.verb(&s, "RELEASE", json!({"lease_id": a["lease_id"], "holder": "threads:other"}))["code"], "not_holder");
    assert_eq!(svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": "threads:other"}))["code"], "not_holder");
    assert_eq!(svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"]}))["code"], "usage", "a renewal names its holder");
    // A requester that withdraws is no longer waited for.
    let w = lease(&svc, &s, "other", "threads:w", 30);
    assert_eq!(w["code"], "busy", "{w}");
    assert_eq!(svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}))["release_requested"]["holder"], "threads:w");
    assert_eq!(svc.verb(&s, "WITHDRAW", json!({"holder": "threads:w"}))["withdrawn"], true);
    assert!(svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}))["release_requested"].is_null());
    // A name nobody registered is refused without unloading the leased one
    // (it would be `busy` here anyway); see i9 for the unleased case.
    // An unload the owner asks for is refused while leased.
    let u = svc.verb(&s, "UNLOAD", json!({}));
    assert_eq!(u["code"], "leased", "{u}");
    assert!(alive(child));
    assert_eq!(loads(&s), before, "nothing was reloaded or swapped");

    // Released: the idle clock runs again and unloads it.
    for l in [&a, &b] {
        assert_eq!(svc.verb(&s, "RELEASE", json!({"lease_id": l["lease_id"], "holder": l["holder"]}))["released"], true);
    }
    assert_eq!(svc.verb(&s, "RELEASE", json!({"lease_id": a["lease_id"], "holder": a["holder"]}))["released"], false, "a second release is not an error");
    assert!(eventually(10, || svc.status(&s)["state"] == "idle"), "{}", svc.status(&s));
    assert!(eventually(5, || !alive(child)));
    let r = svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}));
    assert_eq!(r["code"], "lease_lost", "{r}");
}

/// i7: a lease that is not renewed expires and frees the model; an unload
/// with `force` ends a lease and the holder's renewal says why; a lease for
/// the other model is then granted.
#[test]
fn i7_an_expired_lease_frees_the_model_and_force_ends_one() {
    let s = Scratch::new("i7");
    s.fake(&Fake::default(), "idle_seconds = 1\ncontext = 4096\n");
    s.small("tiny");
    s.small("other");
    let svc = Service::start(&s);

    let a = lease(&svc, &s, "tiny", "threads:gone", 10);
    assert_eq!(a["ok"], true, "{a}");
    // Never renewed: after its ten seconds it is gone, and the idle unload
    // follows.
    assert!(eventually(20, || svc.status(&s)["leases"].as_array().is_some_and(|l| l.is_empty())), "{}", svc.status(&s));
    let r = svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}));
    assert_eq!(r["code"], "lease_lost", "{r}");
    assert!(r["message"].as_str().unwrap().contains("expired"), "{r}");
    assert!(eventually(10, || svc.status(&s)["state"] == "idle"), "{}", svc.status(&s));

    // A live lease on `other`, then the owner's forced unload.
    let b = lease(&svc, &s, "other", "threads:t", 60);
    assert_eq!(b["ok"], true, "{b}");
    let child = svc.status(&s)["model"]["child_pid"].as_u64().unwrap() as u32;
    let u = svc.verb(&s, "UNLOAD", json!({"force": true}));
    assert_eq!(u["ok"], true, "{u}");
    assert!(eventually(5, || !alive(child)));
    let r = svc.verb(&s, "RENEW", json!({"lease_id": b["lease_id"], "holder": b["holder"]}));
    assert_eq!(r["code"], "lease_lost", "{r}");
    assert!(r["message"].as_str().unwrap().contains("unloaded"), "{r}");
}

/// i8: the service stopped while a lease is held leaves no child, and a
/// crash of the child ends the lease with why.
#[test]
fn i8_a_stop_or_a_crash_while_leased_leaves_no_child() {
    let s = Scratch::new("i8");
    s.fake(&Fake::default(), "idle_seconds = 60\ncontext = 4096\n");
    s.small("tiny");
    let mut svc = Service::start(&s);

    let a = lease(&svc, &s, "tiny", "threads:t", 60);
    assert_eq!(a["ok"], true, "{a}");
    let child = svc.status(&s)["model"]["child_pid"].as_u64().unwrap() as u32;
    kill(child, "KILL");
    assert!(eventually(10, || svc.status(&s)["model"].is_null()), "{}", svc.status(&s));
    let r = svc.verb(&s, "RENEW", json!({"lease_id": a["lease_id"], "holder": a["holder"]}));
    assert_eq!(r["code"], "lease_lost", "{r}");
    assert!(r["message"].as_str().unwrap().contains("exited unasked"), "{r}");

    // After the crash's backoff, a new lease loads it again; then the
    // service is stopped with the lease held.
    let b = loop {
        let b = lease(&svc, &s, "tiny", "threads:t", 60);
        if b["ok"] == true {
            break b;
        }
        assert_eq!(b["code"], "busy", "{b}");
        std::thread::sleep(Duration::from_millis(300));
    };
    assert_eq!(b["ok"], true);
    let child = svc.status(&s)["model"]["child_pid"].as_u64().unwrap() as u32;
    kill(svc.pid(), "TERM");
    assert!(svc.wait_exit(30), "the service did not stop");
    assert!(eventually(10, || !alive(child)), "the leased child outlived the service");
}

/// i9: a lease or a completion for a model nobody registered is refused
/// BEFORE the loaded model is unloaded, so a typo costs nobody a reload.
#[test]
fn i9_an_unregistered_name_unloads_nothing() {
    let s = Scratch::new("i9");
    s.fake(&Fake::default(), "idle_seconds = 60\ncontext = 4096\n");
    s.small("tiny");
    let svc = Service::start(&s);
    let a = lease(&svc, &s, "tiny", "threads:t", 60);
    assert_eq!(a["ok"], true, "{a}");
    let child = svc.status(&s)["model"]["child_pid"].as_u64().unwrap() as u32;
    assert_eq!(svc.verb(&s, "RELEASE", json!({"lease_id": a["lease_id"], "holder": "threads:t"}))["released"], true);
    let r = lease(&svc, &s, "nosuch", "threads:t", 60);
    assert_eq!(r["code"], "unknown_model", "{r}");
    assert!(r["message"].as_str().unwrap().contains("registered: tiny"), "{r}");
    assert!(alive(child), "the loaded model was unloaded for a name nobody registered");
    assert_eq!(svc.status(&s)["state"], "ready");
}
