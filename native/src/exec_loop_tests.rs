use super::*;
use crate::exec_core::{Expect, ExpectTest, Request};
use std::cell::RefCell;
use std::collections::VecDeque;

/// A server: `hoi4_snapshot` answers from a queue of (hour, speed, sections), the rest from a map.
struct Server {
    hours: RefCell<VecDeque<(GameHour, u8, Value)>>,
    replies: BTreeMap<String, Value>,
    calls: RefCell<Vec<(String, Value)>>,
}

impl Tools for Server {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls.borrow_mut().push((name.into(), args.clone()));
        if name == "hoi4_snapshot" {
            let q = self.hours.borrow();
            let (h, s, secs) = q.front().cloned().expect("an hour queued");
            let mut sections = json!({"clock": {"counter": h, "changed": true,
                "body": {"speed": s, "paused": false}}});
            for (k, v) in secs.as_object().unwrap() {
                sections[k] = json!({"counter": h, "changed": true, "body": v});
            }
            return Ok(
                json!({"date_raw": h, "image": {"generation": h}, "session": "single_player", "sections": sections}),
            );
        }
        if name == "hoi4_orders" {
            let results: Vec<Value> = args["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    let refused = o["args"]["refuse"] == json!(true);
                    let pend = o["args"]["pend"] == json!(true);
                    json!({"id": o["id"], "tool": o["tool"],
                        "result": if refused { "refused" } else if pend { "pending" } else { "applied" },
                        "code": if refused { json!("not_allowed") } else { Value::Null }})
                })
                .collect();
            return Ok(json!({"posted": results.len(), "results": results}));
        }
        self.replies
            .get(name)
            .cloned()
            .ok_or_else(|| Error::new("unknown_tool", name))
    }
}

fn server(replies: Vec<(&str, Value)>) -> Server {
    Server {
        hours: RefCell::new(VecDeque::new()),
        replies: replies.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        calls: RefCell::new(Vec::new()),
    }
}

impl Server {
    fn at(&self, hour: GameHour, speed: u8, sections: Value) {
        let mut q = self.hours.borrow_mut();
        q.clear();
        q.push_back((hour, speed, sections));
    }
    fn sent(&self, tool: &str) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_orders")
            .flat_map(|(_, a)| a["orders"].as_array().cloned().unwrap_or_default())
            .filter(|o| o["tool"] == tool)
            .collect()
    }
}

/// A lane that sends one order per hour from its section, with what the test gives it (a tool of
/// no ownership family, `hoi4_probe_order`, so the ownership gate passes it).
struct Probe {
    order: Option<Order>,
    seen: Vec<Outcome>,
    request: Option<Request>,
}

impl Lane for Probe {
    fn name(&self) -> &'static str {
        "probe"
    }
    fn sections(&self) -> &[&'static str] {
        &["research"]
    }
    fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
        true
    }
    fn decide(
        &mut self,
        _: &Picture,
        _: &dyn Memory,
        _: &Value,
        out: &[Outcome],
        _: &[Assumption],
    ) -> Decision {
        self.seen.extend(out.iter().cloned());
        Decision {
            orders: self.order.clone().into_iter().collect(),
            writes: Vec::new(),
            requests: self.request.take().into_iter().collect(),
            records: Vec::new(),
        }
    }
}

fn research_order(cause: &str) -> Order {
    let mut o = Order::new(
        "probe",
        "r1",
        "hoi4_probe_order",
        json!({"slot": 1, "tech": "radio"}),
    );
    o.objects = vec!["slot:research:1".into()];
    o.cause = cause.into();
    o.facts = vec!["research".into()];
    o.expect = Some(Expect {
        section: "research".into(),
        path: "/slots/0/tech".into(),
        test: ExpectTest::Equals(json!("radio")),
    });
    o
}

#[test]
fn the_loop_runs_on_a_new_hour_only_and_sends_one_batch() {
    let s = server(vec![]);
    let dir = std::env::temp_dir().join(format!("exec_loop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("decisions.jsonl");
    let _ = std::fs::remove_file(&path);
    let mut core = Core::new("t", Some(path.clone()));
    // the game already at the plan's ceiling (speed.max 4 = internal 3): no speed write
    let plan = json!({"speed": {"max": 4}});
    core.add_lane(Box::new(Probe {
        order: Some(research_order("c1")),
        seen: vec![],
        request: None,
    }));
    s.at(100, 3, json!({"research": {"slots": [{"tech": null}]}}));
    let rep = core.hour(&s, &plan, "L").unwrap().expect("a new hour");
    assert_eq!(rep.speed_order, None, "{:?}", rep.speed_reason);
    assert_eq!(rep.sent, 1);
    assert_eq!(s.sent("hoi4_probe_order").len(), 1);
    // the same hour again: nothing decided, nothing sent
    assert!(core.hour(&s, &plan, "L").unwrap().is_none());
    assert_eq!(s.sent("hoi4_probe_order").len(), 1);
    // the record names the choice
    let text = std::fs::read_to_string(&path).unwrap();
    let row: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(row["kind"], "choose");
    assert_eq!(row["chose"]["order"], "hoi4_probe_order");
    assert_eq!(row["hour"], 100);
}

#[test]
fn an_order_is_judged_from_the_next_picture_and_never_left_pending() {
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Probe {
        order: Some(research_order("c1")),
        seen: vec![],
        request: None,
    }));
    s.at(100, 3, json!({"research": {"slots": [{"tech": null}]}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert_eq!(core.pending(), 1);
    // the next picture shows it: applied; the lane's same order (same cause) is then already so
    s.at(101, 3, json!({"research": {"slots": [{"tech": "radio"}]}}));
    let rep = core.hour(&s, &json!({}), "L").unwrap().unwrap();
    assert_eq!(rep.judged, 1);
    assert_eq!(core.pending(), 0);

    // an order the pictures never show is diverged after UNSEEN_PICTURES, not pending for good
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    let mut once = research_order("c2");
    once.id = "r2".into();
    core.add_lane(Box::new(Probe {
        order: Some(once),
        seen: vec![],
        request: None,
    }));
    s.at(200, 3, json!({"research": {"slots": [{"tech": null}]}}));
    core.hour(&s, &json!({}), "L").unwrap();
    core.lanes.clear();
    let probe = Probe {
        order: None,
        seen: vec![],
        request: None,
    };
    core.add_lane(Box::new(probe));
    for h in 201..=200 + UNSEEN_PICTURES as GameHour {
        s.at(h, 3, json!({"research": {"slots": [{"tech": null}]}}));
        core.hour(&s, &json!({}), "L").unwrap();
    }
    assert_eq!(core.pending(), 0);
}

#[test]
fn a_refused_order_with_an_unchanged_cause_is_not_sent_again() {
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    let mut o = research_order("same");
    o.expect = None;
    o.args["refuse"] = json!(true);
    core.add_lane(Box::new(Probe {
        order: Some(o),
        seen: vec![],
        request: None,
    }));
    for h in 300..305 {
        s.at(h, 3, json!({"research": {"slots": [{"tech": null}]}}));
        core.hour(&s, &json!({}), "L").unwrap();
    }
    assert_eq!(
        s.sent("hoi4_probe_order").len(),
        1,
        "one send, then held by its cause"
    );
}

#[test]
fn a_request_unanswered_by_its_deadline_runs_its_default() {
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    let mut d = Order::new(
        "probe",
        "ev1",
        "hoi4_probe_order",
        json!({"event": "e.1", "option": 0}),
    );
    d.cause = "event:e.1".into();
    core.add_lane(Box::new(Probe {
        order: None,
        seen: vec![],
        request: Some(Request {
            key: "e.1".into(),
            answerer: "model".into(),
            deadline: 405,
            default: d,
        }),
    }));
    s.at(400, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert!(s.sent("hoi4_probe_order").is_empty());
    s.at(405, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert_eq!(
        s.sent("hoi4_probe_order").len(),
        1,
        "the default runs at the deadline"
    );
    s.at(406, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert_eq!(s.sent("hoi4_probe_order").len(), 1, "once");
}

#[test]
fn s1936_a_guard_intent_fronts_the_nearest_army_and_faults_past_its_limit() {
    // a recorded run: the French border stood empty while Poland was declared on; the refused
    // declaration leaves intent:guard:FRA and the core fronts the army the front plan names
    let fp = json!({"fronts": [{"front": "f1", "enemy": "FRA", "role": "hold",
        "divisions": {"missing": 6},
        "armies_here": [{"army": "1. Armee", "divisions": 8, "hops_to_border": 1}],
        "suggested_calls": [
            {"tool": "hoi4_army_front", "args": {"army": "1. Armee", "state_id": 28}},
            {"tool": "hoi4_army_plan", "args": {"army": "1. Armee", "execute": true}}]}]});
    let s = server(vec![("hoi4_front_plan", fp)]);
    let mut core = Core::new("t", None);
    // (the stop-gap stands in for the units lane: the units are hosted)
    core.units_hosted = Some(true);
    // the game at the plan's ceiling (game speed 4): no clock write in this scenario
    core.mem.insert("intent:guard:FRA".into(), json!(1000));
    s.at(1000, 3, json!({"armies": {"armies": []}}));
    let rep = core
        .hour(&s, &json!({"speed": {"max": 4}}), "L")
        .unwrap()
        .unwrap();
    let sent = s.sent("hoi4_army_front");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["args"]["army"], "1. Armee");
    assert!(
        s.sent("hoi4_army_plan").is_empty(),
        "a guard draws the line, it does not attack"
    );
    assert!(rep.faults.is_empty());
    let limit = guard_limit(Some(1));
    s.at(1000 + limit + 1, 3, json!({"armies": {"armies": []}}));
    let rep = core
        .hour(&s, &json!({"speed": {"max": 4}}), "L")
        .unwrap()
        .unwrap();
    assert_eq!(rep.faults, vec!["guard_unanswered:FRA".to_string()]);
    assert!(core.mem.contains_key("fault:guard_unanswered:FRA"));
}

#[test]
fn a_guard_whose_border_is_held_is_dropped() {
    let fp = json!({"fronts": [{"front": "f1", "enemy": "FRA", "role": "hold", "divisions": {"missing": 0},
        "armies_here": [], "suggested_calls": []}]});
    let s = server(vec![("hoi4_front_plan", fp)]);
    let mut core = Core::new("t", None);
    core.mem.insert("intent:guard:FRA".into(), json!(1000));
    s.at(1001, 3, json!({"armies": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert!(!core.mem.contains_key("intent:guard:FRA"));
}

/// The clock's answer as the live bed's `hoi4_time` gave it (its calls log, request
/// c3083604): internal speed 0 (the game's slowest), NOT paused. The core read it as a pause,
/// ordered nine resumes and never a speed; the bed crawled at speed 1.
const LIVE_TIME_SLOWEST: &str = r#"{"date": {"day": 14, "display_hour": 12, "month": 8, "raw": 60791051, "text": "1939.08.14.12", "year": 1939}, "paused": false, "read": true, "speed": 0}"#;
const LIVE_TIME_PAUSED: &str = r#"{"date": {"day": 14, "display_hour": 12, "month": 8, "raw": 60791051, "text": "1939.08.14.12", "year": 1939}, "paused": true, "read": true, "speed": 0}"#;

/// The live clock answers: the slowest speed is no pause, and the writer asks the top from it; a
/// paused clock gets no speed write.
#[test]
fn the_slowest_speed_is_no_pause_and_the_writer_asks_the_top_from_it() {
    let (speed, paused) = clock_of(&serde_json::from_str(LIVE_TIME_SLOWEST).unwrap());
    assert_eq!((speed, paused), (Some(0), false));
    let mut p = SpeedPolicy::default();
    assert_eq!(p.want(1, speed, paused), Some(json!({"speed": 4})));
    let (speed, paused) = clock_of(&serde_json::from_str(LIVE_TIME_PAUSED).unwrap());
    assert!(paused);
    assert_eq!(SpeedPolicy::default().want(1, speed, paused), None);
}

#[test]
fn a_method_is_offered_only_with_its_capabilities_proven() {
    let none = Support::default();
    assert!(
        none.offered("pockets").is_ok(),
        "no table read: offered, the record says so"
    );
    assert!(
        none.offered("teleport").is_err(),
        "an undeclared method never runs"
    );
    let s = Support::from_value(&json!({"proven": ["army_front", "front_plan"]}));
    assert!(s.offered("border_guard").is_ok());
    let why = s.offered("pockets").unwrap_err();
    assert!(why.contains("army_offensive"), "{why}");
    assert_eq!(s.table().as_array().unwrap().len(), METHODS.len());
}

/// The core owns the loop (CONTRACT "the core owns the loop"): the old tick blocks for 10 s of wall
/// time while up to 60 game hours pass; the core, on its own thread beside it, still takes every hour's
/// picture, judges the last hour's order from the snapshot's verdicts and sends one batch each hour.
/// The game's clock never runs more than one hour ahead of the core's last picture (as a game that
/// waits for its reader), so a loaded test machine slows the game instead of failing the count; a core
/// held by the blocking call would see one or two hours in the 10 s, a core beside it at least a third
/// of the 60.
#[test]
fn the_core_runs_every_hour_while_the_old_tick_blocks_ten_seconds() {
    beside_run(0);
}

/// A live 1939 war bed: hoi4_orders blocked 7-8 s on the module's 3 s settle reads and the core ran 65
/// of 886 game hours. The batch goes to the poster thread: with every post blocking 3 s the
/// core still takes every hour's picture and decides.
#[test]
fn a_post_that_blocks_three_seconds_never_holds_a_core_hour() {
    beside_run(3_000);
}

fn beside_run(settle_ms: u64) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    struct Clocked {
        start: Instant,
        ms_per_hour: u64,
        /// the last hour a picture showed: the clock is never more than one hour ahead of it
        shown: AtomicUsize,
        batches: AtomicUsize,
        verdicts: Mutex<Vec<Value>>,
        /// wall ms each hoi4_orders call blocks (the module's settle wait)
        settle_ms: u64,
    }
    impl Clocked {
        fn wall(&self) -> GameHour {
            1_000 + (self.start.elapsed().as_millis() as u64 / self.ms_per_hour) as GameHour
        }
        /// The hour a picture shows now: the wall clock's, at most one past the last one shown.
        fn hour(&self) -> GameHour {
            let next = self.shown.load(Ordering::Relaxed) as GameHour + 1;
            let h = self.wall().min(next);
            self.shown.store(h as usize, Ordering::Relaxed);
            h
        }
    }
    impl Tools for Clocked {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_snapshot" => {
                    let h = self.hour();
                    let v = std::mem::take(&mut *self.verdicts.lock().unwrap());
                    Ok(
                        json!({"date_raw": h, "image": {"generation": h}, "sections": {
                        "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                        "research": {"counter": h, "changed": true, "body": {"slots": []}},
                        "orders": {"counter": h, "changed": true, "body": {"verdicts": v}}}}),
                    )
                }
                "hoi4_orders" => {
                    std::thread::sleep(std::time::Duration::from_millis(self.settle_ms));
                    self.batches.fetch_add(1, Ordering::Relaxed);
                    let mut rows = Vec::new();
                    for o in args["orders"].as_array().unwrap() {
                        self.verdicts
                            .lock()
                            .unwrap()
                            .push(json!({"id": o["id"], "result": "applied"}));
                        rows.push(json!({"id": o["id"], "result": "pending"}));
                    }
                    Ok(json!({"results": rows}))
                }
                _ => Err(Error::new("unknown_tool", name)),
            }
        }
    }
    /// One order an hour, each on its own object, judged by the next hour.
    struct Hourly {
        judged: std::sync::Arc<AtomicUsize>,
    }
    impl Lane for Hourly {
        fn name(&self) -> &'static str {
            "hourly"
        }
        fn sections(&self) -> &[&'static str] {
            &["research"]
        }
        fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
            true
        }
        fn decide(
            &mut self,
            p: &Picture,
            _: &dyn Memory,
            _: &Value,
            out: &[Outcome],
            _: &[Assumption],
        ) -> Decision {
            self.judged.fetch_add(
                out.iter().filter(|o| o.result == Result_::Applied).count(),
                Ordering::Relaxed,
            );
            let mut o = Order::new(
                "hourly",
                format!("h{}", p.hour),
                "hoi4_probe_order",
                json!({"slot": 1}),
            );
            o.objects = vec![format!("slot:{}", p.hour)];
            o.cause = format!("hour {}", p.hour);
            Decision {
                orders: vec![o],
                ..Default::default()
            }
        }
    }
    let game = Clocked {
        start: Instant::now(),
        ms_per_hour: 10_000 / 60,
        shown: AtomicUsize::new(1_000),
        batches: AtomicUsize::new(0),
        verdicts: Mutex::new(Vec::new()),
        settle_ms,
    };
    let judged = std::sync::Arc::new(AtomicUsize::new(0));
    let key = std::path::PathBuf::from("/beside/plan.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.speed.max = 4;
    core.add_lane(Box::new(Hourly {
        judged: judged.clone(),
    }));
    cores.lock().unwrap().insert(key.clone(), core);
    let stop = AtomicBool::new(false);
    let plan = || Some(json!({}));
    let poll = PollSignal {
        every: std::time::Duration::from_millis(20),
    };
    let hours = std::thread::scope(|sc| {
        let t = sc.spawn(|| run_beside(&cores, &key, &game, &plan, "L", &poll, &stop));
        // the old tick: one call that blocks for 10 s
        std::thread::sleep(std::time::Duration::from_secs(10));
        let at_stop = game.shown.load(Ordering::Relaxed) as GameHour;
        stop.store(true, Ordering::Relaxed);
        (t.join().unwrap(), at_stop)
    });
    let (hours, at_stop) = hours;
    // the hours that passed while the core ran (a post still in the poster ends after the stop)
    let passed = (at_stop - 1_000) as usize;
    eprintln!(
        "[beside] {passed} game hours passed, {hours} core hours, {} batches, {} judged applied",
        game.batches.load(Ordering::Relaxed),
        judged.load(Ordering::Relaxed)
    );
    assert!(
        passed >= 20,
        "the core kept the game going beside the blocking call: {passed} of up to 60 hours"
    );
    assert!(
        hours + 1 >= passed,
        "the core ran every hour: {hours} of {passed}"
    );
    if settle_ms == 0 {
        assert!(
            game.batches.load(Ordering::Relaxed) + 1 >= hours,
            "one batch an hour"
        );
        assert!(
            judged.load(Ordering::Relaxed) + 3 >= hours,
            "every order judged within two hours"
        );
    } else {
        assert!(
            game.batches.load(Ordering::Relaxed) >= 2,
            "the poster ran the batches"
        );
    }
}

/// The clock tool as the live server runs it: the core's exact arguments go through the server's
/// own argument code (`launch::macos::clock_request`) and the lease authority; the controller is
/// busy for the first `busy` calls (`input_busy`, as another input action holds it).
#[cfg(target_os = "macos")]
struct RealClock {
    inner: Server,
    authority: crate::input_lease::InputAuthority,
    epoch: crate::actions::Epoch,
    busy: std::cell::Cell<u32>,
    speed: std::cell::Cell<u8>,
    writes: RefCell<Vec<Value>>,
}

#[cfg(target_os = "macos")]
impl Tools for RealClock {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_time" && (args.get("speed").is_some() || args.get("paused").is_some()) {
            self.writes.borrow_mut().push(args.clone());
            let (_, token, steps) = crate::launch::macos::clock_request(args.as_object().unwrap())?;
            self.authority.authorize(token, &self.epoch)?;
            if self.busy.get() > 0 {
                self.busy.set(self.busy.get() - 1);
                return Err(Error::new("input_busy", "Shared controller is in use"));
            }
            for (_, a) in &steps {
                if let crate::actions::Action::SetSpeed(v) = a {
                    self.speed.set(*v);
                }
            }
            return Ok(
                json!({"receipt": {"status": "Verified", "detail": {"speed": self.speed.get()}}}),
            );
        }
        if name == "hoi4_snapshot" {
            let (h, _, secs) = self.inner.hours.borrow().front().cloned().expect("an hour");
            self.inner.at(h, self.speed.get(), secs);
        }
        self.inner.call(name, args)
    }
}

#[cfg(target_os = "macos")]
fn real_clock(busy: u32) -> (RealClock, String) {
    let epoch = crate::actions::Epoch {
        game: crate::platform::Identity {
            pid: 123,
            start_ticks: "5".into(),
            exe: "/fixture".into(),
            uid: 1000,
        },
        campaign: "fixture-generation".into(),
        player: "GER".into(),
    };
    let mut authority =
        crate::input_lease::InputAuthority::new("core".into(), epoch.clone()).unwrap();
    let token = "a".repeat(32);
    authority
        .acquire("core", token.clone(), 300, &epoch)
        .unwrap();
    let c = RealClock {
        inner: server(vec![]),
        authority,
        epoch,
        busy: std::cell::Cell::new(busy),
        speed: std::cell::Cell::new(0),
        writes: RefCell::new(Vec::new()),
    };
    (c, token)
}

/// THE CORE'S CLOCK WRITE THROUGH THE REAL TOOL PATH (a live war bed: seven writes, none taken:
/// one input_busy, six "lease_token must be a string", then silence while the game ran at speed 1
/// all bed). The exact arguments pass the server's argument code and the lease; a busy controller
/// is waited for in its queue, inside the tool; a write not read back is asked again every hour with a fault
/// each hour; the game read at the slowest speed is raised to the top.
#[cfg(target_os = "macos")]
#[test]
fn the_core_clock_write_passes_the_real_argument_and_lease_code_and_retries_until_read_back() {
    // the arguments the core builds, through the server's own code
    let args = speed_args(&json!({"speed": 4}), "run", 7, &"a".repeat(32));
    let (id, _, steps) = crate::launch::macos::clock_request(args.as_object().unwrap()).unwrap();
    assert_eq!(id, "run:speed:7");
    assert_eq!(steps.len(), 1);
    // the live miss: no lease token is refused by the same code
    let e = crate::launch::macos::clock_request(
        json!({"speed": 4, "request_id": "x"}).as_object().unwrap(),
    )
    .unwrap_err();
    assert_eq!(e.message, "lease_token must be a string");
    // the write is one call: a busy controller is waited for in the controller's queue inside
    // the tool (crate::controller_queue), never by retries here; an input_busy answer is the
    // queue's deadline passed, asked again the next hour (below)
    let (c, lease) = real_clock(0);
    let mut core = Core::new("run", None);
    let plan = json!({});
    c.inner.at(100, 0, json!({}));
    let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
    assert_eq!(
        rep.speed_verdict.as_ref().map(|v| v["ok"].clone()),
        Some(json!(true)),
        "{:?}",
        rep.speed_verdict
    );
    assert_eq!(c.writes.borrow().len(), 1, "one call, taken");
    assert_eq!(c.speed.get(), 4);
    // busy longer than the hour's wait: refused this hour, asked again EVERY hour with a fault
    let (c, lease) = real_clock(1000);
    let mut core = Core::new("run", None);
    for h in 0..3 {
        c.inner.at(200 + h, 0, json!({}));
        let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
        assert_eq!(
            rep.speed_verdict.as_ref().map(|v| v["code"].clone()),
            Some(json!("input_busy")),
            "hour {h}"
        );
        assert!(
            rep.faults.iter().any(|f| f.starts_with("speed_unwritten")),
            "hour {h}: {:?}",
            rep.faults
        );
    }
    // the controller frees: the next hour's write is taken and the fault ends
    c.busy.set(0);
    c.inner.at(203, 0, json!({}));
    let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
    assert_eq!(
        rep.speed_verdict.as_ref().map(|v| v["ok"].clone()),
        Some(json!(true))
    );
    assert!(
        !rep.faults.iter().any(|f| f.starts_with("speed_unwritten")),
        "{:?}",
        rep.faults
    );
    c.inner.at(204, 4, json!({}));
    let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
    assert!(rep.speed_verdict.is_none(), "at the top: nothing written");
}

/// The core's cycle is its own work per hour, never the wall between rows: at the slowest speed
/// the game's hour is long, and reading it as the core's cycle held the game slow for good.
#[test]
fn the_cycle_is_the_cores_work_not_the_game_hour() {
    let s = server(vec![]);
    let mut core = Core::new("run", None);
    let plan = json!({});
    for h in 0..4 {
        s.at(300 + h, 4, json!({}));
        core.hour(&s, &plan, "L").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    assert!(
        core.speed.cycle_ms < 100.0,
        "the sleeps between hours are the game's, not the core's: {}",
        core.speed.cycle_ms
    );
}

/// Live war start: the run call ended while the poster still held a slow post; its answer went to
/// a dropped channel and the orders stayed in flight for good, so every pool's lane waited for a
/// verdict that never came (the same 51 orders at each of 15 stops). The answer that comes after
/// the stop is taken, the rest end never_ran, and nothing stays in flight across calls.
#[test]
fn orders_in_flight_when_the_run_call_ends_get_an_outcome() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;

    // One picture per run. At the end of the first hour, stop only while the poster has
    // the batch in hand. The waits bound a broken test, never advance the game clock.
    struct OneHour<'a> {
        started: std::cell::Cell<bool>,
        stop: &'a AtomicBool,
        handoff: Option<(mpsc::Receiver<()>, mpsc::Sender<()>)>,
    }
    impl HourSignal for OneHour<'_> {
        fn wait(&self, _: Duration) -> Option<GameHour> {
            if self.started.replace(true) {
                if let Some((in_hand, release)) = &self.handoff {
                    in_hand
                        .recv_timeout(Duration::from_secs(10))
                        .expect("poster took the order");
                    self.stop.store(true, Ordering::Relaxed);
                    release.send(()).unwrap();
                } else {
                    self.stop.store(true, Ordering::Relaxed);
                }
            }
            None
        }
    }

    struct Slow {
        hour: AtomicUsize,
        posted: AtomicUsize,
        in_hand: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Tools for Slow {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let h = self.hour.load(Ordering::Relaxed) as GameHour;
            match name {
                "hoi4_snapshot" => Ok(
                    json!({"date_raw": h, "image": {"generation": h}, "sections": {
                    "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                    "research": {"counter": h, "changed": true, "body": {"slots": []}}}}),
                ),
                "hoi4_orders" => {
                    // the old tick holds the game: the post answers only after the call's stop
                    self.in_hand.send(()).unwrap();
                    self.release
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .expect("stop released the poster");
                    self.posted.fetch_add(1, Ordering::Relaxed);
                    let rows: Vec<Value> = args["orders"].as_array().unwrap().iter()
                        .map(|o| json!({"id": o["id"], "result": "refused", "code": "action_not_applied"})).collect();
                    Ok(json!({"results": rows}))
                }
                _ => Err(Error::new("unknown_tool", name)),
            }
        }
    }
    struct Once {
        sent: bool,
        seen: std::sync::Arc<Mutex<Vec<Outcome>>>,
    }
    impl Lane for Once {
        fn name(&self) -> &'static str {
            "research"
        }
        fn sections(&self) -> &[&'static str] {
            &["research"]
        }
        fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
            true
        }
        fn decide(
            &mut self,
            p: &Picture,
            _: &dyn Memory,
            _: &Value,
            out: &[Outcome],
            _: &[Assumption],
        ) -> Decision {
            self.seen.lock().unwrap().extend(out.iter().cloned());
            if self.sent {
                return Decision::default();
            }
            self.sent = true;
            let mut o = Order::new(
                "research",
                format!("r{}", p.hour),
                "hoi4_probe_order",
                json!({"slot": 0}),
            );
            o.objects = vec!["slot:research:0".into()];
            o.cause = "c".into();
            Decision {
                orders: vec![o],
                ..Default::default()
            }
        }
    }
    let (in_hand, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let game = Slow {
        hour: AtomicUsize::new(1_000),
        posted: AtomicUsize::new(0),
        in_hand,
        release: Mutex::new(resume),
    };
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let key = std::path::PathBuf::from("/beside/stop.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Once {
        sent: false,
        seen: seen.clone(),
    }));
    cores.lock().unwrap().insert(key.clone(), core);
    let run = |handoff| {
        let stop = AtomicBool::new(false);
        let signal = OneHour {
            started: std::cell::Cell::new(false),
            stop: &stop,
            handoff,
        };
        run_beside(
            &cores,
            &key,
            &game,
            &|| Some(json!({})),
            "L",
            &signal,
            &stop,
        )
    };
    assert_eq!(run(Some((started, release))), 1);
    assert_eq!(
        game.posted.load(Ordering::Relaxed),
        1,
        "the post in hand finished"
    );
    let mut guard = cores.lock().unwrap();
    let c = guard.get_mut(&key).unwrap();
    assert!(
        c.in_flight.is_empty(),
        "nothing stays in flight across calls"
    );
    // the next call's first hour hands the lane the post's answer
    drop(guard);
    // A reconnect in the same game hour has no decision to take. The answer must
    // survive it and reach the first decision of the next hour, exactly once.
    assert_eq!(run(None), 0);
    assert!(seen.lock().unwrap().is_empty());
    game.hour.store(1_001, Ordering::Relaxed);
    assert_eq!(run(None), 1);
    game.hour.store(1_002, Ordering::Relaxed);
    assert_eq!(run(None), 1);
    let seen = seen.lock().unwrap();
    // Pending acknowledges the post. Only the original refusal is a final result.
    let [pending, answer] = seen.as_slice() else {
        panic!("unexpected handoff: {seen:?}");
    };
    assert!(matches!(pending.result, Result_::Pending));
    assert_eq!(pending.id, answer.id);
    assert_eq!(answer.id, "r1000");
    assert_eq!(answer.tool, "hoi4_probe_order");
    assert!(
        matches!(&answer.result, Result_::Refused(code) if code == "action_not_applied"),
        "{seen:?}"
    );
}

/// The process's one input lane: reentrant on its own thread; a try never waits behind an input
/// order another thread runs.
/// Tests that hold the process's one input lane run one at a time (the lane is process-wide).
static LANE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_input_lane_is_one_lock_reentrant_and_the_writer_never_waits_on_it() {
    let _serial = LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(with_input(|| with_input(|| 7)), 7, "reentrant");
    let (tx, rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        with_input(|| {
            tx.send(()).unwrap();
            go_rx.recv().unwrap();
        })
    });
    rx.recv().unwrap();
    assert!(
        try_with_input(|| ()).is_none(),
        "busy: the writer does not wait"
    );
    go_tx.send(()).unwrap();
    t.join().unwrap();
    assert_eq!(with_input(|| 1), 1, "released");
    assert!(is_input_call("hoi4_train", &json!({"lease_token": "L"})));
    assert!(
        !is_input_call("hoi4_orders", &json!({"lease_token": "L"})),
        "in-process batches never take it"
    );
    assert!(
        !is_input_call("hoi4_time", &json!({"lease_token": "L"})),
        "a clock read never takes it"
    );
    assert!(
        !is_input_call("hoi4_time", &json!({"lease_token": "L", "speed": 2})),
        "a clock write is the module's post, never the input lane"
    );
}

/// THE INVARIANT: no order the core sent is left without an outcome when a run call ends, with
/// the input worker on, a poster that fails, and input orders still queued behind a slow one at
/// the stop. Every id a lane sent comes back to it (or waits in the core's outcomes for its next
/// decision); nothing stays in flight, queued or running across calls.
#[test]
fn no_order_is_left_in_flight_without_an_outcome_at_a_stop_a_call_end_or_a_poster_failure() {
    let _serial = LANE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    struct Game {
        hour: AtomicUsize,
        posts: AtomicUsize,
        inputs: AtomicUsize,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_snapshot" => {
                    let h = self.hour.fetch_add(1, Ordering::Relaxed) as GameHour / 2 + 1_000;
                    Ok(
                        json!({"date_raw": h, "image": {"generation": h}, "sections": {
                        "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                        "research": {"counter": h, "changed": true, "body": {"slots": []}}}}),
                    )
                }
                "hoi4_orders" => {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    // every second post fails as a whole (the route broke under it)
                    if self.posts.fetch_add(1, Ordering::Relaxed) % 2 == 1 {
                        return Err(Error::new("post_failed", "the route broke"));
                    }
                    let rows: Vec<Value> = args["orders"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|o| {
                            if o["tool"] == "hoi4_test_input" {
                                json!({"id": o["id"], "result": "refused", "code": "ui_route_only"})
                            } else {
                                json!({"id": o["id"], "result": "applied", "code": null})
                            }
                        })
                        .collect();
                    Ok(json!({"results": rows}))
                }
                "hoi4_test_input" => {
                    // a slow click: orders queue behind it
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    self.inputs.fetch_add(1, Ordering::Relaxed);
                    Ok(json!({"receipt": {"status": "Verified"}}))
                }
                "hoi4_time" => Ok(json!({"receipt": {"status": "Verified", "detail": {}}})),
                _ => Err(Error::new("unknown_tool", name)),
            }
        }
    }
    struct Sender {
        n: usize,
        sent: std::sync::Arc<Mutex<Vec<String>>>,
        seen: std::sync::Arc<Mutex<Vec<Outcome>>>,
    }
    impl Lane for Sender {
        fn name(&self) -> &'static str {
            "research"
        }
        fn sections(&self) -> &[&'static str] {
            &["research"]
        }
        fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
            true
        }
        fn decide(
            &mut self,
            p: &Picture,
            _: &dyn Memory,
            _: &Value,
            out: &[Outcome],
            _: &[Assumption],
        ) -> Decision {
            self.seen.lock().unwrap().extend(out.iter().cloned());
            let mut orders = Vec::new();
            for tool in ["hoi4_research_start", "hoi4_test_input", "hoi4_test_input"] {
                self.n += 1;
                let mut o = Order::new(
                    "research",
                    format!("o{}:{}", self.n, p.hour),
                    tool,
                    json!({"slot": self.n}),
                );
                o.objects = vec![format!("slot:research:{}", self.n)];
                o.cause = format!("c{}", self.n);
                self.sent.lock().unwrap().push(o.id.clone());
                orders.push(o);
            }
            Decision {
                orders,
                ..Default::default()
            }
        }
    }
    let game = Game {
        hour: AtomicUsize::new(0),
        posts: AtomicUsize::new(0),
        inputs: AtomicUsize::new(0),
    };
    let sent = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let key = std::path::PathBuf::from("/core/invariant.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Sender {
        n: 0,
        sent: sent.clone(),
        seen: seen.clone(),
    }));
    cores.lock().unwrap().insert(key.clone(), core);
    let plan = || Some(json!({}));
    let lease = || Some("L".to_string());
    let poll = PollSignal {
        every: std::time::Duration::from_millis(15),
    };
    // two calls, each ended while posts and input orders are in hand
    for wall in [400, 250] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|sc| {
            let t = sc.spawn(|| run_core(&cores, &key, &game, &plan, &lease, &poll, &stop, true));
            std::thread::sleep(std::time::Duration::from_millis(wall));
            stop.store(true, Ordering::Relaxed);
            t.join().unwrap();
        });
        let guard = cores.lock().unwrap();
        let c = guard.get(&key).unwrap();
        assert!(
            c.in_flight.is_empty(),
            "nothing in flight across calls: {:?}",
            c.in_flight.keys().collect::<Vec<_>>()
        );
        assert!(c.ui_queue.is_empty(), "no input order queued across calls");
        assert!(
            c.input_running.is_none(),
            "no input order running across calls"
        );
    }
    assert!(
        game.inputs.load(Ordering::Relaxed) >= 1,
        "the worker ran input orders"
    );
    assert!(game.posts.load(Ordering::Relaxed) >= 2, "a post failed");
    let guard = cores.lock().unwrap();
    let c = guard.get(&key).unwrap();
    let mut answered: std::collections::BTreeSet<String> =
        seen.lock().unwrap().iter().map(|o| o.id.clone()).collect();
    answered.extend(c.outcomes.values().flatten().map(|o| o.id.clone()));
    // waiting for the next picture's verdict (judged, or never_seen after its pictures)
    answered.extend(c.pending.iter().map(|s| s.order.id.clone()));
    let sent = sent.lock().unwrap();
    let lost: Vec<&String> = sent.iter().filter(|id| !answered.contains(*id)).collect();
    assert!(
        lost.is_empty(),
        "{} of {} orders left without an outcome: {lost:?}",
        lost.len(),
        sent.len()
    );
    // the stop's never-ran outcomes are there for the lane to decide again
    let never_ran = seen
        .lock()
        .unwrap()
        .iter()
        .chain(c.outcomes.values().flatten())
        .filter(|o| matches!(&o.result, Result_::Diverged(d) if d.starts_with("never_ran")))
        .count();
    eprintln!(
        "sent {} never_ran {never_ran} inputs {} posts {}",
        sent.len(),
        game.inputs.load(Ordering::Relaxed),
        game.posts.load(Ordering::Relaxed)
    );
}

/// An hour's length is measured only from an interval that ran wholly at one speed.
#[test]
fn an_interval_that_changed_speed_inside_it_is_not_measured() {
    let t0 = Instant::now();
    let ms = |m: u64| t0 + std::time::Duration::from_millis(m);
    let mut p = SpeedPolicy::default();
    p.observe(0, Some(0), false, ms(0));
    p.observe(1, Some(0), false, ms(2700));
    // the speed changed to 1 between the reads: 1,000 ms booked to nothing
    p.observe(2, Some(1), false, ms(3700));
    p.observe(3, Some(1), false, ms(5050));
    assert_eq!(p.hour_ms_at(0).map(|x| x.round()), Some(2700.0));
    assert_eq!(
        p.hour_ms_at(1).map(|x| x.round()),
        Some(1350.0),
        "only the whole interval at speed 1"
    );
}

/// The hours between two reads went at the clock the FIRST read showed (a live war bed counted
/// 88 hours that ran at the top as paused, the harness having paused the game before the next
/// read; summed over rows the counter read 4,757 "paused" hours of 778).
#[test]
fn the_speed_counter_gives_the_hours_to_the_clock_they_ran_at() {
    let mut p = SpeedPolicy::default();
    p.count(Some(4), false, 0);
    p.count(Some(4), true, 88);
    p.count(Some(4), true, 0);
    p.count(Some(0), false, 3);
    p.count(Some(0), false, 5);
    assert_eq!(
        p.hours_at.get("paused").copied().unwrap_or(0),
        0,
        "{:?}",
        p.hours_at
    );
    assert_eq!(p.hours_at["speed 5"], 88);
    // after a paused read the game was resumed: its hours went at the clock read then
    assert_eq!(p.hours_at["speed 1"], 3 + 5);
}

/// The clock write's answer by the module route carries the clock as read back after the write:
/// a write is taken only if that read shows the target, and the record keeps it.
#[test]
fn the_clock_write_is_taken_only_if_the_read_back_shows_the_target() {
    let ok = json!({"receipt": {"status": "Verified"}, "route": "module", "clock": {"speed": 3, "paused": false}});
    assert!(clock_read_back(&ok, Some(3)));
    assert!(
        !clock_read_back(&ok, Some(4)),
        "the game shows another speed"
    );
    let paused = json!({"receipt": {"status": "Verified"}, "route": "module", "clock": {"speed": 3, "paused": true}});
    assert!(
        !clock_read_back(&paused, Some(3)),
        "a speed write on a paused game is not taken"
    );
    assert_eq!(clock_of_answer(&ok), json!({"speed": 3, "paused": false}));
    // the keys' answer without a clock read: the receipt decides, its detail is kept
    let keys = json!({"receipt": {"status": "Verified", "detail": {"speed": 3}}, "route": "keys", "clock": {"speed": null, "paused": null}});
    assert!(clock_read_back(&keys, Some(3)));
    assert_eq!(clock_of_answer(&keys), json!({"speed": 3}));
}

/// A re-sent offensive the tool answers `already_attached` (it stands, read back; nothing sent)
/// is applied, never pending.
#[test]
fn an_already_attached_answer_is_applied() {
    let mut core = Core::new("t", None);
    let o = Order::new(
        "units",
        "u:1:x",
        "hoi4_army_offensive",
        json!({"army": "Army Group 1", "state_id": 10}),
    );
    let row = json!({"id": "u:1:x", "tool": "hoi4_army_offensive", "result": "pending",
        "receipt": {"result": "already_attached", "standing": {"offensive": 10, "front": 7, "divisions": 74, "states": [10]}}});
    assert!(!core.take_result(o, 1, &row, true), "final, not pending");
    assert!(core.pending.is_empty());
    assert!(core.outcomes["units"]
        .iter()
        .any(|x| matches!(x.result, Result_::Applied)));
}

/// THE PAUSE AN ORDER OF OURS LEFT IS UNDONE AT ONCE; ANOTHER'S IS LEFT ALONE, on one game's
/// recorded action rows (a save order answered running before, paused after, and the game stood
/// paused 50 minutes: the core looked only at new game hours). Each row is one look at the clock
/// as that call left it. The save: the next look unpauses (try 1), with a fault row naming the
/// save; while the record still reads paused every look asks again, and after the loud count a
/// louder fault. Earlier in the same game a read saw the game paused under it with no order of
/// ours: one row, no unpause. (Before the save the host had paused the game itself: left alone;
/// the save read the clock running and left it paused: ours.)
#[test]
fn a_pause_our_order_left_is_undone_and_another_is_left_alone_on_recorded_rows() {
    use crate::exec_loop::{left_paused, PauseAct, PauseWatch};
    let f: Value = serde_json::from_str(include_str!("testdata/pause_after_save.json")).unwrap();
    // one look per row, two wall seconds apart; `grace` as in an unattended run, None attended
    let t0 = std::time::Instant::now();
    let run_with = |rows: &Value, grace: Option<u64>| {
        let mut w = PauseWatch::default();
        let (mut recs, mut faults, mut acts) = (Vec::new(), Vec::new(), Vec::new());
        for (i, r) in rows.as_array().unwrap().iter().enumerate() {
            let (before, after) = (r[2].as_bool(), r[3].as_bool());
            let orders: Vec<String> = left_paused(
                r[0].as_str().unwrap(),
                r[1].as_bool().unwrap(),
                before,
                after,
            )
            .into_iter()
            .collect();
            let now = t0 + std::time::Duration::from_secs(2 * i as u64);
            acts.push((
                i,
                r[0].as_str().unwrap().to_string(),
                w.look(
                    0,
                    after == Some(true),
                    &orders,
                    None,
                    grace,
                    None,
                    now,
                    &mut recs,
                    &mut faults,
                ),
            ));
        }
        (recs, faults, acts)
    };
    let run = |rows: &Value| run_with(rows, None);
    let (recs, faults, acts) = run(&f["save"]);
    let save = acts
        .iter()
        .position(|(_, t, _)| t == "hoi4_save")
        .expect("the save row");
    assert_eq!(
        acts[save].2,
        PauseAct::Unpause(1),
        "the save's own look unpauses"
    );
    assert!(
        acts[..save].iter().all(|a| a.2 == PauseAct::Nothing),
        "nothing before it"
    );
    assert_eq!(
        acts[save + 1].2,
        PauseAct::Unpause(2),
        "asked again at the next look while it reads paused"
    );
    assert!(recs
        .iter()
        .any(|r| r["kind"] == "pause_ours" && r["cause"] == "hoi4_save"));
    assert!(
        faults.iter().any(|f| f == "pause_by_our_order:hoi4_save"),
        "{faults:?}"
    );
    assert!(
        faults
            .iter()
            .any(|f| f.starts_with("pause_not_undone:hoi4_save")),
        "{faults:?}"
    );
    // (the host's own pause before the save, with no order of ours: left alone, one row)
    assert!(
        recs.iter()
            .filter(|r| r["kind"] == "paused_by_someone_else")
            .count()
            <= 1
    );
    let (recs, faults, acts) = run(&f["someone_else"]);
    assert!(
        acts.iter().all(|a| a.2 == PauseAct::Nothing),
        "never unpaused"
    );
    assert_eq!(
        recs.iter()
            .filter(|r| r["kind"] == "paused_by_someone_else")
            .count(),
        1,
        "{recs:?}"
    );
    assert!(faults.is_empty());
    // UNATTENDED (the plan's speed.alone): the same host pause is undone after the grace, with a
    // fault; never before it
    let (recs, faults, acts) = run_with(&f["save"], Some(45));
    let first = acts.iter().position(|a| a.2 != PauseAct::Nothing).unwrap();
    assert!(
        first < acts.iter().position(|(_, t, _)| t == "hoi4_save").unwrap(),
        "the host pause before the save: undone after the grace"
    );
    assert!(first as u64 * 2 >= 45, "not before the grace: look {first}");
    assert!(recs.iter().any(|r| r["kind"] == "pause_unexplained_undone"));
    assert!(
        faults
            .iter()
            .any(|f| f.starts_with("pause_unexplained_undone")),
        "{faults:?}"
    );
    // a window open at the pause: the game's own; unpaused at once with its row
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, None, t0, &mut r, &mut fl);
    assert_eq!(
        w.look(
            1,
            true,
            &[],
            Some("an event"),
            Some(45),
            None,
            t0,
            &mut r,
            &mut fl
        ),
        PauseAct::Unpause(1)
    );
    assert!(r.iter().any(|x| x["kind"] == "pause_by_open_window"));
    // attended (no speed.alone): the window's pause is the human's to end, never undone
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, None, t0, &mut r, &mut fl);
    assert_eq!(
        w.look(
            1,
            true,
            &[],
            Some("an event"),
            None,
            None,
            t0,
            &mut r,
            &mut fl
        ),
        PauseAct::Nothing
    );
    assert!(
        !r.iter().any(|x| x["kind"] == "pause_by_open_window"),
        "{r:?}"
    );
    // THE CLOCK NOT OURS (a host's session, or speed.owner none): no pause is undone, not even one
    // our own order left (alone, a window, a save); one row a pause with what would have been asked
    for (orders, window) in [
        (vec!["hoi4_save".to_string()], None),
        (vec![], Some("an event")),
    ] {
        let mut w = PauseWatch::default();
        let (mut r, mut fl) = (Vec::new(), Vec::new());
        w.look(
            0,
            false,
            &[],
            None,
            Some(45),
            Some("the session is host"),
            t0,
            &mut r,
            &mut fl,
        );
        for k in 1..6u64 {
            let at = t0 + std::time::Duration::from_secs(60 * k);
            assert_eq!(
                w.look(
                    k as i64,
                    true,
                    &orders,
                    window,
                    Some(45),
                    Some("the session is host"),
                    at,
                    &mut r,
                    &mut fl
                ),
                PauseAct::Nothing
            );
        }
        assert_eq!(
            r.iter().filter(|x| x["kind"] == "clock_not_ours").count(),
            1,
            "{r:?}"
        );
        assert_eq!(r[0]["would_ask"], json!({"paused": false}));
        assert_eq!(
            fl.iter()
                .filter(|f| f.starts_with("pause_by_our_order"))
                .count(),
            usize::from(!orders.is_empty()),
            "{fl:?}"
        );
    }
    // the clock running again ends either kind with a row
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, None, t0, &mut r, &mut fl);
    assert_eq!(
        w.look(
            1,
            true,
            &["hoi4_save".into()],
            None,
            None,
            None,
            t0,
            &mut r,
            &mut fl
        ),
        PauseAct::Unpause(1)
    );
    assert_eq!(
        w.look(2, false, &[], None, None, None, t0, &mut r, &mut fl),
        PauseAct::Nothing
    );
    assert!(r
        .iter()
        .any(|x| x["kind"] == "pause_undone" && x["tries"] == 1));
}

/// A PAUSE A CLOCK WRITE ASKED IS THE ASKER'S (the live war: a harness's end pause, hoi4_time paused:true
/// with its request id, came while four orders were in flight; the watch blamed them, pause_ours, and undid
/// the pause): taken at a look that reads the game paused, it blames no order, is one row with its request id
/// and is never undone, not even after the unattended grace; the clock running again ends it.
#[test]
fn a_pause_a_clock_write_asked_blames_no_order_and_is_never_undone() {
    let t0 = Instant::now();
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, Some(45), None, t0, &mut r, &mut fl);
    w.asked(Some("bat-e-1".into()));
    for k in 1..6u64 {
        let at = t0 + std::time::Duration::from_secs(60 * k);
        assert_eq!(
            w.look(
                k as i64,
                true,
                &[],
                None,
                Some(45),
                None,
                at,
                &mut r,
                &mut fl
            ),
            PauseAct::Nothing
        );
    }
    assert_eq!(
        r.iter()
            .filter(|x| x["kind"] == "paused_on_request")
            .count(),
        1,
        "{r:?}"
    );
    assert_eq!(r[0]["request_id"], json!("bat-e-1"));
    assert!(
        !r.iter()
            .any(|x| x["kind"] == "pause_ours" || x["kind"] == "pause_unexplained_undone"),
        "{r:?}"
    );
    assert!(fl.is_empty(), "{fl:?}");
    // a pause of ours standing (being undone) is given up when a clock write asks the pause
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, None, t0, &mut r, &mut fl);
    assert_eq!(
        w.look(
            1,
            true,
            &["hoi4_save".into()],
            None,
            None,
            None,
            t0,
            &mut r,
            &mut fl
        ),
        PauseAct::Unpause(1)
    );
    w.asked(Some("player-1".into()));
    assert_eq!(
        w.look(2, true, &[], None, None, None, t0, &mut r, &mut fl),
        PauseAct::Nothing
    );
    // running again: the asked pause is over; a later pause around an order of ours is ours again
    w.look(3, false, &[], None, None, None, t0, &mut r, &mut fl);
    assert_eq!(
        w.look(
            4,
            true,
            &["hoi4_air_mission".into()],
            None,
            None,
            None,
            t0,
            &mut r,
            &mut fl
        ),
        PauseAct::Unpause(1)
    );
    // the tool layer's note: a pause target is noted with its id, a speed-only write leaves it, an unpause clears it
    crate::pause_guard::note_clock_write("a", Some(true));
    crate::pause_guard::note_clock_write("b", None);
    assert_eq!(crate::pause_guard::take_pause_asked().as_deref(), Some("a"));
    assert_eq!(crate::pause_guard::take_pause_asked(), None);
    crate::pause_guard::note_clock_write("c", Some(true));
    crate::pause_guard::note_clock_write("d", Some(false));
    assert_eq!(crate::pause_guard::take_pause_asked(), None);
}

/// THE SHARED INPUT TAKES UNIT ORDERS AND EVENT ANSWERS FIRST within an hour, the rest in the order
/// queued; and a refusal that never reached the game is never held for its cause by the core's
/// same-cause rule (the live bed's chain: an officer-corps order held the controller, both group
/// fronts were refused input_busy, then held "for the same cause" four months).
#[test]
fn the_input_takes_unit_orders_first_and_a_busy_route_is_never_held_for_its_cause() {
    let econ = Order::new("tick", "a", "hoi4_officer_corps_set", json!({}));
    let front = Order::new(
        "units",
        "b",
        "hoi4_army_front",
        json!({"army": "Army Group 1"}),
    );
    let event = Order::new("events", "c", "hoi4_event_choose", json!({}));
    let mut q = [econ.clone(), front.clone(), event.clone()];
    q.sort_by_key(input_rank);
    assert_eq!(
        q.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["b", "c", "a"]
    );
    let mut ledger = crate::exec_rules::Ledger::default();
    let mut f = front.clone();
    f.cause = "op:group_front".into();
    let pic = Picture {
        hour: 10,
        ..Default::default()
    };
    let rules: Vec<Box<dyn Rule>> = vec![Box::new(crate::exec_rules::UnchangedCause)];
    ledger.record(
        &f,
        &Outcome {
            id: "b".into(),
            lane: "units",
            tool: f.tool.clone(),
            hour: 10,
            result: Result_::Pending,
        },
    );
    ledger.record(
        &f,
        &Outcome {
            id: "b".into(),
            lane: "units",
            tool: f.tool.clone(),
            hour: 10,
            result: Result_::Refused("input_busy".into()),
        },
    );
    let (ok, no) = check_all(vec![f.clone()], &pic, &ledger, &rules);
    assert!(no.is_empty() && ok.len() == 1, "{no:?}");
    // the game's own refusal still holds the cause
    ledger.record(
        &f,
        &Outcome {
            id: "b".into(),
            lane: "units",
            tool: f.tool.clone(),
            hour: 11,
            result: Result_::Refused("action_not_applied".into()),
        },
    );
    let (_, no) = check_all(vec![f], &pic, &ledger, &rules);
    assert!(no[0].1.starts_with("unchanged_cause"));
}

/// A BUSY CONTROLLER COSTS THE CORE'S HOUR NOTHING BEYOND THE QUEUE'S DEADLINE, AND NO RETRY: an
/// order's call and the clock write go through the controller's queue once (live, the old eight
/// 250 ms retries on input_busy served 3 orders and failed 4,197 times). With the controller held
/// by another call for a moment, the order waits in the queue on this thread and is served when
/// the holder lets go, in one call, by its priority (unit orders and event answers before the
/// economy) and well inside its deadline.
#[test]
fn an_order_waits_at_the_controller_queue_once_and_is_served() {
    use crate::controller_queue::{hold_current, Gate, Priority};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    static GATE: Gate = Gate::new();
    static STATE: Mutex<()> = Mutex::new(());
    struct Queued {
        calls: AtomicUsize,
    }
    impl Tools for Queued {
        fn call(&self, name: &str, _: &Value) -> Result<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let _calling = crate::controller_queue::calling(name);
            let _held = hold_current(&GATE, &STATE)?;
            Ok(json!({"ok": true}))
        }
    }
    let hold = std::time::Duration::from_millis(300);
    for (tool, rank) in [
        ("hoi4_army_front", 0u8),
        ("hoi4_production_add", 1),
        ("hoi4_time", 1),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _t = GATE
                .turn(
                    "hoi4_officer_corps_set",
                    Priority::Economy,
                    Instant::now() + std::time::Duration::from_secs(1),
                )
                .unwrap();
            tx.send(()).unwrap();
            std::thread::sleep(hold);
        });
        rx.recv().unwrap();
        let tools = Queued {
            calls: AtomicUsize::new(0),
        };
        let t = Instant::now();
        let out = if tool == "hoi4_time" {
            write_clock(&tools, &json!({"speed": 3}))
        } else {
            call_waiting_route(&tools, tool, &json!({}), rank)
        };
        let took = t.elapsed();
        holder.join().unwrap();
        assert!(out.is_ok(), "{tool}: {out:?}");
        assert_eq!(
            tools.calls.load(Ordering::SeqCst),
            1,
            "{tool}: one call, no retry"
        );
        let p = if rank == 0 {
            Priority::Urgent
        } else {
            Priority::Economy
        };
        assert!(
            took + std::time::Duration::from_millis(50) >= hold && took < p.default_wait(),
            "{tool}: served after the holder, inside the deadline: {took:?}"
        );
    }
}

/// An hour sequence like a war bed's where the clock is held from outside like a human host:
/// pictures one to three game hours apart, the game at speeds the holder chose (the top mostly,
/// dips to the slowest), one paused stretch, unit orders in flight across missed hours. Returns
/// the speeds the core wrote (each `hoi4_time` call with a speed) and its rows.
fn clock_writes(plan: &Value, session: &str) -> (Vec<u64>, Vec<HourReport>) {
    struct Clock {
        s: Server,
        session: String,
    }
    impl Tools for Clock {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_time" && args.get("speed").is_some() {
                self.s.calls.borrow_mut().push((name.into(), args.clone()));
                return Ok(
                    json!({"receipt": {"status": "Verified", "detail": {"speed": args["speed"]}}}),
                );
            }
            let mut a = self.s.call(name, args)?;
            if name == "hoi4_snapshot" {
                a["session"] = json!(self.session);
            }
            Ok(a)
        }
    }
    let c = Clock {
        s: server(vec![]),
        session: session.into(),
    };
    let mut core = Core::new("seq", None);
    let mut h = 1_000;
    let mut reps = Vec::new();
    for (i, speed) in [4u8, 4, 4, 0, 0, 1, 4, 4, 2, 4, 4, 4, 0, 4, 4, 4, 3, 4, 4, 4]
        .iter()
        .enumerate()
    {
        h += 1 + (i as i64 % 3);
        c.s.at(h, *speed, json!({"wars": {"enemies": ["X"]}}));
        reps.push(core.hour(&c, plan, "L").unwrap().expect("an hour"));
    }
    let writes =
        c.s.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_time" && a.get("speed").is_some())
            .filter_map(|(_, a)| a["speed"].as_u64())
            .collect();
    (writes, reps)
}

/// THE CLOCK IS THE CORE'S ONLY WHEN IT OWNS IT, AND THEN IT IS THE TOP. With the plan's
/// speed.owner none, or a session that is not single player (a host's, a client's, one not yet
/// known), the core writes no speed at all over the whole sequence: each intent is a row. With
/// the clock ours, every write is the plan's top speed: never a step down for work that waits.
#[test]
fn the_clock_is_written_only_when_ours_and_only_at_the_top_over_an_hour_sequence() {
    for (plan, session) in [
        (json!({"speed": {"owner": "none"}}), "single_player"),
        (json!({}), "host"),
        (json!({}), "client"),
        (json!({}), ""),
    ] {
        let (writes, reps) = clock_writes(&plan, session);
        assert!(writes.is_empty(), "{plan} {session}: {writes:?}");
        assert!(reps
            .iter()
            .all(|r| r.speed_order.is_none() && r.speed_term.as_deref() == Some("clock_not_ours")));
    }
    let (writes, reps) = clock_writes(&json!({}), "single_player");
    assert!(!writes.is_empty());
    assert!(writes.iter().all(|w| *w == 4), "only the top: {writes:?}");
    assert!(reps.iter().all(|r| r.speed_order.is_none_or(|v| v == 4)));
    let (writes, _) = clock_writes(&json!({"speed": {"max": 3}}), "single_player");
    assert!(
        !writes.is_empty() && writes.iter().all(|w| *w == 2),
        "the plan's top (game speed 3): {writes:?}"
    );
    // the not-ours intent rows: one per intent and reason, not one per hour
    assert_eq!(
        clock_ours(&json!({"speed": {"owner": "agent"}}), "single_player"),
        Ok(())
    );
    assert!(clock_ours(&json!({}), "unknown")
        .unwrap_err()
        .contains("unknown"));
    let mut core = Core::new("rows", None);
    let w = json!({"speed": 4});
    assert!(core
        .clock_intent_row(10, &w, "the session is host")
        .is_some());
    assert!(core
        .clock_intent_row(16, &w, "the session is host")
        .is_none());
    assert!(core
        .clock_intent_row(16, &w, "the plan's speed.owner is none")
        .is_some());
    assert!(
        core.clock_intent_row(16 + DAY, &w, "the plan's speed.owner is none")
            .is_some(),
        "again a game day later"
    );
}

/// The writer's intent is the top whatever waits; a paused game gets none; the same ask waits
/// its hours.
#[test]
fn the_writer_asks_the_top_and_keeps_it() {
    let mut p = SpeedPolicy::default();
    assert_eq!(
        p.want(0, Some(1), false),
        Some(json!({"speed": 4})),
        "{}",
        p.last_reason
    );
    assert_eq!(p.want(1, Some(1), false), None, "asked: waits its hours");
    assert_eq!(
        p.want(SpeedPolicy::ASK_AGAIN_HOURS, Some(1), false),
        Some(json!({"speed": 4}))
    );
    assert_eq!(p.want(100, Some(4), false), None, "at the top");
    assert_eq!(
        p.want(200, Some(0), true),
        None,
        "paused: the pause is not the writer's"
    );
    assert_eq!(p.want(300, None, false), None, "unread");
}

/// A tick run in progress is work going on, never starvation; the fact sets no speed.
#[test]
fn a_tick_run_in_progress_is_not_starvation() {
    assert!(
        tick_wait(None, 10, false).is_none(),
        "no fact: the tick is not hosted"
    );
    let f = json!({"hour": 0, "waiting": false});
    assert!(tick_wait(Some(&f), 10, false).is_none());
    assert!(
        tick_wait(Some(&f), DAY + 32, false).is_some(),
        "a game day old, none running: no lane had a turn"
    );
    assert!(
        tick_wait(Some(&f), DAY + 32, true).is_none(),
        "a run in progress: work going on"
    );
    assert!(tick_wait(
        Some(&json!({"hour": 0, "waiting": true, "order_due": true, "steps": ["research"]})),
        1,
        true
    )
    .unwrap()
    .contains("research"));
}

fn load(
    name: &'static str,
    index: usize,
    cost_ms: f64,
    skipped: GameHour,
    daily: bool,
) -> LaneLoad {
    LaneLoad {
        name,
        index,
        cost_ms,
        skipped,
        daily,
    }
}

/// THE HOUR'S LOAD SHEDDING: units and events always run; from the first lane that does not
/// fit, every lane of lower urgency waits; a daily lane is shed last; a lane skipped rises a
/// place a game hour until it runs.
#[test]
fn shedding_skips_the_lowest_urgency_first_and_starves_nothing() {
    let loads = vec![
        load("units", 0, 400.0, 0, false),
        load("research", 1, 50.0, 0, false),
        load("construction", 2, 50.0, 0, false),
        load("factories", 3, 50.0, 0, false),
        load("decisions", 4, 50.0, 0, true),
    ];
    let names = |v: &[usize]| v.iter().map(|k| loads[*k].name).collect::<Vec<_>>();
    // fits: every lane runs, units first, the daily lane before the hourly owners
    let (run, shed) = shed_plan(&loads, 100.0, Some(1_000.0));
    assert_eq!(
        names(&run),
        [
            "units",
            "decisions",
            "research",
            "construction",
            "factories"
        ]
    );
    assert!(shed.is_empty());
    // 100 ms left after units: the daily lane and research fit, the rest wait, lowest first
    let (run, shed) = shed_plan(&loads, 100.0, Some(600.0));
    assert_eq!(names(&run), ["units", "decisions", "research"]);
    assert_eq!(names(&shed), ["construction", "factories"]);
    // the most urgent sheddable lane always runs: here the daily one, the rest wait
    let (run, shed) = shed_plan(&loads, 100.0, Some(520.0));
    assert_eq!(names(&run), ["units", "decisions"]);
    assert_eq!(shed.len(), 3);
    // the picture and units alone overrun the hour: skipping lanes would not fit it, all run
    let (run, shed) = shed_plan(&loads, 300.0, Some(600.0));
    assert_eq!(run.len(), 5);
    assert!(shed.is_empty());
    // paused or unmeasured: no budget, all run
    assert_eq!(shed_plan(&loads, 9_000.0, None).1.len(), 0);
    // a lane skipped rises one place a game hour: factories after two hours skipped goes before
    // construction, after three before research
    let mut l2 = loads.clone();
    l2[3].skipped = 2;
    let (run, _) = shed_plan(&l2, 100.0, Some(600.0));
    assert_eq!(
        run.iter().map(|k| l2[*k].name).collect::<Vec<_>>(),
        ["units", "decisions", "research"]
    );
    l2[3].skipped = 3;
    let (run, shed) = shed_plan(&l2, 100.0, Some(600.0));
    assert_eq!(
        run.iter().map(|k| l2[*k].name).collect::<Vec<_>>(),
        ["units", "decisions", "factories"]
    );
    assert_eq!(
        shed.iter().map(|k| l2[*k].name).collect::<Vec<_>>(),
        ["research", "construction"]
    );
}

fn batch(hour: GameHour, orders: &[(&str, &str)]) -> PostBatch {
    let list: Vec<Value> = orders
        .iter()
        .map(|(id, tool)| json!({"id": id, "tool": tool, "args": {}}))
        .collect();
    PostBatch {
        args: json!({"orders": list}),
        ids: orders.iter().map(|(id, _)| id.to_string()).collect(),
        hour,
    }
}

/// THE POST CUTS NOTHING BY AGE: a batch the poster takes late goes out whole, each order with its
/// lag (the hour's picture judged it when the core handed it over; the poster's load is not a fact
/// of the game); an unknown hour is lag 0.
#[test]
fn a_batch_the_poster_takes_late_goes_out_whole_with_its_lag() {
    let unit = crate::plan_run::UNITS_LANE_ORDERS[0];
    let (_, ut, _) = post_tolerance(unit);
    assert_eq!(post_tolerance(unit).0, "army");
    assert_eq!(
        post_tolerance("hoi4_research_start").1,
        POST_TOLERANCE_OTHER.0
    );
    let orders = [("u1", unit), ("r1", "hoi4_research_start")];
    let b = batch(100, &orders);
    assert_eq!(
        batch_lags(&b, 100 + ut),
        vec![("army", ut), ("research", ut)]
    );
    assert_eq!(
        batch_lags(&b, 101 + POST_TOLERANCE_OTHER.0),
        vec![
            ("army", 1 + POST_TOLERANCE_OTHER.0),
            ("research", 1 + POST_TOLERANCE_OTHER.0)
        ]
    );
    assert_eq!(
        batch_lags(&b, 0),
        vec![("army", 0), ("research", 0)],
        "the hour unknown: lag 0"
    );
}

/// A GROUP'S OWN PLAN ORDER IS NOT DROPPED FOR AN HOUR-SCALE LAG (campaign game 4 on head f15fbe2c:
/// the removal of an empty successor arrow and the group's redraw were dropped stale_at_post six
/// times each, 7-8 game hours old against the army kind's 6, and the group stood three days with
/// no manned offensive): its tolerance is the group plan's, and it goes first in the input queue.
#[test]
fn a_group_plan_order_runs_after_an_hour_scale_lag_and_goes_first() {
    let mut c = Core::new("t", None);
    let mut del = Order::new(
        "units",
        "g1",
        "hoi4_army_plan",
        json!({"army": "Army Group 1", "delete_order": 48}),
    );
    del.objects = vec!["army_group:Army Group 1".into()];
    let mv = Order::new("units", "m1", "hoi4_army_move", json!({"army": "Army 6"}));
    assert!(is_group_plan(&del) && !is_group_plan(&mv));
    assert_eq!(order_tolerance(&del).1, POST_TOLERANCE_GROUP_PLAN.0);
    assert!(POST_TOLERANCE_GROUP_PLAN.0 > post_tolerance("hoi4_army_plan").1);
    let lag = post_tolerance("hoi4_army_plan").1 + 2;
    c.decided.insert("g1".into(), 100);
    assert!(
        c.post_check(&del, 100 + lag),
        "the group's removal decided {lag} hours ago runs"
    );
    c.decided.insert("m1".into(), 100);
    assert!(
        !c.post_check(&mv, 100 + lag),
        "a division's move that old is decided again"
    );
    c.ui_queue = vec![(mv.clone(), 100), (del.clone(), 100)];
    assert_eq!(
        c.take_ui_first().map(|(o, _)| o.id),
        Some("g1".into()),
        "the group's own order first"
    );
}

/// AN ARMY'S OWN PLAN ORDER TAKES THE PLAN'S TOLERANCE TOO (campaign game 5 on head 34585681: 110
/// army-level front, offensive and plan orders dropped stale_at_post at the army kind's 6 hours,
/// 82% of the stale drops of the war's last 40 days): a front, offensive or execute naming an army
/// runs after the same hour-scale lag; a move keeps the army kind's tolerance.
#[test]
fn an_army_plan_order_runs_after_an_hour_scale_lag_and_a_move_does_not() {
    let mut c = Core::new("t", None);
    let lag = post_tolerance("hoi4_army_move").1 + 2;
    for (i, tool) in ["hoi4_army_front", "hoi4_army_offensive", "hoi4_army_plan"]
        .iter()
        .enumerate()
    {
        let mut o = Order::new("units", format!("a{i}"), tool, json!({"army": "Army 2"}));
        o.objects = vec!["army:Army 2".into()];
        assert!(!is_group_plan(&o) && is_plan_order(&o));
        assert_eq!(
            order_tolerance(&o),
            (
                "army_plan",
                POST_TOLERANCE_GROUP_PLAN.0,
                POST_TOLERANCE_GROUP_PLAN.1
            )
        );
        c.decided.insert(o.id.clone(), 100);
        assert!(
            c.post_check(&o, 100 + lag),
            "{tool} decided {lag} hours ago runs"
        );
    }
    let mv = Order::new("units", "m1", "hoi4_army_move", json!({"army": "Army 2"}));
    assert!(!is_plan_order(&mv));
    c.decided.insert("m1".into(), 100);
    assert!(
        !c.post_check(&mv, 100 + lag),
        "a move that old is decided again"
    );
}

/// The input queue's order decided too long ago is not run: it is taken aside and its lane asked
/// again (Deferred `stale_at_post:<d>:<n>:asked`, an asked_at_post row names both hours), never
/// dropped unasked: a lane that does not run (none here) keeps it asked; a fresh one runs with its
/// lag counted; the lag by kind is one row a game day.
#[test]
fn a_stale_input_order_is_asked_again_and_its_lane_decides_again() {
    let path = std::env::temp_dir().join(format!("stale_at_post_{}.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut c = Core::new("t", Some(path.clone()));
    // (a move: a battle-plan order takes the plan's tolerance, a game day)
    let unit = "hoi4_army_move";
    assert!(crate::plan_run::UNITS_LANE_ORDERS.contains(&unit));
    let o = Order::new("units", "u1", unit, json!({}));
    c.decided.insert("u1".into(), 100);
    assert!(!c.post_check(&o, 120), "20 game hours old: stale");
    let row = c
        .judge_records
        .iter()
        .find(|r| r["kind"] == "asked_at_post")
        .expect("the row")
        .clone();
    assert_eq!(
        (
            row["decided_hour"].clone(),
            row["post_hour"].clone(),
            row["input_route"].clone()
        ),
        (json!(100), json!(120), json!(true))
    );
    assert!(c.outcomes.get("units").is_some_and(|v| v
        .iter()
        .any(|x| matches!(&x.result, Result_::Deferred(w) if w == "stale_at_post:100:120:asked"))));
    assert_eq!(c.asking.len(), 1);
    let r = Order::new("research", "r1", "hoi4_research_start", json!({}));
    c.decided.insert("r1".into(), 100);
    assert!(c.post_check(&r, 120), "an economy order 20 hours old runs");
    assert_eq!(c.post_lag["research"][&20], 1);
    assert!(c.post_check(&r, 500), "no decision hour known: it runs");
    // the lag row once a game day, at the first picture of a new day
    let s = server(vec![]);
    s.at(DAY * 10 + 22, 4, json!({}));
    c.hour(&s, &json!({}), "L").unwrap();
    s.at(DAY * 11 + 1, 4, json!({}));
    c.hour(&s, &json!({}), "L").unwrap();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let rows: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|r: &Value| r["kind"] == "post_lag")
        .collect();
    assert_eq!(rows.len(), 1, "{text}");
    assert_eq!(rows[0]["lag_hours_by_kind"]["research"]["20"], 1);
    assert!(text.contains("asked_at_post"));
    assert_eq!(
        c.asking.len(),
        1,
        "no units lane ran: the order stays asked, not dropped"
    );
}

/// The convoy line the dockyards lane adds passes the gate (violations 0); the factories lane's
/// military line passes; a naval line from a lane with no line kind is still refused.
#[test]
fn the_dockyards_convoy_line_passes_the_ownership_gate() {
    let facts = crate::ownership::Facts {
        core: true,
        units_hosted: true,
        production_rows: false,
    };
    let orders = vec![
        Order::new(
            "dockyards",
            "c",
            "hoi4_production_add",
            json!({"equipment": "convoy_1", "factories": 2}),
        ),
        Order::new(
            "factories",
            "m",
            "hoi4_production_add",
            json!({"equipment": "infantry_equipment_1", "factories": 2}),
        ),
        Order::new("construction", "x", "hoi4_production_add", json!({})),
    ];
    let (pass, refused) = ownership_gate(orders, facts);
    assert_eq!(
        pass.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["c", "m"]
    );
    assert_eq!(refused.len(), 1);
}

/// THE OWNERSHIP GATE: an order of a family another lane owns is refused with its row (tool,
/// owner, producer); the owner's own order passes; a delegate's order of its owner's family passes;
/// a tool of no family passes. In the hour the refusal reaches the lane as Refused.
#[test]
fn an_order_of_a_family_another_owns_is_refused_and_a_delegates_passes() {
    use crate::ownership::{delegate_of, owner_of, Facts, DOMAINS};
    let facts = Facts {
        core: true,
        units_hosted: true,
        production_rows: false,
    };
    let orders = vec![
        Order::new("research", "a", "hoi4_research_start", json!({})),
        Order::new("construction", "b", "hoi4_research_start", json!({})),
        Order::new("research", "c", "hoi4_army_front", json!({})),
        Order::new("research", "d", "hoi4_snapshot", json!({})),
    ];
    let (pass, refused) = ownership_gate(orders, facts);
    assert_eq!(
        pass.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["a", "d"]
    );
    assert_eq!(refused.len(), 2);
    assert_eq!(refused[0].1["owner"], "core:research");
    assert_eq!(refused[0].1["producer"], "core:construction");
    assert_eq!(refused[0].1["tool"], "hoi4_research_start");
    assert_eq!(refused[1].1["owner"], "core:units");
    // every delegate lane's own tools of its owner's family pass under any lane name it has
    let mut checked = 0;
    for d in DOMAINS
        .iter()
        .filter(|d| delegate_of(d.lane, facts).is_some())
    {
        for tool in d
            .sends
            .iter()
            .filter(|t| owner_of(t, facts).as_deref() == Some(d.owner))
        {
            let (pass, refused) =
                ownership_gate(vec![Order::new(d.lane, "x", tool, json!({}))], facts);
            assert_eq!((pass.len(), refused.len()), (1, 0), "{} {tool}", d.lane);
            checked += 1;
        }
    }
    assert!(checked > 0, "a delegate was checked");
    // in the hour: the lane is told Refused(ownership_violation)
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    core.units_hosted = Some(true);
    let mut p = Probe {
        order: Some(Order::new("probe", "x1", "hoi4_research_start", json!({}))),
        seen: Vec::new(),
        request: None,
    };
    p.order.as_mut().unwrap().objects = vec!["slot:research:9".into()];
    core.add_lane(Box::new(p));
    s.at(500, 4, json!({"research": {}}));
    let rep = core
        .hour(&s, &json!({"executor": {"core": true}}), "L")
        .unwrap()
        .expect("an hour");
    assert_eq!(rep.refused, 1);
    assert!(s.sent("hoi4_research_start").is_empty(), "never sent");
    assert!(core.outcomes.get("probe").is_some_and(|v| v
        .iter()
        .any(|o| matches!(&o.result, Result_::Refused(n) if n == "ownership_violation"))));
}

/// A lane that sends what the test scripted for each hour and keeps what came back.
struct Script {
    name: &'static str,
    at: BTreeMap<GameHour, Vec<Order>>,
    every: Option<fn(GameHour) -> Order>,
    seen: std::sync::Arc<std::sync::Mutex<Vec<Outcome>>>,
}

impl Lane for Script {
    fn name(&self) -> &'static str {
        self.name
    }
    fn sections(&self) -> &[&'static str] {
        &["research"]
    }
    fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
        true
    }
    fn decide(
        &mut self,
        p: &Picture,
        _: &dyn Memory,
        _: &Value,
        out: &[Outcome],
        _: &[Assumption],
    ) -> Decision {
        self.seen.lock().unwrap().extend(out.iter().cloned());
        let mut orders = self.at.remove(&p.hour).unwrap_or_default();
        if let Some(f) = self.every {
            orders.push(f(p.hour));
        }
        Decision {
            orders,
            ..Default::default()
        }
    }
}

/// The war bed's group order: Army 20 and Army 14 join Army Group 1, decided again every hour by
/// the units lane under a new id and the same cause.
fn bed_group(hour: GameHour) -> Order {
    let mut o = Order::new(
        "units",
        format!("u:{hour}:1cdffe32a45d0f53"),
        "hoi4_army_group_create",
        json!({"armies": ["Army 20", "Army 14"], "group": "Army Group 1"}),
    );
    o.objects = vec!["army:Army 20".into(), "army:Army 14".into()];
    o.cause =
        "Army 20, Army 14 without a field marshal joins Army Group 1 (room under its limit)".into();
    o
}

/// A core with a poster the test answers by hand: (core, batches posted, the answer sender).
fn posted_core(
    lane: Script,
) -> (
    Core,
    std::sync::mpsc::Receiver<PostBatch>,
    std::sync::mpsc::Sender<PostAnswer>,
) {
    let (tx, batches) = std::sync::mpsc::channel::<PostBatch>();
    let (answer, rx) = std::sync::mpsc::channel::<PostAnswer>();
    let mut core = Core::new("run-1828p99406-1", None);
    core.beside = true;
    core.post = Some(tx);
    core.answers = Some(rx);
    core.add_lane(Box::new(lane));
    (core, batches, answer)
}

fn batch_ids(b: &PostBatch) -> Vec<String> {
    b.args["orders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap().to_string())
        .collect()
}

/// THE SEND PATH OF A LIVE 1939 WAR BED: one post of 14.8 s held the poster from 60791052 to
/// 60791212; the units lane's group order decided at 60791113 sat behind it, its copies of every
/// later hour were refused unchanged_cause "pending since 60791113", it was cut stale at the post
/// and its lane never decided it again. Now: while the poster holds a batch the decision waits in
/// the outbox, not pending (no rule refuses the next hour's copy, which replaces it), and goes in
/// the batch of the hour the poster is free.
#[test]
fn war_bed_a_unit_order_decided_behind_a_slow_post_waits_in_the_outbox_and_goes_when_the_poster_is_free(
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut first = bed_group(60791052);
    first.id = "u:60791052:7551fb1cb7755f7b".into();
    first.objects = vec!["army:Army 1".into()];
    first.cause = "3 armies without a field marshal".into();
    let lane = Script {
        name: "units",
        at: BTreeMap::from([(60791052, vec![first])]),
        every: None,
        seen: seen.clone(),
    };
    let (mut core, batches, answer) = posted_core(lane);
    let plan = json!({"speed": {"max": 5}, "executor": {"core": true}});
    let s = server(vec![]);
    s.at(60791052, 4, json!({"research": {}}));
    let rep = core.hour(&s, &plan, "L").unwrap().unwrap();
    assert_eq!((rep.posted, rep.in_flight), (1, 1));
    assert_eq!(
        batch_ids(&batches.try_recv().unwrap()),
        ["u:60791052:7551fb1cb7755f7b"]
    );
    // from 60791113 the lane decides the group order every hour; the poster still holds the post
    let core_lane = |core: &mut Core| {
        let i = core.lanes.iter().position(|l| l.name() == "units").unwrap();
        core.lanes.remove(i);
        core.add_lane(Box::new(Script {
            name: "units",
            at: BTreeMap::new(),
            every: Some(bed_group),
            seen: seen.clone(),
        }));
    };
    core_lane(&mut core);
    for (n, h) in [60791113, 60791114, 60791116].into_iter().enumerate() {
        s.at(h, 4, json!({"research": {}}));
        let rep = core.hour(&s, &plan, "L").unwrap().unwrap();
        assert_eq!(
            rep.refused, 0,
            "no rule holds a decision that never left the core"
        );
        assert_eq!(
            (rep.posted, rep.outbox, rep.superseded),
            (0, 1, usize::from(n > 0))
        );
        assert!(
            batches.try_recv().is_err(),
            "nothing posted while the poster holds a batch"
        );
    }
    assert!(seen.lock().unwrap().iter().any(|o| o.id == "u:60791113:1cdffe32a45d0f53"
        && matches!(&o.result, Result_::Deferred(w) if w.starts_with("superseded by u:60791114"))));
    // the post of 14.8 s ends: the next hour's decision goes at once
    answer
        .send(PostAnswer {
            ids: vec!["u:60791052:7551fb1cb7755f7b".into()],
            hour: 60791052,
            answer: Ok(
                json!({"results": [{"id": "u:60791052:7551fb1cb7755f7b", "result": "pending"}]}),
            ),
            ms: 14_810.0,
            lags: vec![],
        })
        .unwrap();
    s.at(60791117, 4, json!({"research": {}}));
    let rep = core.hour(&s, &plan, "L").unwrap().unwrap();
    assert_eq!((rep.posted, rep.outbox, rep.refused), (1, 0, 0));
    assert_eq!(
        batch_ids(&batches.try_recv().unwrap()),
        ["u:60791117:1cdffe32a45d0f53"]
    );
}

/// An order waiting in the outbox longer than its kind's tolerance (a unit order: 6 game hours)
/// is cut there, every hour, the poster busy or not: its lane is asked again (Deferred
/// `...:asked`, an asked_at_post row) and no pending mark is left, so the lane's next decision of
/// the same cause is not refused. This scripted lane does not decide it again: it ends withdrawn.
#[test]
fn an_outbox_order_older_than_its_tolerance_is_cut_and_its_cause_is_free() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let busy = Order::new("units", "x", "hoi4_army_group_create", json!({}));
    let lane = Script {
        name: "units",
        at: BTreeMap::from([
            (100, vec![busy]),
            (101, vec![bed_group(101)]),
            (109, vec![bed_group(109)]),
        ]),
        every: None,
        seen: seen.clone(),
    };
    let (mut core, batches, _answer) = posted_core(lane);
    let plan = json!({"speed": {"max": 5}, "executor": {"core": true}});
    let s = server(vec![]);
    let mut cut = 0;
    for h in 100..=109 {
        s.at(h, 4, json!({"research": {}}));
        let rep = core.hour(&s, &plan, "L").unwrap().unwrap();
        cut += rep.stale_cut;
        assert_eq!(rep.refused, 0, "hour {h}");
        if h == 108 {
            assert_eq!(
                (rep.stale_cut, rep.outbox),
                (1, 0),
                "7 game hours old at 108: cut"
            );
        }
    }
    assert_eq!(cut, 1);
    assert_eq!(batch_ids(&batches.try_recv().unwrap()), ["x"]);
    for end in [
        "stale_at_post:101:108:asked",
        "stale_at_post:101:108:withdrawn",
    ] {
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|o| o.id == "u:101:1cdffe32a45d0f53"
                    && matches!(&o.result, Result_::Deferred(w) if w == end)),
            "{end}"
        );
    }
    assert_eq!(core.outbox.len(), 1, "the new decision waits");
}

/// THE BATCH'S ORDER: value first, but a lane that has waited STARVE_HOURS goes before any value
/// (a live 1939 war bed: 4 air orders a row went out while the units lane's waited); the cap holds the rest.
#[test]
fn a_starved_lane_goes_before_a_flooding_lane_of_higher_value() {
    let mk = |lane: &'static str, id: &str, value: f64| {
        let mut o = Order::new(lane, id, "hoi4_probe_order", json!({}));
        o.value = value;
        o
    };
    let mut q: Vec<(Order, GameHour)> = (0..8)
        .map(|i| (mk("air", &format!("a{i}"), 5.0), 100))
        .collect();
    q.push((mk("units", "u1", 1.0), 99));
    q.push((mk("research", "r1", 9.0), 100));
    let sh = |lane: &'static str| share_of(&mk(lane, "x", 0.0));
    let fresh = BTreeMap::from([(sh("air"), 100), (sh("units"), 99)]);
    let (b, rest) = pick_batch(q.clone(), 100, &fresh, Some(4));
    assert_eq!(
        b.iter().map(|(o, _)| o.id.as_str()).collect::<Vec<_>>(),
        ["r1", "a0", "a1", "a2"]
    );
    assert_eq!(rest.len(), 6);
    let starved = BTreeMap::from([(sh("air"), 100), (sh("units"), 100 - STARVE_HOURS)]);
    let (b, _) = pick_batch(q, 100, &starved, Some(4));
    assert_eq!(
        b.iter().map(|(o, _)| o.id.as_str()).collect::<Vec<_>>(),
        ["u1", "r1", "a0", "a1"]
    );
    // the cap: what the poster runs in POST_SPAN_HOURS of wall, never under POST_CAP_MIN
    assert_eq!(post_cap(Some(83.0), 60.0), Some(8));
    assert_eq!(post_cap(Some(10.0), 60.0), Some(POST_CAP_MIN));
    assert_eq!(post_cap(None, 60.0), None);
    assert_eq!(post_cap(Some(83.0), 0.0), None);
}

/// ORDER WITHIN ONE ARMY (the schedule property on both Polish wars: Army 2's front posted before
/// an older move of its divisions, Army 8's execute before a move, as the batch picker ranked by
/// value and share): an order is taken only after every older waiting order of its army or its
/// objects, whatever its value or its share's starvation; other armies are not held.
#[test]
fn a_batch_never_takes_an_armys_order_before_an_older_order_of_that_army() {
    let mk = |id: &str, tool: &str, args: Value, objects: &[&str], value: f64| {
        let mut o = Order::new("units", id, tool, args);
        o.objects = objects.iter().map(|s| s.to_string()).collect();
        o.value = value;
        o
    };
    let mv = mk(
        "u:100:move",
        "hoi4_army_move",
        json!({"army": "Army 2", "divisions": ["d1"]}),
        &["division:d1"],
        2.0,
    );
    let front = mk(
        "u:101:front",
        "hoi4_army_front",
        json!({"army": "Army 2"}),
        &["army:Army 2"],
        3.0,
    );
    let other = mk(
        "u:101:other",
        "hoi4_army_move",
        json!({"army": "Army 5", "divisions": ["d9"]}),
        &["division:d9"],
        1.0,
    );
    let q = vec![(mv.clone(), 100), (front.clone(), 101), (other, 101)];
    let ids = |b: &[(Order, GameHour)]| b.iter().map(|(o, _)| o.id.clone()).collect::<Vec<_>>();
    let (b, _) = pick_batch(q.clone(), 101, &BTreeMap::new(), None);
    assert_eq!(ids(&b), ["u:100:move", "u:101:other", "u:101:front"], "value alone would post the front first; the urgent move of Army 5 goes before the necessary front, the front after its army's older move");
    let (b, rest) = pick_batch(q.clone(), 101, &BTreeMap::new(), Some(1));
    assert_eq!(ids(&b), ["u:100:move"]);
    assert_eq!(
        ids(&rest),
        ["u:101:front", "u:101:other"],
        "the rest keeps the decision order"
    );
    // a starved share of the same tier and higher value does not pass its army's older move
    let again = mk(
        "u:101:move2",
        "hoi4_army_move",
        json!({"army": "Army 2", "divisions": ["d1"]}),
        &["division:d1"],
        9.0,
    );
    let same = vec![(mv.clone(), 100), (again.clone(), 101)];
    assert_eq!(
        post_tier(&mv, 1),
        post_tier(&again, 0),
        "one tier: only value and the share's turn tell them apart"
    );
    let starved = BTreeMap::from([(share_of(&again), 101 - STARVE_HOURS)]);
    let (b, _) = pick_batch(same, 101, &starved, Some(1));
    assert_eq!(
        ids(&b),
        ["u:100:move"],
        "a starved, higher value order does not pass its army's older move"
    );
    let held = BTreeSet::from([mv.id.clone()]);
    let (b, rest) = pick_batch_holding(q, &held, 101, &BTreeMap::new(), None);
    assert_eq!(
        ids(&b),
        ["u:101:other"],
        "an order held this hour holds its army's younger orders"
    );
    assert_eq!(ids(&rest), ["u:100:move", "u:101:front"]);
}

/// FAIR SHARES WITHIN A LANE (a Polish war bed, hours 60791510-540: the poster was free about
/// one hour in six with a cap of 4; the units lane decided 2-4 pocket moves (value 4) every hour;
/// the group's daily distribute over its fronts (value 3, decided 60791516) waited behind them,
/// every posted move restarted the whole lane's wait, and after a day it was closed as never
/// ran: 12 times in 8 days). Now the share (lane, kind) keeps its own wait: a starved air share
/// the starved shares (air, moves,
/// distribute) take turns in the next free batch, so the distribute goes in it.
#[test]
fn war_bed_a_groups_distribute_is_not_starved_by_hourly_pocket_moves_of_its_own_lane() {
    let mv = |h: GameHour, i: usize| {
        let mut o = Order::new("units", format!("u:{h}:m{i}"), "hoi4_army_move", json!({}));
        o.objects = vec![format!("division:{h}{i}")];
        o.value = 4.0;
        o
    };
    let mut dist = Order::new(
        "units",
        "u:60791516:distribute",
        "hoi4_army_plan",
        json!({"army": "Army Group 1", "distribute": true}),
    );
    dist.objects = vec!["army_group:Army Group 1".into()];
    dist.value = 3.0;
    let air = |i: usize| {
        let mut o = Order::new(
            "air",
            format!("air:rebase:{i}"),
            "hoi4_air_rebase",
            json!({}),
        );
        o.value = 2.0;
        o
    };
    assert_ne!(
        share_of(&dist),
        share_of(&mv(0, 0)),
        "a group's plan order and a move are two shares of one lane"
    );
    let free = [60791513, 60791520, 60791522, 60791531, 60791536, 60791541];
    let (mut outbox, mut waits, mut posted_at) =
        (Vec::<(Order, GameHour)>::new(), BTreeMap::new(), None);
    for h in 60791510..=60791541 {
        // cut by tolerance, as the core does every hour: the lane is asked again ([`Core::ask_again`]);
        // the group's lane still wants its distribute, which keeps its place; the moves' lane decides new moves
        outbox
            .retain(|(o, d): &(Order, GameHour)| h - d <= order_tolerance(o).1 || o.id == dist.id);
        let mut new: Vec<Order> = (0..3).map(|i| mv(h, i)).collect();
        if h == 60791512 {
            new.extend((0..4).map(air));
        }
        if h == 60791516 {
            new.push(dist.clone());
        }
        for o in new {
            waits.entry(share_of(&o)).or_insert(h);
            outbox.push((o, h));
        }
        if free.contains(&h) {
            let (batch, rest) = take_share(
                std::mem::take(&mut outbox),
                h,
                &mut waits,
                Some(POST_CAP_MIN),
            );
            outbox = rest;
            if batch.iter().any(|(o, _)| o.id == dist.id) {
                posted_at.get_or_insert(h);
            }
        }
    }
    // the hourly moves are urgent and go first (the poster free one hour in six takes no more than the
    // moves that reach their tolerance and the air that reaches its own); the distribute, raised by its
    // wait, goes in the first free batch past its tolerance, before any fresher move: not never
    assert_eq!(
        posted_at,
        Some(60791541),
        "the distribute goes in the first free batch past its tolerance"
    );
    // a newer decision replacing a waiting one keeps its place (the outbox hour) and the share's start:
    // half a day after its first decision it shares the fresh moves' tier and its starved share goes first
    let half = 60791516 + order_tolerance(&dist).1 / 2;
    let mut waits = BTreeMap::from([(share_of(&dist), 60791516)]);
    let mut again = dist.clone();
    again.id = format!("u:{half}:distribute");
    let (b, _) = take_share(
        vec![(mv(half, 0), half), (again.clone(), 60791516)],
        half,
        &mut waits,
        Some(1),
    );
    assert_eq!(
        b[0].0.id, again.id,
        "starved since 60791516 and raised to the moves' tier, before the higher value move"
    );
    let (b, _) = take_share(
        vec![(mv(60791519, 0), 60791519), (again, 60791516)],
        60791519,
        &mut BTreeMap::from([(share_of(&dist), 60791516)]),
        Some(1),
    );
    assert_eq!(
        b[0].0.id, "u:60791519:m0",
        "three hours into a day's tolerance the urgent move still goes first"
    );
}

/// URGENCY UNDER LOAD (the owner's first priority: pending orders prioritised): with more waiting
/// than one batch lets through, every batch takes the lower post tier first (urgent moves before
/// air before the economy, whatever their value), each order is raised by its wait over its own
/// tolerance so every order goes within its tolerance (none is cut or asked again), and an army's
/// orders still reach the game in decision order.
#[test]
fn under_load_urgent_orders_go_first_and_every_order_goes_within_its_tolerance() {
    let mk = |lane: &'static str, id: String, tool: &str, args: Value, obj: String, value: f64| {
        let mut o = Order::new(lane, id, tool, args);
        o.objects = vec![obj];
        o.value = value;
        o
    };
    let (start, end, cap) = (1000 as GameHour, 1000 + 4 * DAY, 4);
    let (mut outbox, mut waits) = (Vec::<(Order, GameHour)>::new(), BTreeMap::new());
    let (mut decided, mut waited_max) = (
        BTreeMap::<String, GameHour>::new(),
        BTreeMap::<usize, GameHour>::new(),
    );
    let mut army_posted: Vec<GameHour> = Vec::new();
    let mut most_pending = 0;
    for h in start..end + DAY {
        if h < end {
            let mut new = vec![
                mk(
                    "units",
                    format!("u:{h}:a"),
                    "hoi4_army_move",
                    json!({"army": "Army 1"}),
                    format!("division:a{h}"),
                    2.0,
                ),
                mk(
                    "units",
                    format!("u:{h}:b"),
                    "hoi4_army_move",
                    json!({"army": "Army 2"}),
                    format!("division:b{h}"),
                    2.0,
                ),
            ];
            // a burst every eight hours: air and economy orders of higher value
            if (h - start) % 8 == 0 {
                new.extend((0..4).map(|i| {
                    mk(
                        "air",
                        format!("air:{h}:{i}"),
                        "hoi4_air_mission",
                        json!({}),
                        format!("wing:{h}{i}"),
                        5.0,
                    )
                }));
                new.extend((0..4).map(|i| {
                    mk(
                        "research",
                        format!("r:{h}:{i}"),
                        "hoi4_research_start",
                        json!({}),
                        format!("slot:{h}{i}"),
                        9.0,
                    )
                }));
            }
            for o in new {
                decided.insert(o.id.clone(), h);
                outbox.push((o, h));
            }
        }
        most_pending = most_pending.max(outbox.len());
        // the classes this hour, before the batch
        let best: Option<i64> = outbox.iter().map(|(o, d)| post_tier(o, h - d)).min();
        let (batch, rest) = take_share(std::mem::take(&mut outbox), h, &mut waits, Some(cap));
        outbox = rest;
        for (o, d) in &batch {
            assert!(
                h - d <= order_tolerance(o).1,
                "{} waited {} past its tolerance",
                o.id,
                h - d
            );
            let w = waited_max.entry(urgency_class(o)).or_default();
            *w = (*w).max(h - d);
            if o.args["army"] == "Army 1" {
                army_posted.push(decided[&o.id]);
            }
        }
        if let (Some(best), Some((o, d))) = (best, batch.first()) {
            assert_eq!(
                post_tier(o, h - d),
                best,
                "hour {h}: the batch starts with the lowest tier waiting"
            );
        }
    }
    assert!(outbox.is_empty(), "every order went: {} left", outbox.len());
    assert!(
        most_pending > cap,
        "the load is more than one batch: {most_pending} waiting at most"
    );
    assert_eq!(
        urgency_class(&mk(
            "u",
            "x".into(),
            "hoi4_army_move",
            json!({}),
            "d".into(),
            0.0
        )),
        0
    );
    assert_eq!(
        urgency_class(&mk(
            "air",
            "x".into(),
            "hoi4_air_mission",
            json!({}),
            "w".into(),
            0.0
        )),
        1
    );
    assert_eq!(
        urgency_class(&mk(
            "research",
            "x".into(),
            "hoi4_research_start",
            json!({}),
            "s".into(),
            0.0
        )),
        2
    );
    assert!(
        waited_max[&0] < waited_max[&2],
        "urgent orders wait less than the economy's: {waited_max:?}"
    );
    assert!(
        army_posted.windows(2).all(|w| w[0] <= w[1]),
        "Army 1's moves reach the game in decision order"
    );
}

/// THE WIRE ID: a live war bed's air ids (up to 96 bytes) made run:hour:id over the journal's 96 and
/// were refused "Invalid request_id" 344 times. On the wire an id is at most WIRE_ID_MAX bytes,
/// stable and distinct; the answer's row maps back to the order.
#[test]
fn a_long_order_id_goes_on_the_wire_short_and_its_answer_maps_back() {
    let long = crate::exec_core::request_id(
        "air:hoi4_air_rebase::763:EJG 2 EKD 'Edelweiß',JG 1 'Oesau',JG 2 'Richthofen',JG 3 'Udet'",
    );
    assert!(long.len() > WIRE_ID_MAX);
    let w = wire_id(&long);
    assert!(w.len() <= WIRE_ID_MAX && w == wire_id(&long) && w != wire_id(&format!("{long}x")));
    assert!(format!("run-1828p99406-1:60791055:{w}").len() <= 96);
    assert_eq!(
        wire_id("u:60791052:7551fb1cb7755f7b"),
        "u:60791052:7551fb1cb7755f7b"
    );
    let mut c = Core::new("t", None);
    let mut o = Order::new("air", long.clone(), "hoi4_air_rebase", json!({}));
    o.objects = vec!["wing:JG 1 'Oesau'".into()];
    let mut rep = SendReport::default();
    let ans = json!({"results": [{"id": w, "result": "applied"}]});
    assert!(c.take_batch(vec![o], 100, &ans, &mut rep).is_empty());
    assert_eq!((rep.receipts, rep.missing.len()), (1, 0));
    assert!(c.outcomes["air"]
        .iter()
        .any(|x| x.id == long && x.result == Result_::Applied));
}

/// SPEED BY WHAT THE CORE KEEPS UP WITH, replayed on a live war bed's rows (hour, game hours the row
/// covered, the row's ms) while one post held the poster from 60791052 to 60791212: at the top
/// speed (83 ms a game hour) the rows covered 3-18 game hours. The held speed steps down one after
/// three rows behind, a row says why, never a pause; and it steps back up after the slack hours
/// once the next speed's predicted hours a row fit.
#[test]
fn war_bed_the_speed_held_steps_down_while_the_core_falls_behind_and_back_up_with_slack() {
    let rows: [(GameHour, GameHour, f64); 22] = [
        (60791180, 1, 573.),
        (60791186, 6, 1070.),
        (60791204, 18, 499.),
        (60791209, 5, 267.),
        (60791212, 3, 704.),
        (60791223, 11, 626.),
        (60791228, 5, 468.),
        (60791231, 3, 545.),
        (60791237, 6, 367.),
        (60791244, 7, 249.),
        (60791249, 5, 257.),
        (60791254, 5, 260.),
        (60791256, 2, 153.),
        (60791257, 1, 344.),
        (60791262, 5, 247.),
        (60791266, 4, 277.),
        (60791271, 5, 363.),
        (60791277, 6, 211.),
        (60791279, 2, 676.),
        (60791285, 6, 344.),
        (60791289, 4, 508.),
        (60791298, 9, 671.),
    ];
    let mut p = SpeedPolicy::default();
    let t0 = Instant::now();
    // the bed's top speed: 2.0 s a game day
    p.observe(60791100, Some(4), false, t0);
    p.observe(
        60791124,
        Some(4),
        false,
        t0 + std::time::Duration::from_millis(2_000),
    );
    let mut avg = 1.0;
    let mut choices = Vec::new();
    for (h, adv, ms) in rows {
        avg = 0.7 * avg + 0.3 * adv as f64;
        p.cycle(ms);
        let k = KeepUp {
            cycle_ms: p.cycle_ms,
            advanced: adv,
            hours_a_row: avg,
            hours_allowed: 0.0,
            queue_age: 0,
            queue_tolerance: 6,
            stale_cut: 0,
            post_age: if h < 60791212 { h - 60791052 } else { 0 },
        };
        if let Some(c) = p.keep_up(h, Some(4), false, &k) {
            choices.push((h, c));
        }
    }
    assert!(!choices.is_empty());
    let (h, first) = &choices[0];
    assert_eq!(
        (first["from"].clone(), first["to"].clone()),
        (json!(5), json!(4)),
        "{first}"
    );
    assert!(*h <= 60791223, "a window of rows behind: {h}");
    assert!(first["why"].as_str().unwrap().contains("behind"));
    assert!(p.held.unwrap() < 4, "{:?}", p.held);
    // the writer asks the held speed, not the plan's top
    let w = p.want(60791300, Some(4), false).expect("a write down");
    assert_eq!(w["speed"], json!(p.held.unwrap()));
    // slack: every hour seen, a light core; the next speed measured at 83 ms: back to the top
    let held = p.held.unwrap();
    p.observe(60791400, Some(held), false, t0);
    p.observe(
        60791424,
        Some(held),
        false,
        t0 + std::time::Duration::from_millis(4_000),
    );
    for _ in 0..30 {
        p.cycle(40.0);
    }
    let mut up = None;
    for h in 60791430..60791500 {
        let k = KeepUp {
            cycle_ms: p.cycle_ms,
            advanced: 1,
            hours_a_row: 1.0,
            queue_tolerance: 6,
            ..Default::default()
        };
        if let Some(c) = p.keep_up(h, Some(p.held.unwrap()), false, &k) {
            up = Some((h, c));
            break;
        }
    }
    let (h, c) = up.expect("a step up");
    assert_eq!(c["to"].as_u64(), Some(u64::from(held) + 2), "{c}");
    assert!(h - 60791430 >= SLACK_HOURS);
    // paused: no judgement at all
    assert!(p
        .keep_up(60791600, Some(4), true, &KeepUp::default())
        .is_none());
}

/// ONE SLOW ROW IS NO TREND, cut from the q81 France bed (MXW-GER40-france, 1.20.2, 1940.05.01):
/// rows (hour, game hours covered, ms, the outbox's oldest wait, orders cut stale). The game hour
/// lasted about 80 ms at 5, 147 at 4, 200 at 3, 300 at 2, 1900 at 1. The core saw nearly every hour;
/// one 2 s picture (60797305, 9 hours covered) and one long post (the outbox waited up to 12 game
/// hours) took the old rule from 5 to 1 within 30 game hours (each slow row was counted three
/// times by the smoothed average), and the bed ran at 7.9 s a game day against 2.5 at 5. Now the
/// speed held never leaves the two fastest speeds on these rows.
#[test]
fn france_bed_one_slow_picture_or_post_never_drags_the_speed_down() {
    let rows: &[(GameHour, GameHour, f64, GameHour, usize)] = &[
        (60797287, 6, 321., 0, 0),
        (60797291, 4, 230., 0, 0),
        (60797294, 3, 238., 3, 0),
        (60797298, 4, 150., 7, 0),
        (60797299, 1, 122., 8, 0),
        (60797300, 1, 125., 9, 0),
        (60797301, 1, 143., 10, 0),
        (60797302, 1, 99., 11, 0),
        (60797303, 1, 120., 12, 0),
        (60797304, 1, 167., 10, 1),
        (60797305, 1, 2025., 11, 0),
        (60797314, 9, 984., 0, 7),
        (60797318, 4, 195., 0, 0),
        (60797319, 1, 182., 1, 0),
        (60797320, 1, 166., 2, 0),
        (60797321, 1, 354., 3, 0),
        (60797322, 1, 146., 0, 0),
        (60797323, 1, 159., 0, 0),
        (60797324, 1, 97., 0, 0),
        (60797325, 1, 92., 0, 0),
        (60797326, 1, 49., 0, 0),
        (60797327, 1, 168., 0, 0),
        (60797328, 1, 163., 0, 0),
        (60797329, 1, 139., 0, 0),
        (60797330, 1, 186., 0, 0),
        (60797331, 1, 150., 0, 0),
        (60797332, 1, 115., 0, 0),
        (60797353, 1, 292., 0, 0),
        (60797354, 1, 173., 0, 0),
        (60797355, 1, 96., 0, 0),
        (60797356, 1, 111., 1, 0),
        (60797357, 1, 70., 2, 0),
        (60797358, 1, 80., 3, 0),
        (60797359, 1, 113., 4, 0),
        (60797360, 1, 134., 5, 0),
        (60797361, 1, 122., 6, 0),
        (60797362, 1, 293., 4, 2),
        (60797363, 1, 70., 5, 0),
        (60797364, 1, 108., 0, 0),
        (60797365, 1, 243., 0, 0),
        (60797371, 1, 489., 0, 0),
        (60797378, 1, 463., 0, 0),
        (60797380, 2, 281., 0, 0),
        (60797395, 1, 449., 0, 0),
        (60797399, 4, 603., 0, 0),
        (60797404, 5, 542., 0, 0),
        (60797408, 4, 259., 0, 0),
        (60797410, 2, 351., 0, 0),
        (60797413, 3, 333., 0, 0),
        (60797414, 1, 299., 0, 0),
        (60797416, 2, 385., 0, 0),
        (60797417, 1, 139., 0, 0),
        (60797418, 1, 314., 0, 0),
        (60797419, 1, 196., 0, 0),
        (60797450, 1, 126., 1, 0),
        (60797451, 1, 93., 2, 0),
        (60797452, 1, 196., 3, 0),
        (60797453, 1, 187., 4, 0),
        (60797454, 1, 89., 5, 0),
        (60797455, 1, 83., 6, 0),
        (60797456, 1, 59., 0, 1),
        (60797457, 1, 187., 0, 0),
    ];
    let mut p = SpeedPolicy::default();
    let t0 = Instant::now();
    for (s, ms) in [(4u8, 80u64), (3, 147), (2, 200), (1, 300), (0, 1900)] {
        p.observe(1000, Some(s), false, t0);
        p.observe(
            1010,
            Some(s),
            false,
            t0 + std::time::Duration::from_millis(10 * ms),
        );
    }
    let mut lowest = 4;
    for &(h, adv, ms, wait, stale) in rows {
        p.cycle(ms);
        // a war bed: army orders decided every hour (tolerance 6: a row may cover 3 hours)
        let k = KeepUp {
            cycle_ms: p.cycle_ms,
            advanced: adv,
            hours_a_row: adv as f64,
            hours_allowed: 3.0,
            queue_age: wait,
            queue_tolerance: 6,
            stale_cut: stale,
            post_age: 0,
        };
        let held = p.held.unwrap_or(4);
        if let Some(c) = p.keep_up(h, Some(held), false, &k) {
            assert!(c["why"].as_str().is_some_and(|w| !w.is_empty()), "{c}");
        }
        lowest = lowest.min(p.held.unwrap());
    }
    assert!(
        lowest >= 3,
        "the speed held fell to {} on single slow rows",
        lowest + 1
    );
    // a trend is still a trend: rows covering 5 game hours, row after row, step it down
    let mut q = SpeedPolicy::default();
    q.observe(1000, Some(4), false, t0);
    q.observe(
        1010,
        Some(4),
        false,
        t0 + std::time::Duration::from_millis(800),
    );
    let mut down = None;
    for h in 0..KEEP_UP_WINDOW as GameHour {
        q.cycle(240.0);
        let k = KeepUp {
            cycle_ms: q.cycle_ms,
            advanced: 5,
            hours_a_row: 5.0,
            hours_allowed: 3.0,
            queue_tolerance: 6,
            ..Default::default()
        };
        down = down.or(q.keep_up(60797000 + 3 * h, Some(4), false, &k));
    }
    assert_eq!(down.expect("a step down")["to"], json!(4));
}

/// The step up predicts the next speed from the core's own work, not from the same-hour looks a
/// slow speed adds: at speed 1 (1.9 s an hour) a core of 150 ms an hour goes up after the slack
/// hours.
#[test]
fn a_light_core_at_the_slowest_speed_steps_up_after_the_slack_hours() {
    let mut p = SpeedPolicy::default();
    let t0 = Instant::now();
    p.observe(1000, Some(0), false, t0);
    p.observe(
        1010,
        Some(0),
        false,
        t0 + std::time::Duration::from_millis(19_000),
    );
    p.held = Some(0);
    let mut up = None;
    for h in 0..(SLACK_HOURS + CHANGE_DWELL_HOURS + 2) {
        p.cycle(150.0);
        let k = KeepUp {
            cycle_ms: p.cycle_ms,
            advanced: 1,
            hours_a_row: 1.0,
            queue_tolerance: 6,
            ..Default::default()
        };
        up = up.or(p.keep_up(60797000 + h, Some(0), false, &k));
    }
    assert_eq!(up.expect("a step up")["to"], json!(2));
}

/// The hours a row may cover follow the work decided lately: army orders within a game day allow
/// 3, the economy's alone 12, nothing decided lately the floor of 2.
#[test]
fn the_hours_a_row_may_cover_follow_the_kinds_decided_within_a_day() {
    let mut kinds = BTreeMap::new();
    assert_eq!(hours_allowed(&kinds, 1000), KEEP_UP_HOURS);
    kinds.insert("other", 990);
    assert_eq!(hours_allowed(&kinds, 1000), 12.0);
    kinds.insert("army", 980);
    assert_eq!(hours_allowed(&kinds, 1000), 3.0);
    assert_eq!(
        hours_allowed(&kinds, 980 + DAY),
        12.0,
        "the army order is a day old"
    );
}

/// A lane that keeps every outcome it is handed (shared with the test).
struct Seen(std::sync::Arc<std::sync::Mutex<Vec<Outcome>>>);
impl Lane for Seen {
    fn name(&self) -> &'static str {
        "probe"
    }
    fn sections(&self) -> &[&'static str] {
        &["research"]
    }
    fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
        true
    }
    fn decide(
        &mut self,
        _: &Picture,
        _: &dyn Memory,
        _: &Value,
        out: &[Outcome],
        _: &[Assumption],
    ) -> Decision {
        self.0.lock().unwrap().extend(out.iter().cloned());
        Decision {
            orders: Vec::new(),
            writes: Vec::new(),
            requests: Vec::new(),
            records: Vec::new(),
        }
    }
}

/// u15-base-a (v1203war 1146): an offensive posted at hour 60791521, its looks skipped while input orders held the
/// controller, closed as order_unanswered at +9 and judged Diverged by the bridge at +16. Its verdict must reach the
/// units lane: kept in flight while the bridge lists its look as deferred, and applied once when it comes even
/// after a close.
#[test]
fn a_deferred_or_late_verdict_reaches_its_lane_once() {
    const ID: &str = "u:60791521:cacdbbf9b722ade7";
    let diverged = || {
        json!({"research": {"slots": [{"tech": null}]},
        "orders": {"verdicts": [{"id": ID, "result": "diverged", "code": "action_diverged", "tool": "hoi4_probe_order"}],
                   "deferred_looks": []}})
    };
    let run = |deferred: bool| {
        let s = server(vec![]);
        let mut core = Core::new("t", None);
        let mut o = Order::new(
            "probe",
            ID,
            "hoi4_probe_order",
            json!({"army": "Army 21", "pend": true}),
        );
        o.cause = "computed:POL:offensive:97".into();
        core.add_lane(Box::new(Probe {
            order: Some(o),
            seen: vec![],
            request: None,
        }));
        s.at(
            60791521,
            4,
            json!({"research": {"slots": [{"tech": null}]}}),
        );
        core.hour(&s, &json!({}), "L").unwrap();
        assert_eq!(core.pending(), 1, "posted, in flight");
        core.lanes.clear();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        core.add_lane(Box::new(Seen(seen.clone())));
        let looks = if deferred {
            json!([{"request_id": format!("c10b-a-1200p48691-1:60791521:{ID}"), "tool": "hoi4_army_offensive", "since_hour": 60791522}])
        } else {
            json!([])
        };
        let mut last = None;
        for h in 60791522..60791537 {
            s.at(h, 4, json!({"research": {"slots": [{"tech": null}]}, "orders": {"verdicts": [], "deferred_looks": looks}}));
            last = core.hour(&s, &json!({}), "L").unwrap();
        }
        let before = last.unwrap();
        s.at(60791537, 4, diverged());
        let rep = core.hour(&s, &json!({}), "L").unwrap().unwrap();
        // handed over once more by mistake: never applied twice
        s.at(60791538, 4, diverged());
        core.hour(&s, &json!({}), "L").unwrap();
        let got: Vec<Result_> = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|x| x.id == ID)
            .map(|x| x.result.clone())
            .collect();
        (before, rep, got, core.pending())
    };
    // listed as deferred: never closed unanswered, the verdict judges it
    let (before, rep, got, pending) = run(true);
    assert_eq!(before.unanswered_total, 0);
    assert!(before.deferred_kept > 0);
    assert_eq!(pending, 0);
    assert_eq!(rep.late_verdicts, 0);
    assert_eq!(
        got.iter()
            .filter(|r| matches!(r, Result_::Diverged(c) if c == "action_diverged"))
            .count(),
        1,
        "{got:?}"
    );
    // not listed: closed unanswered, then the late verdict is applied once and counted
    let (before, rep, got, _) = run(false);
    assert_eq!(before.unanswered_total, 1);
    assert_eq!(rep.late_verdicts, 1);
    assert_eq!(
        got.iter()
            .filter(|r| matches!(r, Result_::Diverged(c) if c == "action_diverged"))
            .count(),
        1,
        "{got:?}"
    );
}

/// An army plan order of the war bed's episodes (R39H on 44c6e68b): one object, its effect in the args.
fn plan_order(id: &str, object: &str, args: Value) -> Order {
    let mut o = Order::new("units", id.to_string(), "hoi4_army_plan", args);
    o.objects = vec![object.to_string()];
    o.cause = id.to_string();
    o
}

fn outbox_ids(core: &Core) -> Vec<String> {
    core.outbox.iter().map(|(o, _)| o.id.clone()).collect()
}

/// THE GROUP'S EXECUTE OF THE POLAND BED: decided at 60791953 for Army Group 1, it was replaced in
/// the outbox 10 times by the same group's distribute and arrow removals and reached the game at
/// 984. Now a distribute or a removal is its own effect: the execute stays, keeps its place and
/// posts within 6 hours; only a newer execute (the same switch) replaces it, in its place.
#[test]
fn poland_bed_group_execute_is_never_displaced_by_distribute_or_arrow_removal_and_posts_within_six_hours(
) {
    let mut core = Core::new("run-delivery", None);
    let g = "army_group:Army Group 1";
    core.enqueue(
        vec![plan_order(
            "u:60791953:c2ac",
            g,
            json!({"army": "Army Group 1", "execute": true}),
        )],
        60791953,
    );
    for (i, h) in (60791954..60791958).enumerate() {
        let o = if i % 2 == 0 {
            plan_order(
                &format!("u:{h}:6c32"),
                g,
                json!({"army": "Army Group 1", "distribute": true}),
            )
        } else {
            plan_order(
                &format!("u:{h}:01ad"),
                g,
                json!({"army": "Army Group 1", "delete_order": 50}),
            )
        };
        core.enqueue(vec![o], h);
    }
    let ids = outbox_ids(&core);
    assert_eq!(
        ids[0], "u:60791953:c2ac",
        "the execute keeps its place: {ids:?}"
    );
    assert_eq!(
        ids.len(),
        3,
        "an execute, the newest distribute, the newest removal of arrow 50: {ids:?}"
    );
    // a newer execute replaces it in its place, its own decision hour kept for the cut
    core.enqueue(
        vec![plan_order(
            "u:60791958:c2ad",
            g,
            json!({"army": "Army Group 1", "execute": true}),
        )],
        60791958,
    );
    assert_eq!(outbox_ids(&core)[0], "u:60791958:c2ad");
    assert_eq!(
        core.superseded, 3,
        "two distributes, one removal and one execute replaced only by their own effect"
    );
    core.cut_outbox(60791959);
    let posted: Vec<String> = core
        .take_outbox(60791959)
        .into_iter()
        .map(|o| o.id)
        .collect();
    assert!(
        posted.contains(&"u:60791958:c2ad".to_string()),
        "the group's execute posts at 959, within 6 hours: {posted:?}"
    );
}

/// ARMY 2'S STOP OF THE POLAND BED: decided at 60791836, it landed at 887 after its rule had turned
/// back to attack. Now the stop stands against later distributes (other effects) but a newer
/// decision of the same switch (execute) replaces it in its place: the stop never posts after the
/// reversal.
#[test]
fn poland_bed_army_stop_does_not_land_after_its_rule_reversed() {
    let mut core = Core::new("run-delivery", None);
    let a = "army:Army 2";
    core.enqueue(
        vec![plan_order(
            "u:60791836:stop",
            a,
            json!({"army": "Army 2", "execute": false}),
        )],
        60791836,
    );
    core.enqueue(
        vec![plan_order(
            "u:60791850:dist",
            a,
            json!({"army": "Army 2", "distribute": true}),
        )],
        60791850,
    );
    assert_eq!(
        outbox_ids(&core),
        vec!["u:60791836:stop", "u:60791850:dist"],
        "a distribute does not displace the stop"
    );
    core.enqueue(
        vec![plan_order(
            "u:60791855:go",
            a,
            json!({"army": "Army 2", "execute": true}),
        )],
        60791855,
    );
    assert!(
        !outbox_ids(&core).contains(&"u:60791836:stop".to_string()),
        "the reversal replaced the stop"
    );
    core.cut_outbox(60791860);
    let posted: Vec<Order> = core.take_outbox(60791860);
    assert!(
        posted.iter().all(|o| o.args["execute"] != json!(false)),
        "no stop posts after the reversal"
    );
    assert!(posted.iter().any(|o| o.id == "u:60791855:go"));
}

#[test]
fn effect_key_tells_apart_the_effects_of_one_tool() {
    let o = |tool: &str, args: Value| Order::new("units", "x".to_string(), tool, args);
    assert_eq!(
        effect_key(&o("hoi4_army_plan", json!({"execute": true}))),
        effect_key(&o("hoi4_army_plan", json!({"execute": false})))
    );
    assert_ne!(
        effect_key(&o("hoi4_army_plan", json!({"execute": true}))),
        effect_key(&o("hoi4_army_plan", json!({"distribute": true})))
    );
    assert_ne!(
        effect_key(&o("hoi4_army_plan", json!({"delete_order": 1}))),
        effect_key(&o("hoi4_army_plan", json!({"delete_order": 2})))
    );
    assert_ne!(
        effect_key(&o("hoi4_fleet_region", json!({"region": 1}))),
        effect_key(&o("hoi4_fleet_region", json!({"region": 2})))
    );
    assert_eq!(
        effect_key(&o(
            "hoi4_fleet_region",
            json!({"region": 1, "remove": true})
        )),
        effect_key(&o("hoi4_fleet_region", json!({"region": 1})))
    );
    assert_ne!(
        effect_key(&o("hoi4_diplomacy_act", json!({"action": "guarantee"}))),
        effect_key(&o("hoi4_diplomacy_act", json!({"action": "declare_war"})))
    );
}

/// Where the sequence matters it stays: an execute replacing one queued before a front drawing goes
/// behind the drawing (it executes what is drawn).
#[test]
fn an_execute_replaced_after_a_drawing_goes_behind_it() {
    let mut core = Core::new("run-delivery", None);
    let a = "army:Army 2";
    core.enqueue(
        vec![plan_order(
            "e1",
            a,
            json!({"army": "Army 2", "execute": true}),
        )],
        10,
    );
    let mut f = Order::new(
        "units",
        "f1".to_string(),
        "hoi4_army_front",
        json!({"army": "Army 2"}),
    );
    f.objects = vec![a.into()];
    core.enqueue(vec![f], 11);
    core.enqueue(
        vec![plan_order(
            "e2",
            a,
            json!({"army": "Army 2", "execute": true}),
        )],
        12,
    );
    assert_eq!(outbox_ids(&core), vec!["f1", "e2"]);
}

// ---- ORDER DELIVERY BY THE PICTURE, NOT BY THE POSTER'S LOAD (the Polish beds on 44c6e68b) ----

/// A lane that reads the armies and divisions (as the units lane does) and decides nothing.
struct ArmiesReader;

impl Lane for ArmiesReader {
    fn name(&self) -> &'static str {
        "armies_reader"
    }
    fn sections(&self) -> &[&'static str] {
        &["armies", "divisions"]
    }
    fn decide(
        &mut self,
        _: &Picture,
        _: &dyn Memory,
        _: &Value,
        _: &[Outcome],
        _: &[Assumption],
    ) -> Decision {
        Decision::default()
    }
}

/// One unit order of the Polish beds' recorded hours and ids.
pub(super) fn unit_order(id: &str, tool: &str, args: Value, objects: &[&str]) -> Order {
    let mut o = Order::new("units", id.to_string(), tool, args);
    o.objects = objects.iter().map(|x| x.to_string()).collect();
    o.cause = id.to_string();
    o
}

/// The four structure orders both beds decided at 60791076 (decision_record G:383-386, F:391-394).
pub(super) fn poland_structure_1076() -> Vec<Order> {
    vec![
        unit_order(
            "u:60791076:571a9aee29d59d53",
            "hoi4_army_create",
            json!({"state_id": 75}),
            &["state:75"],
        ),
        unit_order(
            "u:60791076:49f990f2aab276fa",
            "hoi4_army_create",
            json!({"state_id": 5}),
            &["state:5"],
        ),
        unit_order(
            "u:60791076:6464e363381a210a",
            "hoi4_army_assign",
            json!({"state_id": 67, "army": "Army 2"}),
            &["state:67", "army:Army 2"],
        ),
        unit_order(
            "u:60791076:dc4914e0accd3e25",
            "hoi4_army_assign",
            json!({"state_id": 51, "army": "Army 1"}),
            &["state:51", "army:Army 1"],
        ),
    ]
}

pub(super) const POLAND_A1_MOVE: [&str; 3] = [
    "00000033:0000005d",
    "00000033:0000005e",
    "00000033:0000005f",
];
pub(super) const POLAND_A2_MOVE: [&str; 3] = [
    "00000033:00000045",
    "00000033:00000046",
    "00000033:00000047",
];

/// The two army moves decided at 60791081 (G posted them at 1086, F dropped them at 1088).
pub(super) fn poland_moves_1081() -> Vec<Order> {
    let mv = |id: &str, army: &str, divs: &[&str], prov: u32| {
        let objects: Vec<String> = divs.iter().map(|d| format!("division:{d}")).collect();
        let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
        unit_order(
            id,
            "hoi4_army_move",
            json!({"army": army, "divisions": divs, "state_id": 7, "province_id": prov, "hold": true}),
            &objects,
        )
    };
    vec![
        mv(
            "u:60791081:262d8079969087e0",
            "Army 1",
            &POLAND_A1_MOVE,
            3500,
        ),
        mv(
            "u:60791081:c374b5a9b833d7f8",
            "Army 2",
            &POLAND_A2_MOVE,
            3600,
        ),
    ]
}

/// The armies read of those hours, as far as the orders name it: Army 1 and Army 2 with the moved
/// divisions (elsewhere than the moves' provinces), divisions of no army in states 75, 5, 67 and 51.
/// `folded`: state 75's divisions already in Army 1.
pub(super) fn poland_picture(folded: bool) -> Value {
    let mut a1: Vec<&str> = POLAND_A1_MOVE.to_vec();
    let mut unassigned = vec![
        json!({"state_id": 5, "division_ids": ["d5a"]}),
        json!({"state_id": 67, "division_ids": ["d67a"]}),
        json!({"state_id": 51, "division_ids": ["d51a"]}),
    ];
    if folded {
        a1.extend(["d75a", "d75b"]);
    } else {
        unassigned.push(json!({"state_id": 75, "division_ids": ["d75a", "d75b"]}));
    }
    let rows: Vec<Value> = POLAND_A1_MOVE
        .iter()
        .chain(POLAND_A2_MOVE.iter())
        .map(|d| json!({"id": d, "province_id": 100, "state_id": 7}))
        .collect();
    json!({"research": {}, "armies": {"armies": [{"army": "Army 1", "divisions": a1}, {"army": "Army 2", "divisions": POLAND_A2_MOVE}],
        "unassigned_by_state": unassigned}, "divisions": {"divisions": rows}})
}

/// One run of the core over hours `from..=to`: the lane decides `orders` at `decided`; the poster
/// holds a post from `from` and is free at `free_at`; the picture of each hour is `pic(hour)`.
/// Returns the ids posted after the busy one, in order.
fn poster_run(
    from: GameHour,
    decided: GameHour,
    orders: Vec<Order>,
    free_at: GameHour,
    to: GameHour,
    pic: &dyn Fn(GameHour) -> Value,
) -> Vec<String> {
    poster_run_seen(from, decided, orders, free_at, to, pic).0
}

/// [`poster_run`], with the outcomes the lane saw, each with the hour its decide ran, and the
/// picture cuts per hour.
#[allow(clippy::type_complexity)]
fn poster_run_seen(
    from: GameHour,
    decided: GameHour,
    orders: Vec<Order>,
    free_at: GameHour,
    to: GameHour,
    pic: &dyn Fn(GameHour) -> Value,
) -> (
    Vec<String>,
    Vec<(GameHour, Outcome)>,
    Vec<(GameHour, usize)>,
) {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut seen_at = Vec::new();
    let mut cuts = Vec::new();
    let busy = Order::new("units", "busy", "hoi4_probe_order", json!({}));
    let lane = Script {
        name: "units",
        at: BTreeMap::from([(from, vec![busy]), (decided, orders)]),
        every: None,
        seen: seen.clone(),
    };
    let (mut core, batches, answer) = posted_core(lane);
    core.add_lane(Box::new(ArmiesReader));
    let plan = json!({"speed": {"max": 5}, "executor": {"core": true}});
    let s = server(vec![]);
    let mut posted = Vec::new();
    for h in from..=to {
        if h == free_at {
            answer
                .send(PostAnswer {
                    ids: vec!["busy".into()],
                    hour: from,
                    answer: Ok(json!({"results": [{"id": "busy", "result": "applied"}]})),
                    ms: 5_000.0,
                    lags: vec![],
                })
                .unwrap();
        }
        s.at(h, 4, pic(h));
        let rep = core.hour(&s, &plan, "L").unwrap().unwrap();
        cuts.push((h, rep.picture_cut));
        seen_at.extend(seen.lock().unwrap().drain(..).map(|o| (h, o)));
        while let Ok(b) = batches.try_recv() {
            posted.extend(batch_ids(&b).into_iter().filter(|i| i != "busy"));
        }
    }
    (posted, seen_at, cuts)
}

/// THE SAME DECISIONS ON THE SAME PICTURE GIVE THE SAME ORDERS, WHATEVER THE POSTER'S LOAD. The
/// Polish beds decided the same four structure orders at 60791076; G's poster was free at 1083 and
/// cut all four as 7 hours old, F's at 1082 and posted the state-75 army (the war turned on it).
/// Then the 60791081 moves: posted at 1086 in G, dropped at 1088 in F. Now each waiting order is
/// judged against the hour's picture: the divisions it folds or moves are still there, so it
/// posts whenever the poster is free, in both runs alike.
#[test]
fn poland_beds_a_fast_and_a_slow_poster_post_the_same_orders() {
    let same = |_: GameHour| poland_picture(false);
    let fast = poster_run(
        60791075,
        60791076,
        poland_structure_1076(),
        60791082,
        60791090,
        &same,
    );
    let slow = poster_run(
        60791075,
        60791076,
        poland_structure_1076(),
        60791083,
        60791090,
        &same,
    );
    let want: Vec<String> = poland_structure_1076().into_iter().map(|o| o.id).collect();
    assert_eq!(fast, want, "the poster free at 1082");
    assert_eq!(
        slow, fast,
        "the poster free at 1083 posts what the poster free at 1082 posts"
    );
    let fast = poster_run(
        60791080,
        60791081,
        poland_moves_1081(),
        60791086,
        60791092,
        &same,
    );
    let slow = poster_run(
        60791080,
        60791081,
        poland_moves_1081(),
        60791088,
        60791092,
        &same,
    );
    assert_eq!(
        fast,
        ["u:60791081:262d8079969087e0", "u:60791081:c374b5a9b833d7f8"],
        "the moves, the poster free at 1086"
    );
    assert_eq!(slow, fast, "the moves, the poster free at 1088");
}

/// AN ORDER WHOSE OBJECTS ARE GONE IS DROPPED BY THE PICTURE, IN BOTH RUNS ALIKE, AND ITS LANE HEARS IT
/// IN THE SAME HOUR: from 60791079 the armies read shows state 75's divisions in Army 1; the
/// creation of an army for them is dropped at 1079 (gone: no division of no army in the state)
/// with the poster free at 1082 or 1083, its lane is told in the decide of 1079, and the other
/// three orders post.
#[test]
fn poland_beds_a_creation_whose_divisions_were_folded_is_dropped_by_the_picture_whatever_the_poster(
) {
    let pic = |h: GameHour| poland_picture(h >= 60791079);
    let (fast, seen_fast, cuts_fast) = poster_run_seen(
        60791075,
        60791076,
        poland_structure_1076(),
        60791082,
        60791090,
        &pic,
    );
    let (slow, seen_slow, cuts_slow) = poster_run_seen(
        60791075,
        60791076,
        poland_structure_1076(),
        60791083,
        60791090,
        &pic,
    );
    let want: Vec<String> = poland_structure_1076()
        .into_iter()
        .skip(1)
        .map(|o| o.id)
        .collect();
    assert_eq!(fast, want);
    assert_eq!(slow, fast);
    assert_eq!(cuts_fast, cuts_slow, "the same hours cut the same count");
    assert_eq!(
        cuts_fast.iter().filter(|(_, n)| *n > 0).collect::<Vec<_>>(),
        [&(60791079, 1)]
    );
    for seen in [&seen_fast, &seen_slow] {
        let told: Vec<&(GameHour, Outcome)> = seen.iter().filter(|(_, o)| o.id == "u:60791076:571a9aee29d59d53"
            && matches!(&o.result, Result_::Deferred(w) if w == "judged_at_post:gone:no_division_of_no_army_in_state")).collect();
        assert_eq!(told.len(), 1, "{seen:?}");
        assert_eq!(
            told[0].0, 60791079,
            "the lane decides again in the hour of the cut"
        );
    }
}

/// THE STANDING OF EACH UNIT ORDER KIND on the armies read, and UNKNOWN against the order.
#[test]
fn standing_judges_each_unit_order_kind_on_the_armies_read() {
    let core_pic = |v: Value, err: Option<&str>| {
        let mut p = Picture {
            hour: 10,
            ..Default::default()
        };
        for (k, body) in v.as_object().unwrap() {
            p.sections.insert(
                k.clone(),
                crate::exec_core::Section {
                    counter: 1,
                    body: std::sync::Arc::new(body.clone()),
                    hour: 10,
                    error: if k == "armies" {
                        err.map(str::to_string)
                    } else {
                        None
                    },
                },
            );
        }
        p
    };
    let plan = json!({});
    let judge = |o: &Order, p: &Picture| standing(o, Some(&world_of(p, &plan)), p);
    let p = core_pic(poland_picture(false), None);
    let [c75, _, a67, _] = <[Order; 4]>::try_from(poland_structure_1076()).unwrap();
    assert!(matches!(judge(&c75, &p), Standing::Holds(_)));
    assert!(matches!(judge(&a67, &p), Standing::Holds(_)));
    let mut ghost = a67.clone();
    ghost.args["army"] = json!("Army 9");
    assert_eq!(
        judge(&ghost, &p).clone(),
        Standing::Drop(
            "gone",
            "army_absent".into(),
            match judge(&ghost, &p) {
                Standing::Drop(_, _, i) => i,
                _ => unreachable!(),
            }
        )
    );
    let folded = core_pic(poland_picture(true), None);
    assert!(
        matches!(judge(&c75, &folded), Standing::Drop("gone", ref r, _) if r == "no_division_of_no_army_in_state")
    );
    let [m1, _] = <[Order; 2]>::try_from(poland_moves_1081()).unwrap();
    assert!(matches!(judge(&m1, &p), Standing::Holds(_)));
    let mut there = poland_picture(false);
    for r in there["divisions"]["divisions"].as_array_mut().unwrap() {
        r["province_id"] = json!(3500);
    }
    assert!(
        matches!(judge(&m1, &core_pic(there, None)), Standing::Drop("satisfied", ref r, _) if r == "divisions_at_target")
    );
    let mut left = poland_picture(false);
    left["armies"]["armies"][0]["divisions"] = json!([]);
    assert!(
        matches!(judge(&m1, &core_pic(left, None)), Standing::Drop("gone", ref r, _) if r == "divisions_left_army")
    );
    let mut blind = poland_picture(false);
    blind.as_object_mut().unwrap().remove("divisions");
    assert!(
        matches!(judge(&m1, &core_pic(blind, None)), Standing::Unread(ref r, _) if r == "divisions"),
        "where the divisions stand is UNKNOWN: not posted now, judged again"
    );
    assert!(
        matches!(judge(&c75, &core_pic(poland_picture(false), Some("torn"))), Standing::Unread(ref r, _) if r == "armies")
    );
    // no armies read in the picture at all (a core without the units lane): its kind's tolerance applies
    assert_eq!(
        standing(&c75, None, &core_pic(json!({"research": {}}), None)),
        Standing::Unjudged
    );
    let mut g = Order::new(
        "units",
        "g".to_string(),
        "hoi4_army_group_create",
        json!({"armies": ["Army 1", "Army 2"]}),
    );
    assert!(matches!(judge(&g, &p), Standing::Holds(_)));
    let mut grouped = poland_picture(false);
    for a in grouped["armies"]["armies"].as_array_mut().unwrap() {
        a["army_group"] = json!("Army Group 1");
    }
    assert!(matches!(
        judge(&g, &core_pic(grouped.clone(), None)),
        Standing::Drop("satisfied", _, _)
    ));
    g.args["group"] = json!("Army Group 2");
    assert!(
        matches!(judge(&g, &core_pic(grouped, None)), Standing::Holds(_)),
        "joining another group still holds"
    );
    // a research order is not judged by the armies read
    assert_eq!(
        judge(
            &Order::new(
                "research",
                "r".to_string(),
                "hoi4_research_start",
                json!({})
            ),
            &p
        ),
        Standing::Unjudged
    );
}

/// A RECORDED WAR'S ORDERS CUT BY AGE, JUDGED AGAIN ON THE RECORDED PICTURES (open loop):
/// `DELIVERY_REPLAY=<recorder dir>[;<dir>]`. For every order the run cut stale_at_post, the
/// picture of its cut hour gives its standing under the picture's judgment: kept (it would have
/// posted when the poster was free), dropped (gone, satisfied, unknown) or unjudged (its kind's
/// tolerance still applies). Prints one JSON line per recording.
#[test]
fn delivery_replay_from_the_environment() {
    let Ok(dirs) = std::env::var("DELIVERY_REPLAY") else {
        return;
    };
    for dir in dirs.split(';').filter(|d| !d.trim().is_empty()) {
        let mut hours = Vec::new();
        for text in crate::exec_units::recorder::read_dir(std::path::Path::new(dir.trim())) {
            hours.extend(crate::exec_units::recorder::hours(&text));
        }
        let mut orders: BTreeMap<String, Value> = BTreeMap::new();
        for h in &hours {
            for o in &h.orders {
                orders.insert(o["id"].as_str().unwrap_or("").to_string(), o.clone());
            }
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut kept_ids = Vec::new();
        let mut seen = BTreeSet::new();
        for h in &hours {
            for oc in &h.outcomes {
                let Some(w) = oc["result"]["deferred"]
                    .as_str()
                    .and_then(|w| w.strip_prefix("stale_at_post:"))
                else {
                    continue;
                };
                let id = oc["id"].as_str().unwrap_or("").to_string();
                if !seen.insert(id.clone()) {
                    continue;
                }
                let cut: GameHour = w
                    .split(':')
                    .nth(1)
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(h.pic.hour);
                let tool = oc["tool"].as_str().unwrap_or("").to_string();
                *counts.entry(format!("stale_at_post:{tool}")).or_default() += 1;
                *counts.entry("stale_at_post".into()).or_default() += 1;
                let Some(rec) = orders.get(&id) else {
                    *counts.entry("order_not_in_recording".into()).or_default() += 1;
                    continue;
                };
                let o = Order::new("units", id.clone(), &tool, rec["args"].clone());
                let at = hours.iter().rev().find(|x| x.pic.hour <= cut).unwrap_or(h);
                let st = standing(&o, Some(&world_of(&at.pic, &at.plan)), &at.pic);
                let key = match &st {
                    Standing::Holds(_) => {
                        kept_ids.push(format!("{id}@{cut}"));
                        "now:kept".to_string()
                    }
                    Standing::Drop(v, r, _) => format!("now:{v}:{r}"),
                    Standing::Unread(r, _) => format!("now:unread:{r}"),
                    Standing::Unjudged => "now:unjudged".to_string(),
                };
                *counts.entry(key).or_default() += 1;
            }
        }
        println!(
            "{}",
            json!({"recording": dir, "hours": hours.len(), "counts": counts, "kept": kept_ids})
        );
    }
}

/// THE CORE'S SPEED UNDER THE BACKLOG RULE (plan speed.rule "backlog", executor.core on: the
/// core's own writer). A war hour sequence with an army order decided every hour: while the
/// poster answers each batch at once the backlog clears and the speed rises to the top; when the
/// poster stops answering (necessary orders stop getting through: the post in hand ages, the
/// outbox's order goes over its tolerance) the speed falls, never below the war floor and never a
/// pause; answered again, it rises. Every change is a `speed_choice` row of the core with its
/// inputs (the outbox numbers), and every hour's report carries the outbox numbers.
#[test]
fn the_core_raises_the_speed_when_the_backlog_clears_and_lowers_it_only_when_orders_stop_getting_through(
) {
    struct Clock {
        s: Server,
        speed: std::cell::Cell<u8>,
        writes: RefCell<Vec<Value>>,
    }
    impl Tools for Clock {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_time" && (args.get("speed").is_some() || args.get("pause").is_some()) {
                self.writes.borrow_mut().push(args.clone());
                if let Some(v) = args["speed"].as_u64() {
                    self.speed.set(v as u8);
                }
                return Ok(
                    json!({"receipt": {"status": "Verified", "detail": {"speed": args["speed"]}}}),
                );
            }
            self.s.call(name, args)
        }
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let lane = Script {
        name: "units",
        at: BTreeMap::new(),
        every: Some(bed_group),
        seen,
    };
    let (mut core, batches, answer) = posted_core(lane);
    let plan = json!({"speed": {"rule": "backlog", "max": 5}, "executor": {"core": true}});
    // the game starts at its speed 3 (internal 2)
    let c = Clock {
        s: server(vec![]),
        speed: std::cell::Cell::new(2),
        writes: RefCell::new(Vec::new()),
    };
    let war = json!({"wars": {"wars": {"at_war": true, "enemies": ["X"]}}});
    let mut h: GameHour = 60_791_000;
    let mut run = |core: &mut Core, hours: GameHour, answering: bool| -> Vec<(u8, HourReport)> {
        let mut out = Vec::new();
        for _ in 0..hours {
            h += 1;
            c.s.at(h, c.speed.get(), war.clone());
            let rep = core.hour(&c, &plan, "L").unwrap().expect("an hour");
            if answering {
                while let Ok(b) = batches.try_recv() {
                    let results: Vec<Value> = b.args["orders"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|o| json!({"id": o["id"], "tool": o["tool"], "result": "applied"}))
                        .collect();
                    answer
                        .send(PostAnswer {
                            ids: b.ids.clone(),
                            hour: b.hour,
                            answer: Ok(json!({"results": results})),
                            ms: 1.0,
                            lags: vec![],
                        })
                        .unwrap();
                }
            }
            out.push((c.speed.get(), rep));
        }
        out
    };
    let top = |rows: &[(u8, HourReport)]| rows.iter().map(|(s, _)| *s).max().unwrap();
    let clear = run(&mut core, 3 * DAY, true);
    assert_eq!(
        clear.last().unwrap().0,
        4,
        "the backlog clear: the top (game speed 5): {:?}",
        clear
            .iter()
            .filter_map(|(_, r)| r.speed_choice.clone())
            .collect::<Vec<_>>()
    );
    // never down while orders get through
    let speeds: Vec<u8> = clear.iter().map(|(s, _)| *s).collect();
    assert!(
        speeds.windows(2).all(|w| w[1] >= w[0]),
        "no step down while the backlog clears: {speeds:?}"
    );
    assert!(
        clear
            .iter()
            .all(|(_, r)| r.outbox_stats.sent_per_h.is_some()),
        "every row carries the outbox numbers"
    );
    assert!(
        clear
            .iter()
            .any(|(_, r)| r.outbox_stats.verified_per_h.is_some_and(|v| v > 0.0)),
        "verified orders counted"
    );
    let stalled = run(&mut core, 3 * DAY, false);
    let low = stalled.iter().map(|(s, _)| *s).min().unwrap();
    assert!(
        low < 4,
        "orders stopped getting through: the speed falls: {:?}",
        stalled
            .iter()
            .filter_map(|(_, r)| r.speed_choice.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        low + 1 >= crate::plan_run::BACKLOG_WAR_FLOOR,
        "never under the war floor: {low}"
    );
    assert!(stalled.iter().any(
        |(_, r)| r.outbox_stats.oldest_necessary_h > 0 || r.outbox_stats.oldest_in_flight_h > 0
    ));
    let fall = stalled
        .iter()
        .find_map(|(_, r)| r.speed_choice.clone())
        .expect("a speed_choice row of the fall");
    assert!(
        fall["inputs"]["pending"].is_object() && fall["inputs"]["oldest_necessary_h"].is_number(),
        "{fall}"
    );
    assert!(
        c.writes.borrow().iter().all(|w| w.get("pause").is_none()
            && w["speed"]
                .as_u64()
                .is_some_and(|v| v + 1 >= u64::from(crate::plan_run::BACKLOG_WAR_FLOOR))),
        "never a pause, never under the floor: {:?}",
        c.writes.borrow()
    );
    // answered again (the post in hand and what waits): it rises
    let again = run(&mut core, 4 * DAY, true);
    assert!(
        top(&again) > low,
        "the backlog cleared again: the speed rises from {low}"
    );
}

/// THE SPEED RULE'S INPUTS FROM THE CORE: the outbox numbers report the orders SENT and awaiting
/// the game's answer apart from the orders still WAITING to be sent, each with the kind of its
/// oldest (a peace bed read one sent order's 12 h as a necessary wait and left speed 5 for two
/// months); the plan's dated rows past their planned day and not done (the planner's `[dated]`
/// rows) while named, gone a game day after the last naming; the countries at war with; the
/// input budget; and the rule's `speed_hold` row goes into the decision record, once per row.
#[test]
fn the_speed_rule_sees_sent_apart_from_waiting_the_late_dated_rows_the_wars_and_its_hold_in_the_record(
) {
    struct Clock {
        s: Server,
        speed: std::cell::Cell<u8>,
    }
    impl Tools for Clock {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_time" && (args.get("speed").is_some() || args.get("pause").is_some()) {
                if let Some(v) = args["speed"].as_u64() {
                    self.speed.set(v as u8);
                }
                return Ok(
                    json!({"receipt": {"status": "Verified", "detail": {"speed": args["speed"]}}}),
                );
            }
            self.s.call(name, args)
        }
    }
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    // an order decided while the poster holds an unanswered batch: it WAITS behind the one SENT
    let mut at = BTreeMap::new();
    at.insert(60_791_000 + 2 * DAY + 3, vec![research_order("waits")]);
    let lane = Script {
        name: "units",
        at,
        every: Some(bed_group),
        seen,
    };
    let (mut core, batches, answer) = posted_core(lane);
    let dir = std::env::temp_dir().join(format!("exec_loop_speed_inputs_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("decisions.jsonl");
    let _ = std::fs::remove_file(&path);
    core.record = Some(path.clone());
    // a lane that reads the wars (the war lanes do), deciding nothing
    struct Wars;
    impl Lane for Wars {
        fn name(&self) -> &'static str {
            "theatre"
        }
        fn sections(&self) -> &[&'static str] {
            &["wars"]
        }
        fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
            true
        }
        fn decide(
            &mut self,
            _: &Picture,
            _: &dyn Memory,
            _: &Value,
            _: &[Outcome],
            _: &[Assumption],
        ) -> Decision {
            Decision::default()
        }
    }
    core.add_lane(Box::new(Wars));
    let plan = json!({"speed": {"rule": "backlog", "max": 5}, "executor": {"core": true}});
    let c = Clock {
        s: server(vec![]),
        speed: std::cell::Cell::new(2),
    };
    let war = json!({"wars": {"wars": {"at_war": true, "enemies": ["X"]}}});
    let mut h: GameHour = 60_791_000;
    // the planner names a dated row past its planned day (plan_run `dated_row` writes this to the feed)
    let row = format!("prep_late_{}", std::process::id());
    crate::watch::feed().note("dated_turn", false,
        json!({"lane": "construction", "row": row, "planned": "1939.08.01", "days_past_planned": 3,
            "outcome": "held", "why": "its condition does not hold", "hour": h + 1, "kind": "dated_turn"}));
    let mut run = |core: &mut Core, hours: GameHour, answering: bool| -> Vec<HourReport> {
        let mut out = Vec::new();
        for _ in 0..hours {
            h += 1;
            c.s.at(h, c.speed.get(), war.clone());
            out.push(core.hour(&c, &plan, "L").unwrap().expect("an hour"));
            if answering {
                while let Ok(b) = batches.try_recv() {
                    let results: Vec<Value> = b.args["orders"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|o| json!({"id": o["id"], "tool": o["tool"], "result": "applied"}))
                        .collect();
                    answer
                        .send(PostAnswer {
                            ids: b.ids.clone(),
                            hour: b.hour,
                            answer: Ok(json!({"results": results})),
                            ms: 1.0,
                            lags: vec![],
                        })
                        .unwrap();
                }
            }
        }
        out
    };
    let late = |r: &HourReport| {
        r.outbox_stats
            .dated_late
            .iter()
            .any(|d| d["row"] == json!(row))
    };
    let clear = run(&mut core, 2 * DAY, true);
    assert!(
        late(&clear[0]),
        "the late dated row is named: {:?}",
        clear[0].outbox_stats.dated_late
    );
    assert!(
        !late(clear.last().unwrap()),
        "not named again for a game day: done or no longer due"
    );
    // the wars as read (an hour whose picture did not read them: UNKNOWN, never empty)
    assert!(clear
        .iter()
        .any(|r| r.outbox_stats.at_war_with == Some(vec!["X".to_string()])));
    assert!(clear.iter().all(|r| r
        .outbox_stats
        .at_war_with
        .as_ref()
        .is_none_or(|w| w == &["X".to_string()])));
    let stalled = run(&mut core, DAY, false);
    let both = stalled
        .iter()
        .find(|r| {
            r.outbox_stats.oldest_in_flight_h > 0
                && r.outbox_stats.pending_by_class.iter().sum::<usize>() > 0
        })
        .expect("an hour with a sent order unanswered and orders waiting behind it");
    let st = &both.outbox_stats;
    assert!(
        st.oldest_in_flight_kind.is_some() && st.oldest_pending_kind.is_some(),
        "{:?}",
        st.json()
    );
    assert!(
        st.oldest_in_flight_h > st.oldest_pending_h,
        "the sent order is older than what waits behind it: {:?}",
        st.json()
    );
    let j = st.json();
    for k in [
        "oldest_in_flight_kind",
        "oldest_pending_kind",
        "oldest_necessary_kind",
        "dated_late",
        "at_war_with",
        "input_yields",
        "input_over_ms",
    ] {
        assert!(j.get(k).is_some(), "{k} in the outbox numbers: {j}");
    }
    // the rule's keep rows are in the record, at most one a game day
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let holds: Vec<GameHour> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == json!("speed_hold"))
        .filter_map(|v| v["choice"]["hour"].as_i64())
        .collect();
    assert!(
        !holds.is_empty(),
        "the rule's speed_hold rows reach the record"
    );
    assert!(
        holds.windows(2).all(|w| w[1] - w[0] >= DAY),
        "one a game day at most: {holds:?}"
    );
}

/// THE SESSION'S SETTING END TO END THROUGH THE CORE (HOI4_SPEED_RULE=backlog, set per test
/// thread): with a plan that names no rule, a war speed of 2 and a top of 4, the core's backlog
/// rule carries the owner's range: with every order answered at war the game reaches its speed 5,
/// never held at the plan's war 2.
#[test]
fn the_session_setting_lifts_the_plans_war_speed_through_the_core() {
    struct Clock {
        s: Server,
        speed: std::cell::Cell<u8>,
    }
    impl Tools for Clock {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_time" && (args.get("speed").is_some() || args.get("pause").is_some()) {
                if let Some(v) = args["speed"].as_u64() {
                    self.speed.set(v as u8);
                }
                return Ok(
                    json!({"receipt": {"status": "Verified", "detail": {"speed": args["speed"]}}}),
                );
            }
            self.s.call(name, args)
        }
    }
    crate::plan_run::set_session_backlog(true);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let lane = Script {
        name: "units",
        at: BTreeMap::new(),
        every: Some(bed_group),
        seen,
    };
    let (mut core, batches, answer) = posted_core(lane);
    let plan = json!({"speed": {"war": 2, "max": 3}, "executor": {"core": true}});
    let c = Clock {
        s: server(vec![]),
        speed: std::cell::Cell::new(1),
    };
    let war = json!({"wars": {"wars": {"at_war": true, "enemies": ["X"]}}});
    let mut speeds = Vec::new();
    for h in 60_791_001..60_791_001 + 3 * DAY {
        c.s.at(h, c.speed.get(), war.clone());
        let _rep = core.hour(&c, &plan, "L").unwrap().expect("an hour");
        while let Ok(b) = batches.try_recv() {
            let results: Vec<Value> = b.args["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| json!({"id": o["id"], "tool": o["tool"], "result": "applied"}))
                .collect();
            answer
                .send(PostAnswer {
                    ids: b.ids.clone(),
                    hour: b.hour,
                    answer: Ok(json!({"results": results})),
                    ms: 1.0,
                    lags: vec![],
                })
                .unwrap();
        }
        speeds.push(c.speed.get());
    }
    crate::plan_run::set_session_backlog(false);
    assert_eq!(
        speeds.last().copied(),
        Some(4),
        "the session's rule: game speed 5 over the plan's war 2 and top 4: {speeds:?}"
    );
    assert!(
        speeds.iter().skip(DAY as usize).all(|s| *s > 1),
        "never held at the plan's war speed 2 once orders get through: {speeds:?}"
    );
}

/// THE RULE'S SOURCE DECIDES THE CAP: the plan's key keeps the plan's top (a bed's max 4 caps
/// the rule's 5); the session's setting carries the owner's range over the plan's fixed speeds
/// (a plan's war 2 or max 4 never comes back as the ceiling).
#[test]
fn the_core_caps_the_backlog_rule_by_the_plans_top_only_under_the_plans_key() {
    use crate::plan_run::RuleSource;
    assert_eq!(
        rule_ceiling(RuleSource::Plan, 5, 3),
        4,
        "plan key: the plan's top (game 4) caps"
    );
    assert_eq!(
        rule_ceiling(RuleSource::Plan, 2, 4),
        2,
        "plan key: the plan's war speed stands"
    );
    assert_eq!(
        rule_ceiling(RuleSource::Session, 5, 1),
        5,
        "session: the owner's range over the plan's war 2"
    );
    assert_eq!(
        rule_ceiling(RuleSource::Session, 5, 3),
        5,
        "session: over the plan's max 4"
    );
    // the plan's key is read as the plan's source
    assert_eq!(
        crate::plan_run::backlog_source(&json!({"speed": {"rule": "backlog"}})),
        Some(RuleSource::Plan)
    );
    assert_eq!(
        crate::plan_run::backlog_source(&json!({"speed": {"rule": "weight"}})),
        None
    );
}

/// THE INPUT RUN'S BUDGET (a war bed: an army move waited 11.8 s for its picture while the input
/// worker ran an officer-corps order, 9.0 s, and a template edit, 11.7 s, back to back): a run of
/// mouse orders stops at the hour's measured wall and the rest waits for the next run; an order
/// whose own wall passes the hour starts a run only when nothing of a lower tier waits; UNKNOWN
/// (hour or cost not measured) counts against running more.
#[test]
fn an_input_run_stops_at_the_hours_measured_wall_and_a_long_order_waits_for_nothing_urgent() {
    // the pure rule
    assert_eq!(input_turn(0.0, Some(800.0), Some(300.0), true), Ok(false));
    assert_eq!(
        input_turn(600.0, Some(800.0), Some(300.0), false),
        Err("run_over_hour")
    );
    assert_eq!(
        input_turn(0.0, Some(800.0), Some(9000.0), true),
        Err("long_order_waits_for_a_lower_tier")
    );
    assert_eq!(input_turn(0.0, Some(800.0), Some(9000.0), false), Ok(true));
    assert_eq!(
        input_turn(0.0, Some(800.0), None, true),
        Err("long_order_waits_for_a_lower_tier"),
        "an unmeasured cost counts against"
    );
    assert_eq!(input_turn(0.0, None, Some(300.0), true), Ok(false));
    assert_eq!(
        input_turn(300.0, None, Some(300.0), false),
        Err("hour_ms_unknown"),
        "an unmeasured hour: one order a run"
    );
    // the core: the hour measured at the speed now, the tools' costs measured by their runs
    let mut c = Core::new("t", None);
    c.last_speed = Some(4);
    c.speed.hour_ms.insert(4, 800.0);
    let ord = |lane: &'static str, id: &str, tool: &str| Order::new(lane, id, tool, json!({}));
    let officer = ord("command", "oc", "hoi4_officer_corps");
    let (m1, m2) = (
        ord("units", "m1", "hoi4_army_move"),
        ord("units", "m2", "hoi4_army_move"),
    );
    c.input_ran_ms("hoi4_army_move", 300.0);
    c.input_ran_ms("hoi4_officer_corps", 9000.0);
    assert!(
        c.input_over_ms > 0.0,
        "an order alone past the hour is on the hour's row"
    );
    c.ui_queue = vec![(m1.clone(), 100), (m2.clone(), 100), (officer.clone(), 90)];
    c.outbox = vec![(ord("units", "u9", "hoi4_army_move"), 100)];
    let mut run = 0.0;
    let mut ran = Vec::new();
    while let Some((o, _)) = c.next_input(run, 100) {
        run += c.input_cost[&o.tool];
        ran.push(o.id);
    }
    assert_eq!(
        ran,
        ["m1", "m2"],
        "two moves fit the hour; the long order waits: an urgent move is in the outbox"
    );
    assert_eq!(c.ui_queue.len(), 1);
    assert_eq!(
        c.input_yields, 1,
        "the run past the hour gave the input back"
    );
    // the next run: the long order waits (an urgent move is in the outbox), one row however often asked
    assert_eq!(c.next_input(0.0, 100).map(|(o, _)| o.id), None);
    assert_eq!(c.next_input(0.0, 100).map(|(o, _)| o.id), None);
    assert_eq!(
        c.judge_records
            .iter()
            .filter(|r| r["kind"] == "input_long_held")
            .count(),
        1,
        "one row per held order"
    );
    // nothing urgent waits: it starts a run alone, and its row carries the inputs
    c.outbox.clear();
    assert_eq!(c.next_input(0.0, 100).map(|(o, _)| o.id), Some("oc".into()));
    let row = c
        .judge_records
        .iter()
        .find(|r| r["kind"] == "input_long")
        .expect("input_long row");
    assert_eq!(row["inputs"]["hour_ms"], 800.0);
    // its own wait raises it past fresh urgent orders: it never waits past its tolerance
    c.ui_queue = vec![(officer.clone(), 100)];
    c.outbox = vec![(
        ord("units", "u10", "hoi4_army_move"),
        100 + order_tolerance(&officer).1,
    )];
    assert_eq!(
        c.next_input(0.0, 100 + order_tolerance(&officer).1)
            .map(|(o, _)| o.id),
        Some("oc".into())
    );
    // a run past the hour yields, counted on the hour's row
    c.ui_queue = vec![(m1, 100)];
    assert!(c.next_input(700.0, 100).is_none());
    assert_eq!(c.input_yields, 2);
}

/// THE WAIT NEVER CLOSES A CIRCLE (a 1936 bed: Army 1's move on the input queue waited for a
/// lower tier, the lower tier was Army 1's front in the outbox, held behind the move by its
/// chain: neither ran for 240 game days, 236 fronts decided, 2 sent): an order a long input order
/// holds (its own chain, or any outbox order behind an input chain) is no reason for it to wait;
/// an unrelated urgent order still is.
#[test]
fn a_long_input_order_never_waits_for_an_order_held_behind_it() {
    let mut c = Core::new("t", None);
    c.last_speed = Some(4);
    c.speed.hour_ms.insert(4, 100.0);
    c.input_ran_ms("hoi4_army_move", 2000.0);
    let ord =
        |lane: &'static str, id: &str, tool: &str, args: Value| Order::new(lane, id, tool, args);
    let mv = ord(
        "units",
        "mv",
        "hoi4_army_move",
        json!({"army": "Army 1", "province_id": 266}),
    );
    let front = ord("units", "fr", "hoi4_army_front", json!({"army": "Army 1"}));
    let now = 200;
    assert!(
        post_tier(&front, now - 20) < post_tier(&mv, now - 190),
        "the front waits at a lower tier than the move"
    );
    c.ui_queue = vec![(mv.clone(), 190)];
    c.outbox = vec![(front.clone(), 20)];
    assert_eq!(
        c.next_input(0.0, now).map(|(o, _)| o.id),
        Some("mv".into()),
        "its own front waits behind it: the move runs"
    );
    assert!(c
        .judge_records
        .iter()
        .all(|r| r["kind"] != "input_long_held"));
    // the outbox order is then free to go: nothing of its chain is on the input
    let (batch, _) = {
        let w = std::mem::take(&mut c.outbox);
        take_share_holding(w, &BTreeSet::new(), now, &mut BTreeMap::new(), None)
    };
    assert_eq!(batch.len(), 1);
    // an unrelated urgent order (another army, not behind the input) still makes it wait
    c.ui_queue = vec![(mv, 190)];
    c.outbox = vec![(
        ord("units", "fr2", "hoi4_army_front", json!({"army": "Army 2"})),
        20,
    )];
    assert_eq!(c.next_input(0.0, now).map(|(o, _)| o.id), None);
    assert_eq!(
        c.judge_records
            .iter()
            .filter(|r| r["kind"] == "input_long_held")
            .count(),
        1
    );
}

/// THE POSTER NEVER STARVES AN ORDER BEHIND THE INPUT (a war bed: an army's detach waited 1,247
/// game hours in the outbox behind its army's motorization on the input queue, and the
/// motorization waited for the detach's lower tier; every later order of those armies waited
/// too: 93 breakthrough orders decided, none posted): an outbox order whose chain has an order on
/// the input cannot go before it, so it is no reason for the input to wait; the input runs the
/// blocker, and the waiting order's row names what it waits behind.
#[test]
fn an_order_waiting_behind_the_input_never_holds_the_input_order_it_waits_for() {
    let mut c = Core::new("t", None);
    c.last_speed = Some(4);
    c.speed.hour_ms.insert(4, 120.0);
    let motor = Order::new(
        "supply",
        "motor1",
        "hoi4_army_motorization",
        json!({"army": "Army 1", "level": 2}),
    );
    let detach = Order::new(
        "units",
        "det1",
        "hoi4_army_detach",
        json!({"army": "Army 1", "divisions": ["d1"]}),
    );
    // unmeasured cost: a long order; the detach waited long (its tier far below the motorization's)
    c.ui_queue = vec![(motor.clone(), 100)];
    c.outbox = vec![(detach.clone(), 60)];
    assert!(
        post_tier(&detach, 140 - 60) < post_tier(&motor, 40),
        "the detach is the lower tier"
    );
    let got = c.next_input(0.0, 140).map(|(o, _)| o.id);
    assert_eq!(
        got,
        Some("motor1".into()),
        "the input runs the order the detach waits behind"
    );
    // an urgent order of ANOTHER army still holds a long input order (it can post now)
    c.ui_queue = vec![(motor.clone(), 100)];
    c.outbox = vec![
        (detach.clone(), 60),
        (
            Order::new("units", "mv2", "hoi4_army_move", json!({"army": "Army 2"})),
            60,
        ),
    ];
    assert_eq!(
        c.next_input(0.0, 140).map(|(o, _)| o.id),
        None,
        "a free urgent order of another army goes first"
    );
    // the poster holds the detach behind the input order of its chain, and its row names it
    c.ui_queue = vec![(motor, 100)];
    c.outbox = vec![(detach.clone(), 60)];
    let b = c.input_blocker(&detach, 140).expect("blocker named");
    assert_eq!(b["id"], "motor1");
    assert_eq!(b["chain"], "army:Army 1");
    assert_eq!(b["waited_hours"], 40);
    assert!(
        c.take_outbox(140).is_empty(),
        "held behind its chain's input order"
    );
    assert_eq!(c.outbox.len(), 1, "it keeps its place");
}

/// NO TIER STARVES: under fresh urgent orders that fill every batch the poster takes, an
/// economy order is posted within its own kind's tolerance (its wait raises its tier past the
/// fresh orders), and a replaced order keeps its place and its first wait.
#[test]
fn a_low_tier_order_is_posted_within_its_tolerance_whatever_the_load_and_a_replaced_order_keeps_its_place(
) {
    let eco = Order::new(
        "factories",
        "eco",
        "hoi4_construction_add",
        json!({"state": 1}),
    );
    let tol = order_tolerance(&eco).1;
    let mut waits = BTreeMap::new();
    let mut queue: Vec<(Order, GameHour)> = vec![(eco.clone(), 0)];
    let mut posted_at = None;
    for now in 0..=tol {
        // two fresh urgent orders every hour, as many as the poster takes
        for k in 0..2 {
            queue.push((
                Order::new(
                    "units",
                    format!("m{now}_{k}"),
                    "hoi4_army_move",
                    json!({"army": format!("A{now}{k}")}),
                ),
                now,
            ));
        }
        let (batch, rest) = take_share(queue, now, &mut waits, Some(2));
        queue = rest;
        if batch.iter().any(|(o, _)| o.id == "eco") {
            posted_at = Some(now);
            break;
        }
    }
    let at = posted_at.expect("the economy order is posted");
    assert!(at <= tol, "posted at hour {at}, within its tolerance {tol}");
    // a replaced order keeps its place (the first decision hour's queue slot)
    let mut c = Core::new("t", None);
    let a1 = Order {
        objects: vec!["army:A".into()],
        ..Order::new("units", "a1", "hoi4_army_front", json!({"army": "A"}))
    };
    let b1 = Order {
        objects: vec!["army:B".into()],
        ..Order::new("units", "b1", "hoi4_army_front", json!({"army": "B"}))
    };
    c.enqueue(vec![a1.clone(), b1], 10);
    let a2 = Order {
        id: "a2".into(),
        ..a1
    };
    c.enqueue(vec![a2], 30);
    assert_eq!(
        c.outbox[0].0.id, "a2",
        "the newer decision takes the replaced one's place"
    );
    assert_eq!(
        c.outbox[0].1, 10,
        "and its first hour: its wait is not restarted"
    );
}

/// THE INPUT ROUTE IN A CHAIN (both Polish wars under the poster's schedules: 253 and 513 army
/// order breaks over 19 schedules, an order the batch's answer sent to the input route landing
/// after a younger order of its army posted in the same batch): an order whose tool's last answer
/// went to the input route, or is not known yet, keeps its army's younger orders out of the
/// batch; a tool known to run in process does not; other armies are not held.
#[test]
fn an_order_that_may_go_by_input_keeps_its_armys_younger_orders_out_of_the_batch() {
    let mk = |id: &str, tool: &str, army: &str, obj: &str| {
        let mut o = Order::new("units", id, tool, json!({"army": army}));
        o.objects = vec![obj.to_string()];
        o
    };
    let moto = mk(
        "u:100:moto",
        "hoi4_army_motorization",
        "Army 1",
        "army:Army 1",
    );
    let mv = mk("u:101:mv", "hoi4_army_move", "Army 1", "division:d1");
    let other = mk("u:101:other", "hoi4_army_move", "Army 2", "division:d9");
    let ids = |b: &[Order]| b.iter().map(|o| o.id.clone()).collect::<Vec<_>>();
    let mut c = Core::new("t", None);
    c.input_route.insert("hoi4_army_move".into(), false);
    c.outbox = vec![(moto.clone(), 100), (mv.clone(), 101), (other.clone(), 101)];
    // the motorization's route not known yet: UNKNOWN counts against
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    assert_eq!(
        sorted(ids(&c.take_outbox(101))),
        ["u:100:moto", "u:101:other"]
    );
    assert_eq!(
        c.outbox
            .iter()
            .map(|(o, _)| o.id.as_str())
            .collect::<Vec<_>>(),
        ["u:101:mv"]
    );
    let row = c
        .judge_records
        .iter()
        .find(|r| r["kind"] == "behind_input_route")
        .expect("row");
    assert_eq!(row["inputs"]["older"], "u:100:moto");
    assert!(
        row["inputs"]["older_route_input"].is_null(),
        "named unknown"
    );
    // learned from the answers: by input it bars, in process it does not
    for (route, want) in [
        (true, vec!["u:100:moto", "u:101:other"]),
        (false, vec!["u:100:moto", "u:101:mv", "u:101:other"]),
    ] {
        c.input_route.insert("hoi4_army_motorization".into(), route);
        c.outbox = vec![(moto.clone(), 100), (mv.clone(), 101), (other.clone(), 101)];
        c.ui_queue.clear();
        assert_eq!(
            sorted(ids(&c.take_outbox(101))),
            want,
            "route by input: {route}"
        );
    }
    // the answer teaches the route
    let mut c = Core::new("t", None);
    let ans = json!({"results": [{"id": "u:100:moto", "result": "refused", "code": "ui_route_only"}, {"id": "u:101:other", "result": "applied", "code": null}]});
    let alone = c.take_batch(vec![moto, other], 101, &ans, &mut SendReport::default());
    assert_eq!(alone.len(), 1);
    assert_eq!(c.input_route.get("hoi4_army_motorization"), Some(&true));
    assert_eq!(c.input_route.get("hoi4_army_move"), Some(&false));
}
