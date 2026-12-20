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

/// Game hours the last cadence run spanned from its start to its end (-1: none measured): the age
/// of the picture its decisions were made on, for the speed rule (plan_speed's backlog).
static LAST_RUN_H: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

/// The game hours the last cadence run spanned (None: none measured yet).
pub fn last_run_hours() -> Option<GameHour> {
    let h = LAST_RUN_H.load(Ordering::Relaxed);
    (h >= 0).then_some(h)
}

// THE FULL RUN IN BLOCKS (any game speed, the clock ours or not): one full run outlasted 25
// game hours on a live war bed at speed 4 (`hours_a_run_outlasted`), its decisions made on a
// picture a game day old while army orders keep 6 hours. Once the wall length of a game hour is
// measured, every run is armed with a wall deadline of one block at that length, and yields at
// its first call past it (never before its first call, never mid-order); the cut run's lane is
// carried to the next run (plan_run's tick cut), which serves the most urgent lane first
// (`slice_order`). The faster the game runs the shorter the block's wall; at a slow speed a run
// fits its block and nothing changes.
// Armed: (deadline, calls passed in the block).
// The measured wall milliseconds of one game hour while the cadence's runs ran (smoothed). Both
// live on the cadence's own thread (the tick runs there).
thread_local! {
    static BLOCK: std::cell::Cell<Option<(Instant, usize)>> = const { std::cell::Cell::new(None) };
    static HOUR_MS: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

// EVERY RUN MOVES THE WORK (any game speed): a run's fixed cost (the plan, the core's hour, the
// reads before the first lane) is no lane's turn. At speed 5 that cost alone outlasted the block
// (3 game hours = 354 ms): a 1936-1939 run was cut before its first lane 2184 times in 1318 days,
// left the day's full run due, and the next run was cut at the same place; focus, templates,
// doctrines, politics, decisions and trade got 22 full runs in 1318 days. So: the block never
// cuts a run before one lane's turn closed in it (the block measures the lanes' work, not the
// run's fixed cost), and after a run cut bare (a core input order waiting before its first lane)
// the next run is not cut before one lane's turn closes. Each run but at most every second one
// closes a lane turn; the slices' order (`slice_order`) gives those turns to the most urgent and
// longest-waiting lanes, so every lane turns within a bounded count of runs, at any speed.
thread_local! {
    /// lane turns closed in the current run
    static PROGRESS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// whether the current run was cut before its first lane turn closed
    static CUT_BARE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// runs in a row that were cut bare (0 or 1 once the floor holds)
    static BARE_IN_ROW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// yields the floor refused (counted for the record)
    static FLOOR_HELD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A lane's turn closed in the cadence's run (plan_run's `close_turn`): the run has moved.
pub fn lane_closed() {
    if in_cadence() {
        PROGRESS.with(|c| c.set(c.get() + 1));
    }
}

/// A run begins: no lane turn closed yet.
fn begin_run() {
    PROGRESS.with(|c| c.set(0));
    CUT_BARE.with(|c| c.set(false));
}

/// A run ended: a run cut bare counts one more in a row; a run that closed a lane resets it.
fn end_run() {
    if CUT_BARE.with(|c| c.get()) {
        BARE_IN_ROW.with(|c| c.set(c.get() + 1));
    } else if PROGRESS.with(|c| c.get()) > 0 {
        BARE_IN_ROW.with(|c| c.set(0));
    }
}

/// The yield rule (pure): `progress` lane turns closed in this run, `bare_before` runs in a row
/// cut bare, a core input order `core_waiting`, the block `spent`. Some(why) yields.
pub fn yield_rule(
    progress: u64,
    bare_before: u32,
    core_waiting: bool,
    spent: bool,
) -> Result<Option<&'static str>, &'static str> {
    if progress == 0 && bare_before > 0 && (core_waiting || spent) {
        // the floor: the run after a bare cut closes one lane turn first
        return Err("the run after a bare cut closes one lane's turn first");
    }
    if core_waiting {
        return Ok(Some("core"));
    }
    if spent && progress > 0 {
        return Ok(Some("block"));
    }
    Ok(None)
}

/// A block's game hours: half the shortest post tolerance of any order kind (exec_loop
/// POST_TOLERANCE), so an order decided at a block's start still has half its tolerance to reach
/// the game when the block ends.
pub fn block_hours() -> GameHour {
    let shortest = crate::exec_loop::POST_TOLERANCE
        .iter()
        .map(|(_, t, _)| *t)
        .chain(std::iter::once(crate::exec_loop::POST_TOLERANCE_OTHER.0))
        .min()
        .unwrap_or(DAY);
    (shortest / 2).max(1)
}

/// Arms the next run's block once a game hour's wall is measured.
fn arm_block(now: Instant) {
    let deadline = HOUR_MS
        .with(|c| c.get())
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .map(|ms| now + Duration::from_secs_f64(block_hours() as f64 * ms / 1000.0));
    BLOCK.with(|c| c.set(deadline.map(|d| (d, 0))));
}

/// Books the wall a run took over the game hours that passed during it.
fn learn_hour_ms(wall_ms: f64, hours: GameHour) {
    if hours <= 0 || wall_ms <= 0.0 {
        return;
    }
    let per = wall_ms / hours as f64;
    HOUR_MS.with(|c| c.set(Some(c.get().map_or(per, |old| 0.75 * old + 0.25 * per))));
}

/// Whether the cadence's tick yields at this call (plan_run's budget point, between orders): to a
/// core input order waiting, or because its block is spent. Some(why) names it. Outside the
/// cadence's own tick: never.
pub fn yield_now() -> Option<String> {
    if !in_cadence() {
        return None;
    }
    let block = BLOCK.with(|c| c.get());
    let spent = block.is_some_and(|(deadline, passed)| passed > 0 && Instant::now() >= deadline);
    let progress = PROGRESS.with(|c| c.get());
    let verdict = yield_rule(
        progress,
        BARE_IN_ROW.with(|c| c.get()),
        core_input_waiting(),
        spent,
    );
    if let Some((deadline, passed)) = block {
        BLOCK.with(|c| c.set(Some((deadline, passed + 1))));
    }
    let why = match verdict {
        Err(_) => {
            FLOOR_HELD.with(|c| c.set(c.get() + 1));
            return None;
        }
        Ok(None) => return None,
        Ok(Some("core")) => "the tick yields to a core input order waiting".to_string(),
        Ok(Some(_)) => {
            BLOCK.with(|c| c.set(None));
            format!(
                "the run's block of {} game hours is spent after {progress} lane turns: the rest goes in the next block, the most urgent lane first",
                block_hours()
            )
        }
    };
    if progress == 0 {
        CUT_BARE.with(|c| c.set(true));
    }
    Some(why)
}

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
pub fn turn_kind(
    last_full: Option<GameHour>,
    hour: GameHour,
    kept_plan: bool,
    new_event: Option<bool>,
) -> (bool, &'static str) {
    match (last_full, new_event) {
        (None, _) => (true, "no full run yet"),
        _ if !kept_plan => (true, "no merged plan kept"),
        (_, None) => (true, "events UNKNOWN (unread): the full run reads them"),
        (_, Some(true)) => (true, "an event the last full run did not see is open"),
        (Some(last), _) if hour - last >= DAY => (true, "a game day since the last full run ended"),
        _ => (false, "the full run of this game day is done"),
    }
}

/// The starvation bound: a lane waiting this long outranks every other urgency.
pub const STARVE: GameHour = 2 * DAY;

/// What raises a lane in the slices' order besides its wait (`plan_run::slice_urgency`): its plan
/// rows newly due, a change of the game it answers or an alert it owns raised (`woken`, with the
/// change), the hours it has been owed the input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Urgency {
    pub due: bool,
    pub woken: Option<String>,
    pub owed_h: Option<GameHour>,
}

impl Urgency {
    /// Why the lane is raised, for the slice's row.
    pub fn why(&self) -> Option<String> {
        if self.due {
            return Some("plan rows newly due".into());
        }
        if let Some(w) = &self.woken {
            return Some(w.clone());
        }
        self.owed_h.map(|h| format!("owed the input {h} h"))
    }
}

/// A lane's class in the slices' order (higher first): 4 waiting past [`STARVE`] (never turned
/// counts here), 3 raised (rows newly due, a change it answers, an alert it owns), 2 waiting a
/// game day, 1 owed the input, 0 quiet. The wait orders lanes within a class. Pure.
pub fn urgency_class(u: Option<&Urgency>, wait: GameHour) -> u8 {
    if wait >= STARVE {
        4
    } else if u.is_some_and(|u| u.due || u.woken.is_some()) {
        3
    } else if wait >= DAY {
        2
    } else if u.is_some_and(|u| u.owed_h.is_some()) {
        1
    } else {
        0
    }
}

/// THE SLICES BY URGENCY (management by event and priority, not another
/// interval; SCHED1: slices that chose by the longest wait alone left a lane due an hour ago
/// behind quiet lanes, and fuel short, a war begun, a state lost woke nobody): the lane order is
/// [`urgency_class`] first, then the longest wait (a lane never turned waits longest), then the
/// key. `waits` are game hours since each lane's last turn (`lane_waits`), `urgency` what raised
/// a lane; both looked up by the lane's key, else its name. Pure.
pub fn slice_order<'a>(
    candidates: &[(&'a str, &'a str)],
    waits: &std::collections::BTreeMap<String, GameHour>,
    urgency: &std::collections::BTreeMap<String, Urgency>,
) -> Vec<(&'a str, &'a str)> {
    let wait = |(name, key): &(&str, &str)| {
        waits
            .get(*key)
            .or(waits.get(*name))
            .copied()
            .unwrap_or(GameHour::MAX)
    };
    let class = |c: &(&str, &str)| urgency_class(urgency.get(c.1).or(urgency.get(c.0)), wait(c));
    let mut out = candidates.to_vec();
    out.sort_by(|a, b| {
        class(b)
            .cmp(&class(a))
            .then_with(|| wait(b).cmp(&wait(a)))
            .then_with(|| a.1.cmp(b.1))
    });
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

/// What the core's hourly picture says about the changes a lane answers (`plan_run::wake_facts`,
/// from sections the core already read: no read of its own). None: UNKNOWN (the section was not
/// in the picture or carried no such field); an UNKNOWN fact wakes nobody and is named in the
/// slice's row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WakeFacts {
    pub hour: GameHour,
    /// fuel below the operations' need (`hoi4_country_status` fuel days against the plan's
    /// operation deadline, as the air lane judges it)
    pub fuel_short: Option<bool>,
    /// resources and equipment the game shows short (`hoi4_production_shortages`)
    pub short: Option<std::collections::BTreeSet<String>>,
    /// the tags at war with us (`hoi4_wars`)
    pub enemies: Option<std::collections::BTreeSet<String>>,
    /// states we control (`hoi4_country_status` states_controlled)
    pub states: Option<i64>,
    /// techs in research (`hoi4_research`): one gone from the set finished
    pub research: Option<std::collections::BTreeSet<String>>,
    /// construction projects queued (`hoi4_construction_queue`): fewer, one finished
    pub building: Option<i64>,
    /// the game's open alerts (`hoi4_alerts`)
    pub alerts: Option<std::collections::BTreeSet<String>>,
    /// the armies (with divisions) and army groups that read without a commander (`hoi4_armies`)
    pub unled: Option<std::collections::BTreeSet<String>>,
}

impl WakeFacts {
    /// The facts that could not be read (named in the row).
    pub fn unknown(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (k, none) in [
            ("fuel", self.fuel_short.is_none()),
            ("shortages", self.short.is_none()),
            ("wars", self.enemies.is_none()),
            ("states", self.states.is_none()),
            ("research", self.research.is_none()),
            ("construction", self.building.is_none()),
            ("alerts", self.alerts.is_none()),
            ("armies", self.unled.is_none()),
        ] {
            if none {
                out.push(k);
            }
        }
        out
    }
}

/// The lanes a change of the game wakes and the change, from the hour before to this one (a fact
/// UNKNOWN on either side wakes nobody). Alerts raised are returned apart (their owning lane is
/// the manage table's route). Pure.
pub fn wakes(before: &WakeFacts, now: &WakeFacts) -> (Vec<(&'static str, String)>, Vec<String>) {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut wake = |lanes: &[&'static str], why: String| {
        for l in lanes {
            out.push((*l, why.clone()));
        }
    };
    if let (Some(false), Some(true)) = (before.fuel_short, now.fuel_short) {
        wake(
            &["fuel", "trade", "fast:trade", "resources", "import_budget"],
            "fuel fell short of the operations' need".into(),
        );
    }
    if let (Some(b), Some(n)) = (&before.short, &now.short) {
        let new: Vec<&String> = n.difference(b).collect();
        if !new.is_empty() {
            let names: Vec<&str> = new.iter().map(|s| s.as_str()).collect();
            wake(
                &[
                    "trade",
                    "fast:trade",
                    "resources",
                    "import_budget",
                    "equipment",
                ],
                format!("short now: {}", names.join(", ")),
            );
        }
    }
    if let (Some(b), Some(n)) = (&before.enemies, &now.enemies) {
        let begun: Vec<&str> = n.difference(b).map(|s| s.as_str()).collect();
        let ended: Vec<&str> = b.difference(n).map(|s| s.as_str()).collect();
        if !begun.is_empty() {
            wake(
                &[
                    "diplomacy",
                    "call_allies",
                    "faction",
                    "volunteers",
                    "navy",
                    "convoys",
                    "templates",
                    "fuel",
                    "trade",
                    "fast:trade",
                    "fast:politics",
                ],
                format!("war begun with {}", begun.join(", ")),
            );
        }
        if !ended.is_empty() {
            wake(
                &[
                    "occupation",
                    "diplomacy",
                    "faction",
                    "templates",
                    "decommission",
                    "fast:politics",
                ],
                format!("war ended with {}", ended.join(", ")),
            );
        }
    }
    // a formation newly without a commander (an army or group just made, a leader lost) wakes the
    // commander lane in the hour it reads so: led from the day it exists
    if let (Some(b), Some(n)) = (&before.unled, &now.unled) {
        let new: Vec<&str> = n.difference(b).map(|s| s.as_str()).collect();
        if !new.is_empty() {
            wake(
                &["command"],
                format!("without a commander now: {}", new.join(", ")),
            );
        }
    }
    if let (Some(b), Some(n)) = (before.states, now.states) {
        if n < b {
            wake(
                &[
                    "occupation",
                    "logistics",
                    "navy",
                    "convoys",
                    "resources",
                    "trade",
                ],
                format!("states lost: {b} -> {n}"),
            );
        }
    }
    if let (Some(b), Some(n)) = (&before.research, &now.research) {
        let done: Vec<&str> = b.difference(n).map(|s| s.as_str()).collect();
        if !done.is_empty() {
            wake(
                &[
                    "designs",
                    "line_designs",
                    "templates",
                    "equipment",
                    "fast:research",
                ],
                format!("research finished: {}", done.join(", ")),
            );
        }
    }
    if let (Some(b), Some(n)) = (before.building, now.building) {
        if n < b {
            wake(
                &["equipment", "fast:factories", "balance", "production"],
                format!("construction finished: {b} -> {n} queued"),
            );
        }
    }
    let raised = match (&before.alerts, &now.alerts) {
        (Some(b), Some(n)) => n.difference(b).cloned().collect(),
        _ => Vec::new(),
    };
    (out, raised)
}

/// THE STANDING ALERTS RAISE THEIR LANES AGAIN EACH GAME DAY: an alert raised once woke its lane
/// once; a slot the game keeps empty (no national focus, doctrines available, decisions
/// available, a vacant seat) stood 1200 days with its lane quiet. While an alert stands, its lane
/// is raised on the first picture of each new game day (and on the alert's appearance by
/// [`wakes`]). Alerts unread on either side: none (UNKNOWN wakes nobody). Pure.
pub fn standing_alerts(before: &WakeFacts, now: &WakeFacts) -> Vec<String> {
    if before.hour == 0 || now.hour.div_euclid(DAY) == before.hour.div_euclid(DAY) {
        return Vec::new();
    }
    match (&before.alerts, &now.alerts) {
        (Some(b), Some(n)) => n.intersection(b).cloned().collect(),
        _ => Vec::new(),
    }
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
    /// game hours the last run spanned (for the record and the speed rule)
    last_span: Option<GameHour>,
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
        arm_block(began);
        begin_run();
        let out = run();
        end_run();
        BLOCK.with(|c| c.set(None));
        let wall = began.elapsed();
        self.wall_ms += wall.as_millis() as u64;
        if let Some(end) = end_hour() {
            learn_hour_ms(wall.as_secs_f64() * 1000.0, end - hour);
            // never two at once: the hours that passed while it ran got no run of their own
            if end > hour + 1 {
                self.outlasted_hours += (end - hour - 1) as u64;
            }
            self.last_span = Some((end - hour).max(0));
            LAST_RUN_H.store((end - hour).max(0), Ordering::Relaxed);
            self.last_hour = Some(end.max(hour));
        }
        match out {
            Err(e) => {
                self.failed += 1;
                rows.push(
                    json!({"kind": "failed", "by": "tick_cadence", "hour": hour, "error": e}),
                );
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
                        // every slice writes its row (the bed of 25ab48e4 ran 26 slices and wrote
                        // none: rows came only for a held lane or none served, so whether slices
                        // ran, and what they served and why, was unreadable)
                        rows.push(r.turn.clone());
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
            let mut waits: Vec<(String, GameHour)> =
                std::mem::take(&mut self.day_waits).into_iter().collect();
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
            "longest_run_gap_h": self.run_gap_max, "last_run_h": self.last_span, "block_h": block_hours(),
            "hour_ms": HOUR_MS.with(|c| c.get()), "full_runs": self.full_runs, "slices": self.slices, "event_turns": self.event_turns,
            "tick_reads": crate::plan_run::tick_read_counts(),
            "run_cost": crate::plan_run::tick_cost(),
            "lane_turns_floor": {"yields_refused": FLOOR_HELD.with(|c| c.get()), "bare_cuts_in_row": BARE_IN_ROW.with(|c| c.get())},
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
    // a new cadence measures its own game hour (a thread reused by another run keeps none)
    HOUR_MS.with(|c| c.set(None));
    BLOCK.with(|c| c.set(None));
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

    /// `host` sets the process-wide flags (ACTIVE, TICK_RUNNING): the tests that run it take turns.
    static HOST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn res(acted: bool, carried: Option<&str>, starved: &[&str]) -> Result<TickResult, String> {
        Ok(TickResult {
            acted,
            carried: carried.map(str::to_string),
            due_cut: carried.is_some(),
            starved: starved.iter().map(|s| s.to_string()).collect(),
            turns: Value::Null,
            waits: Default::default(),
            turn: Value::Null,
        })
    }

    /// With no plan-run call at all the tick runs: again at once while it acts or yielded, else
    /// once a game hour; never two at once (the hours a run outlasted get no run of their own).
    #[test]
    fn the_tick_runs_without_any_call_while_it_acts_and_hourly_when_quiet() {
        let mut c = Cadence::default();
        let h0 = 1000 * DAY;
        let ran = Cell::new(0);
        let go = |c: &mut Cadence, h: GameHour, r: Result<TickResult, String>, end: GameHour| {
            c.step(
                h,
                false,
                || {
                    ran.set(ran.get() + 1);
                    r
                },
                || Some(end),
            )
        };
        go(&mut c, h0, res(true, None, &[]), h0);
        // acted: due again within the same hour
        assert!(c.due(h0));
        go(&mut c, h0, res(false, Some("production"), &[]), h0);
        assert!(
            c.due(h0),
            "a run that yielded to a core order resumes at once"
        );
        go(&mut c, h0, res(false, None, &[]), h0 + 3);
        assert_eq!(c.outlasted_hours, 2);
        // quiet: not in the hours it covered, then the next hour
        assert!(!c.due(h0 + 3));
        assert!(c
            .step(h0 + 3, false, || panic!("two at once"), || None)
            .is_empty());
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
        let rows = c.step(
            h0,
            false,
            || res(false, None, &["air_war", "politics"]),
            || Some(h0),
        );
        let f = rows.iter().find(|r| r["kind"] == "fault").expect("fault");
        assert_eq!(f["lanes"], json!(["air_war", "politics"]));
        let rows = c.step(
            h0 + 1,
            false,
            || res(false, None, &["air_war"]),
            || Some(h0 + 1),
        );
        assert!(rows.iter().all(|r| r["kind"] != "fault"), "once a game day");
        let rows = c.step(
            h0 + DAY,
            false,
            || res(false, None, &["air_war"]),
            || Some(h0 + DAY),
        );
        assert!(rows.iter().any(|r| r["kind"] == "day"), "{rows:?}");
        assert!(
            rows.iter().any(|r| r["kind"] == "fault"),
            "a new day's fault"
        );
        let fact = waiting_fact(
            &TickResult {
                carried: Some("air".into()),
                due_cut: true,
                ..Default::default()
            },
            h0,
        );
        assert_eq!(
            (fact["waiting"].clone(), fact["order_due"].clone()),
            (json!(true), json!(true))
        );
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
        assert_eq!(
            day["longest_wait_h_day_before"],
            json!([["mio", 40], ["navy", 30]]),
            "{day}"
        );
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
    fn campaign(
        old: bool,
        full_ms: f64,
        days: i64,
    ) -> (
        std::collections::BTreeMap<String, GameHour>,
        Vec<Value>,
        Cadence,
    ) {
        const DAY_MS: f64 = 3500.0;
        const OLD_RUN_MS: f64 = 16_700.0;
        const ROUNDS_MS: f64 = 2000.0;
        let hour_ms = DAY_MS / DAY as f64;
        // (lane, by command ms, input order ms or 0); a lane with input work has a mouse order
        // due every INPUT_EVERY game hours (staggered), judged quiet by command in between
        const INPUT_EVERY: GameHour = 20 * DAY;
        const INPUT_MS: f64 = 3000.0;
        let lanes: Vec<(String, f64, f64)> = (0..40)
            .map(|i| {
                (
                    format!("lane{i:02}"),
                    10.0 + (i % 5) as f64 * 10.0,
                    if i % 10 == 0 { INPUT_MS } else { 0.0 },
                )
            })
            .collect();
        let input_done: RefCell<std::collections::BTreeMap<String, GameHour>> = RefCell::new(
            lanes
                .iter()
                .enumerate()
                .map(|(i, l)| (l.0.clone(), 6000 * DAY - (i as GameHour) * DAY / 4))
                .collect(),
        );
        let input_due = |lane: &str, now: GameHour| {
            input_done
                .borrow()
                .get(lane)
                .is_some_and(|t| now - t >= INPUT_EVERY)
        };
        let h0 = 6000 * DAY;
        let wall = Cell::new(0.0f64);
        let hour = |w: f64| h0 + (w / hour_ms) as GameHour;
        let last: RefCell<std::collections::BTreeMap<String, GameHour>> =
            RefCell::new(lanes.iter().map(|l| (l.0.clone(), h0)).collect());
        let longest: RefCell<std::collections::BTreeMap<String, GameHour>> =
            RefCell::new(Default::default());
        let last_full: Cell<Option<GameHour>> = Cell::new(None);
        let mut c = Cadence::default();
        let mut rows = Vec::new();
        let waits_at = |now: GameHour| -> std::collections::BTreeMap<String, GameHour> {
            last.borrow()
                .iter()
                .map(|(l, t)| (l.clone(), now - t))
                .collect()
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
                let names: Vec<(&str, &str)> =
                    lanes.iter().map(|l| (l.0.as_str(), l.0.as_str())).collect();
                let order: Vec<String> = slice_order(&names, &waits, &Default::default())
                    .into_iter()
                    .map(|(n, _)| n.to_string())
                    .collect();
                let cost = |n: &str| {
                    lanes
                        .iter()
                        .find(|l| l.0 == n)
                        .map(|l| (l.1, l.2))
                        .unwrap_or((0.0, 0.0))
                };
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
                    let (full, cause) =
                        turn_kind(last_full.get(), now, last_full.get().is_some(), Some(false));
                    if full {
                        wall.set(begin + full_ms);
                        last_full.set(Some(hour(wall.get())));
                        row = json!({"kind": "full", "cause": cause});
                    } else if let Some(first) =
                        order.iter().find(|n| waits.get(*n).is_some_and(|w| *w > 0))
                    {
                        let (cmd, input) = cost(first);
                        let order_due = input > 0.0 && input_due(first, now);
                        wall.set(wall.get() + cmd + if order_due { input } else { 0.0 });
                        turn(first);
                        if order_due {
                            input_done
                                .borrow_mut()
                                .insert(first.clone(), hour(wall.get()));
                        }
                        acted = order_due;
                        let rest: Vec<String> = order
                            .iter()
                            .filter(|n| *n != first && waits.get(*n).is_some_and(|w| *w > 0))
                            .cloned()
                            .collect();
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
                    .map(|(l, _)| {
                        format!("{l} (not reached: the slices served longer waits first)")
                    })
                    .collect();
                Ok(TickResult {
                    acted,
                    starved,
                    waits,
                    turn: row,
                    ..Default::default()
                })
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
        assert!(
            worst_after <= DAY + order_hours + 1,
            "gaps after: {worst_after} h ({after:?})"
        );
        // shorter than the old cadence's gap between its runs alone
        let old_gap = old.counters()["longest_run_gap_h"].as_i64().unwrap();
        assert!(
            worst_after < old_gap,
            "{worst_after} vs the old runs' gap {old_gap}"
        );
        assert_eq!(after.len(), 40);
        // a full run comes a game day after the last one ENDED, so each cycle is a game day plus the
        // run's own hours: fewer full runs than days (open: the old "one every game day" is not met
        // until the full run is cut into steps, the ignored step-3 test below)
        let cycle = DAY as u64 + (1000.0 / (3500.0 / DAY as f64)).ceil() as u64;
        let span = days as u64 * DAY as u64;
        assert!(
            new.full_runs * cycle <= span + cycle && (new.full_runs + 1) * cycle >= span,
            "{}",
            new.full_runs
        );
        assert!(new.slices > new.full_runs * 4, "slices {}", new.slices);
        for f in rows.iter().filter(|r| r["kind"] == "fault") {
            assert!(
                f["lanes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|l| l.as_str().unwrap().contains(" (")),
                "{f}"
            );
        }

        // a full run as long as the record's whole run: past a day, named with its cause
        let (long_gaps, rows, long) = campaign(false, 16_700.0, days);
        let worst_long = long_gaps.values().copied().max().unwrap_or(0);
        assert!(worst_long < worst_before, "{worst_long} vs {worst_before}");
        assert!(long.full_runs <= days as u64, "{}", long.full_runs);
        let faults: Vec<&Value> = rows.iter().filter(|r| r["kind"] == "fault").collect();
        assert!(!faults.is_empty());
        for f in faults {
            for l in f["lanes"].as_array().unwrap() {
                assert!(
                    l.as_str().unwrap().contains(" ("),
                    "a lane without its cause: {l}"
                );
            }
        }
    }

    /// STEP 3 OF THE EVENT-DRIVEN CADENCE (design, not built): with the full
    /// run's RECORDED walls (one run 3.9 s in peace, median 8.5 s, p90 41.8 s, at 3.5 s a game
    /// day) one full run blocks every lane for one to twelve game days. The design: the full run
    /// becomes resumable steps in the same urgency queue as the slices (strategy, the military
    /// block, events, picks, dated rows, due rows, owed lanes, the war's rounds), a cursor kept
    /// in the cadence's state; each turn runs steps until one game hour of wall is spent (the
    /// `SLICE_UNTIL` bound the slices already use: reads past it cut, orders never) and the next
    /// turn resumes at the cursor; the hourly army path keeps its priority (a core input order
    /// waiting cuts any turn, `TICK_CUT`); a step whose inputs did not change since its last
    /// run is skipped (finding 4/5: no costly assessment without a changed input). Proof: this
    /// test passes with the full run cut into steps of at most one game hour of wall. Today it
    /// fails: the worst wait with a 3.9 s full run is past a day and one order's hours.
    #[test]
    #[ignore = "step 3 not built: the full run is one blocking piece (see the doc)"]
    fn with_the_recorded_full_run_walls_every_lane_turns_within_a_day_and_one_input_order() {
        let order_hours = (3000.0 / (3500.0 / DAY as f64)).ceil() as GameHour;
        // SCHED1's record walls and the first bed of the cadence (25ab48e4: 2.2-9.3 s, one 40.4 s)
        for full_ms in [2200.0, 3900.0, 8500.0, 9300.0, 40_400.0, 41_800.0] {
            let (after, rows, _) = campaign(false, full_ms, 30);
            let worst = after.values().copied().max().unwrap_or(0);
            assert!(
                worst <= DAY + order_hours + 1,
                "full run {full_ms} ms: worst wait {worst} h"
            );
            for f in rows.iter().filter(|r| r["kind"] == "fault") {
                assert!(
                    f["lanes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|l| l.as_str().unwrap().contains(" (")),
                    "{f}"
                );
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
        assert_eq!(
            turn_kind(Some(h - 3), h, true, Some(false)),
            (false, "the full run of this game day is done")
        );
        assert!(
            !turn_kind(Some(h - 6), h, true, Some(false)).0,
            "a new calendar day alone is no full run"
        );
        assert!(
            turn_kind(Some(h - DAY), h, true, Some(false)).0,
            "a game day since the last full run ended"
        );
        assert!(turn_kind(Some(h - 1), h, false, Some(false)).0);
        assert!(turn_kind(Some(h - 1), h, true, Some(true)).0);
        assert!(turn_kind(Some(h - 1), h, true, None).1.contains("UNKNOWN"));
        let waits: std::collections::BTreeMap<String, GameHour> = [
            ("navy".to_string(), 30),
            ("fast:trade".to_string(), 50),
            ("mio".to_string(), 2),
        ]
        .into_iter()
        .collect();
        let order = slice_order(
            &[
                ("mio", "mio"),
                ("trade", "fast:trade"),
                ("navy", "navy"),
                ("fuel", "fuel"),
            ],
            &waits,
            &Default::default(),
        );
        assert_eq!(
            order.iter().map(|o| o.1).collect::<Vec<_>>(),
            ["fuel", "fast:trade", "navy", "mio"]
        );
    }

    /// THE SLICES BY URGENCY: a lane whose
    /// plan rows fell due an hour ago turns before a quiet lane waiting 30 hours; a lane past the
    /// starvation bound before both; a fuel shortage in the core's picture wakes the fuel and
    /// trade lanes, which then turn before the quiet lane; a fact UNKNOWN on either side wakes
    /// nobody; the wait only breaks ties.
    #[test]
    fn a_lane_due_an_hour_ago_turns_before_a_quiet_one_waiting_thirty_hours() {
        use std::collections::{BTreeMap, BTreeSet};
        let waits: BTreeMap<String, GameHour> = [
            ("quiet", 30),
            ("due", 1),
            ("starving", STARVE + 1),
            ("fuel", 3),
            ("fast:trade", 2),
            ("calm", 5),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let lanes = [
            ("quiet", "quiet"),
            ("due", "due"),
            ("starving", "starving"),
            ("fuel", "fuel"),
            ("trade", "fast:trade"),
            ("calm", "calm"),
        ];
        let mut urgency: BTreeMap<String, Urgency> = BTreeMap::new();
        urgency.insert(
            "due".into(),
            Urgency {
                due: true,
                ..Default::default()
            },
        );
        let order: Vec<&str> = slice_order(&lanes, &waits, &urgency)
            .into_iter()
            .map(|o| o.1)
            .collect();
        assert_eq!(order[..3], ["starving", "due", "quiet"], "{order:?}");
        // the wait alone breaks ties among the quiet
        assert_eq!(order[3..], ["calm", "fuel", "fast:trade"]);

        // a fuel shortage between two hours of the picture wakes the fuel and trade lanes
        let before = WakeFacts {
            hour: 10,
            fuel_short: Some(false),
            enemies: Some(BTreeSet::new()),
            ..Default::default()
        };
        let now = WakeFacts {
            hour: 11,
            fuel_short: Some(true),
            enemies: Some(BTreeSet::new()),
            ..Default::default()
        };
        let (woke, _) = wakes(&before, &now);
        for lane in ["fuel", "trade", "fast:trade"] {
            assert!(
                woke.iter().any(|(l, w)| *l == lane && w.contains("fuel")),
                "{lane}: {woke:?}"
            );
        }
        for (lane, why) in &woke {
            urgency.insert(
                lane.to_string(),
                Urgency {
                    woken: Some(why.clone()),
                    ..Default::default()
                },
            );
        }
        let order: Vec<&str> = slice_order(&lanes, &waits, &urgency)
            .into_iter()
            .map(|o| o.1)
            .collect();
        assert_eq!(
            order[..5],
            ["starving", "fuel", "fast:trade", "due", "quiet"],
            "{order:?}"
        );
        // UNKNOWN on either side wakes nobody; the unknown facts are named
        let unread = WakeFacts {
            hour: 11,
            ..Default::default()
        };
        assert!(wakes(&before, &unread).0.is_empty());
        assert!(wakes(&unread, &now).0.is_empty());
        assert!(unread.unknown().contains(&"fuel"));
        // a war begun, a state lost, a research finished, an alert raised
        let a = WakeFacts {
            hour: 1,
            enemies: Some(BTreeSet::new()),
            states: Some(40),
            research: Some(["t1".to_string()].into()),
            alerts: Some(BTreeSet::new()),
            ..Default::default()
        };
        let b = WakeFacts {
            hour: 2,
            enemies: Some(["POL".to_string()].into()),
            states: Some(39),
            research: Some(BTreeSet::new()),
            alerts: Some(["no_national_focus".to_string()].into()),
            ..Default::default()
        };
        let (woke, raised) = wakes(&a, &b);
        assert!(
            woke.iter()
                .any(|(l, w)| *l == "diplomacy" && w.contains("war begun with POL")),
            "{woke:?}"
        );
        assert!(woke
            .iter()
            .any(|(l, w)| *l == "occupation" && w.contains("states lost")));
        assert!(woke
            .iter()
            .any(|(l, w)| *l == "designs" && w.contains("research finished: t1")));
        assert_eq!(raised, ["no_national_focus"]);
    }

    /// The loop stops with the core and drives the tick on its own thread: active (the
    /// autopilot stands aside) only while it runs; the tick flag only while a tick runs; a core
    /// input order counted as waiting while it waits behind the tick.
    #[test]
    fn the_loop_stops_with_the_core_and_measures_core_orders_waiting() {
        let _host = HOST.lock().unwrap_or_else(|e| e.into_inner());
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
            assert!(
                active()
                    && TICK_RUNNING.load(Ordering::Relaxed)
                    && in_cadence()
                    && !other_than_tick()
            );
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
        let c = host(
            &stop,
            Duration::from_millis(1),
            &clock,
            &|| false,
            &tick,
            &|r, _, fact| {
                assert!(fact.is_some());
                rows.borrow_mut().extend(r);
            },
        );
        assert_eq!(c.started, 3);
        assert!(!active() && !TICK_RUNNING.load(Ordering::Relaxed) && !in_cadence());
        assert!(
            c.counters()["input_waits_behind_tick"]["count"]
                .as_u64()
                .unwrap()
                >= 3
        );
        assert!(!core_input_waiting());
    }

    /// ANY SPEED WITHOUT CONTROL (in multiplayer the players set the speed;
    /// a higher speed must never make the agent stop functioning). The game clock runs several
    /// times faster than the tick serves: each order costs three game hours of the game's clock
    /// (one real millisecond), so one full run of eight quiet orders would span 24 game hours. An
    /// urgent order (a unit in contact) arrives after the fourth order. Once the first run measured
    /// the hour, runs are cut into blocks of half the shortest tolerance, the next block re-sorts
    /// by urgency, so the urgent order is the next one sent; and while anything is pending the
    /// loop never sleeps between runs.
    #[test]
    fn at_a_clock_faster_than_service_the_most_urgent_order_goes_next_and_the_loop_never_idles() {
        let _host = HOST.lock().unwrap_or_else(|e| e.into_inner());
        let stop = AtomicBool::new(false);
        let hour = Cell::new(6000 * DAY);
        // (lane, its urgency): two lanes waiting at the start (the first run measures the hour)
        let pending: RefCell<Vec<(String, Option<Urgency>)>> =
            RefCell::new((0..2).map(|i| (format!("warm{i}"), None)).collect());
        let sent: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let events: RefCell<Vec<char>> = RefCell::new(Vec::new());
        let clock = || {
            events.borrow_mut().push('c');
            Some(hour.get())
        };
        let tick = || {
            events.borrow_mut().push('t');
            // the run's order of work: the slices' urgency order (the most urgent lane first)
            let order: Vec<String> = {
                let p = pending.borrow();
                let cands: Vec<(&str, &str)> =
                    p.iter().map(|(l, _)| (l.as_str(), l.as_str())).collect();
                let waits = p.iter().map(|(l, _)| (l.clone(), 1)).collect();
                let urg = p
                    .iter()
                    .filter_map(|(l, u)| u.clone().map(|u| (l.clone(), u)))
                    .collect();
                slice_order(&cands, &waits, &urg)
                    .into_iter()
                    .map(|(l, _)| l.to_string())
                    .collect()
            };
            for lane in order {
                // plan_run's budget point between orders
                if yield_now().is_some() {
                    return Ok(TickResult {
                        acted: true,
                        carried: Some(lane),
                        ..res(false, None, &[]).unwrap()
                    });
                }
                std::thread::sleep(Duration::from_millis(1));
                hour.set(hour.get() + 3);
                pending.borrow_mut().retain(|(l, _)| *l != lane);
                sent.borrow_mut().push(lane);
                // the lane's turn closed (plan_run's close_turn)
                lane_closed();
                if sent.borrow().len() == 2 {
                    pending
                        .borrow_mut()
                        .extend((0..8).map(|i| (format!("quiet{i}"), None)));
                }
                if sent.borrow().len() == 4 {
                    let u = Urgency {
                        woken: Some("a unit in contact".into()),
                        ..Default::default()
                    };
                    pending.borrow_mut().push(("contact".into(), Some(u)));
                }
            }
            if pending.borrow().is_empty() {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(TickResult {
                acted: !sent.borrow().is_empty(),
                ..res(false, None, &[]).unwrap()
            })
        };
        let c = host(
            &stop,
            Duration::from_millis(1),
            &clock,
            &|| false,
            &tick,
            &|_, _, _| {},
        );
        let sent = sent.into_inner();
        assert_eq!(sent.len(), 11, "{sent:?}");
        let at = sent.iter().position(|l| l == "contact").unwrap();
        // it arrived after the fourth order: one block later at most (a full run of the eight
        // quiet orders would have sent it last, at 10)
        assert!(
            at <= 6,
            "the urgent order waited behind quiet ones: {sent:?}"
        );
        assert!(
            c.slices + c.full_runs + c.started > 1 && c.yielded + c.acted > 1,
            "{}",
            c.counters()
        );
        // never idle: between two runs only the loop's own clock reads (top and end), no sleep
        let ev: String = events.into_inner().into_iter().collect();
        for gap in ev.split('t').skip(1) {
            assert!(gap.len() <= 2, "the loop idled with work pending: {ev}");
        }
    }

    /// THE FLOOR (CHAIN36 1936-1939, speed 5: 2184 runs cut before their first lane): a run whose
    /// block is spent before its first lane is not cut until one lane's turn closed; a core order
    /// may cut a run bare once, never twice in a row.
    #[test]
    fn a_run_is_never_cut_before_its_first_lane_twice_in_a_row() {
        // the block alone never cuts a run bare
        assert_eq!(yield_rule(0, 0, false, true), Ok(None));
        assert_eq!(yield_rule(1, 0, false, true), Ok(Some("block")));
        // a core order may cut bare once ...
        assert_eq!(yield_rule(0, 0, true, false), Ok(Some("core")));
        // ... and the next run closes a lane first
        assert!(yield_rule(0, 1, true, true).is_err());
        assert_eq!(yield_rule(1, 1, true, false), Ok(Some("core")));
        assert_eq!(yield_rule(0, 1, false, false), Ok(None));
    }

    /// A TICK CUT N TIMES IN A ROW STILL RUNS EVERY LANE: every run's block is spent before its
    /// first call (the fixed cost of speed 5) and every run is cut; still each run closes one
    /// lane's turn, and the slices' order hands those turns round, so all lanes turn within as many
    /// runs as there are lanes (runs come at least once a game hour: within lanes/24 game days).
    #[test]
    fn a_tick_cut_every_run_still_turns_every_lane_within_a_bounded_count_of_runs() {
        IN_CADENCE.with(|f| f.set(true));
        BARE_IN_ROW.with(|c| c.set(0));
        let lanes: Vec<(&str, &str)> = [
            "focus",
            "templates",
            "extras",
            "politics",
            "decisions",
            "trade",
            "diplomacy",
            "air",
        ]
        .iter()
        .map(|l| (*l, *l))
        .collect();
        let mut last_turn: std::collections::BTreeMap<String, GameHour> = Default::default();
        let mut cuts = 0;
        for run in 0..lanes.len() as GameHour {
            begin_run();
            // the block was spent before the run's first call
            BLOCK.with(|c| c.set(Some((Instant::now() - Duration::from_millis(1), 1))));
            // the fixed cost: reads before any lane are never cut
            for _ in 0..5 {
                assert_eq!(yield_now(), None, "run {run} cut before its first lane");
            }
            let waits: std::collections::BTreeMap<String, GameHour> = lanes
                .iter()
                .filter_map(|(_, k)| last_turn.get(*k).map(|t| (k.to_string(), run - t)))
                .collect();
            let (_, key) = slice_order(&lanes, &waits, &Default::default())[0];
            lane_closed();
            last_turn.insert(key.to_string(), run);
            // the block cuts right after the lane's turn: carried to the next run
            assert!(yield_now().is_some());
            cuts += 1;
            end_run();
            assert_eq!(BARE_IN_ROW.with(|c| c.get()), 0);
        }
        IN_CADENCE.with(|f| f.set(false));
        assert_eq!(cuts, lanes.len());
        assert_eq!(
            last_turn.len(),
            lanes.len(),
            "every lane turned: {last_turn:?}"
        );
    }

    /// A core input order waiting at every call: the first run is cut bare, the second closes a
    /// lane before it yields; at most every second run is bare.
    #[test]
    fn core_orders_waiting_at_every_call_leave_every_second_run_a_lane_turn() {
        // the rule as the run applies it (the core's waiter count is process-wide: not touched here)
        let mut bare_in_row = 0u32;
        let mut turned = 0;
        for _ in 0..6 {
            let mut progress = 0u64;
            let mut bare = false;
            if let Ok(Some(_)) = yield_rule(progress, bare_in_row, true, true) {
                bare = true;
            } else {
                progress += 1;
                turned += 1;
                assert_eq!(
                    yield_rule(progress, bare_in_row, true, true),
                    Ok(Some("core"))
                );
            }
            bare_in_row = if bare { bare_in_row + 1 } else { 0 };
            assert!(bare_in_row <= 1);
        }
        assert_eq!(turned, 3);
    }

    /// AN EMPTY FOCUS SLOT IS FILLED ON THE NEXT RUN: the game's standing alert raises its lane on
    /// each new game day (not only when it appears), and a raised lane goes ahead of lanes that
    /// merely waited a game day.
    #[test]
    fn a_standing_alert_raises_its_lane_each_new_game_day_ahead_of_waiting_lanes() {
        let alerts = |a: &[&str]| {
            Some(
                a.iter()
                    .map(|s| s.to_string())
                    .collect::<std::collections::BTreeSet<_>>(),
            )
        };
        let at = |hour, a| WakeFacts {
            hour,
            alerts: a,
            ..Default::default()
        };
        let d = 4000 * DAY;
        let before = at(
            d + 22,
            alerts(&["no_national_focus", "doctrines_available"]),
        );
        // the same game day: no wake (the appearance woke it)
        assert!(standing_alerts(&before, &at(d + 23, alerts(&["no_national_focus"]))).is_empty());
        // a new game day: the alerts still standing
        assert_eq!(
            standing_alerts(&before, &at(d + DAY, alerts(&["no_national_focus"]))),
            vec!["no_national_focus".to_string()]
        );
        // UNKNOWN alerts wake nobody
        assert!(standing_alerts(&before, &at(d + DAY, None)).is_empty());
        let cands = [("templates", "templates"), ("focus", "fast:focus")];
        let waits: std::collections::BTreeMap<String, GameHour> = [
            ("templates".to_string(), DAY + 6),
            ("fast:focus".to_string(), 2),
        ]
        .into();
        let urgency: std::collections::BTreeMap<String, Urgency> = [(
            "fast:focus".to_string(),
            Urgency {
                woken: Some("alert no_national_focus stands".into()),
                ..Default::default()
            },
        )]
        .into();
        assert_eq!(slice_order(&cands, &waits, &urgency)[0].1, "fast:focus");
    }

    /// CARRY-OVER KEEPS ORDER BY DUE DATE: lanes whose rows fell due go first, the one due longest
    /// (waiting longest) first; a lane past the starvation bound outranks them all.
    #[test]
    fn carried_lanes_keep_their_order_by_due_date() {
        let cands = [("a", "a"), ("b", "b"), ("c", "c"), ("d", "d")];
        let due = Urgency {
            due: true,
            ..Default::default()
        };
        let urgency: std::collections::BTreeMap<String, Urgency> =
            [("a".to_string(), due.clone()), ("b".to_string(), due)].into();
        let waits: std::collections::BTreeMap<String, GameHour> = [
            ("a".to_string(), 5),
            ("b".to_string(), 9),
            ("c".to_string(), DAY + 1),
            ("d".to_string(), STARVE),
        ]
        .into();
        let order: Vec<&str> = slice_order(&cands, &waits, &urgency)
            .iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(order, vec!["d", "b", "a", "c"]);
    }
}
