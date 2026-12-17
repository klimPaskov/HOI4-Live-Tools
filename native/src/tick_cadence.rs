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
            "longest_run_gap_h": self.run_gap_max,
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
            starved: starved.iter().map(|s| s.to_string()).collect(), turns: Value::Null, waits: Default::default() })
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
