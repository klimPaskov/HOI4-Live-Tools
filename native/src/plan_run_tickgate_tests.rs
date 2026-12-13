//! THE TICK-LEVEL GATE (coordinator 9, 11 Dec 2026, after J2p): the supervisor's own call, the
//! real `run` with its real ticks, scheduler and lanes, driven against a fake game on a SIMULATED
//! WALL CLOCK (`sim_wall_set`): every tool call moves the clock by the length the live leg measured
//! for that tool, and the game's clock runs at the leg's measured rate while the calls run. The
//! leg's own scoring is asserted on the simulated dates.
//!
//! What is real: `run` (the loop the server's hoi4_plan_run calls), `tick`, the war block, the
//! lanes, the tick budget (`TickReads`), the fence, the speed rule, the executor's memory; plan
//! v3 as the leg ran it (live-j2p/plan_base.json).
//! What the record gives: the start moment (J2p day/1940_04_01_01: armies, supply, wars,
//! pockets), every call's length (cost.json: reads by their mean as the executor felt them, the
//! [step] lines' timing; orders one by one in the order the leg's [action] lines measured them,
//! the 44.3 s MIO trait included, plus the call path's measured share), the pause until the
//! player's unpause (137 s) and the game rate at speed 2 (575.6 ms a game hour, from the leg's
//! own budget stamps 04.02 and 04.21).
//! What is stubbed: the leg recorded no read bodies of the executor, so a read the start moment
//! does not hold answers as the replay's quiet game (`ReplayTools` fill: empty); the armies
//! move by the responsive game's rules (plan_replay_game.rs); state positions come from another
//! moment of the same map (positions are static), every listed state ours; the focus
//! completions, the diplomacy view and the war risk the declarations read are answered as the
//! leg's own record shows them on the day (Weserübung and Around the Maginot done, Declare war
//! offered, no joiner);
//! speeds 1 and 3 run at the default ratios of plan_speed.rs to the measured speed 2.
use super::plan_replay::{load, ReplayTools};
use super::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// The leg's measured lengths (cost.json).
struct Cost {
    reads: HashMap<String, f64>,
    orders: RefCell<HashMap<String, VecDeque<f64>>>,
    order_mean: HashMap<String, f64>,
    overhead: f64,
    unpause_s: f64,
    hour_ms2: f64,
    /// an order the record has no length for
    order_default: f64,
}

/// The simulated game: the clock (wall seconds, game hour, internal speed, paused) and the moment.
struct Sim<'a> {
    inner: &'a ReplayTools,
    cost: Cost,
    /// (wall at the last clock step, game hour then as a fraction, internal speed, paused)
    clock: RefCell<(f64, f64, i64, bool)>,
    /// every order: (wall, game hour, tool, args)
    pub orders: RefCell<Vec<(f64, GameHour, String, Value)>>,
    /// the longest single call (wall s, game hours at its speed, tool)
    pub longest: RefCell<Vec<(f64, f64, String)>>,
    calls: Cell<u64>,
    /// the targets a declaration was taken on: at war with us from then (hoi4_wars `enemies`)
    at_war: RefCell<Vec<String>>,
    /// per tool: (calls, wall ms) since the last `tally_take`
    tally: RefCell<BTreeMap<String, (u32, f64)>>,
    /// the whole drive: (read calls, read ms, order calls, order ms)
    totals: Cell<(u64, f64, u64, f64)>,
}

const DAY_MS_DEFAULT: [f64; 5] = [16000.0, 9000.0, 5119.0, 2741.0, 1340.0];

impl Sim<'_> {
    fn hour_ms(&self, internal: i64) -> f64 {
        let game = (internal + 1).clamp(1, 5) as usize;
        self.cost.hour_ms2 * DAY_MS_DEFAULT[game - 1] / DAY_MS_DEFAULT[1]
    }
    /// Moves the game's clock to the wall clock now.
    fn step_clock(&self) -> f64 {
        let wall = sim_wall_now().unwrap_or(0.0);
        let mut c = self.clock.borrow_mut();
        // the player's unpause at speed 2 (internal 1), as the leg's own hoi4_time call
        if c.3 && wall >= self.cost.unpause_s {
            c.0 = self.cost.unpause_s;
            c.3 = false;
            c.2 = 1;
        }
        if !c.3 && wall > c.0 {
            c.1 += (wall - c.0) * 1000.0 / self.hour_ms(c.2);
        }
        c.0 = wall;
        c.1
    }
    fn hour(&self) -> GameHour {
        self.step_clock() as GameHour
    }
    fn spend(&self, ms: f64, name: &str) {
        let speed = self.clock.borrow().2;
        let wall = sim_wall_now().unwrap_or(0.0);
        sim_wall_set(Some(wall + ms / 1000.0));
        self.step_clock();
        if ms >= 5000.0 {
            self.longest.borrow_mut().push((
                ms / 1000.0,
                ms / self.hour_ms(speed),
                name.to_string(),
            ));
        }
    }
}

thread_local! {
    /// The real instant the last simulated call returned: the executor's own time runs from it
    /// to the next call (see `executor_ms`).
    static LAST_END: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    /// Tool -> (calls, the executor's own real ms before them).
    static EXECUTOR_MS: RefCell<BTreeMap<String, (u32, f64)>> = const { RefCell::new(BTreeMap::new()) };
}

/// The executor's own real time between simulated calls, by the tool it led to (the gate's
/// measurement of the code path the record's felt cost includes; run in release for the leg's
/// figures).
fn executor_ms() -> Vec<(String, (u32, f64))> {
    let mut v: Vec<_> = EXECUTOR_MS
        .with(|m| m.borrow().clone())
        .into_iter()
        .collect();
    v.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
    v
}

impl Tools for Sim<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if let Some(t) = LAST_END.with(|c| c.get()) {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            EXECUTOR_MS.with(|m| {
                let mut m = m.borrow_mut();
                let e = m.entry(name.to_string()).or_default();
                e.0 += 1;
                e.1 += ms;
            });
        }
        let out = self.call_inner(name, args);
        LAST_END.with(|c| c.set(Some(std::time::Instant::now())));
        out
    }
}

impl Sim<'_> {
    fn call_inner(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls.set(self.calls.get() + 1);
        let order = args.get("request_id").is_some();
        let ms = if order {
            let next = self
                .cost
                .orders
                .borrow_mut()
                .get_mut(name)
                .and_then(VecDeque::pop_front);
            next.or_else(|| self.cost.order_mean.get(name).copied())
                .unwrap_or(self.cost.order_default)
                + self.cost.overhead
        } else {
            match name {
                "hoi4_overview" | "hoi4_time" => 3.0,
                _ => self
                    .cost
                    .reads
                    .get(name)
                    .copied()
                    .unwrap_or(self.cost.overhead),
            }
        };
        let before = self.hour();
        let t = &mut *self.tally.borrow_mut();
        let traced = std::env::var("GATE_TRACE").ok().and_then(|v| {
            let (a, b) = v.split_once('-')?;
            Some((date_hour(a)?, date_hour(b)?))
        });
        if traced.is_some_and(|(a, b)| before >= a && before < b) {
            eprintln!(
                "[gate-call] {} {:.1} {name} {ms:.0} {}",
                hour_ymd(before),
                self.step_clock() % 24.0,
                args.to_string().chars().take(90).collect::<String>()
            );
        }
        if traced.is_some() && std::env::var_os("GATE_BT").is_some_and(|v| v == name) {
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            if std::env::var_os("GATE_BTRAW").is_some() {
                eprintln!("[gate-raw] {bt}");
            }
            let fns: Vec<&str> = bt
                .lines()
                .filter(|l| {
                    l.contains("hoi4_live_native::")
                        && !l.contains("tickgate")
                        && !l.contains("Tools")
                        && !l.contains("as core")
                })
                .map(|l| {
                    l.trim()
                        .trim_start_matches(|c: char| c.is_ascii_digit() || c == ':' || c == ' ')
                })
                .take(9)
                .collect();
            eprintln!("[gate-bt] {name} {} <- {}", args, fns.join(" <- "));
        }
        if std::env::var_os("GATE_ARGS").is_some_and(|v| v == name) {
            eprintln!("[gate-args] {} {name} {args}", hour_ymd(before));
        }
        let e = t.entry(name.to_string()).or_insert((0, 0.0));
        e.0 += 1;
        e.1 += ms;
        if !matches!(name, "hoi4_overview" | "hoi4_time") {
            let mut tot = self.totals.get();
            if order {
                tot.2 += 1;
                tot.3 += ms;
            } else {
                tot.0 += 1;
                tot.1 += ms;
            }
            self.totals.set(tot);
        }
        self.spend(ms, name);
        let now = self.hour();
        if let Some(g) = self.inner.game.borrow_mut().as_mut() {
            g.advance(now);
        }
        match name {
            "hoi4_overview" => {
                let c = self.clock.borrow();
                let raw = c.1 as GameHour;
                return Ok(json!({"player": "GER", "country": "GER", "speed": c.2,
                    "paused": c.3, "date": {"raw": raw, "text": hour_ymd(raw)}}));
            }
            "hoi4_time" if order => {
                if let Some(s) = args["speed"].as_i64() {
                    self.step_clock();
                    self.clock.borrow_mut().2 = s.clamp(0, 4);
                }
                self.orders.borrow_mut().push((
                    sim_wall_now().unwrap_or(0.0),
                    now,
                    name.into(),
                    args.clone(),
                ));
                return Ok(json!({"receipt": {"status": "Verified"}, "in_process": true}));
            }
            // the target's diplomacy view offers Declare war (the leg's declarations went out at
            // the hold bound, so the view offered it)
            "hoi4_diplomacy" if !order => {
                return Ok(json!({"actions": [{"key": "declare_war", "enabled": true}]}))
            }
            // nobody joins the target (the leg's declarations drew no joiner)
            "hoi4_war_risk" => return Ok(json!({"would_join": []})),
            "hoi4_focus_completed" => {
                return Ok(json!({"completed": ["GER_operation_weserubung", "GER_around_maginot"]}))
            }
            _ => {}
        }
        if order {
            self.orders.borrow_mut().push((
                sim_wall_now().unwrap_or(0.0),
                before,
                name.into(),
                args.clone(),
            ));
            // a declaration taken: the target is at war with us from now (the game's own answer)
            if name == "hoi4_diplomacy_act" && args.to_string().contains("declare") {
                for v in args.as_object().into_iter().flatten().map(|(_, v)| v) {
                    if let Some(t) = v
                        .as_str()
                        .filter(|t| t.len() == 3 && t.chars().all(|c| c.is_ascii_uppercase()))
                    {
                        self.at_war.borrow_mut().push(t.to_string());
                    }
                }
            }
        }
        let mut out = self.inner.call(name, args);
        if name == "hoi4_wars" {
            if let Ok(body) = out.as_mut() {
                for t in self.at_war.borrow().iter() {
                    if let Some(e) = body["wars"]["enemies"].as_array_mut() {
                        if !e.iter().any(|x| x == t) {
                            e.push(json!(t));
                        }
                    }
                    if let Some(f) = body["wars"]["fighting"].as_array_mut() {
                        if !f.iter().any(|x| x == t) {
                            f.push(json!(t));
                        }
                    }
                }
            }
        }
        out
    }
}

fn cost_of(fixture: &Value) -> Cost {
    let mut reads: HashMap<String, f64> = fixture["reads"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_f64().unwrap_or(0.0)))
                .collect()
        })
        .unwrap_or_default();
    let mut orders = HashMap::new();
    let mut order_mean = HashMap::new();
    for (k, v) in fixture["orders"].as_object().into_iter().flatten() {
        let q: VecDeque<f64> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if !q.is_empty() {
            order_mean.insert(k.clone(), q.iter().sum::<f64>() / q.len() as f64);
        }
        orders.insert(k.clone(), q);
    }
    // THE PATH'S COST (coordinator 9, 11 Dec 2026): the record's felt cost of a call is what the
    // tool serves plus the supervisor's path, about 200 ms a call in J2p (`overhead_ms`; the
    // executor's own time between calls measures 0.06 ms a call in release). GATE_PATH_MS models
    // the path at another cost: every read and order pays it instead of the record's.
    let recorded = fixture["overhead_ms"].as_f64().unwrap_or(200.0);
    let path = std::env::var("GATE_PATH_MS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(recorded);
    for ms in reads.values_mut() {
        *ms = (*ms - recorded).max(1.0) + path;
    }
    Cost {
        reads,
        orders: RefCell::new(orders),
        order_mean,
        overhead: path,
        unpause_s: fixture["unpause_s"].as_f64().unwrap_or(0.0),
        hour_ms2: fixture["hour_ms_speed2"].as_f64().unwrap_or(575.6),
        order_default: 2000.0,
    }
}

/// What the gate saw, per simulated run of the supervisor.
#[derive(Default)]
struct Seen {
    /// per war-block step: the game hours it ran at (`wbran:` stamps as they changed)
    steps: HashMap<String, Vec<GameHour>>,
    /// the run lines: (game hour at the start, wall s, the result's first line)
    runs: Vec<(GameHour, f64, String)>,
    /// the simulator's (read calls, read ms, order calls, order ms) over the drive
    totals: (u64, f64, u64, f64),
    /// a game day's wall ms at speed 2 (the war's speed)
    day_ms2: f64,
}

const MOMENT: &str = "live-j2p/1940.04.01.01";

/// Drives the supervisor's calls of `run` until the game reaches `until`; returns the simulator's
/// order log, the longest calls and what was seen.
/// The simulator's orders: (wall second, game hour, tool, arguments).
type Orders = Vec<(f64, GameHour, String, Value)>;

fn drive(until: GameHour) -> (Orders, Vec<(f64, f64, String)>, Seen, State) {
    drive_with(until, None)
}

/// [`drive`] with the call costs given (None: the record's, cost.json).
fn drive_with(
    until: GameHour,
    costs: Option<Box<dyn Fn(Cost) -> Cost>>,
) -> (Orders, Vec<(f64, f64, String)>, Seen, State) {
    let mut m = load(MOMENT);
    m.game_on();
    m.tools.fill.set(true);
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/replay")
                .join(MOMENT)
                .join("cost.json"),
        )
        .expect("cost.json"),
    )
    .expect("cost.json parses");
    let plan_path = m.run_dir.join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec(&m.plan).unwrap()).unwrap();
    sim_wall_set(Some(0.0));
    let sim = Sim {
        inner: &m.tools,
        cost: match &costs {
            Some(f) => f(cost_of(&fixture)),
            None => cost_of(&fixture),
        },
        clock: RefCell::new((0.0, m.now as f64, 1, true)),
        orders: RefCell::new(Vec::new()),
        longest: RefCell::new(Vec::new()),
        calls: Cell::new(0),
        at_war: RefCell::new(Vec::new()),
        tally: RefCell::new(BTreeMap::new()),
        totals: Cell::new((0, 0.0, 0, 0.0)),
    };
    let mut state = std::mem::take(&mut m.state);
    state.issues.set_run_dir(&m.run_dir);
    // the lengths the run before measured (J2o: hoi4_mio_trait 4.4 s then 52.7 s), as a run's
    // state carries them (`toolms:`, see `long_call_rule`); J2p's own start state predates that
    state.done.insert("toolms:hoi4_mio_trait".into(), 52666);
    let mut seen = Seen::default();
    let mut guard = 0;
    while sim.hour() < until && guard < 5000 {
        guard += 1;
        let at = sim.hour();
        let began = sim_wall_now().unwrap_or(0.0);
        let out = run(&mut state, &sim, &plan_path, "l", 60);
        let said = match &out {
            Ok(v) => {
                let first = v["actions"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(110)
                    .collect::<String>();
                format!("{} {first}", v["reason"])
            }
            Err(e) => format!("error {}: {}", e.code, e.message),
        };
        let mut t: Vec<(String, (u32, f64))> = std::mem::take(&mut *sim.tally.borrow_mut())
            .into_iter()
            .collect();
        t.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
        let top: Vec<String> = t
            .iter()
            .take(6)
            .map(|(k, (n, ms))| format!("{k} x{n} {:.0}", ms))
            .collect();
        seen.runs.push((
            at,
            sim_wall_now().unwrap_or(0.0) - began,
            format!("{said} | {}", top.join(", ")),
        ));
        for (k, v) in &state.done {
            if let Some(step) = k.strip_prefix("wbran:") {
                let row = seen.steps.entry(step.to_string()).or_default();
                if row.last() != Some(v) {
                    row.push(*v);
                }
            }
        }
        // the supervisor calls again at once; a run that did nothing waits a game hour's wall
        if sim_wall_now().unwrap_or(0.0) - began < 0.01 {
            sim.spend(500.0, "supervisor");
        }
    }
    sim_wall_set(None);
    seen.totals = sim.totals.get();
    seen.day_ms2 = sim.hour_ms(1) * 24.0;
    let orders = sim.orders.borrow().clone();
    let longest = sim.longest.borrow().clone();
    (orders, longest, seen, state)
}

/// The game hour of the first declaration order on `tag`, if any.
fn declared(orders: &[(f64, GameHour, String, Value)], tag: &str) -> Option<GameHour> {
    orders
        .iter()
        .find(|(_, _, n, a)| {
            n == "hoi4_diplomacy_act"
                && a.to_string().contains("declare")
                && a.to_string().contains(&format!("\"{tag}\""))
        })
        .map(|(_, h, _, _)| *h)
}

/// J2p (coordinator 9, 11 Dec 2026, FAULTS R-q21): DEN declared only at the hold bound (04.20.20),
/// NOR never; every tick across 04.09-04.19 ended at its budget; war steps 122-427 game hours
/// apart. The leg's scoring on the simulated dates: DEN and NOR declared on 04.09 or 04.10; HOL,
/// BEL, LUX on 05.10 or 05.11; every war step at least once a game day while a war or a dated
/// declaration is within 10 days (Germany is at war with France and Britain from the start, so the
/// whole span); no single call over one game day.
#[test]
#[ignore = "tick-level gate: run with --ignored (about a minute)"]
fn j2p_tick_gate_declarations_on_their_day_and_war_steps_daily() {
    let end = date_hour("1940.5.12").unwrap();
    let (orders, longest, seen, state) = drive(end);
    let show =
        |h: Option<GameHour>| h.map_or("never".to_string(), |h| format!("{} ({h})", hour_ymd(h)));
    let mut report = Vec::new();
    for tag in ["DEN", "NOR", "HOL", "BEL", "LUX"] {
        report.push(format!("{tag} declared {}", show(declared(&orders, tag))));
    }
    // THE BAR (coordinator 9, 11 Dec 11:40): a war step runs at least once a game day; a gap
    // that carries a dated declaration burst (a declaration order inside it) is war work and may
    // last up to two game days
    let bursts: Vec<GameHour> = orders
        .iter()
        .filter(|(_, _, n, a)| n == "hoi4_diplomacy_act" && a.to_string().contains("declare"))
        .map(|(_, h, _, _)| *h)
        .collect();
    let mut over: Vec<String> = Vec::new();
    let mut gaps: Vec<(String, GameHour)> = seen
        .steps
        .iter()
        .map(|(step, hours)| {
            let mut gap = 0;
            let mut from = 0;
            let mut prev = date_hour("1940.4.1").unwrap();
            for h in hours.iter().chain(std::iter::once(&end)) {
                let span = h.saturating_sub(prev);
                let burst = bursts.iter().any(|b| *b >= prev && *b <= *h);
                if span > if burst { 2 * DAY } else { DAY } {
                    over.push(format!(
                        "war step {step}: {span} game hours without a run from {}{}",
                        hour_ymd(prev),
                        if burst {
                            " (a declaration burst inside)"
                        } else {
                            ""
                        }
                    ));
                }
                if span > gap {
                    gap = span;
                    from = prev;
                }
                prev = *h;
            }
            eprintln!("[gate-gap] {step} {gap} h from {}", hour_ymd(from));
            (step.clone(), gap)
        })
        .collect();
    gaps.sort_by_key(|(_, g)| std::cmp::Reverse(*g));
    report.push(format!(
        "war-step longest gaps (game hours): {}",
        gaps.iter()
            .map(|(s, g)| format!("{s} {g}"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let never: Vec<&str> = WAR_BLOCK_STEPS
        .iter()
        .copied()
        .filter(|s| !seen.steps.contains_key(*s))
        .collect();
    report.push(format!("war steps never run: {never:?}"));
    report.push(format!(
        "calls over 5 s: {}",
        longest
            .iter()
            .map(|(s, h, t)| format!("{t} {s:.1} s = {h:.0} h"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let cpu = executor_ms();
    let total: f64 = cpu.iter().map(|(_, (_, ms))| ms).sum();
    let n: u32 = cpu.iter().map(|(_, (n, _))| n).sum();
    report.push(format!(
        "executor's own real time: {total:.0} ms over {n} calls ({:.2} ms a call); by the next \
         tool: {}",
        total / f64::from(n.max(1)),
        cpu.iter()
            .take(8)
            .map(|(t, (n, ms))| format!("{t} x{n} {:.1} ms each", ms / f64::from(*n)))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    report.push(format!(
        "speed orders: {:?}",
        orders
            .iter()
            .filter(|(_, _, n, _)| n == "hoi4_time")
            .map(|(_, h, _, a)| format!("{} speed {}", hour_ymd(*h), a["speed"]))
            .collect::<Vec<_>>()
    ));
    for (h, secs, said) in &seen.runs {
        eprintln!("[gate] {} {secs:5.1} s {said}", hour_ymd(*h));
    }
    for line in &report {
        eprintln!("[gate] {line}");
    }
    if std::env::var_os("GATE_NOTES").is_some() {
        for (k, v) in plan_affairs::notes(&state) {
            eprintln!("[gate-note] {k}: {v}");
        }
    }
    let on = |tag: &str, from: &str, to: &str| {
        declared(&orders, tag)
            .is_some_and(|h| h >= date_hour(from).unwrap() && h < date_hour(to).unwrap() + DAY)
    };
    let mut fails = Vec::new();
    for (tag, from, to) in [
        ("DEN", "1940.4.9", "1940.4.10"),
        ("NOR", "1940.4.9", "1940.4.10"),
        ("HOL", "1940.5.10", "1940.5.11"),
        ("BEL", "1940.5.10", "1940.5.11"),
        ("LUX", "1940.5.10", "1940.5.11"),
    ] {
        if !on(tag, from, to) {
            fails.push(format!(
                "{tag} not declared {from}-{to}: {}",
                show(declared(&orders, tag))
            ));
        }
    }
    fails.extend(over);
    // a checkpoint is judged within a game day of its date (coordinator 9: plan v3's
    // cp_1940_weser_den, by 04.20)
    let by = date_hour("1940.4.20").unwrap();
    match state.strategy.checkpoints.get("cp_1940_weser_den") {
        Some((at, met)) if *at < by + DAY => report.push(format!(
            "cp_1940_weser_den judged {} (met {met})",
            hour_ymd(*at)
        )),
        other => fails.push(format!(
            "cp_1940_weser_den not judged within a day of 04.20: {:?}",
            other.map(|(at, met)| (hour_ymd(*at), *met))
        )),
    }
    if !never.is_empty() {
        fails.push(format!("war steps never run: {never:?}"));
    }
    for (s, h, t) in &longest {
        if *h > DAY as f64 {
            fails.push(format!("{t}: one call of {s:.1} s spans {h:.0} game hours"));
        }
    }
    assert!(
        fails.is_empty(),
        "tick-level gate failed:\n{}",
        fails.join("\n")
    );
}

/// R-q21 (J2p, 04.08): the 44.3 s `hoi4_mio_trait` listing went with the lease past `act`'s fence.
/// An input call outside `act` meets the fence of a dated declaration: deferred on its eve while
/// its length is unknown, never the declaration itself; a call without the lease is a read.
#[test]
fn an_input_call_outside_act_meets_the_dated_fence() {
    let gate = |at: GameHour, long_bar: Option<f64>| super::TickGate {
        fence: Some(1000),
        at,
        began: super::wall_secs(),
        day_ms: 9000.0,
        speed: 2,
        long_bar,
    };
    super::TICK_GATE.with(|c| c.set(Some(gate(960, None))));
    assert!(super::fence_gate("hoi4_mio_trait").is_some());
    assert!(super::fence_gate("hoi4_diplomacy_act").is_none());
    super::TICK_GATE.with(|c| c.set(Some(gate(900, None))));
    assert!(
        super::fence_gate("hoi4_mio_trait").is_none(),
        "four days ahead: no eve yet"
    );
    // the long-call class: 44 s against a game day of 16 s at speed 1
    super::note_tool_secs("hoi4_mio_trait", 44.3);
    super::TICK_GATE.with(|c| c.set(Some(gate(900, Some(16.0)))));
    assert!(super::fence_gate("hoi4_mio_trait").is_some());
    super::note_tool_secs("hoi4_mio_trait", 4.4);
    assert!(super::fence_gate("hoi4_mio_trait").is_none());
    super::TICK_GATE.with(|c| c.set(None));
    assert!(super::fence_gate("hoi4_mio_trait").is_none());
}

/// J3b fault B, the executor's half (11 Dec 2026): dip_declare_den, due since 04.09 and never sent
/// (Denmark out of the war), headed every tick from 05.01 to 07.11; the strategy was never
/// judged, cp_1940_lowlands (by 05.31) never read missed and its `else` contingency
/// C_france_stall never applied, with no model call needed. A due declaration heads the tick
/// for DATED_HEAD_SPAN only: the missed checkpoint's contingency is applied by the executor.
#[test]
fn j3b_a_declaration_that_never_goes_out_does_not_starve_the_checkpoints() {
    struct NoReads;
    impl Tools for NoReads {
        fn call(&self, _: &str, _: &Value) -> crate::error::Result<Value> {
            Ok(json!({}))
        }
    }
    let plan = json!({
        "war": {"enemies": ["DEN"]},
        "diplomacy": [{"action": "declare", "id": "dip_declare_den", "target": "DEN",
                       "when": {"all": ["date >= 1940.4.9"]}}],
        "checkpoints": [{"id": "cp_1940_lowlands", "by": "1940.5.31",
                         "must": ["date >= 1941.1.1"], "else": "contingency:C_france_stall"}],
        "contingencies": [{"id": "C_france_stall", "revise": "quick",
                           "when": {"all": ["date >= 1940.6.9"]}}]});
    let mut state = State::default();
    let now = crate::plan_predicate::date_hour("1940.6.1").unwrap();
    state.sched.dated_head = dated_head(&state, &plan, now);
    strategy_step(&mut state, &NoReads, &plan, now);
    assert!(
        !state.sched.dated_head
            && state
                .strategy
                .checkpoints
                .get("cp_1940_lowlands")
                .is_some_and(|c| !c.1)
            && state.strategy.contingencies.contains_key("C_france_stall"),
        "head {} checkpoints {:?} contingencies {:?}",
        state.sched.dated_head,
        state.strategy.checkpoints,
        state.strategy.contingencies
    );
    // on its day the declaration still heads the tick
    let day = crate::plan_predicate::date_hour("1940.4.9").unwrap();
    assert!(dated_head(&state, &plan, day));
}

/// One measured drive of the war weeks (F2, F3, F4 marks).
#[derive(Debug)]
#[allow(dead_code)] // read through Debug in the report
struct Pace {
    days: f64,
    step_p50_ms: f64,
    step_p95_ms: f64,
    ticks_per_day: f64,
    orders_per_day: f64,
    reads_made_per_tick: f64,
    reads_again_per_tick: f64,
    read_ms_per_day: f64,
    order_ms_mean: f64,
    day_ms: f64,
    /// orders a game day at speed 2 the wall left after one tick's reads allows at the mean
    /// order length: the executor's capacity when the war asks for it
    possible_per_day: f64,
}

fn pace(days: i64, keep_land: bool, costs: Option<Box<dyn Fn(Cost) -> Cost>>) -> Pace {
    let start = date_hour("1940.4.1").unwrap() + 1;
    super::LAND_KEEP.with(|c| c.set(keep_land));
    let ticks0 = 0;
    let again0 = super::TICK_REREADS.with(|c| c.get());
    super::REREAD_TOOLS.with(|m| m.borrow_mut().clear());
    super::TICK_WALLS.with(|m| m.borrow_mut().clear());
    super::READ_TOOLS.with(|m| m.borrow_mut().clear());
    let (orders, _, seen, state) = drive_with(start + days * DAY, costs);
    let mut made: Vec<(String, u64)> = super::READ_TOOLS
        .with(|m| m.borrow().clone())
        .into_iter()
        .collect();
    made.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    eprintln!("[pace-reads] made {:?}", &made[..made.len().min(14)]);
    eprintln!(
        "[pace-reads] again {:?}",
        super::REREAD_TOOLS.with(|m| m.borrow().clone())
    );
    super::LAND_KEEP.with(|c| c.set(true));
    let again = super::TICK_REREADS.with(|c| c.get()) - again0;
    let ticks = (state.sched.ticks - ticks0).max(1) as f64;
    let span = days as f64;
    let (reads, read_ms, n, order_ms) = seen.totals;
    let order_mean = if n > 0 { order_ms / n as f64 } else { 0.0 };
    let read_day = read_ms / span;
    // a tick's reads (wall ms) and the orders a game day the rest of the day leaves room for
    let tick_read_ms = read_day / (ticks / span);
    let mut walls: Vec<f64> =
        super::TICK_WALLS.with(|w| w.borrow().iter().map(|s| s * 1000.0).collect());
    walls.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| {
        walls
            .get(((walls.len() as f64 - 1.0) * p).round() as usize)
            .copied()
            .unwrap_or(0.0)
    };
    eprintln!(
        "[pace-step] ticks {} step ms p50 {:.0} p95 {:.0} max {:.0}; tick reads {:.0} ms",
        walls.len(),
        pct(0.5),
        pct(0.95),
        pct(1.0),
        tick_read_ms
    );
    let mut by: BTreeMap<&str, u32> = BTreeMap::new();
    for o in &orders {
        *by.entry(o.2.as_str()).or_insert(0) += 1;
    }
    eprintln!("[pace-orders] {by:?}");
    Pace {
        step_p50_ms: pct(0.5),
        step_p95_ms: pct(0.95),
        days: span,
        ticks_per_day: ticks / span,
        orders_per_day: n as f64 / span,
        reads_made_per_tick: reads as f64 / ticks,
        reads_again_per_tick: again as f64 / ticks,
        read_ms_per_day: read_day,
        order_ms_mean: order_mean,
        day_ms: seen.day_ms2,
        possible_per_day: ((seen.day_ms2 - tick_read_ms).max(0.0)) / order_mean.max(1.0),
    }
}

/// Call lengths of the fast-read route (CONTRACT.md: a read from the shared image, an order by the
/// game's own command): 20 ms a read, 100 ms an order, 5 ms the call path. Assumed lengths for the
/// comparison only, not marks; the battery's live bed measures the real ones.
fn contract_costs(mut c: Cost) -> Cost {
    for v in c.reads.values_mut() {
        *v = 20.0;
    }
    c.orders = RefCell::new(HashMap::new());
    c.order_mean = HashMap::new();
    c.order_default = 100.0;
    c.overhead = 5.0;
    c.reads.insert("hoi4_camera".into(), 20.0);
    c
}

/// F2 (coordinator 10, 13 Dec 2026; FUNDAMENTALS v2: measure, no fixed number): the war weeks
/// of the J2p moment (Germany at war with France and Britain, 1940.04) driven through the real
/// `run` on the simulated clock, three times: the old read rule (an army's order forgot the land
/// reads), the new one at the record's call lengths, and the new one at the fast-read contract's
/// lengths. Prints ticks and orders a game day, reads made and made again a tick with the reason
/// of every repeat, tick wall time p50/p95, and the orders a game day one tick's reads leave room
/// for. Fails when an army's order makes a land read be read again in its tick (the structural
/// property), or when the new rule repeats more reads a tick than the old one.
#[test]
#[ignore = "war-weeks pace replay: run with --ignored --nocapture (about a minute)"]
fn f2_war_weeks_pace_one_read_of_a_fact_a_tick() {
    let days = std::env::var("GATE_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let before = pace(days, false, None);
    let after = pace(days, true, None);
    let after_land: u64 = super::REREAD_TOOLS.with(|m| {
        m.borrow()
            .iter()
            .filter(|(k, _)| k.contains(" after hoi4_army_"))
            .map(|(_, n)| *n)
            .sum()
    });
    let fast = pace(days, true, Some(Box::new(contract_costs)));
    for (name, p) in [
        (
            "before (land orders forget the land reads), record costs",
            &before,
        ),
        ("after (one read a tick), record costs", &after),
        ("after, contract costs", &fast),
    ] {
        eprintln!("[pace] {name}: {p:?}");
    }
    assert_eq!(
        after_land, 0,
        "an army's order made a land read be read again in its tick"
    );
    assert!(
        after.reads_again_per_tick <= before.reads_again_per_tick,
        "{before:?} {after:?}"
    );
}
