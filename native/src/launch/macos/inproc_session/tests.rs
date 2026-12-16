//! The session connection against a fake module (a Unix socket speaking the module's protocol; no game, no module).
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::sync::atomic::AtomicUsize;

use std::sync::Arc;

/// What the fake module saw.
#[derive(Default)]
struct Seen {
    accepted: AtomicUsize,
    hellos: AtomicUsize,
    game_posts: AtomicUsize,
    /// take the next post (and post it), then end the connection without answering (one shot)
    drop_next_post: std::sync::atomic::AtomicBool,
    rids: Mutex<HashMap<String, Value>>,
    order: Mutex<Vec<String>>,
}

struct Fake {
    path: String,
    seen: Arc<Seen>,
}

fn fake(tag: &str) -> Fake {
    let dir = std::env::temp_dir().join(format!("c9s{}{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.join("s").display().to_string();
    std::fs::write(format!("{path}.token"), "t0k").unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for c in listener.incoming() {
            let Ok(c) = c else { return };
            s2.accepted.fetch_add(1, Ordering::SeqCst);
            let seen = s2.clone();
            std::thread::spawn(move || serve(c, &seen));
        }
    });
    Fake { path, seen }
}

fn serve(c: std::os::unix::net::UnixStream, seen: &Seen) {
    let mut w = c.try_clone().unwrap();
    for line in BufReader::new(c).lines() {
        let Ok(line) = line else { return };
        let req: Value = serde_json::from_str(&line).unwrap();
        let id = req["id"].clone();
        let reply = match req["op"].as_str().unwrap() {
            "hello" => {
                seen.hellos.fetch_add(1, Ordering::SeqCst);
                if req["token"] != "t0k" {
                    json!({"v":1,"id":id,"op":"hello","ok":false,"error":"bad token"})
                } else {
                    json!({"v":1,"id":id,"op":"hello","ok":true,"post":{"enabled":true},
                        "families":{"production":{"on":true,"live_passed":true}}})
                }
            }
            "read" => json!({"v":1,"id":id,"op":"read","ok":true,"speed":1}),
            "post" => {
                let rid = req["rid"].as_str().map(str::to_string);
                let mut rids = seen.rids.lock().unwrap();
                match rid.as_ref().and_then(|r| rids.get(r)) {
                    Some(first) => {
                        let mut r = first.clone();
                        r["id"] = id;
                        r["replayed"] = json!(true);
                        r
                    }
                    None => {
                        let n = seen.game_posts.fetch_add(1, Ordering::SeqCst) + 1;
                        let r = json!({"v":1,"id":id,"op":"post","ok":true,"posted":1,"objects":1,
                            "stage":"queued","game_posts":n,"rid":rid});
                        if let Some(rid) = rid {
                            rids.insert(rid, r.clone());
                        }
                        r
                    }
                }
            }
            other => json!({"v":1,"id":id,"op":other,"ok":false,"error":"unknown op"}),
        };
        seen.order.lock().unwrap().push(format!(
            "{}{}",
            req["op"].as_str().unwrap(),
            req["rid"]
                .as_str()
                .map(|r| format!(":{r}"))
                .unwrap_or_default()
        ));
        if req["op"] == "post" && seen.drop_next_post.swap(false, Ordering::SeqCst) {
            return; // the module ended the connection before answering (superseded, or a restart)
        }
        if w.write_all(format!("{reply}\n").as_bytes()).is_err() {
            return;
        }
    }
}

fn session() -> &'static Session {
    Box::leak(Box::new(Session::new()))
}

fn channel(s: &'static Session, f: &Fake) -> super::super::inproc::Channel {
    super::super::inproc::Channel::connect_at(s, &f.path).expect("channel")
}

#[test]
fn one_connection_serves_the_whole_session() {
    let f = fake("one");
    let s = session();
    for _ in 0..50 {
        let mut ch = channel(s, &f);
        let r = ch.call_raw(json!({"op":"read"})).unwrap();
        assert_eq!(r["ok"], true);
    }
    assert_eq!(f.seen.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(f.seen.hellos.load(Ordering::SeqCst), 1);
    assert_eq!(s.stats.connects.load(Ordering::Relaxed), 1);
    assert_eq!(s.stats.requests.load(Ordering::Relaxed), 50);
}

/// The before/after number: N tool calls, each one read, with a connection per call (as before bridge c9) and with
/// the session connection. Printed with --nocapture; the counts are asserted.
#[test]
fn before_and_after_a_connection_per_call() {
    const N: usize = 200;
    let f = fake("ba");
    let s = session();
    let t = Instant::now();
    for _ in 0..N {
        s.drop_pooled(); // before: nothing kept between calls
        let mut ch = channel(s, &f);
        ch.call_raw(json!({"op":"read"})).unwrap();
    }
    let before = t.elapsed();
    let (c_before, h_before) = (
        f.seen.accepted.load(Ordering::SeqCst),
        f.seen.hellos.load(Ordering::SeqCst),
    );
    s.drop_pooled();
    let t = Instant::now();
    for _ in 0..N {
        let mut ch = channel(s, &f);
        ch.call_raw(json!({"op":"read"})).unwrap();
    }
    let after = t.elapsed();
    let c_after = f.seen.accepted.load(Ordering::SeqCst) - c_before;
    let h_after = f.seen.hellos.load(Ordering::SeqCst) - h_before;
    eprintln!(
        "[c9 before/after] {N} calls: connection per call {c_before} connects, {h_before} hellos, {:.1} us/call; \
         session {c_after} connects, {h_after} hellos, {:.1} us/call; round trips per call 2 -> 1",
        before.as_secs_f64() * 1e6 / N as f64,
        after.as_secs_f64() * 1e6 / N as f64
    );
    assert_eq!((c_before, h_before), (N, N));
    assert_eq!((c_after, h_after), (1, 1));
}

#[test]
fn a_broken_connection_is_reopened_with_a_clean_hello_and_a_post_is_not_doubled() {
    let f = fake("rh");
    let s = session();
    {
        let mut ch = channel(s, &f);
        assert_eq!(ch.call_raw(json!({"op":"read"})).unwrap()["ok"], true);
    }
    // the module takes the next post, posts it, and ends the connection before the reply reaches us
    f.seen.drop_next_post.store(true, Ordering::SeqCst);
    let r = with_request(Some("req-7"), || {
        let mut ch = channel(s, &f);
        ch.post_raw(json!({"op":"post","cmd":"production.add_factories","objs":"0x1","vals":"1"}))
    })
    .unwrap();
    assert_eq!(r["replayed"], true, "the resend got the first receipt");
    assert_eq!(f.seen.game_posts.load(Ordering::SeqCst), 1, "posted once");
    assert_eq!(s.stats.reconnects.load(Ordering::Relaxed), 1);
    assert_eq!(f.seen.hellos.load(Ordering::SeqCst), 2);
    let order = f.seen.order.lock().unwrap().clone();
    let posts: Vec<&String> = order.iter().filter(|o| o.starts_with("post")).collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0], posts[1], "the same request id both times");
    // the reopened connection is the session's from now on
    let mut ch = channel(s, &f);
    ch.call_raw(json!({"op":"read"})).unwrap();
    assert_eq!(f.seen.accepted.load(Ordering::SeqCst), 2);
}

#[test]
fn a_post_without_a_request_id_is_never_resent() {
    let f = fake("nr");
    let s = session();
    let mut lease = s.lease(&f.path).unwrap();
    f.seen.drop_next_post.store(true, Ordering::SeqCst);
    let e = lease
        .call(json!({"op":"post","cmd":"production.add_factories","objs":"0x1"}))
        .unwrap_err();
    assert_eq!(e.code, "inproc_channel");
    assert_eq!(s.stats.reconnects.load(Ordering::Relaxed), 0);
    assert_eq!(
        f.seen
            .order
            .lock()
            .unwrap()
            .iter()
            .filter(|o| o.starts_with("post"))
            .count(),
        1
    );
}

#[test]
fn the_queue_is_bounded_and_a_full_queue_refuses_with_its_reason() {
    let f = fake("q");
    let s = session();
    let held = s.lease(&f.path).unwrap();
    let path = f.path.clone();
    let waiters: Vec<_> = (0..MAX_WAITING)
        .map(|_| {
            let p = path.clone();
            std::thread::spawn(move || s.lease(&p).map(|_| ()).map_err(|e| e.code))
        })
        .collect();
    let t = Instant::now();
    while s.state.lock().unwrap().waiting < MAX_WAITING {
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    let refused = std::thread::spawn(move || s.lease(&path).map(|_| ()).map_err(|e| e.code))
        .join()
        .unwrap();
    assert_eq!(refused, Err("inproc_queue_full"));
    drop(held);
    for w in waiters {
        assert_eq!(w.join().unwrap(), Ok(()));
    }
    assert_eq!(s.stats.queue_full.load(Ordering::Relaxed), 1);
    assert_eq!(
        f.seen.accepted.load(Ordering::SeqCst),
        1,
        "the waiters shared the one connection"
    );
}

#[test]
fn a_wait_longer_than_the_bound_is_refused() {
    let f = fake("w");
    let s = session();
    let held = s.lease(&f.path).unwrap();
    let path = f.path.clone();
    let t = Instant::now();
    let r = std::thread::spawn(move || s.lease(&path).map(|_| ()).map_err(|e| e.code))
        .join()
        .unwrap();
    assert_eq!(r, Err("inproc_queue_wait"));
    assert!(t.elapsed() >= WAIT);
    drop(held);
}

#[test]
fn the_same_thread_leasing_again_gets_a_one_off_connection() {
    let f = fake("re");
    let s = session();
    let mut outer = channel(s, &f);
    let mut inner = channel(s, &f);
    assert_eq!(inner.call_raw(json!({"op":"read"})).unwrap()["ok"], true);
    drop(inner);
    assert_eq!(outer.call_raw(json!({"op":"read"})).unwrap()["ok"], true);
    assert_eq!(s.stats.one_off.load(Ordering::Relaxed), 1);
    drop(outer);
    // the pooled one stays the session's
    let mut again = channel(s, &f);
    again.call_raw(json!({"op":"read"})).unwrap();
    assert_eq!(f.seen.accepted.load(Ordering::SeqCst), 2);
}

#[test]
fn request_ids_follow_the_call() {
    let a1 = with_request(Some("abc"), || (next_rid(), next_rid()));
    let a2 = with_request(Some("abc"), || (next_rid(), next_rid()));
    assert_eq!(a1, a2, "a repeat of the same call names the same posts");
    assert!(a1.0.ends_with(".1") && a1.1.ends_with(".2"));
    assert_eq!(a1.0.len(), 24 + 2);
    let b = with_request(Some("abd"), next_rid);
    assert_ne!(a1.0, b);
    let nested = with_request(Some("outer"), || {
        let o1 = next_rid();
        let i = with_request(Some("inner"), next_rid);
        (o1, i, next_rid())
    });
    assert!(nested.0.ends_with(".1") && nested.2.ends_with(".2") && nested.1.ends_with(".1"));
    let anon = next_rid();
    assert!(anon.starts_with('p'), "{anon}");
    assert!(anon.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'));
    let r = with_request(Some("x"), || with_rid(json!({"op":"post","cmd":"a.b"})));
    assert!(r["rid"].as_str().unwrap().ends_with(".1"));
    let kept = with_rid(json!({"op":"post","rid":"mine"}));
    assert_eq!(kept["rid"], "mine");
    assert!(with_rid(json!({"op":"read"})).get("rid").is_none());
}

#[test]
fn stages_map_to_the_settled_results_without_losing_the_module_stage() {
    assert_eq!(
        settled_stage(Some("queued"), Some("Verified")),
        Some("verified")
    );
    assert_eq!(
        settled_stage(Some("queued"), Some("Diverged")),
        Some("executed")
    );
    assert_eq!(
        settled_stage(Some("executed"), Some("NotApplied")),
        Some("executed")
    );
    assert_eq!(
        settled_stage(Some("queued"), Some("NotApplied")),
        Some("queued")
    );
    assert_eq!(
        settled_stage(Some("constructed"), None),
        Some("constructed")
    );
    assert_eq!(settled_stage(None, Some("Verified")), Some("verified"));
    assert_eq!(settled_stage(None, Some("NotApplied")), None);
    assert_eq!(settled_stage(Some("bogus"), None), None);
    assert_eq!(
        module_stage(&json!([{"stage":"accepted"},{"stage":"queued"},{"x":1}])),
        Some("queued")
    );
    let mut out = json!({"receipt":{"status":"Verified"},"in_process":{"stage":"queued"}});
    annotate(&mut out);
    assert_eq!(
        (out["stage"].as_str(), out["module_stage"].as_str()),
        (Some("verified"), Some("queued"))
    );
    let mut refused =
        json!({"receipt":{"status":"NotApplied"},"in_process":{"stage":"constructed"}});
    annotate(&mut refused);
    assert_eq!(refused["stage"], "constructed");
    let mut gui = json!({"receipt":{"status":"Verified"}});
    annotate(&mut gui);
    assert!(
        gui.get("stage").is_none(),
        "no in-process reply, no stage claim"
    );
}

#[test]
fn the_module_stage_is_read_where_the_tool_answer_nests_it() {
    // live F3 (9 Dec, b0/play-rename1.json): in_process = {backend, module: {stage: "queued", ...}}
    let mut out = json!({"receipt":{"status":"Verified"},
        "in_process":{"backend":"inprocess","module":{"op":"units.rename","stage":"queued"}}});
    annotate(&mut out);
    assert_eq!(out["stage"], "verified");
    assert_eq!(out["module_stage"], "queued");
    let mut many = json!({"receipt":{"status":"NotApplied"},
        "in_process":{"replies":[{"stage":"accepted"},{"stage":"executed"}]}});
    annotate(&mut many);
    assert_eq!(many["module_stage"], "executed");
}

#[test]
fn a_replayed_request_says_so_and_names_its_settled_stage() {
    // live F4 (9 Dec, b0/play-rename2.json): the stored receipt alone came back
    let mut out = json!({"receipt":{"status":"Verified"}});
    mark_replay(&mut out, "Verified");
    assert_eq!(out["replayed"], true);
    assert_eq!(out["stage"], "verified");
    let mut kept = json!({"stage":"executed"});
    mark_replay(&mut kept, "Diverged");
    assert_eq!(kept["stage"], "executed");
}

#[test]
fn an_answer_that_dropped_its_module_reply_gets_the_posts_of_its_call() {
    // live F15 (9 Dec, fs/s1.json): orders2.new_root posted (stage queued), receipt Verified, no in_process
    let (mut out, posts) = with_request_posts(Some("s1-85"), || {
        note_post(
            &json!({"op":"orders2.new_root","rid":"x.1","stage":"queued","result":"posted","posted":1,"per_object":[1]}),
        );
        json!({"receipt":{"status":"Verified"}})
    });
    assert_eq!(posts.len(), 1);
    assert!(posts[0].get("per_object").is_none());
    attach_posts(&mut out, posts);
    annotate(&mut out);
    assert_eq!(out["in_process"]["posts"][0]["op"], "orders2.new_root");
    assert_eq!(
        (out["stage"].as_str(), out["module_stage"].as_str()),
        (Some("verified"), Some("queued"))
    );
    // an answer with its own reply keeps it; outside a call nothing is collected
    let mut own = json!({"in_process":{"stage":"executed"}});
    attach_posts(&mut own, vec![json!({"stage":"queued"})]);
    assert_eq!(own["in_process"]["stage"], "executed");
    note_post(&json!({"stage":"queued"}));
    let ((), none) = with_request_posts(None, || ());
    assert!(none.is_empty());
}

/// A 1939 war bed: one picture's orders section took 4052 ms, its verdict look waiting out the lease queue behind a
/// tool call that held the channel. A later look at a posted order takes a one-off connection at once.
#[test]
fn a_verdict_look_never_waits_for_the_lease() {
    let f = fake("judge");
    let s = session();
    let held = s.lease(&f.path).unwrap();
    let path = f.path.clone();
    let t = Instant::now();
    let r = std::thread::spawn(move || {
        crate::image::with_verdict_mode(crate::image::VerdictMode::Judge, || {
            s.lease(&path).map(|_| ()).map_err(|e| e.code)
        })
    })
    .join()
    .unwrap();
    assert_eq!(r, Ok(()));
    assert!(t.elapsed() < WAIT / 3, "{:?}", t.elapsed());
    assert_eq!(s.stats.one_off.load(Ordering::Relaxed), 1);
    drop(held);
}
