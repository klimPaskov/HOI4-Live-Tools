use super::*;
use crate::exec_core::{Expect, ExpectTest, Request};
use std::cell::RefCell;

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
            return Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": sections}));
        }
        if name == "hoi4_orders" {
            let results: Vec<Value> = args["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    let refused = o["args"]["refuse"] == json!(true);
                    json!({"id": o["id"], "tool": o["tool"],
                        "result": if refused { "refused" } else { "applied" },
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

/// A lane that sends one order per hour from its section, with what the test gives it.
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
    fn decide(&mut self, _: &Picture, _: &dyn Memory, _: &Value, out: &[Outcome], _: &[Assumption]) -> Decision {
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
    let mut o = Order::new("probe", "r1", "hoi4_research_start", json!({"slot": 1, "tech": "radio"}));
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
    core.add_lane(Box::new(Probe { order: Some(research_order("c1")), seen: vec![], request: None }));
    s.at(100, 3, json!({"research": {"slots": [{"tech": null}]}}));
    let rep = core.hour(&s, &plan, "L").unwrap().expect("a new hour");
    assert_eq!(rep.speed_order, None, "{:?}", rep.speed_reason);
    assert_eq!(rep.sent, 1);
    assert_eq!(s.sent("hoi4_research_start").len(), 1);
    // the same hour again: nothing decided, nothing sent
    assert!(core.hour(&s, &plan, "L").unwrap().is_none());
    assert_eq!(s.sent("hoi4_research_start").len(), 1);
    // the record names the choice
    let text = std::fs::read_to_string(&path).unwrap();
    let row: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(row["kind"], "choose");
    assert_eq!(row["chose"]["order"], "hoi4_research_start");
    assert_eq!(row["hour"], 100);
}

#[test]
fn an_order_is_judged_from_the_next_picture_and_never_left_pending() {
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Probe { order: Some(research_order("c1")), seen: vec![], request: None }));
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
    core.add_lane(Box::new(Probe { order: Some(once), seen: vec![], request: None }));
    s.at(200, 3, json!({"research": {"slots": [{"tech": null}]}}));
    core.hour(&s, &json!({}), "L").unwrap();
    core.lanes.clear();
    let probe = Probe { order: None, seen: vec![], request: None };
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
    core.add_lane(Box::new(Probe { order: Some(o), seen: vec![], request: None }));
    for h in 300..305 {
        s.at(h, 3, json!({"research": {"slots": [{"tech": null}]}}));
        core.hour(&s, &json!({}), "L").unwrap();
    }
    assert_eq!(s.sent("hoi4_research_start").len(), 1, "one send, then held by its cause");
}

#[test]
fn a_request_unanswered_by_its_deadline_runs_its_default() {
    let s = server(vec![]);
    let mut core = Core::new("t", None);
    let mut d = Order::new("probe", "ev1", "hoi4_event_choose", json!({"event": "e.1", "option": 0}));
    d.cause = "event:e.1".into();
    core.add_lane(Box::new(Probe {
        order: None,
        seen: vec![],
        request: Some(Request { key: "e.1".into(), answerer: "model".into(), deadline: 405, default: d }),
    }));
    s.at(400, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert!(s.sent("hoi4_event_choose").is_empty());
    s.at(405, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert_eq!(s.sent("hoi4_event_choose").len(), 1, "the default runs at the deadline");
    s.at(406, 3, json!({"research": {}}));
    core.hour(&s, &json!({}), "L").unwrap();
    assert_eq!(s.sent("hoi4_event_choose").len(), 1, "once");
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
    // the game at the plan's ceiling (game speed 4): no clock write in this scenario
    core.mem.insert("intent:guard:FRA".into(), json!(1000));
    s.at(1000, 3, json!({"armies": {"armies": []}}));
    let rep = core.hour(&s, &json!({"speed": {"max": 4}}), "L").unwrap().unwrap();
    let sent = s.sent("hoi4_army_front");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["args"]["army"], "1. Armee");
    assert!(s.sent("hoi4_army_plan").is_empty(), "a guard draws the line, it does not attack");
    assert!(rep.faults.is_empty());
    let limit = guard_limit(Some(1));
    s.at(1000 + limit + 1, 3, json!({"armies": {"armies": []}}));
    let rep = core.hour(&s, &json!({"speed": {"max": 4}}), "L").unwrap().unwrap();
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

/// A live 1939 declaration bed at the top speed: a game hour of about 70 ms, a core cycle of about 750 ms, 2,147
/// hours missed while orders waited. Under that pressure the writer picks the fastest speed whose
/// measured (or, below it, doubled) game hour holds a core cycle, says both figures, and returns
/// to the top when the queue drains.
#[test]
fn the_speed_under_pressure_is_derived_from_the_cycle_and_the_game_hour() {
    let t0 = Instant::now();
    let mut p = SpeedPolicy::default();
    for h in 0..30 {
        p.observe(h, Some(4), false, 700.0, t0 + std::time::Duration::from_millis(h as u64 * 70));
    }
    p.cycle_ms = 750.0;
    let w = p.want(40, Some(4), false, Some("12 game hours went by unseen while 9 orders waited".into()), false, Instant::now());
    // 70 ms at 4, 140 at 3, 280 at 2, 560 at 1, 1120 at 0: the fastest holding 750 ms is 0
    assert_eq!(w, Some(json!({"speed": 0})), "{}", p.last_reason);
    assert!(p.last_reason.contains("750") && p.last_reason.contains("1120"), "{}", p.last_reason);
    p.cycle_ms = 200.0;
    // a faster cycle while orders still wait: the speed it fits (280 ms at speed 2 holds 200)
    assert_eq!(p.want(50, Some(0), false, None, false, Instant::now()), Some(json!({"speed": 2})), "{}", p.last_reason);
    p.clear();
    assert_eq!(p.want(60, Some(2), false, None, false, Instant::now()), Some(json!({"speed": 4})), "the queue drained: the top");
}

/// The clock's answer as the live bed's `hoi4_time` gave it (its calls log, request
/// c3083604): internal speed 0 (the game's slowest), NOT paused. The core read it as a pause,
/// ordered nine resumes and never a speed; the bed crawled at speed 1.
const LIVE_TIME_SLOWEST: &str = r#"{"date": {"day": 14, "display_hour": 12, "month": 8, "raw": 60791051, "text": "1939.08.14.12", "year": 1939}, "paused": false, "read": true, "speed": 0}"#;
const LIVE_TIME_PAUSED: &str = r#"{"date": {"day": 14, "display_hour": 12, "month": 8, "raw": 60791051, "text": "1939.08.14.12", "year": 1939}, "paused": true, "read": true, "speed": 0}"#;

#[test]
fn the_speed_is_the_top_unless_war_work_waits_then_one_step_down_and_back() {
    let now = Instant::now();
    let clock = |body: &str| clock_of(&serde_json::from_str::<Value>(body).unwrap());
    let mut p = SpeedPolicy::default();
    // the live answer at the slowest speed, running: the first hour orders the top (internal 4)
    let (s0, paused) = clock(LIVE_TIME_SLOWEST);
    assert!(!paused);
    assert_eq!(p.want(0, s0, paused, None, false, now), Some(json!({"speed": 4})), "{}", p.last_reason);
    // a peaceful month at the top with spare hours (hours missed, nothing due): it stays there
    for h in 1..(30 * 24) {
        p.count(Some(4), false, 2);
        assert_eq!(p.want(h * 2, Some(4), false, None, false, now), None, "hour {h}");
    }
    assert!(p.hours_at["speed 5"] >= 1400, "{:?}", p.hours_at);
    // war, an hour unseen while unit orders waited: one step down, only one
    let w = p.want(2000, Some(4), false, Some("2 hours unseen, 3 orders waited".into()), false, now);
    assert_eq!(w, Some(json!({"speed": 3})));
    assert!(p.last_reason.contains("orders waited"), "{}", p.last_reason);
    assert_eq!(p.want(2003, Some(3), false, Some("again".into()), false, now), None, "never two steps");
    // the orders judged: back to the top at once
    p.clear();
    assert_eq!(p.want(2004, Some(3), false, None, false, now), Some(json!({"speed": 4})));
    // the live paused answer: the speed writer never orders over a pause (the core's pause
    // watch undoes only a pause our own order made)
    let (s1, paused1) = clock(LIVE_TIME_PAUSED);
    let mut q = SpeedPolicy::default();
    assert_eq!(q.want(10, s1, paused1, None, false, now), None);
    let later = now + std::time::Duration::from_secs(3600);
    assert_eq!(q.want(10, s1, paused1, None, true, later), None, "marked: stands");
    assert_eq!(q.want(10, s1, paused1, None, false, later), None, "unmarked: stands too");
}

#[test]
fn a_method_is_offered_only_with_its_capabilities_proven() {
    let none = Support::default();
    assert!(none.offered("pockets").is_ok(), "no table read: offered, the record says so");
    assert!(none.offered("teleport").is_err(), "an undeclared method never runs");
    let s = Support::from_value(&json!({"proven": ["army_front", "front_plan"]}));
    assert!(s.offered("border_guard").is_ok());
    let why = s.offered("pockets").unwrap_err();
    assert!(why.contains("army_offensive"), "{why}");
    assert_eq!(s.table().as_array().unwrap().len(), METHODS.len());
}

/// The core owns the loop (CONTRACT "the core owns the loop"): the old tick blocks for 10 s of wall
/// time while 60 game hours pass; the core, on its own thread beside it, still takes every hour's
/// picture, judges the last hour's order from the snapshot's verdicts and sends one batch each hour.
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
        batches: AtomicUsize,
        verdicts: Mutex<Vec<Value>>,
        /// wall ms each hoi4_orders call blocks (the module's settle wait)
        settle_ms: u64,
    }
    impl Clocked {
        fn hour(&self) -> GameHour {
            1_000 + (self.start.elapsed().as_millis() as u64 / self.ms_per_hour) as GameHour
        }
    }
    impl Tools for Clocked {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let h = self.hour();
            match name {
                "hoi4_snapshot" => {
                    let v = std::mem::take(&mut *self.verdicts.lock().unwrap());
                    Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": {
                        "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                        "research": {"counter": h, "changed": true, "body": {"slots": []}},
                        "orders": {"counter": h, "changed": true, "body": {"verdicts": v}}}}))
                }
                "hoi4_orders" => {
                    std::thread::sleep(std::time::Duration::from_millis(self.settle_ms));
                    self.batches.fetch_add(1, Ordering::Relaxed);
                    let mut rows = Vec::new();
                    for o in args["orders"].as_array().unwrap() {
                        self.verdicts.lock().unwrap().push(json!({"id": o["id"], "result": "applied"}));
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
        fn decide(&mut self, p: &Picture, _: &dyn Memory, _: &Value, out: &[Outcome], _: &[Assumption]) -> Decision {
            self.judged.fetch_add(out.iter().filter(|o| o.result == Result_::Applied).count(), Ordering::Relaxed);
            let mut o = Order::new("hourly", format!("h{}", p.hour), "hoi4_research_start", json!({"slot": 1}));
            o.objects = vec![format!("slot:{}", p.hour)];
            o.cause = format!("hour {}", p.hour);
            Decision { orders: vec![o], ..Default::default() }
        }
    }
    let game = Clocked { start: Instant::now(), ms_per_hour: 10_000 / 60, batches: AtomicUsize::new(0), verdicts: Mutex::new(Vec::new()), settle_ms };
    let judged = std::sync::Arc::new(AtomicUsize::new(0));
    let key = std::path::PathBuf::from("/beside/plan.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.speed.max = 4;
    core.add_lane(Box::new(Hourly { judged: judged.clone() }));
    cores.lock().unwrap().insert(key.clone(), core);
    let stop = AtomicBool::new(false);
    let plan = || Some(json!({}));
    let poll = PollSignal { every: std::time::Duration::from_millis(20) };
    let hours = std::thread::scope(|sc| {
        let t = sc.spawn(|| run_beside(&cores, &key, &game, &plan, "L", &poll, &stop));
        // the old tick: one call that blocks for 10 s
        std::thread::sleep(std::time::Duration::from_secs(10));
        let at_stop = game.hour();
        stop.store(true, Ordering::Relaxed);
        (t.join().unwrap(), at_stop)
    });
    let (hours, at_stop) = hours;
    // the hours that passed while the core ran (a post still in the poster ends after the stop)
    let passed = (at_stop - 1_000) as usize;
    eprintln!("[beside] {passed} game hours passed, {hours} core hours, {} batches, {} judged applied",
        game.batches.load(Ordering::Relaxed), judged.load(Ordering::Relaxed));
    assert!(passed >= 59, "{passed}");
    assert!(hours + 1 >= passed, "the core ran every hour: {hours} of {passed}");
    if settle_ms == 0 {
        assert!(game.batches.load(Ordering::Relaxed) + 1 >= hours, "one batch an hour");
        assert!(judged.load(Ordering::Relaxed) + 3 >= hours, "every order judged within two hours");
    } else {
        assert!(game.batches.load(Ordering::Relaxed) >= 2, "the poster ran the batches");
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
            return Ok(json!({"receipt": {"status": "Verified", "detail": {"speed": self.speed.get()}}}));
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
        game: crate::platform::Identity { pid: 123, start_ticks: "5".into(), exe: "/fixture".into(), uid: 1000 },
        campaign: "fixture-generation".into(),
        player: "GER".into(),
    };
    let mut authority = crate::input_lease::InputAuthority::new("core".into(), epoch.clone()).unwrap();
    let token = "a".repeat(32);
    authority.acquire("core", token.clone(), 300, &epoch).unwrap();
    let c = RealClock { inner: server(vec![]), authority, epoch, busy: std::cell::Cell::new(busy),
        speed: std::cell::Cell::new(0), writes: RefCell::new(Vec::new()) };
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
    let e = crate::launch::macos::clock_request(json!({"speed": 4, "request_id": "x"}).as_object().unwrap()).unwrap_err();
    assert_eq!(e.message, "lease_token must be a string");
    // the write is one call: a busy controller is waited for in the controller's queue inside
    // the tool (crate::controller_queue), never by retries here; an input_busy answer is the
    // queue's deadline passed, asked again the next hour (below)
    let (c, lease) = real_clock(0);
    let mut core = Core::new("run", None);
    let plan = json!({});
    c.inner.at(100, 0, json!({}));
    let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
    assert_eq!(rep.speed_verdict.as_ref().map(|v| v["ok"].clone()), Some(json!(true)), "{:?}", rep.speed_verdict);
    assert_eq!(c.writes.borrow().len(), 1, "one call, taken");
    assert_eq!(c.speed.get(), 4);
    // busy longer than the hour's wait: refused this hour, asked again EVERY hour with a fault
    let (c, lease) = real_clock(1000);
    let mut core = Core::new("run", None);
    for h in 0..3 {
        c.inner.at(200 + h, 0, json!({}));
        let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
        assert_eq!(rep.speed_verdict.as_ref().map(|v| v["code"].clone()), Some(json!("input_busy")), "hour {h}");
        assert!(rep.faults.iter().any(|f| f.starts_with("speed_unwritten")), "hour {h}: {:?}", rep.faults);
    }
    // the controller frees: the next hour's write is taken and the fault ends
    c.busy.set(0);
    c.inner.at(203, 0, json!({}));
    let rep = core.hour(&c, &plan, &lease).unwrap().expect("an hour");
    assert_eq!(rep.speed_verdict.as_ref().map(|v| v["ok"].clone()), Some(json!(true)));
    assert!(!rep.faults.iter().any(|f| f.starts_with("speed_unwritten")), "{:?}", rep.faults);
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
    assert!(core.speed.cycle_ms < 100.0, "the sleeps between hours are the game's, not the core's: {}", core.speed.cycle_ms);
}

/// Live war start: the run call ended while the poster still held a slow post; its answer went to
/// a dropped channel and the orders stayed in flight for good, so every pool's lane waited for a
/// verdict that never came (the same 51 orders at each of 15 stops). The answer that comes after
/// the stop is taken, the rest end never_ran, and nothing stays in flight across calls.
#[test]
fn orders_in_flight_when_the_run_call_ends_get_an_outcome() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    struct Slow {
        hour: AtomicUsize,
        posted: AtomicUsize,
    }
    impl Tools for Slow {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let h = self.hour.fetch_add(1, Ordering::Relaxed) as GameHour / 4 + 1_000;
            match name {
                "hoi4_snapshot" => Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": {
                    "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                    "research": {"counter": h, "changed": true, "body": {"slots": []}}}})),
                "hoi4_orders" => {
                    // the old tick holds the game: the post answers only after the call's stop
                    std::thread::sleep(std::time::Duration::from_millis(400));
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
        fn decide(&mut self, p: &Picture, _: &dyn Memory, _: &Value, out: &[Outcome], _: &[Assumption]) -> Decision {
            self.seen.lock().unwrap().extend(out.iter().cloned());
            if self.sent {
                return Decision::default();
            }
            self.sent = true;
            let mut o = Order::new("research", format!("r{}", p.hour), "hoi4_research_start", json!({"slot": 0}));
            o.objects = vec!["slot:research:0".into()];
            o.cause = "c".into();
            Decision { orders: vec![o], ..Default::default() }
        }
    }
    let game = Slow { hour: AtomicUsize::new(0), posted: AtomicUsize::new(0) };
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let key = std::path::PathBuf::from("/beside/stop.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Once { sent: false, seen: seen.clone() }));
    cores.lock().unwrap().insert(key.clone(), core);
    let stop = AtomicBool::new(false);
    let plan = || Some(json!({}));
    let poll = PollSignal { every: std::time::Duration::from_millis(20) };
    std::thread::scope(|sc| {
        let t = sc.spawn(|| run_beside(&cores, &key, &game, &plan, "L", &poll, &stop));
        // the call ends while the post is in the poster's hands
        std::thread::sleep(std::time::Duration::from_millis(150));
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    });
    assert_eq!(game.posted.load(Ordering::Relaxed), 1, "the post in hand finished");
    let mut guard = cores.lock().unwrap();
    let c = guard.get_mut(&key).unwrap();
    assert!(c.in_flight.is_empty(), "nothing stays in flight across calls");
    // the next call's first hour hands the lane the post's answer
    drop(guard);
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let t = sc.spawn(|| run_beside(&cores, &key, &game, &plan, "L", &poll, &stop));
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
    });
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|o| o.tool == "hoi4_research_start" && matches!(o.result, Result_::Refused(_) | Result_::Diverged(_))), "{seen:?}");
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
    assert!(try_with_input(|| ()).is_none(), "busy: the writer does not wait");
    go_tx.send(()).unwrap();
    t.join().unwrap();
    assert_eq!(with_input(|| 1), 1, "released");
    assert!(is_input_call("hoi4_train", &json!({"lease_token": "L"})));
    assert!(!is_input_call("hoi4_orders", &json!({"lease_token": "L"})), "in-process batches never take it");
    assert!(!is_input_call("hoi4_time", &json!({"lease_token": "L"})), "a clock read never takes it");
    assert!(!is_input_call("hoi4_time", &json!({"lease_token": "L", "speed": 2})), "a clock write is the module's post, never the input lane");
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
                    Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": {
                        "clock": {"counter": h, "changed": true, "body": {"speed": 5, "paused": false}},
                        "research": {"counter": h, "changed": true, "body": {"slots": []}}}}))
                }
                "hoi4_orders" => {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    // every second post fails as a whole (the route broke under it)
                    if self.posts.fetch_add(1, Ordering::Relaxed) % 2 == 1 {
                        return Err(Error::new("post_failed", "the route broke"));
                    }
                    let rows: Vec<Value> = args["orders"].as_array().unwrap().iter()
                        .map(|o| if o["tool"] == "hoi4_test_input" {
                            json!({"id": o["id"], "result": "refused", "code": "ui_route_only"})
                        } else {
                            json!({"id": o["id"], "result": "applied", "code": null})
                        }).collect();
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
        fn decide(&mut self, p: &Picture, _: &dyn Memory, _: &Value, out: &[Outcome], _: &[Assumption]) -> Decision {
            self.seen.lock().unwrap().extend(out.iter().cloned());
            let mut orders = Vec::new();
            for tool in ["hoi4_research_start", "hoi4_test_input", "hoi4_test_input"] {
                self.n += 1;
                let mut o = Order::new("research", format!("o{}:{}", self.n, p.hour), tool, json!({"slot": self.n}));
                o.objects = vec![format!("slot:research:{}", self.n)];
                o.cause = format!("c{}", self.n);
                self.sent.lock().unwrap().push(o.id.clone());
                orders.push(o);
            }
            Decision { orders, ..Default::default() }
        }
    }
    let game = Game { hour: AtomicUsize::new(0), posts: AtomicUsize::new(0), inputs: AtomicUsize::new(0) };
    let sent = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let key = std::path::PathBuf::from("/core/invariant.json");
    let cores = Mutex::new(std::collections::HashMap::new());
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(Sender { n: 0, sent: sent.clone(), seen: seen.clone() }));
    cores.lock().unwrap().insert(key.clone(), core);
    let plan = || Some(json!({}));
    let lease = || Some("L".to_string());
    let poll = PollSignal { every: std::time::Duration::from_millis(15) };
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
        assert!(c.in_flight.is_empty(), "nothing in flight across calls: {:?}", c.in_flight.keys().collect::<Vec<_>>());
        assert!(c.ui_queue.is_empty(), "no input order queued across calls");
        assert!(c.input_running.is_none(), "no input order running across calls");
    }
    assert!(game.inputs.load(Ordering::Relaxed) >= 1, "the worker ran input orders");
    assert!(game.posts.load(Ordering::Relaxed) >= 2, "a post failed");
    let guard = cores.lock().unwrap();
    let c = guard.get(&key).unwrap();
    let mut answered: std::collections::BTreeSet<String> = seen.lock().unwrap().iter().map(|o| o.id.clone()).collect();
    answered.extend(c.outcomes.values().flatten().map(|o| o.id.clone()));
    // waiting for the next picture's verdict (judged, or never_seen after its pictures)
    answered.extend(c.pending.iter().map(|s| s.order.id.clone()));
    let sent = sent.lock().unwrap();
    let lost: Vec<&String> = sent.iter().filter(|id| !answered.contains(*id)).collect();
    assert!(lost.is_empty(), "{} of {} orders left without an outcome: {lost:?}", lost.len(), sent.len());
    // the stop's never-ran outcomes are there for the lane to decide again
    let never_ran = seen.lock().unwrap().iter().chain(c.outcomes.values().flatten())
        .filter(|o| matches!(&o.result, Result_::Diverged(d) if d.starts_with("never_ran"))).count();
    eprintln!("sent {} never_ran {never_ran} inputs {} posts {}", sent.len(), game.inputs.load(Ordering::Relaxed), game.posts.load(Ordering::Relaxed));
}

/// WHILE AN OPERATION RUNS THE SPEED IS JUDGED BY WHAT DELAY COSTS, ONE STEP AT A TIME: a single
/// game hour of waiting work unseen in a day passes; a second steps down one speed; a game day
/// with none steps up one; hours missed while nothing waits never count.
#[test]
fn while_an_operation_runs_the_speed_steps_by_unseen_hours_of_waiting_work() {
    let t0 = Instant::now();
    let mut p = SpeedPolicy { operation: Some("op_poland".into()), ..Default::default() };
    // at the top, hours missed while nothing waits: stays
    for h in 0..30 {
        p.war_miss = false;
        assert_eq!(p.want(h, Some(4), false, None, false, t0), None, "hour {h}");
    }
    // one hour of waiting work unseen: passes
    p.war_miss = true;
    assert_eq!(p.want(30, Some(4), false, None, false, t0), None, "a single slow hour passes");
    p.war_miss = false;
    assert_eq!(p.want(31, Some(4), false, None, false, t0), None);
    // a second in the same game day: one step down, never two
    p.war_miss = true;
    assert_eq!(p.want(32, Some(4), false, None, false, t0), Some(json!({"speed": 3})), "{}", p.last_reason);
    assert!(p.last_reason.contains("unseen"), "{}", p.last_reason);
    p.war_miss = false;
    for h in 33..(32 + DAY) {
        assert_eq!(p.want(h, Some(3), false, None, false, t0), None, "hour {h}");
    }
    // a whole game day without one: one step up
    assert_eq!(p.want(32 + DAY, Some(3), false, None, false, t0), Some(json!({"speed": 4})), "{}", p.last_reason);
}

/// THE LIVE BED'S HOURS (the hosted core's 30 war days: 877 core hours, 138 ms at the median,
/// one spike a day, the game hour 50 ms at the top, 212 at the fourth, 2.7 s at the slowest; the
/// bed took 26.4 s of wall per game day, 579 of 1,118 hours at the slowest speed): the policy,
/// run over the same core hours, stays at the top and the fourth and takes a small part of that
/// wall.
#[test]
fn the_war_speed_over_the_live_beds_core_hours_takes_a_fraction_of_its_wall() {
    let f: Value = serde_json::from_str(include_str!("exec_units/fixtures/war_hours_1939.json")).unwrap();
    let hour_ms = |v: u8| match v { 4 => 50.0, 3 => 212.0, 2 => 424.0, 1 => 1350.0, _ => 2700.0 };
    // the policy over one bed's core hours: (wall s per game day, game hours by speed, hours
    // missed while work waited)
    let run = |rows: &Vec<Value>, operation: bool| {
        let t0 = Instant::now();
        let mut p = SpeedPolicy { operation: operation.then(|| "op_poland".to_string()), at_war: true, ..Default::default() };
        let (mut v, mut hour, mut wall, mut missed) = (4u8, 0i64, 0.0f64, 0u32);
        let mut at: BTreeMap<u8, i64> = BTreeMap::new();
        for r in rows {
            let (c, waiting) = (r[0].as_f64().unwrap(), r[1] == 1);
            let hv = hour_ms(v);
            let adv = if c <= hv { 1 } else { (c / hv).ceil() as i64 };
            wall += c.max(hv);
            hour += adv;
            *at.entry(v).or_default() += adv;
            p.war_miss = adv > 1 && waiting;
            missed += u32::from(p.war_miss);
            if let Some(w) = p.want(hour, Some(v), false, None, false, t0) {
                v = w["speed"].as_u64().unwrap() as u8;
            }
        }
        (wall / 1000.0 / (hour as f64 / 24.0), at, missed)
    };
    let (per_day, at, missed) = run(f["rows"].as_array().unwrap(), true);
    eprintln!("[war speed] first bed: {per_day:.1} s of wall per game day, hours by speed {at:?}, {missed} hours missed with work waiting");
    let bed = f["wall_s_per_game_day"].as_f64().unwrap();
    assert!(per_day < bed / 3.0, "{per_day:.1} s per day against the bed's {bed}");
    assert!(at.get(&0).copied().unwrap_or(0) == 0, "never the slowest: {at:?}");
    // the second bed (no army group, so no operation named: the war alone holds the rule; live it
    // missed 267 hours with work waiting at the top 97% of the war)
    let (per_day, at, missed) = run(f["second"]["rows"].as_array().unwrap(), false);
    let live = f["second"]["missed_with_work"].as_u64().unwrap() as u32;
    eprintln!("[war speed] second bed: {per_day:.1} s of wall per game day, hours by speed {at:?}, {missed} hours missed with work waiting (live {live})");
    assert!(missed * 3 < live, "{missed} missed hours with work waiting against the live {live}");
    assert!(at.get(&0).copied().unwrap_or(0) == 0, "never the slowest: {at:?}");
}

/// An hour's length is measured only from an interval that ran wholly at one speed.
#[test]
fn an_interval_that_changed_speed_inside_it_is_not_measured() {
    let t0 = Instant::now();
    let ms = |m: u64| t0 + std::time::Duration::from_millis(m);
    let mut p = SpeedPolicy::default();
    p.observe(0, Some(0), false, 0.0, ms(0));
    p.observe(1, Some(0), false, 0.0, ms(2700));
    // the speed changed to 1 between the reads: 1,000 ms booked to nothing
    p.observe(2, Some(1), false, 0.0, ms(3700));
    p.observe(3, Some(1), false, 0.0, ms(5050));
    assert_eq!(p.hour_ms_at(0).map(|x| x.round()), Some(2700.0));
    assert_eq!(p.hour_ms_at(1).map(|x| x.round()), Some(1350.0), "only the whole interval at speed 1");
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
    assert_eq!(p.hours_at.get("paused").copied().unwrap_or(0), 0, "{:?}", p.hours_at);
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
    assert!(!clock_read_back(&ok, Some(4)), "the game shows another speed");
    let paused = json!({"receipt": {"status": "Verified"}, "route": "module", "clock": {"speed": 3, "paused": true}});
    assert!(!clock_read_back(&paused, Some(3)), "a speed write on a paused game is not taken");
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
    let o = Order::new("units", "u:1:x", "hoi4_army_offensive", json!({"army": "Army Group 1", "state_id": 10}));
    let row = json!({"id": "u:1:x", "tool": "hoi4_army_offensive", "result": "pending",
        "receipt": {"result": "already_attached", "standing": {"offensive": 10, "front": 7, "divisions": 74, "states": [10]}}});
    assert!(!core.take_result(o, 1, &row, true), "final, not pending");
    assert!(core.pending.is_empty());
    assert!(core.outcomes["units"].iter().any(|x| matches!(x.result, Result_::Applied)));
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
            let orders: Vec<String> = left_paused(r[0].as_str().unwrap(), r[1].as_bool().unwrap(), before, after).into_iter().collect();
            let now = t0 + std::time::Duration::from_secs(2 * i as u64);
            acts.push((i, r[0].as_str().unwrap().to_string(), w.look(0, after == Some(true), &orders, None, grace, now, &mut recs, &mut faults)));
        }
        (recs, faults, acts)
    };
    let run = |rows: &Value| run_with(rows, None);
    let (recs, faults, acts) = run(&f["save"]);
    let save = acts.iter().position(|(_, t, _)| t == "hoi4_save").expect("the save row");
    assert_eq!(acts[save].2, PauseAct::Unpause(1), "the save's own look unpauses");
    assert!(acts[..save].iter().all(|a| a.2 == PauseAct::Nothing), "nothing before it");
    assert_eq!(acts[save + 1].2, PauseAct::Unpause(2), "asked again at the next look while it reads paused");
    assert!(recs.iter().any(|r| r["kind"] == "pause_ours" && r["cause"] == "hoi4_save"));
    assert!(faults.iter().any(|f| f == "pause_by_our_order:hoi4_save"), "{faults:?}");
    assert!(faults.iter().any(|f| f.starts_with("pause_not_undone:hoi4_save")), "{faults:?}");
    // (the host's own pause before the save, with no order of ours: left alone, one row)
    assert!(recs.iter().filter(|r| r["kind"] == "paused_by_someone_else").count() <= 1);
    let (recs, faults, acts) = run(&f["someone_else"]);
    assert!(acts.iter().all(|a| a.2 == PauseAct::Nothing), "never unpaused");
    assert_eq!(recs.iter().filter(|r| r["kind"] == "paused_by_someone_else").count(), 1, "{recs:?}");
    assert!(faults.is_empty());
    // UNATTENDED (the plan's speed.alone): the same host pause is undone after the grace, with a
    // fault; never before it
    let (recs, faults, acts) = run_with(&f["save"], Some(45));
    let first = acts.iter().position(|a| a.2 != PauseAct::Nothing).unwrap();
    assert!(first < acts.iter().position(|(_, t, _)| t == "hoi4_save").unwrap(), "the host pause before the save: undone after the grace");
    assert!(first as u64 * 2 >= 45, "not before the grace: look {first}");
    assert!(recs.iter().any(|r| r["kind"] == "pause_unexplained_undone"));
    assert!(faults.iter().any(|f| f.starts_with("pause_unexplained_undone")), "{faults:?}");
    // a window open at the pause: the game's own; unpaused at once with its row
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, t0, &mut r, &mut fl);
    assert_eq!(w.look(1, true, &[], Some("an event"), None, t0, &mut r, &mut fl), PauseAct::Unpause(1));
    assert!(r.iter().any(|x| x["kind"] == "pause_by_open_window"));
    // the clock running again ends either kind with a row
    let mut w = PauseWatch::default();
    let (mut r, mut fl) = (Vec::new(), Vec::new());
    w.look(0, false, &[], None, None, t0, &mut r, &mut fl);
    assert_eq!(w.look(1, true, &["hoi4_save".into()], None, None, t0, &mut r, &mut fl), PauseAct::Unpause(1));
    assert_eq!(w.look(2, false, &[], None, None, t0, &mut r, &mut fl), PauseAct::Nothing);
    assert!(r.iter().any(|x| x["kind"] == "pause_undone" && x["tries"] == 1));
}

/// THE OLD TICK'S WAITING WORK SETS A CEILING, ONE STEP AT A TIME, over a recorded war bed's
/// cadence rows (the tick's runs and its lanes a game day without a turn, by game hour, from the
/// hosted core's 30 war days, where the speed stood at the top for 2,173 of 2,789 hours): each
/// fault row becomes the waiting fact's `lanes_without_turn` at its hour, each day row a fact with
/// nothing waiting. The ceiling steps down one a game day while lanes starve, never two in a day,
/// names the lanes, and goes again one step a clean day until the top; no fact, no ceiling; a
/// paused game gets no speed write.
#[test]
fn the_tick_s_waiting_work_steps_the_speed_down_one_a_day_over_recorded_cadence_rows() {
    // (hour offset from the first row, lanes a game day without a turn; 0 = a day row, runs only)
    const ROWS: [(i64, usize); 33] = [
        (0, 12), (29, 12), (69, 52), (116, 52), (149, 52), (188, 52), (224, 52), (309, 52), (961, 52), (1106, 52),
        (1253, 52), (1355, 52), (1456, 52), (1568, 52), (1726, 52), (1844, 52), (1971, 52), (1995, 2), (2006, 2),
        (2032, 52), (2073, 0), (2075, 52), (2101, 26), (2130, 52), (2215, 24), (2220, 6), (2244, 2), (2271, 2),
        (2294, 2), (2316, 1), (2341, 1), (2400, 0), (2424, 0),
    ];
    assert!(tick_wait(None, 10).is_none(), "no fact: the tick is not hosted, nothing waits");
    assert!(tick_wait(Some(&json!({"hour": 0, "waiting": false})), 10).is_none());
    assert!(tick_wait(Some(&json!({"hour": 0, "waiting": false})), DAY).is_some(), "a fact a game day old: no lane had a turn");
    assert!(tick_wait(Some(&json!({"hour": 0, "waiting": true, "order_due": true, "steps": ["research"]})), 1).unwrap().contains("research"));
    let t0 = Instant::now();
    let mut p = SpeedPolicy { at_war: true, ..Default::default() };
    let (mut speed, mut top_hours, mut fact) = (4u8, 0u32, None::<Value>);
    let mut downs: Vec<GameHour> = Vec::new();
    let end = ROWS[ROWS.len() - 1].0 + 6 * DAY;
    for h in 0..end {
        if let Some((_, n)) = ROWS.iter().find(|(at, _)| *at == h) {
            let lanes: Vec<String> = (0..*n).map(|i| format!("lane{i}")).collect();
            fact = Some(json!({"hour": h, "waiting": false, "order_due": false, "lanes_without_turn": lanes}));
        }
        // after the last row the tick runs every hour with nothing waiting
        if h > ROWS[ROWS.len() - 1].0 {
            fact = Some(json!({"hour": h, "waiting": false}));
        }
        p.tick_wait = tick_wait(fact.as_ref(), h);
        if let Some(w) = p.want(h, Some(speed), false, None, false, t0) {
            let v = w["speed"].as_u64().unwrap() as u8;
            if v < speed {
                downs.push(h);
                assert!(p.last_reason.contains("lanes") || p.last_reason.contains("tick"), "{}", p.last_reason);
            }
            speed = v;
        }
        if speed == 4 && h <= ROWS[ROWS.len() - 1].0 {
            top_hours += 1;
        }
    }
    eprintln!("[tick ceiling] top {top_hours} of {} hours; steps down at {downs:?}; end speed {speed}", ROWS[ROWS.len() - 1].0);
    assert!(!downs.is_empty() && downs[0] == 0, "the first starved fact steps down at once");
    assert!(downs.windows(2).all(|w| w[1] - w[0] >= DAY), "never two steps down in a game day: {downs:?}");
    assert!(top_hours < 100, "the top no longer stands while lanes starve: {top_hours}");
    assert_eq!(speed, 4, "clean game days bring it back to the top");
    assert!(p.tick_cap.is_none(), "the ceiling goes at the top");
    // a paused game gets no speed write, ceiling or not
    p.tick_wait = Some("lanes".into());
    assert_eq!(p.want(end + 1, Some(4), true, None, false, t0), None);
}

/// THE SHARED INPUT TAKES UNIT ORDERS AND EVENT ANSWERS FIRST within an hour, the rest in the order
/// queued; and a refusal that never reached the game is never held for its cause by the core's
/// same-cause rule (the live bed's chain: an officer-corps order held the controller, both group
/// fronts were refused input_busy, then held "for the same cause" four months).
#[test]
fn the_input_takes_unit_orders_first_and_a_busy_route_is_never_held_for_its_cause() {
    let econ = Order::new("tick", "a", "hoi4_officer_corps_set", json!({}));
    let front = Order::new("units", "b", "hoi4_army_front", json!({"army": "Army Group 1"}));
    let event = Order::new("events", "c", "hoi4_event_choose", json!({}));
    let mut q = [econ.clone(), front.clone(), event.clone()];
    q.sort_by_key(input_rank);
    assert_eq!(q.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["b", "c", "a"]);
    let mut ledger = crate::exec_rules::Ledger::default();
    let mut f = front.clone();
    f.cause = "op:group_front".into();
    let pic = Picture { hour: 10, ..Default::default() };
    let rules: Vec<Box<dyn Rule>> = vec![Box::new(crate::exec_rules::UnchangedCause)];
    ledger.record(&f, &Outcome { id: "b".into(), lane: "units", tool: f.tool.clone(), hour: 10, result: Result_::Pending });
    ledger.record(&f, &Outcome { id: "b".into(), lane: "units", tool: f.tool.clone(), hour: 10, result: Result_::Refused("input_busy".into()) });
    let (ok, no) = check_all(vec![f.clone()], &pic, &ledger, &rules);
    assert!(no.is_empty() && ok.len() == 1, "{no:?}");
    // the game's own refusal still holds the cause
    ledger.record(&f, &Outcome { id: "b".into(), lane: "units", tool: f.tool.clone(), hour: 11, result: Result_::Refused("action_not_applied".into()) });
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
    for (tool, rank) in [("hoi4_army_front", 0u8), ("hoi4_production_add", 1), ("hoi4_time", 1)] {
        let (tx, rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _t = GATE.turn("hoi4_officer_corps_set", Priority::Economy, Instant::now() + std::time::Duration::from_secs(1)).unwrap();
            tx.send(()).unwrap();
            std::thread::sleep(hold);
        });
        rx.recv().unwrap();
        let tools = Queued { calls: AtomicUsize::new(0) };
        let t = Instant::now();
        let out = if tool == "hoi4_time" { write_clock(&tools, &json!({"speed": 3})) } else { call_waiting_route(&tools, tool, &json!({}), rank) };
        let took = t.elapsed();
        holder.join().unwrap();
        assert!(out.is_ok(), "{tool}: {out:?}");
        assert_eq!(tools.calls.load(Ordering::SeqCst), 1, "{tool}: one call, no retry");
        let p = if rank == 0 { Priority::Urgent } else { Priority::Economy };
        assert!(took + std::time::Duration::from_millis(50) >= hold && took < p.default_wait(), "{tool}: served after the holder, inside the deadline: {took:?}");
    }
}
