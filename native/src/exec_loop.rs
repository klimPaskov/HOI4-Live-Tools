//! The executor core loop (CONTRACT.md "executor core interface", draft 0): driven by
//! the hour signal (a picture whose game hour is new), never by a wall timer. Each new hour:
//!
//! 1. one picture (`hoi4_snapshot` with the held counters, or one read a section where the server
//!    has none), plus the extra reads the lanes declare, each made once;
//! 2. the orders still pending are judged from this picture (`Expect`), never re-sent; an order
//!    unseen after [`UNSEEN_PICTURES`] newer pictures is `Diverged("never_seen")`;
//! 3. every due lane decides (pure: no tool call, no sleep, no model wait); requests whose deadline
//!    passed unanswered run their default order;
//! 4. the stop-gap guard answers `intent:guard:<TAG>` while no units lane is registered;
//! 5. one order per object (`resolve_objects`), every invariant (`exec_rules::check_all`, the one
//!    place orders are checked), then ONE batch out (`hoi4_orders`, or one call an order where the
//!    server has none);
//! 6. a decision record for every choice, refusal and hold (`RUN/decisions.jsonl`);
//! 7. the speed policy: the fastest speed at which every game hour is captured, decided and
//!    ordered, lowered on measured lag ([`SpeedPolicy`]).
//!
//! Orders return at once; their effect is judged from the next picture.

use crate::error::{Error, Result};
use crate::exec_core::{
    resolve_objects, Assumption, Decision, Lane, Memory, Order, Outcome, Picture, PictureBuilder,
    Result_,
};
use crate::exec_rules::{check_all, rules, Ledger, Rule};
use crate::plan_run::{GameHour, Tools};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

/// Newer pictures an order with an expectation may stay unseen before it is judged diverged: one
/// picture for the game to take the order, one more for the image to carry it.
pub const UNSEEN_PICTURES: u32 = 2;

const DAY: GameHour = 24;

/// An order sent and not yet judged.
#[derive(Clone, Debug)]
struct Sent {
    order: Order,
    /// the hour it was sent (in the never_seen outcome's text)
    hour: GameHour,
    pictures: u32,
    /// sent in a batch: its verdict comes in the snapshot's `orders` section
    batched: bool,
}

/// What one hour of the loop did, with its measured parts (FUNDAMENTALS v2: latency by layer).
#[derive(Clone, Debug, Default)]
pub struct HourReport {
    pub hour: GameHour,
    /// game hours since the previous picture (more than 1: hours went by unseen)
    pub advanced: GameHour,
    /// game hours that went by with no core turn (advanced - 1 after the first picture)
    pub hours_missed: GameHour,
    /// orders with no in-process route queued for the slow path (the input's owner)
    pub queued: usize,
    pub picture_ms: f64,
    /// where the picture's milliseconds went: the snapshot call, the server's own parts (capture,
    /// per section) and each extra read
    pub picture_parts: Value,
    pub decide_ms: f64,
    pub send_ms: f64,
    pub total_ms: f64,
    pub lanes_run: Vec<&'static str>,
    /// orders the order tool gave a receipt for (a result row in the batch answer, or the tool's
    /// own answer when sent alone): an order without one is not counted as sent
    pub sent: usize,
    /// of those, sent alone because the batch has no in-process route for their kind
    pub alone: usize,
    /// orders that went out and came back with no receipt (each also a fault row)
    pub unreceipted: usize,
    pub refused: usize,
    pub deferred: usize,
    pub judged: usize,
    /// orders whose receipt was already final at the post (the tool read the game back at once):
    /// they get no verdict in a later picture, so `judged` does not count them
    pub settled_at_send: usize,
    pub speed_order: Option<u8>,
    pub faults: Vec<String>,
}

impl HourReport {
    pub fn json(&self) -> Value {
        json!({"hour": self.hour, "advanced": self.advanced, "hours_missed": self.hours_missed, "queued": self.queued,
            "ms": {"picture": self.picture_ms, "picture_parts": self.picture_parts, "decide": self.decide_ms, "send": self.send_ms, "total": self.total_ms},
            "lanes": self.lanes_run, "sent": self.sent, "alone": self.alone, "unreceipted": self.unreceipted,
            "refused": self.refused, "deferred": self.deferred,
            "judged": self.judged, "settled_at_send": self.settled_at_send, "speed_order": self.speed_order, "faults": self.faults})
    }
}

/// The speed policy ("as fast as possible always"): the highest speed at which
/// every game hour is fully captured, decided and ordered; lower only on measured lag.
///
/// Measured: the wall milliseconds a game hour lasts at each speed seen, and the loop's own
/// milliseconds an hour. Lag = an hour that went by unseen (the picture advanced by more than one
/// hour). One lagged hour in the window steps the speed down at once; a full window (one game day)
/// with no lag and the loop's slowest hour fitting inside the next speed's hour steps it up. A speed
/// never measured is assumed to halve the hour of the one below it (stated, replaced by the
/// measurement as soon as it runs there).
#[derive(Clone, Debug)]
pub struct SpeedPolicy {
    pub max: u8,
    hour_ms: BTreeMap<u8, f64>,
    loop_ms: VecDeque<f64>,
    lagged: VecDeque<bool>,
    last_change: Option<GameHour>,
    last_seen: Option<(GameHour, Instant)>,
    /// the speed the policy last asked for and why (for the decision record)
    pub last_reason: String,
}

impl Default for SpeedPolicy {
    fn default() -> Self {
        Self {
            max: 5,
            hour_ms: BTreeMap::new(),
            loop_ms: VecDeque::new(),
            lagged: VecDeque::new(),
            last_change: None,
            last_seen: None,
            last_reason: String::new(),
        }
    }
}

impl SpeedPolicy {
    /// The window: one game day of hours.
    pub const WINDOW: usize = DAY as usize;

    /// Feeds one picture: its hour, the game speed and pause, the loop's milliseconds for the
    /// previous hour. `now` is the wall clock of the picture.
    pub fn observe(
        &mut self,
        hour: GameHour,
        speed: Option<u8>,
        paused: bool,
        loop_ms: f64,
        now: Instant,
    ) {
        if let (Some((h0, t0)), Some(s), false) = (self.last_seen, speed, paused) {
            if hour > h0 {
                let per = now.duration_since(t0).as_secs_f64() * 1000.0 / (hour - h0) as f64;
                let e = self.hour_ms.entry(s).or_insert(per);
                *e = 0.8 * *e + 0.2 * per;
                self.lagged.push_back(hour - h0 > 1);
                self.loop_ms.push_back(loop_ms);
                while self.lagged.len() > Self::WINDOW {
                    self.lagged.pop_front();
                }
                while self.loop_ms.len() > Self::WINDOW {
                    self.loop_ms.pop_front();
                }
            }
        }
        if paused {
            self.last_seen = None;
        } else {
            self.last_seen = Some((hour, now));
        }
    }

    /// The wall milliseconds of one game hour at `speed`: measured, or half the measured speed
    /// below it.
    pub fn hour_ms_at(&self, speed: u8) -> Option<f64> {
        if let Some(v) = self.hour_ms.get(&speed) {
            return Some(*v);
        }
        let (s, v) = self.hour_ms.range(..speed).next_back()?;
        Some(v / f64::from(1u32 << (speed - s).min(8)))
    }

    /// The speed to ask for, if any change: down at once on a lagged hour, up after a clean full
    /// window whose slowest loop fits inside the next speed's hour.
    pub fn want(&mut self, hour: GameHour, speed: Option<u8>, paused: bool) -> Option<u8> {
        let s = speed?;
        if paused || s == 0 {
            return None;
        }
        let since_change = self.last_change.map_or(GameHour::MAX, |c| hour.saturating_sub(c));
        if self.lagged.iter().rev().take(Self::WINDOW).any(|l| *l) && s > 1 {
            self.last_change = Some(hour);
            self.lagged.clear();
            self.loop_ms.clear();
            self.last_reason = "an hour went by unseen: one speed down".into();
            return Some(s - 1);
        }
        if s >= self.max
            || self.lagged.len() < Self::WINDOW
            || since_change < Self::WINDOW as GameHour
        {
            return None;
        }
        let slowest = self.loop_ms.iter().copied().fold(0.0, f64::max);
        let next = self.hour_ms_at(s + 1)?;
        if slowest < next {
            self.last_change = Some(hour);
            self.lagged.clear();
            self.loop_ms.clear();
            self.last_reason = format!(
                "a clean game day; slowest hour {slowest:.0} ms fits speed {}'s {next:.0} ms",
                s + 1
            );
            return Some(s + 1);
        }
        None
    }
}

/// Method -> the capabilities it needs (methods declare their support). A method
/// is offered only when every capability it needs is proven in a battery bed; with no table read
/// every method is offered and the record says so.
pub const METHODS: &[(&str, &[&str])] = &[
    ("pockets", &["army_front", "army_offensive", "army_plan_execute", "encirclement_candidates"]),
    ("sea_landing", &["naval_invasion", "fleet_mission", "port_control"]),
    ("paradrop", &["paradrop", "air_superiority", "transport_planes"]),
    ("rail", &["railway_build", "supply_read"]),
    ("structure", &["army_create", "army_assign", "army_merge", "field_marshal_assign"]),
    ("border_guard", &["army_front", "front_plan"]),
    ("declaration", &["war_goal_justify", "declare_war", "war_risk"]),
    ("volunteers", &["send_volunteers"]),
    ("lend_lease", &["lend_lease"]),
    ("trade", &["trade_buy", "trade_cancel"]),
    ("designs", &["design_create", "design_options"]),
];

/// The capabilities proven in battery beds (`{"proven": [...]}`), read once per run.
#[derive(Clone, Debug, Default)]
pub struct Support {
    proven: Option<BTreeSet<String>>,
}

impl Support {
    pub fn from_value(v: &Value) -> Self {
        Self {
            proven: v["proven"].as_array().map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            }),
        }
    }
    /// Ok when the method may be used; Err names what is unproven. A method missing from the
    /// table is not offered (nothing undeclared runs in a campaign).
    pub fn offered(&self, method: &str) -> std::result::Result<(), String> {
        let Some(need) = METHODS.iter().find(|m| m.0 == method).map(|m| m.1) else {
            return Err(format!("method {method} declares no support"));
        };
        let Some(proven) = &self.proven else {
            return Ok(());
        };
        let missing: Vec<&str> = need
            .iter()
            .copied()
            .filter(|c| !proven.contains(*c))
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!("unproven: {}", missing.join(", ")))
        }
    }
    pub fn table(&self) -> Value {
        json!(METHODS
            .iter()
            .map(|(m, need)| json!({"method": m, "needs": need,
                "offered": self.offered(m).is_ok(),
                "why": self.offered(m).err()}))
            .collect::<Vec<_>>())
    }
}

/// The game hours a guard intent may stand unanswered: the march of the nearest free army (its
/// hops to the border, two days a hop: a foot army crosses about one state in one to two days)
/// plus two days to draw the line and settle. With no army known, two days (the fault is then
/// "no army", and it should surface fast).
pub fn guard_limit(hops: Option<u64>) -> GameHour {
    hops.map_or(2 * DAY, |h| (h as GameHour) * 2 * DAY + 2 * DAY)
}

/// The hour signal: what wakes the loop. The module's producer pushes hour, day, pause, resume and
/// speed events to the runtime's ring and posts its semaphore, so nothing polls; a runtime without
/// it (an older module, Linux, Windows, tests) polls the picture: each picture names its own hour,
/// and the loop decides only on a new one.
pub trait HourSignal {
    /// Blocks until the game hour moves on or `timeout` passes; the new hour when one came.
    fn wait(&self, timeout: std::time::Duration) -> Option<GameHour>;
}

/// The polling stand-in: sleeps `every`, then lets the loop read the picture (which knows the hour).
pub struct PollSignal {
    pub every: std::time::Duration,
}

impl HourSignal for PollSignal {
    fn wait(&self, timeout: std::time::Duration) -> Option<GameHour> {
        std::thread::sleep(self.every.min(timeout));
        None
    }
}

/// The core on its own thread beside the old tick (CONTRACT "the core owns the loop"): woken by
/// the hour signal, it takes the lock only for its own hour. `key` names the core in the map (a
/// turn with none registered yet does nothing). Returns the hours it ran.
pub fn run_beside(
    cores: &std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Core>>,
    key: &std::path::Path,
    tools: &(dyn Tools + Sync),
    plan: &(dyn Fn() -> Option<Value> + Sync),
    lease: &str,
    signal: &dyn HourSignal,
    stop: &std::sync::atomic::AtomicBool,
) -> usize {
    let mut hours = 0;
    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
        let _ = signal.wait(std::time::Duration::from_millis(100));
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let Some(plan) = plan() else { continue };
        let mut guard = cores.lock().unwrap_or_else(|e| e.into_inner());
        let Some(c) = guard.get_mut(key) else { continue };
        c.beside = true;
        match c.hour(tools, &plan, lease) {
            Ok(Some(rep)) => {
                hours += 1;
                eprintln!("[core] {}", rep.json());
            }
            Ok(None) => {}
            Err(e) => eprintln!("[core] {}", json!({"error": e.code, "message": e.message})),
        }
    }
    hours
}

/// Runs the loop until `stop` says so: each signal (or poll) one `Core::hour`. Returns the reports.
pub fn run_hours(
    core: &mut Core,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    signal: &dyn HourSignal,
    stop: &dyn Fn(usize) -> bool,
) -> Result<Vec<HourReport>> {
    let mut out = Vec::new();
    let mut turns = 0;
    while !stop(turns) {
        turns += 1;
        if let Some(rep) = core.hour(tools, plan, lease)? {
            out.push(rep);
        }
        signal.wait(std::time::Duration::from_secs(1));
    }
    Ok(out)
}

/// A verdict row of the snapshot's `orders` section as an outcome (None: still pending).
fn verdict(v: &Value) -> Option<Result_> {
    let code = v["code"].as_str().unwrap_or("").to_string();
    match v["result"].as_str() {
        Some("applied") => Some(Result_::Applied),
        Some("refused") => Some(Result_::Refused(code)),
        Some("diverged") => Some(Result_::Diverged(code)),
        Some("never_ran") => Some(Result_::Diverged("never_ran".into())),
        _ => None,
    }
}

/// What one send gave back: receipts, how many went alone, and the orders without a receipt.
#[derive(Default)]
struct SendReport {
    receipts: usize,
    /// receipts that were already final (applied or refused at the post): no verdict follows
    settled: usize,
    /// receipts refused (or diverged) at the post
    refused: usize,
    alone: usize,
    queued: usize,
    missing: Vec<(String, String)>,
}

/// The core.
pub struct Core {
    /// the run's id, prefix of every request_id
    pub run: String,
    builder: PictureBuilder,
    lanes: Vec<Box<dyn Lane>>,
    rules: Vec<Box<dyn Rule>>,
    pub ledger: Ledger,
    pub mem: BTreeMap<String, Value>,
    pending: Vec<Sent>,
    outcomes: BTreeMap<&'static str, Vec<Outcome>>,
    last_hour: Option<GameHour>,
    last_loop_ms: f64,
    record: Option<PathBuf>,
    pub speed: SpeedPolicy,
    pub support: Support,
    /// the server answered `hoi4_orders` (None: not tried yet)
    batch: Option<bool>,
    /// on its own thread beside the old tick: orders with no in-process route are queued for the
    /// slow path instead of sent alone (they need the input, which the slow path owns)
    pub beside: bool,
    ui_queue: Vec<(Order, GameHour)>,
    /// orders judged from same-hour pictures since the last hour's report
    judged_between: usize,
    /// orders whose receipt was final at the send: the server hands their result over once more
    /// in the orders section (`at_send: true`), where they are judged and recorded
    settled: BTreeMap<String, (Order, Result_, GameHour)>,
    /// verdict records of the judging (written with the hour's records)
    judge_records: Vec<Value>,
}

impl Core {
    pub fn new(run: impl Into<String>, record: Option<PathBuf>) -> Self {
        Self {
            run: run.into(),
            builder: PictureBuilder::default(),
            lanes: Vec::new(),
            rules: rules(),
            ledger: Ledger::default(),
            mem: BTreeMap::new(),
            pending: Vec::new(),
            outcomes: BTreeMap::new(),
            last_hour: None,
            last_loop_ms: 0.0,
            record,
            speed: SpeedPolicy::default(),
            support: Support::default(),
            batch: None,
            beside: false,
            ui_queue: Vec::new(),
            judged_between: 0,
            settled: BTreeMap::new(),
            judge_records: Vec::new(),
        }
    }

    pub fn add_lane(&mut self, lane: Box<dyn Lane>) {
        self.lanes.push(lane);
    }

    pub fn has_lane(&self, name: &str) -> bool {
        self.lanes.iter().any(|l| l.name() == name)
    }

    fn sections(&self) -> BTreeSet<String> {
        let mut s: BTreeSet<String> = self
            .lanes
            .iter()
            .flat_map(|l| l.sections().iter().map(|x| x.to_string()))
            .collect();
        s.insert("clock".into());
        // the verdicts of batch orders come in this section, each delivered once: a picture
        // without it loses them (the live 1939 bed judged nothing)
        s.insert("orders".into());
        if self.guards().next().is_some() {
            s.insert("armies".into());
        }
        s
    }

    fn guards(&self) -> impl Iterator<Item = (String, GameHour)> + '_ {
        self.mem
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix("intent:guard:")?.to_string(), v.as_i64()?)))
    }

    /// One turn of the hour signal: Ok(None) when the game hour has not moved since the last
    /// picture (nothing to decide), else the hour's report.
    pub fn hour(&mut self, tools: &dyn Tools, plan: &Value, lease: &str) -> Result<Option<HourReport>> {
        let began = Instant::now();
        let mut pic = self.builder.build(tools, &self.sections(), &[])?;
        if pic.hour == 0 || self.last_hour == Some(pic.hour) {
            // the server hands each verdict over once: a picture of the same hour still carries
            // them (a poll between hours took them and they were lost)
            let n = self.judge(&pic, false).0;
            self.judged_between += n;
            return Ok(None);
        }
        let mut rep = HourReport {
            hour: pic.hour,
            advanced: self.last_hour.map_or(1, |h| pic.hour.saturating_sub(h)),
            ..Default::default()
        };
        rep.hours_missed = (rep.advanced - 1).max(0);
        let (speed, paused) = clock_speed(&pic);
        self.speed
            .observe(pic.hour, speed, paused, self.last_loop_ms, began);
        // extra reads: every lane's (and the guard's), each made once
        let mut extra: Vec<(String, Value)> = Vec::new();
        for l in &self.lanes {
            for e in l.extra_reads(&pic, &self.mem) {
                if !extra.contains(&e) {
                    extra.push(e);
                }
            }
        }
        let guarding = !self.has_lane("units");
        if guarding {
            for (tag, _) in self.guards() {
                let e = ("hoi4_front_plan".to_string(), json!({"enemy": [tag]}));
                if !extra.contains(&e) {
                    extra.push(e);
                }
            }
        }
        let snapshot_ms = began.elapsed().as_secs_f64() * 1000.0;
        let mut extra_ms = serde_json::Map::new();
        for (tool, args) in &extra {
            let key = crate::exec_core::extra_key(tool, args);
            let t = Instant::now();
            if let Ok(body) = tools.call(tool, args) {
                pic.extra.insert(key, std::sync::Arc::new(body));
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let e = extra_ms.entry(tool.clone()).or_insert(json!(0.0));
            *e = json!(e.as_f64().unwrap_or(0.0) + ms);
        }
        rep.picture_ms = began.elapsed().as_secs_f64() * 1000.0;
        rep.picture_parts = json!({"snapshot": snapshot_ms, "server": pic.server_ms, "extra": extra_ms});
        let (judged, unanswered) = self.judge(&pic, true);
        rep.judged = judged + std::mem::take(&mut self.judged_between);
        for (tool, id, since) in unanswered {
            // an order that went out and in two newer pictures had neither a verdict nor a sign in
            // the picture: nothing reached the game, or nothing reports it
            let key = format!("fault:order_unanswered:{tool}");
            self.mem.insert(key, json!({"order": id, "since": since, "hour": pic.hour}));
            rep.faults.push(format!("order_unanswered:{tool}:{id}"));
        }

        // decide
        let t = Instant::now();
        let mut orders: Vec<Order> = Vec::new();
        let mut records: Vec<Value> = std::mem::take(&mut self.judge_records);
        let mem_view = self.mem.clone();
        for l in self.lanes.iter_mut() {
            if !l.due(&pic, &mem_view) {
                continue;
            }
            let outcomes = self.outcomes.remove(l.name()).unwrap_or_default();
            let broken: Vec<Assumption> = Vec::new();
            let Decision {
                orders: o,
                writes,
                requests,
                records: lane_records,
            } = l.decide(&pic, &mem_view, plan, &outcomes, &broken);
            let unix_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            for mut r in lane_records {
                if let Some(m) = r.as_object_mut() {
                    m.insert("v".into(), json!(1));
                    m.insert("hour".into(), json!(pic.hour));
                    m.insert("picture".into(), json!(pic.generation));
                    m.insert("unix_ms".into(), json!(unix_ms));
                    m.entry("by").or_insert_with(|| json!(format!("lane:{}", l.name())));
                }
                records.push(r);
            }
            rep.lanes_run.push(l.name());
            orders.extend(o);
            for w in writes {
                self.mem.insert(w.key, w.value);
            }
            for r in requests {
                let key = format!("request:{}", r.key);
                if let std::collections::btree_map::Entry::Vacant(slot) = self.mem.entry(key) {
                    records.push(record(&pic, &format!("lane:{}", r.default.lane), "ask",
                        Some(&r.default), &format!("asks {} by hour {}", r.answerer, r.deadline), None));
                    slot.insert(
                        json!({"deadline": r.deadline, "answerer": r.answerer,
                            "default": {"lane": r.default.lane, "id": r.default.id, "tool": r.default.tool,
                                "args": r.default.args, "objects": r.default.objects, "cause": r.default.cause}}),
                    );
                }
            }
        }
        orders.extend(self.due_defaults(&pic));
        if guarding {
            let (o, faults) = self.guard_orders(&pic);
            orders.extend(o);
            rep.faults.extend(faults);
        }
        rep.decide_ms = t.elapsed().as_secs_f64() * 1000.0;

        // one order per object, every invariant
        let (orders, deferred) = resolve_objects(orders);
        let (orders, mut refused) = check_all(orders, &pic, &self.ledger, &self.rules);
        // the running budget of the batch: the game checks every order against the pools as
        // they stood before the batch, so the core keeps the sum
        let (orders, over) = crate::exec_rules::fit_batch(orders, &pic);
        refused.extend(over);
        for (o, why) in &deferred {
            records.push(record(&pic, &format!("lane:{}", o.lane), "hold", Some(o), why, None));
            self.outcome(o, pic.hour, Result_::Deferred(why.clone()));
        }
        for (o, why) in &refused {
            let (name, rest) = why.split_once(": ").unwrap_or((why, ""));
            let sub = rest.split_once("; first: ").map(|x| x.1.to_string());
            records.push(record(&pic, &format!("rule:{name}"), "refuse", Some(o), rest,
                Some(json!({"name": name, "substitute": sub}))));
            // a rule's refusal goes back to the lane, not into the ledger: only the game's
            // answers hold an order by its cause (a held order would otherwise hold itself)
            let out = Outcome { id: o.id.clone(), lane: o.lane, tool: o.tool.clone(), hour: pic.hour,
                result: Result_::Refused(name.to_string()) };
            self.outcomes.entry(o.lane).or_default().push(out);
        }
        rep.deferred = deferred.len();
        rep.refused = refused.len();

        // speed: an order like any other, from the core
        let mut orders = orders;
        if let Some(want) = self.speed.want(pic.hour, speed, paused) {
            let mut o = Order::new("core", "speed", "hoi4_time", json!({"speed": want}));
            o.objects = vec!["game:speed".into()];
            o.cause = format!("speed:{want}");
            orders.push(o);
            rep.speed_order = Some(want);
        }
        for o in &orders {
            let why = if o.lane == "core" && o.id == "speed" {
                self.speed.last_reason.clone()
            } else {
                o.cause.clone()
            };
            records.push(record(&pic, &format!("lane:{}", o.lane), "choose", Some(o), &why, None));
        }
        self.write_records(&records);

        // one batch out
        let t = Instant::now();
        if !orders.is_empty() {
            let s = self.send(tools, lease, pic.hour, orders)?;
            rep.sent = s.receipts;
            rep.settled_at_send = s.settled;
            // the row's refusals: the core's rules' and the game's at the post
            rep.refused += s.refused;
            rep.alone = s.alone;
            rep.queued = s.queued;
            rep.unreceipted = s.missing.len();
            for (tool, id) in s.missing {
                self.mem.insert(format!("fault:no_receipt:{tool}"), json!({"order": id, "hour": pic.hour}));
                rep.faults.push(format!("no_receipt:{tool}:{id}"));
            }
        }
        rep.send_ms = t.elapsed().as_secs_f64() * 1000.0;
        self.last_hour = Some(pic.hour);
        rep.total_ms = began.elapsed().as_secs_f64() * 1000.0;
        self.last_loop_ms = rep.total_ms;
        Ok(Some(rep))
    }

    fn outcome(&mut self, o: &Order, hour: GameHour, result: Result_) {
        let out = Outcome {
            id: o.id.clone(),
            lane: o.lane,
            tool: o.tool.clone(),
            hour,
            result,
        };
        // pending is recorded too: an order is never re-sent while the game has not shown it
        if !matches!(out.result, Result_::Deferred(_)) {
            self.ledger.record(o, &out);
        }
        self.outcomes.entry(o.lane).or_default().push(out);
    }

    /// Judges the pending orders from the picture: first the order tool's own verdicts (the
    /// snapshot's `orders` section: applied, refused, diverged, never_ran), then the order's
    /// expected effect, then `never_seen` after [`UNSEEN_PICTURES`] newer pictures. Returns how
    /// many got a terminal outcome, and the orders that ended with neither a verdict nor a sign.
    fn judge(&mut self, pic: &Picture, new_hour: bool) -> (usize, Vec<(String, String, GameHour)>) {
        let verdicts: BTreeMap<String, Value> = pic
            .get("orders")
            .map(|b| b["verdicts"].as_array().cloned().unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| Some((v["id"].as_str()?.to_string(), v)))
            .collect();
        let mut keep = Vec::new();
        let mut n = 0;
        let mut unanswered = Vec::new();
        // results final at the send, handed over once in the orders section: judged now (the
        // outcome was taken at the send; the verdict is counted and recorded)
        for (id, v) in &verdicts {
            if v["at_send"] != json!(true) {
                continue;
            }
            if let Some((o, r, _)) = self.settled.remove(id) {
                n += 1;
                let verdict = v["result"].as_str().unwrap_or("").to_string();
                let mut rec = record(pic, &format!("lane:{}", o.lane), "verdict", Some(&o),
                    &format!("{verdict} at the send{}", v["code"].as_str().map(|c| format!(" ({c})")).unwrap_or_default()), None);
                rec["verdict"] = json!({"result": verdict, "code": v["code"], "tool": o.tool, "at_send": true,
                    "outcome": format!("{r:?}")});
                self.judge_records.push(rec);
            }
        }
        for mut s in std::mem::take(&mut self.pending) {
            if !new_hour {
                // between hours only the verdicts count (no picture of a new hour was seen)
                if let Some(r) = verdicts.get(&s.order.id).and_then(verdict) {
                    self.outcome(&s.order, pic.hour, r);
                    n += 1;
                } else {
                    keep.push(s);
                }
                continue;
            }
            s.pictures += 1;
            if let Some(v) = verdicts.get(&s.order.id) {
                let code = v["code"].as_str().unwrap_or("").to_string();
                let r = match v["result"].as_str() {
                    Some("applied") => Some(Result_::Applied),
                    Some("refused") => Some(Result_::Refused(code)),
                    Some("diverged") => Some(Result_::Diverged(code)),
                    Some("never_ran") => Some(Result_::Diverged("never_ran".into())),
                    _ => None,
                };
                if let Some(r) = r {
                    let mut rec = record(pic, &format!("lane:{}", s.order.lane), "verdict", Some(&s.order),
                        &format!("{} on a newer picture", v["result"].as_str().unwrap_or("")), None);
                    rec["verdict"] = json!({"result": v["result"], "code": v["code"], "tool": s.order.tool, "at_send": false});
                    self.judge_records.push(rec);
                    self.outcome(&s.order, pic.hour, r);
                    n += 1;
                    continue;
                }
            }
            let seen = s.order.expect.as_ref().and_then(|e| e.holds(pic));
            match seen {
                Some(true) => {
                    self.outcome(&s.order, pic.hour, Result_::Applied);
                    n += 1;
                }
                _ if s.pictures >= UNSEEN_PICTURES => {
                    if s.batched || s.order.expect.is_some() {
                        unanswered.push((s.order.tool.clone(), s.order.id.clone(), s.hour));
                    }
                    self.outcome(&s.order, pic.hour, Result_::Diverged(format!("never_seen since {}", s.hour)));
                    n += 1;
                }
                _ => keep.push(s),
            }
        }
        self.pending = keep;
        (n, unanswered)
    }

    /// The default orders of requests whose deadline passed unanswered (an answer is the memory
    /// row `answer:<key>`).
    fn due_defaults(&mut self, pic: &Picture) -> Vec<Order> {
        let due: Vec<String> = self
            .mem
            .iter()
            .filter_map(|(k, v)| {
                let key = k.strip_prefix("request:")?;
                let d = v["deadline"].as_i64()?;
                (pic.hour >= d && !self.mem.contains_key(&format!("answer:{key}")))
                    .then(|| key.to_string())
            })
            .collect();
        let mut out = Vec::new();
        for key in due {
            let Some(v) = self.mem.remove(&format!("request:{key}")) else {
                continue;
            };
            let d = &v["default"];
            let lane = self
                .lanes
                .iter()
                .map(|l| l.name())
                .find(|n| Some(*n) == d["lane"].as_str())
                .unwrap_or("core");
            let mut o = Order::new(lane, d["id"].as_str().unwrap_or(&key), d["tool"].as_str().unwrap_or(""), d["args"].clone());
            o.objects = d["objects"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            o.cause = format!("default:{key}");
            out.push(o);
        }
        out
    }

    /// The stop-gap answer to `intent:guard:<TAG>` until the units lane owns it: the armies the
    /// front plan assigns to a hold front that is short front the border (its own
    /// `hoi4_army_front` calls); armies an operation or the units layer holds
    /// (`intent:army:<name>` in memory) are left alone. A guard older than [`guard_limit`] is a
    /// fault row `guard_unanswered:<TAG>`.
    fn guard_orders(&mut self, pic: &Picture) -> (Vec<Order>, Vec<String>) {
        let mut orders = Vec::new();
        let mut faults = Vec::new();
        let guards: Vec<(String, GameHour)> = self.guards().collect();
        for (tag, since) in guards {
            let Some(fp) = pic.extra("hoi4_front_plan", &json!({"enemy": [tag.clone()]})) else {
                continue;
            };
            let mut short = 0u64;
            let mut hops: Option<u64> = None;
            for f in fp["fronts"].as_array().into_iter().flatten() {
                if f["role"] != "hold" {
                    continue;
                }
                let missing = f["divisions"]["missing"].as_u64().unwrap_or(0);
                short += missing;
                if missing == 0 {
                    continue;
                }
                for a in f["armies_here"].as_array().into_iter().flatten() {
                    if let Some(h) = a["hops_to_border"].as_u64() {
                        hops = Some(hops.map_or(h, |x| x.max(h)));
                    }
                }
                for c in f["suggested_calls"].as_array().into_iter().flatten() {
                    if c["tool"] != "hoi4_army_front" {
                        continue;
                    }
                    let Some(army) = c["args"]["army"].as_str() else {
                        continue;
                    };
                    if self.mem.contains_key(&format!("intent:army:{army}")) {
                        continue;
                    }
                    let mut o = Order::new("core", format!("guard:{tag}:{army}"), "hoi4_army_front", c["args"].clone());
                    o.objects = vec![format!("army:{army}")];
                    o.cause = format!("guard:{tag}:{}:{missing}", f["front"].as_str().unwrap_or(""));
                    o.facts = vec!["armies".into()];
                    // below any operation's order on the same army
                    o.value = 1.0;
                    orders.push(o);
                }
            }
            if short == 0 {
                self.mem.remove(&format!("intent:guard:{tag}"));
                continue;
            }
            let limit = guard_limit(hops);
            if pic.hour.saturating_sub(since) > limit {
                let key = format!("fault:guard_unanswered:{tag}");
                self.mem
                    .entry(key)
                    .or_insert_with(|| json!({"since": since, "limit_hours": limit, "missing": short}));
                faults.push(format!("guard_unanswered:{tag}"));
            }
        }
        (orders, faults)
    }

    /// One batch out; orders the batch has no in-process route for (`ui_route_only`) go alone
    /// through their own tool in the same hour. Every order needs a receipt: a result row or its
    /// tool's answer; one without is not counted as sent and is reported.
    fn send(&mut self, tools: &dyn Tools, lease: &str, hour: GameHour, orders: Vec<Order>) -> Result<SendReport> {
        let rid = format!("{}:{hour}", self.run);
        let mut rep = SendReport::default();
        let mut alone: Vec<Order> = Vec::new();
        if self.batch != Some(false) {
            let list: Vec<Value> = orders
                .iter()
                .map(|o| json!({"id": o.id, "tool": o.tool, "args": o.args}))
                .collect();
            match tools.call(
                "hoi4_orders",
                &json!({"orders": list, "lease_token": lease, "request_id": rid}),
            ) {
                Ok(ans) => {
                    self.batch = Some(true);
                    let by_id: BTreeMap<String, Value> = ans["results"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|r| Some((r["id"].as_str()?.to_string(), r.clone())))
                        .collect();
                    for o in orders {
                        match by_id.get(&o.id) {
                            Some(r) if r["code"] == "ui_route_only" => alone.push(o),
                            Some(r) => {
                                rep.receipts += 1;
                                let r = r.clone();
                                if matches!(r["result"].as_str(), Some("refused") | Some("diverged")) {
                                    rep.refused += 1;
                                }
                                if !self.take_result(o, hour, &r, true) {
                                    rep.settled += 1;
                                }
                            }
                            None => {
                                rep.missing.push((o.tool.clone(), o.id.clone()));
                                self.outcome(&o, hour, Result_::Diverged("no_receipt".into()));
                            }
                        }
                    }
                }
                Err(e) if e.code == "unknown_tool" || e.code == "not_available" => {
                    self.batch = Some(false);
                    alone = orders;
                }
                Err(e) => return Err(e),
            }
        } else {
            alone = orders;
        }
        if self.beside {
            rep.queued = alone.len();
            self.ui_queue.extend(alone.into_iter().map(|o| (o, hour)));
            return Ok(rep);
        }
        for o in alone {
            let mut args = o.args.clone();
            if let Some(m) = args.as_object_mut() {
                m.insert("lease_token".into(), json!(lease));
                m.insert("request_id".into(), json!(format!("{rid}:{}", o.id)));
            }
            let answer = tools.call(&o.tool, &args);
            let r = self.receipt_of(&o, answer);
            rep.receipts += 1;
            rep.alone += 1;
            if matches!(r["result"].as_str(), Some("refused") | Some("diverged")) {
                rep.refused += 1;
            }
            if !self.take_result(o, hour, &r, false) {
                rep.settled += 1;
            }
        }
        Ok(rep)
    }

    /// The receipt's result; true when the order now waits for a verdict or a sign.
    fn take_result(&mut self, o: Order, hour: GameHour, r: &Value, batched: bool) -> bool {
        let code = r["code"].as_str().unwrap_or("").to_string();
        let final_now = match r["result"].as_str() {
            Some("refused") => Some(Result_::Refused(code)),
            Some("diverged") => Some(Result_::Diverged(code)),
            Some("applied") if o.expect.is_none() => Some(Result_::Applied),
            _ => None,
        };
        if let Some(res) = final_now {
            self.outcome(&o, hour, res.clone());
            // the server hands it over once more (at_send); an old one never handed over is dropped
            self.settled.retain(|_, (_, _, h)| hour - *h < 48);
            self.settled.insert(o.id.clone(), (o, res, hour));
            return false;
        }
        match r["result"].as_str() {
            Some("applied") | Some("pending") => {
                self.outcome(&o, hour, Result_::Pending);
                self.pending.push(Sent { order: o, hour, pictures: 0, batched });
                return true;
            }
            _ => self.outcome(&o, hour, Result_::Diverged("no_result".into())),
        }
        false
    }

    fn write_records(&self, records: &[Value]) {
        let Some(path) = &self.record else { return };
        if records.is_empty() {
            return;
        }
        let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
            return;
        };
        let mut buf = String::new();
        for r in records {
            buf.push_str(&r.to_string());
            buf.push('\n');
        }
        let _ = f.write_all(buf.as_bytes());
    }

    /// Orders still waiting for the picture to show them.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// The orders queued for the slow path (taken out: the caller runs them without the lock).
    pub fn take_ui_queue(&mut self) -> Vec<(Order, GameHour)> {
        std::mem::take(&mut self.ui_queue)
    }

    /// The slow path ran a queued order: its tool's answer becomes its receipt and outcome.
    pub fn ui_ran(&mut self, o: Order, hour: GameHour, answer: Result<Value>) {
        let r = self.receipt_of(&o, answer);
        let _ = self.take_result(o, hour, &r, false);
    }

    /// The receipt of an order its own tool ran. A read that only the slow path can make (an
    /// order whose id starts `read:`, e.g. a listing that opens a panel) keeps its answer in the
    /// core's memory as `answer:<id>` for its lane, and counts as applied.
    fn receipt_of(&mut self, o: &Order, answer: Result<Value>) -> Value {
        match answer {
            Ok(v) if o.id.starts_with("read:") => {
                self.mem.insert(format!("answer:{}", o.id), v);
                json!({"result": "applied", "code": null})
            }
            Ok(v) => {
                let status = v["status"]
                    .as_str()
                    .or_else(|| v["receipt"]["status"].as_str())
                    .unwrap_or("");
                json!({"result": match status {
                    "Diverged" => "diverged",
                    "NotApplied" => "refused",
                    "Verified" | "Applied" => "applied",
                    _ => "pending",
                }, "code": v["code"]})
            }
            Err(e) => json!({"result": "refused", "code": e.code}),
        }
    }

    /// The tool arguments a queued order is run with (lease and request id added).
    pub fn ui_args(&self, o: &Order, hour: GameHour, lease: &str) -> Value {
        let mut args = o.args.clone();
        if let Some(m) = args.as_object_mut() {
            m.insert("lease_token".into(), json!(lease));
            m.insert("request_id".into(), json!(format!("{}:{hour}:{}", self.run, o.id)));
        }
        args
    }
}

impl Memory for Core {
    fn get(&self, key: &str) -> Option<&Value> {
        self.mem.get(key)
    }
    fn hour_of(&self, key: &str) -> Option<GameHour> {
        self.mem.get(key).and_then(Value::as_i64)
    }
}

/// The game speed and pause from the picture's clock section.
pub fn clock_speed(pic: &Picture) -> (Option<u8>, bool) {
    let Some(c) = pic.get("clock") else {
        return (None, false);
    };
    let speed = c["speed"]
        .as_u64()
        .or_else(|| c["date"]["speed"].as_u64())
        .and_then(|s| u8::try_from(s).ok());
    let paused = c["paused"]
        .as_bool()
        .or_else(|| c["date"]["paused"].as_bool())
        .unwrap_or(false);
    (speed, paused)
}

/// One decision record (CONTRACT.md "decision record", v1).
fn record(
    pic: &Picture,
    by: &str,
    kind: &str,
    order: Option<&Order>,
    why: &str,
    rule: Option<Value>,
) -> Value {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let facts: serde_json::Map<String, Value> = order
        .map(|o| {
            o.facts
                .iter()
                .filter_map(|f| Some((f.clone(), json!(pic.sections.get(f)?.counter))))
                .collect()
        })
        .unwrap_or_default();
    json!({"v": 1, "hour": pic.hour, "unix_ms": unix_ms, "picture": pic.generation,
        "by": by, "kind": kind,
        "chose": order.map(|o| json!({"id": o.id, "order": o.tool, "objects": o.objects,
            "value": o.value, "order_id": o.id})),
        "why": why, "rejected": [], "assumptions": [], "facts": facts, "rule": rule,
        "refs": {"cause": order.map(|o| o.cause.clone())}})
}

/// Whether the error means the server lacks the batch or the snapshot (an older server).
pub fn missing_tool(e: &Error) -> bool {
    e.code == "unknown_tool" || e.code == "not_available"
}

#[cfg(test)]
#[path = "exec_loop_tests.rs"]
mod tests;
