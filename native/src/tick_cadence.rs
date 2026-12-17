//! The old tick's driver under the hosted core. The core runs every game hour on its own thread;
//! the old tick runs every step with no core lane yet (focus, politics, diplomacy, the war
//! declaration, templates, air, navy, ...). Before this, the autopilot drove it from the stdio
//! loop's idle moments, `hoi4_plan_run {seconds: 1}`, and each tick was cut at a game day of game
//! time: at the core's speeds a game day is 1-3 s of wall while one lane's reads and mouse order
//! take 2-6 s, so ticks ended in production or command and the later lanes (air, doctrines,
//! political seats) rarely had a turn.
//!
//! Under the hosted core this thread is the one driver (the autopilot's step stands aside while
//! it runs): a tick runs again at once while its runs act, else on the next game hour, never two
//! at once, aside for a plan-run call in flight. The tick's budget is its work: it is not cut by
//! the game clock; it yields between its own orders (never mid-order) when a core input order is
//! waiting for the input lane, and the scheduler's fair turns give the oldest-waiting lane the next
//! turn.
//!
//! Recorded (`[cadence]` rows on stderr; counters in the core memory row `tick:cadence`): one row
//! a game day with the runs started and finished, the runs that yielded to a core order with the
//! step carried, the hours a run outlasted, the hours left to a plan-run call, and how long core
//! input orders waited behind the tick; a fault row a game day naming the lanes with no turn in
//! the last game day. Published for the speed rule (`tick:waiting`): whether tick work waits.
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type GameHour = i64;
const DAY: GameHour = 24;

/// The core memory row of the cadence's counters.
pub const CADENCE_ROW: &str = "tick:cadence";
/// The core memory row of the tick's waiting work (for the speed rule).
pub const WAITING_ROW: &str = "tick:waiting";

static TICK_RUNNING: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CORE_WAITERS: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static IN_CADENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Input-lane waits of other callers while a cadence tick ran: (count, total ms, max ms).
static WAITS: Mutex<(u64, f64, f64)> = Mutex::new((0, 0.0, 0.0));

/// Whether the cadence drives the old tick now (the autopilot's step stands aside).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Whether a cadence tick runs now and the caller is not that tick.
pub fn other_than_tick() -> bool {
    TICK_RUNNING.load(Ordering::Relaxed) && !in_cadence()
}

/// Whether the current thread is the cadence's tick.
pub fn in_cadence() -> bool {
    IN_CADENCE.with(|c| c.get())
}

/// Whether a core input order waits for the input lane now (the tick yields to it).
pub fn core_input_waiting() -> bool {
    CORE_WAITERS.load(Ordering::Relaxed) > 0
}

/// Runs `f` (taking the input lane) as another caller's input order: counted as waiting while it
/// waits, its wait measured while a cadence tick runs.
pub fn other_input<T>(take: impl FnOnce(&dyn Fn()) -> T) -> T {
    let behind = other_than_tick().then(Instant::now);
    CORE_WAITERS.fetch_add(1, Ordering::Relaxed);
    let got = || {
        CORE_WAITERS.fetch_sub(1, Ordering::Relaxed);
        if let Some(t) = behind {
            waited(t.elapsed());
        }
    };
    take(&got)
}

fn waited(d: Duration) {
    let ms = d.as_secs_f64() * 1000.0;
    let mut w = WAITS.lock().unwrap_or_else(|e| e.into_inner());
    w.0 += 1;
    w.1 += ms;
    w.2 = w.2.max(ms);
}

/// One run's result as the cadence reads it.
#[derive(Clone, Debug, Default)]
pub struct TickResult {
    /// the run acted (it runs again at once: more may be waiting)
    pub acted: bool,
    /// the step a tick was cut at (it yielded to a core input order)
    pub carried: Option<String>,
    /// an order that was due was cut with it
    pub due_cut: bool,
    /// the tick's lanes with no turn in the last game day
    pub starved: Vec<String>,
    /// each lane's counted turns in the run's game day and the lanes owed the input
    /// (`plan_run::lane_turns_today`)
    pub turns: Value,
    /// each lane's game hours since its last turn at the run's end (`plan_run::lane_waits`)
    pub waits: std::collections::BTreeMap<String, GameHour>,
    /// the run's turn row (`plan_run::cadence_turn`): full or slice, why, its inputs, the lane it
    /// served and the lanes it held with their causes; Null outside the cadence's turns
    pub turn: Value,
}

/// WHICH TURN THE CADENCE RUNS (the class fix of the old tick's starvation: campaign 7a4fc8a7,
/// 1939.08-1940.07, 70 runs in 334 game days, 16.7 s each, back to back, a day row every 127 game
/// hours on average and up to 340; 30-39 lanes without a turn every day): a full run (strategy,
/// stage, operations, events, picks, the war's rounds) at most once a game day; between full runs
/// a slice serves the lanes, the one waiting longest first, under the plan the last full run
/// merged. A full run comes a game day after the last full run ended (so the slices have a game day
/// between two full runs however long one took), when no merged plan is kept, and when an event is
/// open that the last full run did not see; events that could not be read are UNKNOWN and count
/// against the slice (the full run reads them). Pure: (full, cause).
pub fn turn_kind(last_full: Option<GameHour>, hour: GameHour, kept_plan: bool, new_event: Option<bool>) -> (bool, &'static str) {
    match (last_full, new_event) {
        (None, _) => (true, "no full run yet"),
        _ if !kept_plan => (true, "no merged plan kept"),
        (_, None) => (true, "events UNKNOWN (unread): the full run reads them"),
        (_, Some(true)) => (true, "an event the last full run did not see is open"),
        (Some(last), _) if hour - last >= DAY => (true, "a game day since the last full run ended"),
        _ => (false, "the full run of this game day is done"),
    }
}

/// The slice's lane order: the lane waiting longest first (a lane never turned before any that
/// turned), then by name; `waits` are game hours since each lane's last turn (`lane_waits`, a lane
/// looked up by its key, else its name). Pure.
pub fn slice_order<'a>(candidates: &[(&'a str, &'a str)], waits: &std::collections::BTreeMap<String, GameHour>) -> Vec<(&'a str, &'a str)> {
    let wait = |(name, key): &(&str, &str)| waits.get(*key).or(waits.get(*name)).copied().unwrap_or(GameHour::MAX);
    let mut out = candidates.to_vec();
    out.sort_by(|a, b| wait(b).cmp(&wait(a)).then_with(|| a.1.cmp(b.1)));
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

/// The cadence's state and counters (pure: the clock and the run are given).
#[derive(Default)]
pub struct Cadence {
    pub started: u64,
    pub finished: u64,
    pub failed: u64,
    pub acted: u64,
    pub yielded: u64,
    pub outlasted_hours: u64,
    pub aside_player: u64,
    /// the cadence's full runs and slices (see [`turn_kind`])
    pub full_runs: u64,
    pub slices: u64,
    /// full runs that only answered an event (they leave the day's full run due)
    pub event_turns: u64,
    /// wall milliseconds the runs took (the tick's wall per game day is this over the day)
    pub wall_ms: u64,
    /// the steps the yields carried
    pub carried: Vec<String>,
    last_hour: Option<GameHour>,
    again: bool,
    day: Option<GameHour>,
    day_from: Option<Value>,
    faulted_day: Option<GameHour>,
    /// the last run's per-lane turns of its game day (the day's row carries the day before's)
    last_turns: Option<Value>,
    /// each lane's longest wait (game hours since its last turn) seen at a run's end this game day
    day_waits: std::collections::BTreeMap<String, GameHour>,
    /// the longest wait of each lane over the whole cadence
    pub longest_waits: std::collections::BTreeMap<String, GameHour>,
    /// game hours from one run's start to the next one's (the longest, and the last day's)
    run_gap_max: GameHour,
    day_gap_max: GameHour,
    last_start: Option<GameHour>,
}

impl Cadence {
    /// Whether a run is due at `hour`: at once after a run that acted, else on a new game hour.
    pub fn due(&self, hour: GameHour) -> bool {
        self.again || self.last_hour.is_none_or(|h| hour > h)
    }

    /// One look at the clock. `run` runs the tick; `end_hour` reads the clock after it. Returns
    /// the rows to record (the day's row when a game day ends, fault rows).
    pub fn step(
        &mut self,
        hour: GameHour,
        player_run: bool,
        run: impl FnOnce() -> Result<TickResult, String>,
        end_hour: impl FnOnce() -> Option<GameHour>,
    ) -> Vec<Value> {
        if !self.due(hour) {
            return Vec::new();
        }
        let mut rows = self.day_turn(hour);
        self.last_hour = Some(hour);
        self.again = false;
        if player_run {
            self.aside_player += 1;
            return rows;
        }
        self.started += 1;
        if let Some(prev) = self.last_start {
            let gap = hour - prev;
            self.run_gap_max = self.run_gap_max.max(gap);
            self.day_gap_max = self.day_gap_max.max(gap);
        }
        self.last_start = Some(hour);
        let began = Instant::now();
        let out = run();
        self.wall_ms += began.elapsed().as_millis() as u64;
        if let Some(end) = end_hour() {
            // never two at once: the hours that passed while it ran got no run of their own
            if end > hour + 1 {
                self.outlasted_hours += (end - hour - 1) as u64;
            }
            self.last_hour = Some(end.max(hour));
        }
        match out {
            Err(e) => {
                self.failed += 1;
                rows.push(json!({"kind": "failed", "by": "tick_cadence", "hour": hour, "error": e}));
            }
            Ok(r) => {
                self.finished += 1;
                if !r.turns.is_null() {
                    self.last_turns = Some(r.turns.clone());
                }
                // the turn after a full run or a slice that served a lane comes at once (slices run
                // back to back while a lane waits; a core input order waiting cuts any of them)
                match r.turn["kind"].as_str() {
                    Some("full") => {
                        self.full_runs += 1;
                        self.again = true;
                        rows.push(r.turn.clone());
                    }
                    // an event's answer (a full run that ended before its lanes): its row,
                    // the next turn at once, the day's full run still due
                    Some("event") => {
                        self.event_turns += 1;
                        self.again = true;
                        rows.push(r.turn.clone());
                    }
                    Some("slice") => {
                        self.slices += 1;
                        self.again |= r.turn["lane"].is_string();
                        // a slice row when it held a lane (the lane's cause) or served none
                        if r.turn["held"].as_array().is_some_and(|h| !h.is_empty()) || r.turn["lane"].is_null() {
                            rows.push(r.turn.clone());
                        }
                    }
                    _ => {}
                }
                for (lane, h) in &r.waits {
                    let d = self.day_waits.entry(lane.clone()).or_insert(0);
                    *d = (*d).max(*h);
                    let l = self.longest_waits.entry(lane.clone()).or_insert(0);
                    *l = (*l).max(*h);
                }
                if r.acted {
                    self.acted += 1;
                    self.again = true;
                }
                if let Some(step) = &r.carried {
                    self.yielded += 1;
                    self.carried.push(step.clone());
                    self.again = true;
                }
                let day = hour.div_euclid(DAY);
                if !r.starved.is_empty() && self.faulted_day != Some(day) {
                    self.faulted_day = Some(day);
                    rows.push(json!({"kind": "fault", "by": "tick_cadence", "fault": "tick_lanes_without_turn",
                        "hour": hour, "lanes": r.starved,
                        "why": format!("these old-tick lanes had no turn in the last game day (old-tick runs so far: {}): they are the first to become core lanes: {}",
                            self.started, r.starved.join(", "))}));
                }
            }
        }
        rows
    }

    /// The day's row when a new game day begins (what the day before did).
    fn day_turn(&mut self, hour: GameHour) -> Vec<Value> {
        let day = hour.div_euclid(DAY);
        let mut rows = Vec::new();
        if self.day.is_some_and(|d| day > d) {
            let now = self.counters();
            let mut waits: Vec<(String, GameHour)> = std::mem::take(&mut self.day_waits).into_iter().collect();
            waits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            rows.push(json!({"kind": "day", "by": "tick_cadence", "hour": hour, "counters": now,
                "since_day_before": self.day_from.clone(), "lanes_day_before": self.last_turns.take(),
                "longest_run_gap_h_day_before": std::mem::take(&mut self.day_gap_max),
                "longest_wait_h_day_before": waits.into_iter().map(|(l, h)| json!([l, h])).collect::<Vec<_>>()}));
        }
        if self.day != Some(day) {
            self.day = Some(day);
            self.day_from = Some(self.counters());
        }
        rows
    }

    /// The counters as one row.
    pub fn counters(&self) -> Value {
        let w = *WAITS.lock().unwrap_or_else(|e| e.into_inner());
        json!({"runs_started": self.started, "runs_finished": self.finished, "runs_failed": self.failed,
            "runs_acted": self.acted, "yielded_to_core_order": self.yielded,
            "hours_a_run_outlasted": self.outlasted_hours, "run_wall_ms": self.wall_ms, "left_to_plan_run_call": self.aside_player,
            "longest_run_gap_h": self.run_gap_max, "full_runs": self.full_runs, "slices": self.slices, "event_turns": self.event_turns,
            "tick_reads": crate::plan_run::tick_read_counts(),
            "run_cost": crate::plan_run::tick_cost(),
            "carried": self.carried.len(), "carried_last": self.carried.iter().rev().take(8).collect::<Vec<_>>(),
            "input_waits_behind_tick": {"count": w.0, "total_ms": (w.1 * 10.0).round() / 10.0, "max_ms": (w.2 * 10.0).round() / 10.0}})
    }
}

/// The waiting-work fact for the speed rule (core memory `tick:waiting`).
pub fn waiting_fact(r: &TickResult, hour: GameHour) -> Value {
    json!({"waiting": r.carried.is_some() || r.acted, "steps": r.carried.iter().collect::<Vec<_>>(),
        "order_due": r.due_cut, "hour": hour,
        "why": match &r.carried {
            Some(s) => format!("the old tick yielded at {s}: its work waits for the next run"),
            None if r.acted => "the old tick acted: it runs again at once".to_string(),
            None => "the old tick found nothing to do".to_string(),
        }})
}

/// The driver's loop beside the hosted core, until `stop`: reads the clock every `poll`, runs
/// `tick` on this thread when due (aside while `player_run`), hands rows, counters and the
/// waiting fact to `record`.
pub fn host(
    stop: &AtomicBool,
    poll: Duration,
    clock: &dyn Fn() -> Option<GameHour>,
    player_run: &dyn Fn() -> bool,
    tick: &dyn Fn() -> Result<TickResult, String>,
    record: &dyn Fn(Vec<Value>, Value, Option<Value>),
) -> Cadence {
    let mut c = Cadence::default();
    IN_CADENCE.with(|f| f.set(true));
    ACTIVE.store(true, Ordering::Relaxed);
    while !stop.load(Ordering::Relaxed) {
        if let Some(hour) = clock() {
            if c.due(hour) {
                let mut fact = None;
                let rows = c.step(
                    hour,
                    player_run(),
                    || {
                        TICK_RUNNING.store(true, Ordering::Relaxed);
                        let out = tick();
                        TICK_RUNNING.store(false, Ordering::Relaxed);
                        if let Ok(r) = &out {
                            fact = Some(waiting_fact(r, hour));
                        }
                        out
                    },
                    clock,
                );
                record(rows, c.counters(), fact);
                if c.due(hour) {
                    continue;
                }
            }
        }
        std::thread::sleep(poll);
    }
    ACTIVE.store(false, Ordering::Relaxed);
    IN_CADENCE.with(|f| f.set(false));
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn res(acted: bool, carried: Option<&str>, starved: &[&str]) -> Result<TickResult, String> {
        Ok(TickResult { acted, carried: carried.map(str::to_string), due_cut: carried.is_some(),
            starved: starved.iter().map(|s| s.to_string()).collect(), turns: Value::Null, waits: Default::default(), turn: Value::Null })
    }

    /// With no plan-run call at all the tick runs: again at once while it acts or yielded, else
    /// once a game hour; never two at once (the hours a run outlasted get no run of their own).
    #[test]
    fn the_tick_runs_without_any_call_while_it_acts_and_hourly_when_quiet() {
        let mut c = Cadence::default();
        let h0 = 1000 * DAY;
        let ran = Cell::new(0);
        let go = |c: &mut Cadence, h: GameHour, r: Result<TickResult, String>, end: GameHour| {
            c.step(h, false, || { ran.set(ran.get() + 1); r }, || Some(end))
        };
        go(&mut c, h0, res(true, None, &[]), h0);
        // acted: due again within the same hour
        assert!(c.due(h0));
        go(&mut c, h0, res(false, Some("production"), &[]), h0);
        assert!(c.due(h0), "a run that yielded to a core order resumes at once");
        go(&mut c, h0, res(false, None, &[]), h0 + 3);
        assert_eq!(c.outlasted_hours, 2);
        // quiet: not in the hours it covered, then the next hour
        assert!(!c.due(h0 + 3));
        assert!(c.step(h0 + 3, false, || panic!("two at once"), || None).is_empty());
        go(&mut c, h0 + 4, res(false, None, &[]), h0 + 4);
        assert_eq!(ran.get(), 4);
        assert_eq!((c.started, c.acted, c.yielded), (4, 1, 1));
        assert_eq!(c.counters()["carried_last"], json!(["production"]));
    }

    /// A plan-run call in flight runs the tick itself: the cadence stands aside and counts it.
    #[test]
    fn a_plan_run_call_in_flight_runs_the_tick_instead() {
        let mut c = Cadence::default();
        let h0 = 2000 * DAY;
        c.step(h0, true, || panic!("aside"), || None);
        c.step(h0 + 1, false, || res(false, None, &[]), || Some(h0 + 1));
        assert_eq!((c.aside_player, c.started), (1, 1));
    }

    /// Lanes with no turn in the last game day: one fault row a game day naming them; the day's
    /// row comes when a new game day begins; the waiting fact says what waits.
    #[test]
    fn lanes_without_a_turn_are_a_fault_once_a_day_and_each_day_has_its_row() {
        let mut c = Cadence::default();
        let h0 = 3000 * DAY;
        let rows = c.step(h0, false, || res(false, None, &["air_war", "politics"]), || Some(h0));
        let f = rows.iter().find(|r| r["kind"] == "fault").expect("fault");
        assert_eq!(f["lanes"], json!(["air_war", "politics"]));
        let rows = c.step(h0 + 1, false, || res(false, None, &["air_war"]), || Some(h0 + 1));
        assert!(rows.iter().all(|r| r["kind"] != "fault"), "once a game day");
        let rows = c.step(h0 + DAY, false, || res(false, None, &["air_war"]), || Some(h0 + DAY));
        assert!(rows.iter().any(|r| r["kind"] == "day"), "{rows:?}");
        assert!(rows.iter().any(|r| r["kind"] == "fault"), "a new day's fault");
        let fact = waiting_fact(&TickResult { carried: Some("air".into()), due_cut: true, ..Default::default() }, h0);
        assert_eq!((fact["waiting"].clone(), fact["order_due"].clone()), (json!(true), json!(true)));
    }

    /// The day's row says how long each lane waited and how far apart the runs started: a run
    /// that outlasts game days is seen as the gap, each lane's wait as its longest of the day.
    #[test]
    fn the_day_row_carries_each_lanes_longest_wait_and_the_run_gap() {
        let mut c = Cadence::default();
        let h0 = 3000 * DAY;
        let with = |navy: GameHour, mio: GameHour| {
            let mut r = TickResult::default();
            r.waits.insert("navy".into(), navy);
            r.waits.insert("mio".into(), mio);
            Ok(r)
        };
        c.step(h0, false, || with(30, 2), || Some(h0 + 5));
        c.step(h0 + 6, false, || with(12, 40), || Some(h0 + 6));
        let rows = c.step(h0 + DAY + 3, false, || with(0, 0), || Some(h0 + DAY + 3));
        let day = rows.iter().find(|r| r["kind"] == "day").expect("day row");
        assert_eq!(day["longest_wait_h_day_before"], json!([["mio", 40], ["navy", 30]]), "{day}");
        assert_eq!(day["longest_run_gap_h_day_before"], json!(6));
        assert_eq!(c.longest_waits.get("navy"), Some(&30));
        assert!(day["counters"]["run_cost"]["reads"].is_object(), "{day}");
        assert_eq!(day["counters"]["longest_run_gap_h"], json!(6));
    }

    /// A simulated campaign at the recorded cadence's costs (campaign 7a4fc8a7, 1939.08-1940.07:
    /// a game day ~3.5 s of wall, 7,927 game hours in 1,171 s of runs; a run 16.7 s; ~40 lanes, a
    /// handful needing a mouse order of seconds). `old`: every call a full run of the record's
    /// length serving the lanes its rounds reach; else the cadence's turns ([`turn_kind`],
    /// [`slice_order`]): a full run of `full_ms` at most once a game day, slices between, each a
    /// first lane (input allowed) and then lanes by command for one game hour of wall. Returns
    /// each lane's longest wait (game hours) and the cadence's rows.
    fn campaign(old: bool, full_ms: f64, days: i64) -> (std::collections::BTreeMap<String, GameHour>, Vec<Value>, Cadence) {
        const DAY_MS: f64 = 3500.0;
        const OLD_RUN_MS: f64 = 16_700.0;
        const ROUNDS_MS: f64 = 2000.0;
        let hour_ms = DAY_MS / DAY as f64;
        // (lane, by command ms, input order ms or 0); a lane with input work has a mouse order
        // due every INPUT_EVERY game hours (staggered), judged quiet by command in between
        const INPUT_EVERY: GameHour = 20 * DAY;
        const INPUT_MS: f64 = 3000.0;
        let lanes: Vec<(String, f64, f64)> = (0..40)
            .map(|i| (format!("lane{i:02}"), 10.0 + (i % 5) as f64 * 10.0, if i % 10 == 0 { INPUT_MS } else { 0.0 }))
            .collect();
        let input_done: RefCell<std::collections::BTreeMap<String, GameHour>> = RefCell::new(
            lanes.iter().enumerate().map(|(i, l)| (l.0.clone(), 6000 * DAY - (i as GameHour) * DAY / 4)).collect(),
        );
        let input_due = |lane: &str, now: GameHour| input_done.borrow().get(lane).is_some_and(|t| now - t >= INPUT_EVERY);
        let h0 = 6000 * DAY;
        let wall = Cell::new(0.0f64);
        let hour = |w: f64| h0 + (w / hour_ms) as GameHour;
        let last: RefCell<std::collections::BTreeMap<String, GameHour>> =
            RefCell::new(lanes.iter().map(|l| (l.0.clone(), h0)).collect());
        let longest: RefCell<std::collections::BTreeMap<String, GameHour>> = RefCell::new(Default::default());
        let last_full: Cell<Option<GameHour>> = Cell::new(None);
        let mut c = Cadence::default();
        let mut rows = Vec::new();
        let waits_at = |now: GameHour| -> std::collections::BTreeMap<String, GameHour> {
            last.borrow().iter().map(|(l, t)| (l.clone(), now - t)).collect()
        };
        // a lane's turn at the hour the wall reached
        let turn = |lane: &str| {
            let now = hour(wall.get());
            let mut last = last.borrow_mut();
            let w = now - last[lane];
            let mut lg = longest.borrow_mut();
            let e = lg.entry(lane.to_string()).or_insert(0);
            *e = (*e).max(w);
            last.insert(lane.to_string(), now);
        };
        while hour(wall.get()) < h0 + days * DAY {
            let now = hour(wall.get());
            if !c.due(now) {
                // the next game hour's start (a hair past it: float rounding never stalls the clock)
                wall.set(((now - h0 + 1) as f64 + 1e-6) * hour_ms);
                continue;
            }
            let run = || -> Result<TickResult, String> {
                let begin = wall.get();
                let waits = waits_at(now);
                let names: Vec<(&str, &str)> = lanes.iter().map(|l| (l.0.as_str(), l.0.as_str())).collect();
                let order: Vec<String> = slice_order(&names, &waits).into_iter().map(|(n, _)| n.to_string()).collect();
                let cost = |n: &str| lanes.iter().find(|l| l.0 == n).map(|l| (l.1, l.2)).unwrap_or((0.0, 0.0));
                let mut acted = false;
                let mut row = Value::Null;
                // the lanes by command until `until` (a lane needing the input is owed, no turn)
                let by_command = |order: &[String], until: f64| {
                    for n in order {
                        if wall.get() >= until {
                            break;
                        }
                        let (cmd, input) = cost(n);
                        wall.set(wall.get() + cmd);
                        if input == 0.0 || !input_due(n, hour(wall.get())) {
                            turn(n);
                        }
                    }
                };
                if old {
                    // the run's rounds reach what their budget allows, the rest is its judgement
                    by_command(&order, begin + ROUNDS_MS);
                    wall.set(begin + OLD_RUN_MS);
                } else {
                    let (full, cause) = turn_kind(last_full.get(), now, last_full.get().is_some(), Some(false));
                    if full {
                        wall.set(begin + full_ms);
                        last_full.set(Some(hour(wall.get())));
                        row = json!({"kind": "full", "cause": cause});
                    } else if let Some(first) = order.iter().find(|n| waits.get(*n).is_some_and(|w| *w > 0)) {
                        let (cmd, input) = cost(first);
                        let order_due = input > 0.0 && input_due(first, now);
                        wall.set(wall.get() + cmd + if order_due { input } else { 0.0 });
                        turn(first);
                        if order_due {
                            input_done.borrow_mut().insert(first.clone(), hour(wall.get()));
                        }
                        acted = order_due;
                        let rest: Vec<String> =
                            order.iter().filter(|n| *n != first && waits.get(*n).is_some_and(|w| *w > 0)).cloned().collect();
                        by_command(&rest, begin + hour_ms);
                        row = json!({"kind": "slice", "lane": first, "held": []});
                    } else {
                        // every lane turned in this game hour: the next slice comes with the next
                        row = json!({"kind": "slice", "lane": null, "held": []});
                    }
                }
                let end = hour(wall.get());
                let waits = waits_at(end);
                let starved = waits
                    .iter()
                    .filter(|(_, w)| **w >= DAY)
                    .map(|(l, _)| format!("{l} (not reached: the slices served longer waits first)"))
                    .collect();
                Ok(TickResult { acted, starved, waits, turn: row, ..Default::default() })
            };
            rows.extend(c.step(now, false, run, || Some(hour(wall.get()))));
        }
        // the waits still open at the end count too
        let end = hour(wall.get());
        let mut lg = longest.into_inner();
        for (l, t) in last.into_inner() {
            let e = lg.entry(l).or_insert(0);
            *e = (*e).max(end - t);
        }
        (lg, rows, c)
    }

    /// THE CLASS FIX'S REGRESSION (gaps before, gaps after): at the record's costs the old cadence
    /// left lanes days without a turn (its runs alone stood 4-5 game days apart, a lane with mouse
    /// work never had it); under the cadence's turns, with a full run shorter than a game day,
    /// every lane turns within a game day but for the hours one mouse order holds the input (a
    /// 4 s order is more than a game day of wall at the record's speed: a lane waiting past a day
    /// then is named with its cause), a full run comes at most once a game day, and the slices
    /// fill the hours between. With a full
    /// run as long as the record's whole run (not yet measured without the sweeps), a lane past a
    /// game day is named in that day's fault row with its cause, and no lane waits longer than
    /// under the old cadence.
    #[test]
    fn every_lane_turns_each_game_day_under_the_cadences_turns_and_did_not_before() {
        let days = 30;
        let (before, _, old) = campaign(true, 0.0, days);
        let worst_before = before.values().copied().max().unwrap_or(0);
        assert!(worst_before > 4 * DAY, "gaps before: {worst_before} h");
        assert!(old.counters()["longest_run_gap_h"].as_i64().unwrap() >= 4 * DAY);

        let (after, rows, new) = campaign(false, 1000.0, days);
        let worst_after = after.values().copied().max().unwrap_or(0);
        // one mouse order's hours (4 s at 3.5 s a game day) on top of a game day
        let order_hours = (3000.0 / (3500.0 / DAY as f64)).ceil() as GameHour;
        assert!(worst_after <= DAY + order_hours + 1, "gaps after: {worst_after} h ({after:?})");
        // shorter than the old cadence's gap between its runs alone
        let old_gap = old.counters()["longest_run_gap_h"].as_i64().unwrap();
        assert!(worst_after < old_gap, "{worst_after} vs the old runs' gap {old_gap}");
        assert_eq!(after.len(), 40);
        // a full run at most once a game day (a mouse order across a day boundary skips one)
        assert!(new.full_runs <= days as u64 + 1 && new.full_runs * 2 >= days as u64, "{}", new.full_runs);
        assert!(new.slices > new.full_runs * 4, "slices {}", new.slices);
        for f in rows.iter().filter(|r| r["kind"] == "fault") {
            assert!(f["lanes"].as_array().unwrap().iter().all(|l| l.as_str().unwrap().contains(" (")), "{f}");
        }

        // a full run as long as the record's whole run: past a day, named with its cause
        let (_, rows, long) = campaign(false, 16_700.0, days);
        assert!(long.full_runs <= days as u64, "{}", long.full_runs);
        let faults: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "fault").collect();
        assert!(!faults.is_empty());
        for f in faults {
            for l in f["lanes"].as_array().unwrap() {
                assert!(l.as_str().unwrap().contains(" ("), "a lane without its cause: {l}");
            }
        }
    }

    /// The cadence's turn: a full run first, a game day after the last one ended, when no merged plan is kept and
    /// when an event the last full run did not see is open; events UNKNOWN count against the
    /// slice. The slice's order: never turned first, then the longest wait.
    #[test]
    fn a_full_run_once_a_game_day_and_slices_longest_wait_first() {
        let h = 7000 * DAY + 5;
        assert!(turn_kind(None, h, false, Some(false)).0);
        assert_eq!(turn_kind(Some(h - 3), h, true, Some(false)), (false, "the full run of this game day is done"));
        assert!(!turn_kind(Some(h - 6), h, true, Some(false)).0, "a new calendar day alone is no full run");
        assert!(turn_kind(Some(h - DAY), h, true, Some(false)).0, "a game day since the last full run ended");
        assert!(turn_kind(Some(h - 1), h, false, Some(false)).0);
        assert!(turn_kind(Some(h - 1), h, true, Some(true)).0);
        assert!(turn_kind(Some(h - 1), h, true, None).1.contains("UNKNOWN"));
        let waits: std::collections::BTreeMap<String, GameHour> =
            [("navy".to_string(), 30), ("fast:trade".to_string(), 50), ("mio".to_string(), 2)].into_iter().collect();
        let order = slice_order(&[("mio", "mio"), ("trade", "fast:trade"), ("navy", "navy"), ("fuel", "fuel")], &waits);
        assert_eq!(order.iter().map(|o| o.1).collect::<Vec<_>>(), ["fuel", "fast:trade", "navy", "mio"]);
    }

    /// The loop stops with the core and drives the tick on its own thread: active (the
    /// autopilot stands aside) only while it runs; the tick flag only while a tick runs; a core
    /// input order counted as waiting while it waits behind the tick.
    #[test]
    fn the_loop_stops_with_the_core_and_measures_core_orders_waiting() {
        let stop = AtomicBool::new(false);
        let hour = Cell::new(5000 * DAY);
        let rows: RefCell<Vec<Value>> = RefCell::new(Vec::new());
        let ticks = Cell::new(0u32);
        let clock = || {
            let h = hour.get();
            hour.set(h + 1);
            Some(h)
        };
        let tick = || {
            assert!(active() && TICK_RUNNING.load(Ordering::Relaxed) && in_cadence() && !other_than_tick());
            // another thread's input order behind this tick
            std::thread::scope(|s| {
                s.spawn(|| {
                    assert!(other_than_tick());
                    other_input(|got| {
                        assert!(core_input_waiting());
                        got();
                    });
                });
            });
            ticks.set(ticks.get() + 1);
            if ticks.get() >= 3 {
                stop.store(true, Ordering::Relaxed);
            }
            res(false, None, &[])
        };
        let c = host(&stop, Duration::from_millis(1), &clock, &|| false, &tick, &|r, _, fact| {
            assert!(fact.is_some());
            rows.borrow_mut().extend(r);
        });
        assert_eq!(c.started, 3);
        assert!(!active() && !TICK_RUNNING.load(Ordering::Relaxed) && !in_cadence());
        assert!(c.counters()["input_waits_behind_tick"]["count"].as_u64().unwrap() >= 3);
        assert!(!core_input_waiting());
    }
}
