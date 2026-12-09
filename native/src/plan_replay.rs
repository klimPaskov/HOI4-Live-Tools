//! Replay gate (coordinator 8, 9 Dec 2026; c8/b-evidence/GATE.md): the executor's decisions at a
//! recorded moment of a real run, with no game and no model. A moment is a slice of the run's
//! records under `native/tests/replay/<date>/`, written by the extractor
//! (`c8/c-builder/extract_replay.py`, which reads the records and never edits them):
//!
//! - `snapshot.json`: the run's state snapshot sections the gate reads, and the active phase
//! - `plan.json`: `{"set", "remove"}` over `plan_base.json` (the plan as the host last set it)
//! - `issues_open.json`: the monitor's issues folded up to the moment
//! - `bodies.jsonl`: the recorded read replies near the moment (tool, args, body)
//! - `states.json`: the own states with their positions (hoi4_states of the own tag)
//! - `memory.json`: the run's plan_state.json, work dated at or before the moment
//!
//! [`ReplayTools`] answers reads from those bodies and records every order (answered Verified,
//! as the test fakes do). What it cannot prove: that an order executes in the game, how the game
//! answers it, input contention, timing, and what the player chooses.
use super::*;
use std::cell::RefCell;
use std::path::PathBuf;

fn fixture(date: &str, file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("replay")
        .join(date)
        .join(file)
}

fn read_json(path: &std::path::Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("replay fixture {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("replay fixture {}: {e}", path.display()))
}

/// The recorded game at one moment: reads from the run's bodies, orders recorded.
pub(super) struct ReplayTools {
    reads: Vec<(String, Value, Value)>,
    tag: String,
    states: Value,
    snap: Value,
    /// every order sent (tool, args without the lease and request id), in order
    pub(super) acts: RefCell<Vec<(String, Value)>>,
    /// reads with no recorded or synthesized answer (answered `replay_unrecorded`)
    pub(super) unrecorded: RefCell<Vec<String>>,
}

impl ReplayTools {
    fn states_query(&self, args: &Value) -> Value {
        let query = args["query"].as_str().unwrap_or_default();
        let rows: Vec<Value> = list(&self.states, "states")
            .iter()
            .filter(|r| {
                query.is_empty()
                    || query == self.tag
                    || r["state_id"].as_i64().map(|i| i.to_string()).as_deref() == Some(query)
                    // another tag: the own states it controls (what the game's read of its
                    // controlled states would hold of ours)
                    || r["controller"].as_str() == Some(query)
            })
            .cloned()
            .collect();
        json!({"tag": self.tag, "states": rows})
    }

    /// Orders of `tool`.
    pub(super) fn sent(&self, tool: &str) -> Vec<Value> {
        self.acts
            .borrow()
            .iter()
            .filter(|(n, _)| n == tool)
            .map(|(_, a)| a.clone())
            .collect()
    }
}

impl Tools for ReplayTools {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let mut a = args.clone();
        if let Some(o) = a.as_object_mut() {
            o.remove("lease_token");
        }
        if args.get("request_id").is_some() {
            if let Some(o) = a.as_object_mut() {
                o.remove("request_id");
            }
            self.acts.borrow_mut().push((name.to_string(), a));
            return Ok(json!({"receipt": {"status": "Verified"}}));
        }
        if name == "hoi4_states" {
            return Ok(self.states_query(&a));
        }
        if let Some((_, _, body)) = self.reads.iter().find(|(t, x, _)| t == name && *x == a) {
            return Ok(body.clone());
        }
        if let Some((_, _, body)) = self.reads.iter().rev().find(|(t, _, _)| t == name) {
            return Ok(body.clone());
        }
        match name {
            "hoi4_battles" => Ok(json!({
                "player": self.tag,
                "list": self.snap["battles"]["list"],
                "summary": self.snap["battles"]["summary"],
                "battles": self.snap["battles"]["count"]})),
            "hoi4_overview" => Ok(json!({"player": self.tag, "country": self.tag})),
            "hoi4_events" => Ok(json!({"events": []})),
            _ => {
                self.unrecorded.borrow_mut().push(name.to_string());
                Err(Error::new(
                    "replay_unrecorded",
                    format!("{name}: no recorded reply at this moment"),
                ))
            }
        }
    }
}

/// One recorded moment, ready to run.
pub(super) struct Moment {
    pub(super) state: State,
    pub(super) plan: Value,
    pub(super) tools: ReplayTools,
    pub(super) now: GameHour,
    pub(super) snap: Value,
    pub(super) run_dir: PathBuf,
}

impl Drop for Moment {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.run_dir);
    }
}

static RUN_DIRS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Loads the moment `date` (a folder under tests/replay).
pub(super) fn load(date: &str) -> Moment {
    let mut plan = read_json(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("replay")
            .join("plan_base.json"),
    );
    let diff = read_json(&fixture(date, "plan.json"));
    if let (Some(p), Some(set)) = (plan.as_object_mut(), diff["set"].as_object()) {
        for (k, v) in set {
            p.insert(k.clone(), v.clone());
        }
        for k in strings(&diff, "remove") {
            p.remove(&k);
        }
    }
    let snap = read_json(&fixture(date, "snapshot.json"));
    let now = snap["game_hour"].as_i64().expect("snapshot game_hour");
    let states = read_json(&fixture(date, "states.json"));
    let tag = snap["player"]
        .as_str()
        .or_else(|| states["tag"].as_str())
        .unwrap_or_default()
        .to_string();
    let reads: Vec<(String, Value, Value)> = std::fs::read_to_string(fixture(date, "bodies.jsonl"))
        .expect("bodies.jsonl")
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|r| {
            (
                text(&r["tool"]).to_string(),
                r["args"].clone(),
                r["body"].clone(),
            )
        })
        .collect();
    let mut state = State::default();
    state.restore(&read_json(&fixture(date, "memory.json")), now);
    if let Some(phase) = snap["phase"].as_str() {
        state.strategy.phase = Some((phase.to_string(), now));
    }
    let plan = strategy_overrides(&state, &plan).unwrap_or(plan);
    state.war_active = snap["wars"]["at_war"] == json!(true);
    state.clock = now;
    // the monitor's open issues, read the way the executor reads them (RUN/issues_open.json)
    let run_dir = std::env::temp_dir().join(format!(
        "hoi4-replay-{date}-{}-{}",
        std::process::id(),
        RUN_DIRS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&run_dir).expect("replay run dir");
    std::fs::copy(
        fixture(date, "issues_open.json"),
        run_dir.join("issues_open.json"),
    )
    .expect("issues_open.json");
    state.issues.set_run_dir(&run_dir);
    state.issues.refresh();
    // an obliged issue's deadline runs from when the monitor first saw it
    let open = state.issues.open.clone();
    for issue in &open {
        if let (Some(id), Some(seen)) = (
            issue["id"].as_str(),
            issue["first_seen"].as_str().and_then(seen_hour),
        ) {
            state.oblige.first_seen(id, seen.min(now));
        }
    }
    let tools = ReplayTools {
        reads,
        tag,
        states,
        snap: snap.clone(),
        acts: RefCell::new(Vec::new()),
        unrecorded: RefCell::new(Vec::new()),
    };
    Moment {
        state,
        plan,
        tools,
        now,
        snap,
        run_dir,
    }
}

/// "1939.09.09.14" -> its game hour.
fn seen_hour(date: &str) -> Option<GameHour> {
    let hour: GameHour = date
        .split('.')
        .nth(3)
        .and_then(|h| h.parse().ok())
        .unwrap_or(0);
    date_hour(date).map(|d| d + hour)
}

impl Moment {
    /// The war-first block's ticks over `hours` game hours from the moment, one every `every`
    /// hours: the operations' ownership, the monitor-issue lanes (idle capacity, the obliged
    /// duties) and the war-first steps, as `tick` runs them at war. Returns the lines acted
    /// and the errors met.
    pub(super) fn run(&mut self, hours: GameHour, every: GameHour) -> (Vec<String>, Vec<String>) {
        let mut lines = Vec::new();
        let mut errors = Vec::new();
        let owners = issue_owners(&self.plan, true);
        let mut at = self.now;
        while at <= self.now + hours {
            self.state.clock = at;
            self.state.sched.tick_turned.clear();
            plan_operation::refresh(&mut self.state, &self.tools, &self.plan, at);
            match issue_lanes(&mut self.state, &self.tools, &self.plan, "l", at, &owners) {
                Ok(Some(l)) => lines.push(format!("{at} issue: {l}")),
                Ok(None) => {}
                Err(e) => errors.push(format!("{at} issue: {}: {}", e.code, e.message)),
            }
            match war_first_steps(&mut self.state, &self.tools, &self.plan, "l", at) {
                Ok(Some(l)) => lines.push(format!("{at} war: {l}")),
                Ok(None) => {}
                Err(e) => errors.push(format!("{at} war: {}: {}", e.code, e.message)),
            }
            at += every.max(1);
        }
        (lines, errors)
    }

    /// RUN/issue_outcomes.jsonl rows written so far.
    pub(super) fn outcomes(&self) -> Vec<Value> {
        std::fs::read_to_string(self.run_dir.join("issue_outcomes.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The orders sent (tool, args), for a failure message.
    pub(super) fn acts_said(&self) -> String {
        self.tools
            .acts
            .borrow()
            .iter()
            .map(|(n, a)| format!("{n} {a}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The armies standing in `state_id` or beside it (`near`), by the snapshot's land rows.
pub(super) fn armies_in(snap: &Value, states: &[i64]) -> Vec<String> {
    list(&snap["land"], "armies")
        .iter()
        .filter(|a| {
            a["states"].as_object().is_some_and(|m| {
                m.keys()
                    .any(|k| k.parse::<i64>().is_ok_and(|s| states.contains(&s)))
            })
        })
        .map(|a| text(&a["army"]).to_string())
        .collect()
}

/// A land order (`hoi4_army_front`, `hoi4_army_move`, `hoi4_army_offensive`) on `state_id`.
pub(super) fn land_order_on(m: &Moment, state_id: i64) -> Vec<(String, Value)> {
    m.tools
        .acts
        .borrow()
        .iter()
        .filter(|(n, a)| {
            matches!(
                n.as_str(),
                "hoi4_army_front" | "hoi4_army_move" | "hoi4_army_offensive"
            ) && a["state_id"].as_i64() == Some(state_id)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The harness itself: each moment loads, its plan is the run's (war-first, land orders off
    /// in the war phases), the issues fold to the monitor's open set and the reads answer.
    #[test]
    fn every_moment_loads_with_the_runs_plan_issues_and_reads() {
        for (date, phase, issue) in [
            (
                "1939.09.09.14",
                "P2_poland",
                "threatened_state_undefended:763",
            ),
            ("1939.09.18.04", "P2_poland", "own_state_enemy_held:763"),
            ("1939.10.09.10", "P3_west_hold", "own_state_enemy_held:188"),
            ("1939.11.30.10", "P3_west_hold", "losing_exchange:FRA"),
            ("1940.03.14.21", "P3_west_hold", "losing_exchange:FRA"),
        ] {
            let m = load(date);
            assert_eq!(m.snap["phase"], json!(phase), "{date}");
            assert!(m.plan["war"]["first"].is_null(), "{date}: war-first");
            assert!(!land_orders(&m.plan), "{date}: land orders off in {phase}");
            assert!(
                m.state.issues.open.iter().any(|i| i["key"] == json!(issue)),
                "{date}: {issue} open"
            );
            assert!(m.tools.call("hoi4_wars", &json!({})).is_ok(), "{date}");
            assert!(m
                .tools
                .call("hoi4_armies", &json!({"threat": false}))
                .is_ok());
            let own = m
                .tools
                .call("hoi4_states", &json!({"query": "GER"}))
                .unwrap();
            assert!(list(&own, "states").len() > 30, "{date}");
        }
    }
}

/// The diagnostic: what the executor does at REPLAY_DATE (default 1939.09.09.14) over two game
/// days: lines, errors, orders, reads with no recorded answer, issue outcomes, ownership.
/// `cargo test --lib -- replay_diagnostic --ignored --nocapture`
#[test]
#[ignore = "diagnostic: prints a moment's decisions"]
fn replay_diagnostic() {
    let date = std::env::var("REPLAY_DATE").unwrap_or_else(|_| "1939.09.09.14".into());
    let mut m = load(&date);
    let (lines, errors) = m.run(49, 6);
    eprintln!("LINES:\n{}", lines.join("\n"));
    eprintln!("ERRORS:\n{}", errors.join("\n"));
    eprintln!("ACTS:\n{}", m.acts_said());
    let unrecorded: std::collections::BTreeSet<String> =
        m.tools.unrecorded.borrow().iter().cloned().collect();
    eprintln!("UNRECORDED: {unrecorded:?}");
    for o in m.outcomes() {
        eprintln!("OUTCOME {o}");
    }
    eprintln!("OWNED: {:?}", m.state.op_owned);
}

/// The gate's assertions (GATE.md T1, T2, T3, T6) over two game days from each moment.
#[cfg(test)]
mod gate {
    use super::*;

    /// Two game days and one tick, a tick every six game hours.
    const WINDOW: GameHour = 2 * DAY + 1;
    const EVERY: GameHour = 6;

    fn obliged_acted(m: &Moment, id: &str) -> Vec<Value> {
        m.outcomes()
            .into_iter()
            .filter(|o| {
                o["id"] == json!(id)
                    && text(&o["outcome"]).starts_with("obliged:")
                    && text(&o["reason"]).starts_with("acted")
            })
            .collect()
    }

    /// T1, 1939.09.09.14: Königsberg (763) threatened and undefended (I0215), Armee Nord, the
    /// only army in East Prussia, executing into Poland under op_poland. Within two game days a
    /// land order targets 763 (a front or a move, by a free army or one op_poland releases) and
    /// an air mission covers it. On 032ee3e7: a player wake only.
    #[test]
    #[ignore = "gate: fails on 032ee3e7, see c8"]
    fn t1_a_threatened_undefended_own_state_gets_a_land_order_and_air_within_two_days() {
        let mut m = load("1939.09.09.14");
        let (lines, _) = m.run(WINDOW, EVERY);
        let land = land_order_on(&m, 763);
        assert!(
            !land.is_empty(),
            "no land order on 763:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        let air = m.tools.sent("hoi4_air_mission");
        assert!(
            air.iter().any(|a| a["state_id"] == json!(763)),
            "no air mission over 763:\n{}",
            m.acts_said()
        );
        assert!(!obliged_acted(&m, "I0215").is_empty(), "{:?}", m.outcomes());
    }

    /// T2, 1939.09.18.04: Memel (188, I0236) and Königsberg (763, I0248) held by France. A front
    /// and an execute go to each within two game days; the obliged answer is an executor act,
    /// not a player wake.
    #[test]
    #[ignore = "gate: fails on 032ee3e7, see c8"]
    fn t2_enemy_held_own_states_get_a_front_and_an_execute() {
        let mut m = load("1939.09.18.04");
        let (lines, _) = m.run(WINDOW, EVERY);
        for (state_id, id) in [(188, "I0236"), (763, "I0248")] {
            let fronts: Vec<Value> = m
                .tools
                .sent("hoi4_army_front")
                .into_iter()
                .filter(|a| a["state_id"] == json!(state_id))
                .collect();
            assert!(
                !fronts.is_empty(),
                "no front on {state_id}:\n{}\n{}",
                lines.join("\n"),
                m.acts_said()
            );
            let armies: Vec<&str> = fronts.iter().map(|a| text(&a["army"])).collect();
            assert!(
                m.tools
                    .sent("hoi4_army_plan")
                    .iter()
                    .any(|a| a["execute"] == json!(true) && armies.contains(&text(&a["army"]))),
                "no execute for {armies:?}:\n{}",
                m.acts_said()
            );
            let acted = obliged_acted(&m, id);
            assert!(!acted.is_empty(), "{id}: {:?}", m.outcomes());
            assert!(acted
                .iter()
                .all(|o| o["outcome"] != json!("obliged:player")));
        }
    }

    /// T3, 1939.10.09.10: Poland capitulated, op_lowlands and op_france prepare (Heeresgruppe
    /// Ost to the west) while 188 and 763 are held. No prepare order moves the eastern group
    /// west in the window (the operation yields to the duty) and own soil gets a land order.
    #[test]
    #[ignore = "gate: fails on 032ee3e7, see c8"]
    fn t3_a_preparing_operation_yields_to_enemy_held_own_soil() {
        let mut m = load("1939.10.09.10");
        let east: Vec<String> = list(&m.plan, "army_group")
            .iter()
            .filter(|g| text(&g["id"]) == "ag_ost")
            .flat_map(|g| strings(g, "armies"))
            .chain(["Heeresgruppe Ost".to_string()])
            .collect();
        let (lines, _) = m.run(WINDOW, EVERY);
        let soil = [188_i64, 763, 5, 97];
        let west: Vec<String> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, a)| {
                matches!(
                    n.as_str(),
                    "hoi4_army_move" | "hoi4_army_front" | "hoi4_army_offensive"
                ) && east.iter().any(|e| e == text(&a["army"]))
                    && !a["state_id"].as_i64().is_some_and(|s| soil.contains(&s))
            })
            .map(|(n, a)| format!("{n} {a}"))
            .collect();
        assert!(west.is_empty(), "the eastern group was moved: {west:?}");
        assert!(
            !land_order_on(&m, 188).is_empty() || !land_order_on(&m, 763).is_empty(),
            "no land order on 188 or 763:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
    }

    /// The armies of the moment's roster (hoi4_armies).
    fn roster(m: &Moment) -> Vec<String> {
        let r = m
            .tools
            .call("hoi4_armies", &json!({"threat": false}))
            .unwrap_or_default();
        list(&r, "armies")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect()
    }

    /// T6, 1939.11.30.10: losing_exchange:FRA (I0397) while we only defend (no battle of ours
    /// attacks): no stop goes to "FRA" or to any name that is not an army of ours.
    #[test]
    fn t6_a_losing_exchange_never_stops_a_country_tag() {
        let mut m = load("1939.11.30.10");
        m.run(WINDOW, EVERY);
        let armies = roster(&m);
        for a in m.tools.sent("hoi4_army_plan") {
            assert!(
                armies.iter().any(|x| x == text(&a["army"])),
                "hoi4_army_plan to {}: not an army of ours",
                a["army"]
            );
        }
    }

    /// T6, 1940.03.14.21: losing_exchange:FRA (I0397) recurred while our attack on Brandenburg
    /// (state 64, province 6487) runs: the stop goes to the own army fighting there, read from
    /// the battle, not to "FRA".
    #[test]
    #[ignore = "gate: fails on 032ee3e7, see c8"]
    fn t6_a_losing_exchange_stops_the_army_attacking_in_the_battle() {
        let mut m = load("1940.03.14.21");
        let in_64 = armies_in(&m.snap, &[64]);
        assert!(!in_64.is_empty());
        let (lines, _) = m.run(WINDOW, EVERY);
        let stops: Vec<Value> = m
            .tools
            .sent("hoi4_army_plan")
            .into_iter()
            .filter(|a| a["execute"] == json!(false))
            .collect();
        assert!(
            stops
                .iter()
                .any(|a| in_64.iter().any(|x| x == text(&a["army"]))),
            "no stop to an army in 64 ({in_64:?}):\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        assert!(stops.iter().all(|a| a["army"] != json!("FRA")));
    }
}
