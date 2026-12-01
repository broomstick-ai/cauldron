//! `soup_changes`: what landed since a cursor, and the cursor's refusals.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use soup_door::grants::Scope;

use crate::support::*;

fn task(label: &str, handle: &str) -> Value {
    json!({"id": label, "type": "task", "state": "ready", "handle": handle, "edges": [{"kind": "in_region", "to": "R-1"}]})
}

/// Every change from `since` on, following `cursor` while `more`, `limit`
/// at a time; also answers how many calls it took.
fn follow(svc: &Service, c: &Value, since: &str, extra: Value) -> (Vec<Value>, usize) {
    let mut out = Vec::new();
    let mut since = since.to_string();
    for calls in 1..=100 {
        let mut args = json!({"cauldron": "kb", "since": since});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        let d = ok(&svc.call("soup_changes", args, c));
        out.extend(d["changes"].as_array().unwrap().iter().cloned());
        if d["more"] != json!(true) {
            assert!(d.get("next").is_none(), "{d}");
            assert_eq!(d["cursor"], d["head"], "{d}");
            return (out, calls);
        }
        assert!(d["next"].as_str().is_some_and(|n| n.contains("since")), "{d}");
        since = d["cursor"].as_str().unwrap().to_string();
    }
    panic!("never reached the head");
}

#[test]
fn c1_a_cursor_round_trips_through_puts_and_links() {
    let s = Scratch::new("c1", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let c = json!({"client": "test", "cwd": s.project("p").display().to_string(), "session_id": "sess-c1"});

    // No `since`: the cursor only, never the soup.
    let first = ok(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c));
    assert_eq!(first["changes"], json!([]), "{first}");
    assert_eq!(first["more"], json!(false));
    let cursor = first["cursor"].as_str().unwrap().to_string();
    assert_eq!(first["head"].as_str(), Some(cursor.as_str()));
    let st = ok(&svc.call("soup_status", json!({"cauldron": "kb"}), &c));
    assert_eq!(st["cursor"].as_str(), Some(cursor.as_str()), "status and changes agree on the cursor");

    // Since the head: nothing.
    let none = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cursor}), &c));
    assert_eq!((none["changes"].clone(), none["cursor"].clone()), (json!([]), json!(cursor)), "{none}");

    // A put, then a link: two changes, in order, with what each did.
    let put = ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("a", "Changes task a"), task("b", "Changes task b")]}), &c));
    let (a, b) = (put["id_map"]["a"].as_str().unwrap().to_string(), put["id_map"]["b"].as_str().unwrap().to_string());
    let link = ok(&svc.call("soup_link", json!({"cauldron": "kb", "links": [{"from": a, "kind": "ref", "to": b}]}), &c));
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cursor}), &c));
    let ch = d["changes"].as_array().unwrap();
    assert_eq!(ch.len(), 2, "{d}");
    assert_eq!(ch[0]["op"], "create");
    assert_eq!(ch[0]["count"], 2);
    assert_eq!(ch[0]["tx"], put["landed"]["tx"]);
    assert_eq!(ch[0]["by"], "mcp:test:sess-c1");
    assert!(ch[0].get("by_declared_by_caller").is_none(), "the service sets its own label: {d}");
    let ids: BTreeSet<&str> = ch[0]["ids"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, BTreeSet::from([a.as_str(), b.as_str()]));
    assert!(ch[0]["ids"].as_array().unwrap().iter().any(|i| i["handle"] == "Changes task a" && i["type"] == "task"), "{d}");
    assert_eq!(ch[1]["op"], "link", "{d}");
    assert_eq!(ch[1]["ids"], json!([{"id": a, "type": "task", "handle": "Changes task a"}]));
    assert_eq!(ch[1]["edges"], 1);
    assert!(ch[0]["seq"].as_u64().unwrap() < ch[1]["seq"].as_u64().unwrap());
    // The cursor after the last change is the head, and the one the link answered.
    assert_eq!(d["cursor"], link["cursor"], "{d}");
    assert_eq!(d["cursor"], d["head"]);
    assert_eq!(d["more"], json!(false));
    // From the put's own cursor: only the link.
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": put["cursor"]}), &c));
    assert_eq!(d["changes"].as_array().unwrap().len(), 1);
    assert_eq!(d["changes"][0]["op"], "link");
    // A read-only grant may read the stream.
    s.grant("kb", &[Scope::Read], &[]);
    ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cursor}), &c));
}

#[test]
fn c2_unknown_foreign_recreated_and_stale_cursors_are_refused() {
    let s = Scratch::new("c2", &["kb", "other"]);
    s.grant("kb", &Scope::ALL, &[]);
    s.grant("other", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let c = ctx(&s.project("p"));
    let kb = ok(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c))["cursor"].as_str().unwrap().to_string();
    let other = ok(&svc.call("soup_changes", json!({"cauldron": "other"}), &c))["cursor"].as_str().unwrap().to_string();
    assert_ne!(kb, other);
    for bad in ["", "nonsense", "v2.000000000000.0", "v1.abc", &format!("{kb}x")] {
        let (code, msg, _) = refused(&svc.call("soup_changes", json!({"cauldron": "kb", "since": bad}), &c));
        assert_eq!(code, "cursor_unknown", "{bad}: {msg}");
    }
    // Another cauldron's cursor.
    let (code, msg, _) = refused(&svc.call("soup_changes", json!({"cauldron": "kb", "since": other}), &c));
    assert_eq!(code, "cursor_unknown", "{msg}");
    assert!(msg.contains("another cauldron"), "{msg}");
    // Ahead of the soup.
    // The cursor's parts: v1, instance, soup counter, dumps counter (and
    // its history mark, once the soup has a write).
    let p: Vec<&str> = kb.split('.').collect();
    let n = p[3];
    let ahead = format!("{}.{}.{}.{}", p[0], p[1], p[2], n.parse::<u64>().unwrap() + 5);
    let (code, msg, _) = refused(&svc.call("soup_changes", json!({"cauldron": "kb", "since": ahead}), &c));
    assert_eq!(code, "cursor_stale", "{msg}");
    assert!(msg.contains(&kb), "the refusal names the current cursor: {msg}");
    // Removed and made again under the same name: the old cursor is unknown,
    // even though the new soup's counter is the same number.
    std::fs::remove_dir_all(s.data().join("cauldrons").join("kb")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    s.create("kb");
    // The old grant does not open the new cauldron; granted again, it does.
    assert_eq!(refused(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c)).0, "cauldron_gone");
    s.grant("kb", &Scope::ALL, &[]);
    let fresh = ok(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c))["cursor"].as_str().unwrap().to_string();
    assert_ne!(fresh, kb);
    assert_eq!(fresh.split('.').skip(2).take(2).collect::<Vec<_>>(), p[2..4].to_vec(), "same counters, other instance");
    let (code, _, _) = refused(&svc.call("soup_changes", json!({"cauldron": "kb", "since": kb}), &c));
    assert_eq!(code, "cursor_unknown");
    ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": fresh}), &c));
}

#[test]
fn c3_a_bounded_list_says_where_to_read_on_and_misses_nothing() {
    let s = Scratch::new("c3", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let c = ctx(&s.project("p"));
    let start = ok(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c))["cursor"].as_str().unwrap().to_string();
    let mut txs = Vec::new();
    for i in 0..7 {
        let d = ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("t", &format!("Bounded change {i} with a handle long enough to weigh something in a reply"))]}), &c));
        txs.push(d["landed"]["tx"].as_str().unwrap().to_string());
    }
    // By `limit`.
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": start, "limit": 2}), &c));
    assert_eq!(d["changes"].as_array().unwrap().len(), 2);
    assert_eq!(d["more"], json!(true));
    let p: Vec<&str> = start.split('.').collect();
    assert!(d["cursor"].as_str().unwrap().starts_with(&format!("{}.{}.{}.{}.", p[0], p[1], d["changes"][1]["seq"], p[3])), "{d}");
    assert_ne!(d["cursor"], d["head"]);
    let (all, calls) = follow(&svc, &c, &start, json!({"limit": 2}));
    assert_eq!(calls, 4);
    let seen: Vec<String> = all.iter().map(|x| x["tx"].as_str().unwrap().to_string()).collect();
    assert_eq!(seen, txs, "every change once, in order");
    // By `max_chars`: the whole reply stays bounded, the cursor moves back to
    // the last change kept, and following it still misses nothing.
    // (800: a cursor carries its history mark, and the reply three cursors.)
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": start, "max_chars": 800}), &c));
    assert!(serde_json::to_string(&d).unwrap().len() <= 800, "{d}");
    // Fewer changes than landed: the call builds only what fits (it stops
    // there, or the reply bound drops the rest).
    assert!(d["changes"].as_array().unwrap().len() < txs.len(), "{d}");
    assert_eq!(d["more"], json!(true));
    let kept = d["changes"].as_array().unwrap();
    assert!(d["cursor"].as_str().unwrap().starts_with(&format!("{}.{}.{}.{}.", p[0], p[1], kept.last().unwrap()["seq"], p[3])), "{d}");
    let (all, _) = follow(&svc, &c, &start, json!({"max_chars": 800}));
    let seen: Vec<String> = all.iter().map(|x| x["tx"].as_str().unwrap().to_string()).collect();
    assert_eq!(seen, txs, "every change once, in order, under the bound");
}

/// `wait_secs`: a waiting call answers as soon as a write lands through the
/// service (well inside its wait), at its timeout with nothing and the same
/// cursor, and within about a second of a write by another process. Bounds
/// and a wait without `since` are usage.
#[test]
fn c9_a_change_wait_ends_on_a_write_or_at_its_timeout() {
    use std::time::{Duration, Instant};
    let s = Scratch::new("c9", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &[Scope::Read, Scope::Write], &[]);
    let svc = Service::start(&s);
    let c = ctx(&s.project("p"));
    let cur = ok(&svc.call("soup_status", json!({"cauldron": "kb"}), &c))["cursor"].as_str().unwrap().to_string();
    for (args, why) in [
        (json!({"cauldron": "kb", "since": cur, "wait_secs": 61}), "0 to 60"),
        (json!({"cauldron": "kb", "wait_secs": 5}), "needs `since`"),
    ] {
        let (code, msg, _) = refused(&svc.call("soup_changes", args, &c));
        assert_eq!(code, "usage");
        assert!(msg.contains(why), "{msg}");
    }
    // The timeout: nothing lands, the cursor is unchanged.
    let t0 = Instant::now();
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 2}), &c));
    let took = t0.elapsed();
    assert!(took >= Duration::from_millis(1900) && took < Duration::from_secs(5), "{took:?}");
    assert_eq!((d["changes"].clone(), d["cursor"].clone(), d["waited"]["ended"].clone()), (json!([]), json!(cur), json!("timeout")), "{d}");
    // A write through the service ends the wait at once.
    std::thread::scope(|sc| {
        let waiter = sc.spawn(|| {
            let t0 = Instant::now();
            (ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 30}), &c)), t0.elapsed())
        });
        std::thread::sleep(Duration::from_millis(500));
        let t1 = Instant::now();
        ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("t", "Wakes the waiter")]}), &c));
        let (d, took) = waiter.join().unwrap();
        assert_eq!(d["waited"]["ended"], "landed", "{d}");
        assert_eq!(d["changes"][0]["op"], "create", "{d}");
        assert!(took < Duration::from_secs(10) && t1.elapsed() < Duration::from_secs(5), "{took:?}");
    });
    // A write by another process (the service is not this cauldron's writer
    // here: a second cauldron, imported directly) is seen within the look.
    let s2 = Scratch::new("c9b", &["kb"]);
    s2.import("kb", &example());
    s2.grant("kb", &[Scope::Read], &[]);
    let svc2 = Service::start(&s2);
    let c2 = ctx(&s2.project("p"));
    let cur2 = ok(&svc2.call("soup_status", json!({"cauldron": "kb"}), &c2))["cursor"].as_str().unwrap().to_string();
    std::thread::scope(|sc| {
        let waiter = sc.spawn(|| ok(&svc2.call("soup_changes", json!({"cauldron": "kb", "since": cur2, "wait_secs": 30}), &c2)));
        std::thread::sleep(Duration::from_millis(500));
        let t1 = Instant::now();
        s2.import("kb", &[task("o", "Written by another process")]);
        let d = waiter.join().unwrap();
        assert_eq!(d["waited"]["ended"], "landed", "{d}");
        assert!(t1.elapsed() < Duration::from_secs(4), "seen within about a second: {:?}", t1.elapsed());
    });
}

/// A revoke while a call waits past the head ends it with `not_granted`.
#[test]
fn c10_a_revoke_ends_a_change_wait() {
    use std::time::{Duration, Instant};
    let s = Scratch::new("c10", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &[Scope::Read], &[]);
    let svc = Service::start(&s);
    let c = ctx(&s.project("p"));
    let cur = ok(&svc.call("soup_status", json!({"cauldron": "kb"}), &c))["cursor"].as_str().unwrap().to_string();
    std::thread::scope(|sc| {
        let waiter = sc.spawn(|| svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 30}), &c));
        std::thread::sleep(Duration::from_millis(500));
        let t1 = Instant::now();
        s.revoke("kb");
        let r = waiter.join().unwrap();
        let (code, msg, _) = refused(&r);
        assert_eq!(code, "not_granted", "{msg}");
        assert!(t1.elapsed() < Duration::from_secs(4), "{:?}", t1.elapsed());
    });
}

/// A `soup_changes` wait sent on a raw connection that the test then closes
/// (a hung-up caller): the request, as the bridge sends it.
fn open_wait(svc: &Service, since: &str, session: &str, secs: u64, cwd: &std::path::Path) -> std::net::TcpStream {
    use std::io::Write;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "soup_changes", "arguments": {
        "cauldron": "kb", "since": since, "wait_secs": secs,
        "_ctx": {"client": "test", "cwd": cwd.display().to_string(), "session_id": session}}}})
    .to_string();
    let mut s = std::net::TcpStream::connect(svc.door).unwrap();
    write!(
        s,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        svc.door.port(),
        svc.bearer,
        body.len()
    )
    .unwrap();
    s.flush().unwrap();
    s
}

/// Open `n` holding waits (`session(i)` each) and keep them all held: a
/// wait answered at once (the slots were not free yet, the calls racing
/// each other in) is sent again, until a whole look finds every one still
/// waiting.
fn hold_waits(svc: &Service, since: &str, n: usize, session: &dyn Fn(usize) -> String, secs: u64, cwd: &std::path::Path) -> Vec<std::net::TcpStream> {
    let mut held: Vec<std::net::TcpStream> = (0..n).map(|i| open_wait(svc, since, &session(i), secs, cwd)).collect();
    let t0 = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut answered = 0;
        for (i, c) in held.iter_mut().enumerate() {
            c.set_nonblocking(true).unwrap();
            let mut b = [0u8; 1];
            let early = c.peek(&mut b).is_ok();
            c.set_nonblocking(false).unwrap();
            if early {
                answered += 1;
                *c = open_wait(svc, since, &session(i), secs, cwd);
            }
        }
        if answered == 0 {
            return held;
        }
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the waits were never all held");
    }
}

fn session_ctx(cwd: &std::path::Path, session: &str) -> Value {
    json!({"client": "test", "cwd": cwd.display().to_string(), "session_id": session})
}

/// Sixteen waits whose callers hang up free their slots at once, not at
/// their deadlines: a wait asked right after them is given a slot and waits.
/// While all sixteen hold, one more is answered at once with `not-waited`
/// and a `retry_after_secs` of at least a second and at most the time until
/// the soonest slot frees.
#[test]
fn c11_a_wait_whose_caller_hangs_up_gives_its_slot_back_at_once() {
    use std::time::{Duration, Instant};
    let s = Scratch::new("c11", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &[Scope::Read], &[]);
    let svc = Service::start(&s);
    let p = s.project("p");
    let cur = ok(&svc.call("soup_status", json!({"cauldron": "kb"}), &ctx(&p)))["cursor"].as_str().unwrap().to_string();
    let held = hold_waits(&svc, &cur, 16, &|i| format!("s{i}"), 40, &p);
    // Every slot taken: the next caller is told when to call again.
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 5}), &session_ctx(&p, "late")));
    assert_eq!(d["waited"]["ended"], "not-waited", "{d}");
    let retry = d["waited"]["retry_after_secs"].as_u64().unwrap_or(0);
    assert!((1..=40).contains(&retry), "{d}");
    assert!(d["waited"]["why"].as_str().unwrap().contains("retry_after_secs"), "{d}");
    // The sixteen hang up.
    drop(held);
    let t1 = Instant::now();
    let d = loop {
        let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 1}), &session_ctx(&p, "late")));
        if d["waited"]["ended"] == "timeout" {
            break d;
        }
        assert!(t1.elapsed() < Duration::from_secs(5), "the hung-up waits kept their slots: {d}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(d["cursor"], json!(cur), "{d}");
    assert!(t1.elapsed() < Duration::from_secs(5), "{:?}", t1.elapsed());
}

/// One session holds at most four of the sixteen slots: its fifth wait is
/// answered at once (`not-waited`, saying so, with `retry_after_secs`),
/// while another session's wait is still given a slot.
#[test]
fn c12_one_session_cannot_hold_every_wait_slot() {
    let s = Scratch::new("c12", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &[Scope::Read], &[]);
    let svc = Service::start(&s);
    let p = s.project("p");
    let cur = ok(&svc.call("soup_status", json!({"cauldron": "kb"}), &ctx(&p)))["cursor"].as_str().unwrap().to_string();
    let held = hold_waits(&svc, &cur, 4, &|_| "greedy".to_string(), 30, &p);
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 3}), &session_ctx(&p, "greedy")));
    assert_eq!(d["waited"]["ended"], "not-waited", "{d}");
    assert!(d["waited"]["why"].as_str().unwrap().contains("this session already has 4"), "{d}");
    assert!(d["waited"]["retry_after_secs"].as_u64().is_some_and(|r| r >= 1), "{d}");
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": cur, "wait_secs": 1}), &session_ctx(&p, "other")));
    assert_eq!(d["waited"]["ended"], "timeout", "another session still waits: {d}");
    drop(held);
}

/// A label the command line stored for its caller (`--agent`), here one that
/// a release before the reserved names allowed (`ripple`, which no ripple
/// write carries: a ripple's writes are of the `ripple` class and have no
/// label). `soup_changes` shows it as declared by the caller, from the
/// stored row as it is; the service's own writes are not marked.
#[test]
fn c13_a_label_the_caller_declared_is_shown_as_declared() {
    let s = Scratch::new("c13", &["kb"]);
    s.import("kb", &example());
    let before = soup_door::changes::changes(&s.target("kb"), None, None).unwrap()["cursor"].as_str().unwrap().to_string();
    let o = soup_door::import::ImportOptions {
        remint: true,
        agent: "ripple".into(),
        dispatch: "cauldron soup import old.json".into(),
        ..soup_door::import::ImportOptions::default()
    };
    soup_door::import::import(&s.target("kb"), &[task("x", "Declared task")], &o).unwrap();
    s.grant("kb", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let c = json!({"client": "test", "cwd": s.project("p").display().to_string(), "session_id": "sess-c13"});
    ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("y", "Service task")]}), &c));
    let d = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": before}), &c));
    let by: Vec<(Value, Value)> = d["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["by"].clone(), c.get("by_declared_by_caller").cloned().unwrap_or(Value::Null)))
        .collect();
    assert_eq!(by, [(json!("ripple"), json!(true)), (json!("mcp:test:sess-c13"), Value::Null)], "{d}");
}

/// The door's `_ctx.client` is the `mcp:<client>` label of every write a
/// call makes, so it may not take a reserved provenance name either (folded
/// as `--agent` is). A write with one is refused and writes nothing; `cli`
/// (a forwarded `cauldron soup` write) and `claude-code` write as before.
#[test]
fn c14_a_door_client_may_not_take_a_reserved_name() {
    let s = Scratch::new("c14", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let cwd = s.project("p").display().to_string();
    let held = s.node_count("kb");
    for client in ["owner", "ripple", "mcp", "Owner"] {
        let c = json!({"client": client, "cwd": cwd});
        let r = svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("z", "Refused task")]}), &c);
        let (code, msg, _) = refused(&r);
        assert_eq!(code, "bad_ctx", "{client}: {msg}");
        assert!(msg.contains("Nothing was written"), "{client}: {msg}");
    }
    assert_eq!(s.node_count("kb"), held, "a refused client wrote");
    for client in ["cli", "claude-code"] {
        let c = json!({"client": client, "cwd": cwd});
        ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("y", &format!("Task by {client}"))]}), &c));
    }
    assert_eq!(s.node_count("kb"), held + 2);
}

/// **The kept history, with `detail`**: `start` reads from the first write;
/// each change names its writer and its deltas (a `supersedes` edge as a
/// `link` of that kind, a citation as a `set` of its field), never a value;
/// without `detail` an answer carries neither.
#[test]
fn c13_detail_names_the_writer_and_every_delta_without_values() {
    let s = Scratch::new("c9", &["kb"]);
    s.import("kb", &example());
    s.grant("kb", &Scope::ALL, &[]);
    let svc = Service::start(&s);
    let c = json!({"client": "test", "cwd": s.project("p").display().to_string(), "session_id": "sess-c9"});
    let first = ok(&svc.call("soup_changes", json!({"cauldron": "kb"}), &c));
    let start = first["start"].as_str().unwrap().to_string();
    assert!(start.starts_with("v1.") && start.ends_with(".0.0"), "{first}");

    let put = ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [task("a", "Detail task a")]}), &c));
    let a = put["id_map"]["a"].as_str().unwrap().to_string();
    let mut b = task("b", "Detail task b");
    b["edges"].as_array_mut().unwrap().push(json!({"kind": "supersedes", "to": a}));
    let put_b = ok(&svc.call("soup_put", json!({"cauldron": "kb", "remint": true, "records": [b]}), &c));
    let b = put_b["id_map"]["b"].as_str().unwrap().to_string();
    let secret = "https://example.com/detail-c9-value";
    ok(&svc.call("soup_cite", json!({"cauldron": "kb", "id": b, "add": {"kind": "url", "url": secret}}), &c));

    // Without detail: no writer, no deltas; `start` on every answer.
    let plain = ok(&svc.call("soup_changes", json!({"cauldron": "kb", "since": put["cursor"]}), &c));
    assert_eq!(plain["start"], json!(start), "{plain}");
    for ch in plain["changes"].as_array().unwrap() {
        assert!(ch.get("deltas").is_none() && ch.get("writer").is_none(), "{ch}");
    }

    // From `start`: the import's writes first, ours last, in order.
    let (all, _) = follow(&svc, &c, &start, json!({"detail": true, "limit": 1000}));
    assert!(all.len() >= 3, "{all:?}");
    let seqs: Vec<u64> = all.iter().map(|x| x["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]) && seqs[0] == 1, "{seqs:?}");
    let n = all.len();
    let (ca, cb, cite) = (&all[n - 3], &all[n - 2], &all[n - 1]);
    assert_eq!(ca["writer"], json!({"class": "agent", "thread": "mcp:test:sess-c9", "dispatch": ca["writer"]["dispatch"]}), "{ca}");
    assert!(ca["writer"]["dispatch"].is_string(), "{ca}");
    let made = ca["deltas"].as_array().unwrap().iter().find(|d| d["op"] == "create").expect("a create delta");
    assert_eq!((made["id"].clone(), made["type"].clone(), made["state"].clone()), (json!(a), json!("task"), json!("ready")), "{ca}");
    assert!(made["fields"].as_array().unwrap().contains(&json!("handle")), "{ca}");
    assert!(!made.to_string().contains("Detail task a"), "no value in a delta: {made}");
    assert_eq!(ca["deltas_count"].as_u64().unwrap() as usize, ca["deltas"].as_array().unwrap().len());
    let sup = cb["deltas"].as_array().unwrap().iter().find(|d| d["kind"] == "supersedes").expect("the supersedes edge");
    assert_eq!((sup["op"].clone(), sup["from"].clone(), sup["to"].clone()), (json!("link"), json!(b), json!(a)), "{cb}");
    assert!(sup.get("to_pool").is_none(), "same pool: {sup}");
    assert_eq!(cite["op"], "update", "{cite}");
    let set: Vec<&Value> = cite["deltas"].as_array().unwrap().iter().filter(|d| d["op"] == "set").collect();
    assert!(!set.is_empty() && set.iter().all(|d| d["id"] == json!(b)), "{cite}");
    assert!(set.iter().any(|d| d["field"].as_str().unwrap().starts_with("meta")), "{cite}");
    assert!(!cite.to_string().contains("detail-c9-value"), "no value in a change: {cite}");

    // `detail` must be a boolean.
    let (code, _, _) = refused(&svc.call("soup_changes", json!({"cauldron": "kb", "since": start, "detail": "yes"}), &c));
    assert_eq!(code, "usage");
}

/// Copy every file of `from` (a soup at rest: its databases and any log
/// beside them) into `to`, as a backup tool copies a soup.
fn copy_soup(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let p = e.unwrap().path();
        if p.is_file() {
            std::fs::copy(&p, to.join(p.file_name().unwrap())).unwrap();
        }
    }
}

/// A soup restored from a backup copy has a second history under the same
/// counters. A cursor taken before the restore must never be read on once
/// the new history passes its counter: the writes it would skip are not the
/// writes its holder saw. It is refused as a cursor of another history
/// (`cursor_unknown`), so its holder reads the soup again; one at or behind
/// the restored head that names the SAME write is still read on.
#[test]
fn c14_a_cursor_from_before_a_restore_is_never_read_on_silently() {
    let s = Scratch::new("c14", &["kb"]);
    s.import("kb", &example());
    let t = s.target("kb");
    let c1 = soup_door::cursor::now(&t.cauldron).unwrap();
    let backup = s.0.join("backup");
    copy_soup(&s.soup("kb"), &backup);
    for i in 0..6 {
        s.import("kb", &[task(&format!("old{i}"), &format!("Before the restore {i}"))]);
    }
    let c2 = soup_door::cursor::now(&t.cauldron).unwrap();
    // The restore: the soup's files replaced by the backup's.
    let aside = s.0.join("aside");
    std::fs::rename(s.soup("kb"), &aside).unwrap();
    copy_soup(&backup, &s.soup("kb"));
    let e = soup_door::changes::changes(&t, Some(&c2), None).unwrap_err();
    assert_eq!(e.code, soup_door::Code::CursorStale, "{}", e.message);
    for i in 0..8 {
        s.import("kb", &[task(&format!("new{i}"), &format!("After the restore {i}"))]);
    }
    let e = match soup_door::changes::changes(&t, Some(&c2), None) {
        Ok(d) => panic!("a cursor of the history before the restore was read on: {d}"),
        Err(e) => e,
    };
    assert_eq!(e.code, soup_door::Code::CursorUnknown, "{}", e.message);
    assert!(e.message.contains("another history"), "{}", e.message);
    // Opposition: the cursor taken before the backup names a write both
    // histories hold, so it reads on, and answers the 8 new writes.
    let d = soup_door::changes::changes(&t, Some(&c1), None).unwrap();
    assert_eq!(d["changes"].as_array().unwrap().len(), 8, "{d}");
}

/// `max_chars` bounds the WORK of a call, not only its
/// answer. With a budget of the reply's fixed part and about three changes,
/// a call over thirty builds only the whole changes that fit (and one more,
/// which it stops at), never all thirty; following its cursor under that
/// budget reads every change once, none of them cut.
#[test]
fn c15_a_small_budget_builds_only_what_it_can_answer() {
    let s = Scratch::new("c15", &["kb"]);
    s.import("kb", &example());
    let t = s.target("kb");
    let since = soup_door::cursor::now(&t.cauldron).unwrap();
    for i in 0..30 {
        s.import("kb", &[task(&format!("t{i}"), &format!("Budget task {i:02}, with a handle long enough to count"))]);
    }
    let all = soup_door::changes::changes_within(&t, Some(&since), Some(1000), true, None).unwrap();
    let all_tx: Vec<String> = all["changes"].as_array().unwrap().iter().map(|c| c["tx"].as_str().unwrap().to_string()).collect();
    assert_eq!(all_tx.len(), 30, "{all}");
    let one = soup_door::budget::size(&all["changes"][0]);
    let fixed = soup_door::budget::size(&json!({"cursor": all["cursor"], "head": all["head"], "since": since, "start": all["start"], "env": "dev", "cauldron": "kb", "more": true, "next": soup_door::changes::NEXT, "changes": [], "dumps": []}));
    let budget = fixed + 200 + 3 * one + 10;
    let d = soup_door::changes::changes_within(&t, Some(&since), Some(1000), true, Some(budget)).unwrap();
    let built = d["changes"].as_array().unwrap();
    assert!((2..=4).contains(&built.len()), "built {} of 30 changes for a budget of about 3", built.len());
    assert!(soup_door::budget::size(&d) <= budget, "what it built fits the budget whole");
    assert_eq!(d["more"], json!(true));
    let last = built.last().unwrap()["seq"].as_u64().unwrap().to_string();
    assert_eq!(d["cursor"].as_str().unwrap().split('.').nth(2), Some(last.as_str()), "{d}");
    let mut seen = Vec::new();
    let mut from = since.clone();
    for _ in 0..40 {
        let d = soup_door::changes::changes_within(&t, Some(&from), Some(1000), true, Some(budget)).unwrap();
        seen.extend(d["changes"].as_array().unwrap().iter().map(|c| c["tx"].as_str().unwrap().to_string()));
        from = d["cursor"].as_str().unwrap().to_string();
        if d["more"] != json!(true) {
            break;
        }
    }
    assert_eq!(seen, all_tx, "every change once, in order, under the budget");
}
