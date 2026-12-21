//! Replays of a clean start: the skeleton plan (targets and a focus path, no rows) and a full plan
//! with research, construction and production rows; both with the core on.
use super::*;
use crate::error::{Error, Result};
use crate::exec_loop::Core;
use crate::plan_run::Tools;
use std::cell::RefCell;

/// The battery's two plans (a full campaign plan and a targets-only skeleton) with the core on, as
/// its core arm runs them: the fixtures (scripts/refresh_owner_plan_fixtures.py keeps them in step
/// with the battery's files), plus any plan file OWNERS_PLANS names (path:path), which must exist.
fn battery_plans() -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = [
        (
            "fixture:plan_full",
            include_str!("owner_fixtures/plan_full.json"),
        ),
        (
            "fixture:plan_skeleton",
            include_str!("owner_fixtures/plan_skeleton.json"),
        ),
    ]
    .into_iter()
    .map(|(n, text)| (n.to_string(), serde_json::from_str::<Value>(text).expect(n)))
    .collect();
    for path in std::env::var("OWNERS_PLANS")
        .unwrap_or_default()
        .split(':')
        .filter(|p| !p.is_empty())
    {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("OWNERS_PLANS names {path}: {e}"));
        out.push((
            path.to_string(),
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}")),
        ));
    }
    for (_, p) in out.iter_mut() {
        p["executor"]["core"] = json!(true);
    }
    out
}

/// A game: research slots that take what the tree takes; a batch endpoint (`hoi4_orders`).
struct Game {
    hour: RefCell<GameHour>,
    slots: RefCell<Vec<Option<String>>>,
    sent: RefCell<Vec<Value>>,
    /// civilian factories building (15 a line)
    queued: RefCell<i64>,
    /// slots taken in state 1
    taken: RefCell<i64>,
    /// factories given to line 0
    given: RefCell<i64>,
    /// the server answers the pure decisions read (else only the panel listing)
    decisions_state: bool,
    /// factories given to line 1
    given_gun: RefCell<i64>,
    /// the image's research section carries the slots (the single-read fallback); else it is the
    /// research bonuses (hoi4_research_extras, as the macOS image) and the slots are hoi4_research
    image_slots: bool,
    /// tool -> calls
    calls: RefCell<HashMap<String, usize>>,
    /// lines queued for training
    lines: RefCell<u64>,
    /// decisions taken
    decided: RefCell<Vec<String>>,
    /// officer corps spirits taken
    spirits: RefCell<Vec<String>>,
}

const NOT_TAKEN: [&str; 4] = ["t_big_a", "t_big_b", "t_big_c", "t_big_d"];
const TECHS: [&str; 8] = [
    "t_big_a", "t_big_b", "t_big_c", "t_big_d", "t_1", "t_2", "t_3", "t_4",
];

impl Game {
    fn new(start: GameHour, image_slots: bool) -> Self {
        Game {
            hour: RefCell::new(start),
            slots: RefCell::new(vec![None, None, None]),
            sent: RefCell::new(Vec::new()),
            queued: RefCell::new(0),
            taken: RefCell::new(0),
            given: RefCell::new(0),
            decisions_state: true,
            given_gun: RefCell::new(0),
            image_slots,
            calls: RefCell::new(HashMap::new()),
            lines: RefCell::new(0),
            decided: RefCell::new(Vec::new()),
            spirits: RefCell::new(Vec::new()),
        }
    }
    fn idle_civ(&self) -> i64 {
        (30 - 15 * *self.queued.borrow()).max(0)
    }
    fn alerts(&self) -> Value {
        let mut a = Vec::new();
        if self.slots.borrow().iter().any(Option::is_none) {
            a.push(json!({"alert": "research_slot_available"}));
        }
        if self.idle_civ() > 0 {
            a.push(json!({"alert": "free_civilian_factories"}));
        }
        if *self.lines.borrow() == 0 {
            a.push(json!({"alert": "no_divisions_in_training"}));
        }
        if !self.decided.borrow().iter().any(|t| t == "d_good") {
            a.push(json!({"alert": "decisions_available"}));
        }
        if self.spirits.borrow().len() < 2 {
            a.push(json!({"alert": "modify_officer_corps"}));
        }
        json!({"alerts": a})
    }
    fn calls(&self, tool: &str) -> usize {
        self.calls.borrow().get(tool).copied().unwrap_or(0)
    }
    fn research(&self) -> Value {
        json!({"researched_count": 1, "researched": [{"id": "t_done"}],
            "slots": self.slots.borrow().iter().enumerate()
                .map(|(i, s)| json!({"slot": i, "researching": s})).collect::<Vec<_>>()})
    }
}

impl Tools for Game {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let h = *self.hour.borrow();
        *self.calls.borrow_mut().entry(name.to_string()).or_insert(0) += 1;
        match name {
            "hoi4_snapshot" => {
                let mut sections = json!({"clock": {"counter": h, "changed": true,
                    "body": {"speed": 4, "paused": false}}});
                for want in args["sections"].as_array().into_iter().flatten() {
                    let body = match want.as_str().unwrap_or("") {
                        "research" if self.image_slots => self.research(),
                        "research" => json!({"tech_bonuses": {"entries": []}}),
                        "alerts" => self.alerts(),
                        "construction" => json!({"queue_length": *self.queued.borrow()}),
                        "wars" => {
                            json!({"borders": [{"hostile": true, "own_border_states": [3]}], "enemies": [],
                            "capital_land": {"capital_state": 9}})
                        }
                        "production" => json!({"lines": [
                            {"entry_index": 0, "equipment_id": "eq_rifle_1", "line_kind": "military",
                             "factory_counters": {"requested_factories_raw_signed": 10 + *self.given.borrow()},
                             "output": {"efficiency": 50.0}},
                            {"entry_index": 1, "equipment_id": "eq_gun_1", "line_kind": "military",
                             "factory_counters": {"requested_factories_raw_signed": 5 + *self.given_gun.borrow()}, "output": {"efficiency": 80.0}}]}),
                        "stockpile" => {
                            json!({"equipment": [{"archetype": "eq_rifle", "fielded_short": 900.0,
                            "cover_after_shortfall": 1500.0, "produced_per_day": 10.0}]})
                        }
                        "country" => json!({"fields": {"manpower": {"value": 100000.0}}}),
                        "clock" => continue,
                        _ => json!({}),
                    };
                    sections[want.as_str().unwrap()] =
                        json!({"counter": h, "changed": true, "body": body});
                }
                Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": sections}))
            }
            "hoi4_orders" => {
                let mut results = Vec::new();
                for o in args["orders"].as_array().into_iter().flatten() {
                    // a tool with no in-process route goes alone (the listing opens a panel)
                    if o["tool"] == "hoi4_decisions_list" || o["tool"] == "hoi4_officer_corps" {
                        results.push(json!({"id": o["id"], "tool": o["tool"], "result": "refused", "code": "ui_route_only"}));
                        continue;
                    }
                    self.sent.borrow_mut().push(o.clone());
                    let ok = match o["tool"].as_str().unwrap_or("") {
                        "hoi4_research_start" => {
                            let t = o["args"]["technology"].as_str().unwrap_or("").to_string();
                            let ok = !NOT_TAKEN.contains(&t.as_str());
                            if ok {
                                let i = o["args"]["slot"].as_u64().unwrap_or(0) as usize;
                                self.slots.borrow_mut()[i] = Some(t);
                            }
                            ok
                        }
                        "hoi4_decision_take" => {
                            self.decided
                                .borrow_mut()
                                .push(o["args"]["decision"].as_str().unwrap_or("").to_string());
                            true
                        }
                        "hoi4_train" => {
                            *self.lines.borrow_mut() += o["args"]["count"].as_u64().unwrap_or(0);
                            true
                        }
                        "hoi4_production_set" => {
                            if o["args"]["line"] == 0 {
                                *self.given.borrow_mut() =
                                    o["args"]["factories"].as_i64().unwrap_or(10) - 10;
                            }
                            if o["args"]["line"] == 1 {
                                *self.given_gun.borrow_mut() =
                                    o["args"]["factories"].as_i64().unwrap_or(5) - 5;
                            }
                            true
                        }
                        "hoi4_construction_add" => {
                            *self.queued.borrow_mut() += 1;
                            if o["args"]["state_id"] == 1 {
                                *self.taken.borrow_mut() +=
                                    o["args"]["count"].as_i64().unwrap_or(1);
                            }
                            true
                        }
                        _ => true,
                    };
                    results.push(json!({"id": o["id"], "tool": o["tool"],
                        "result": if ok { "applied" } else { "refused" },
                        "code": if ok { Value::Null } else { json!("not_allowed") }}));
                }
                Ok(json!({"posted": results.len(), "results": results}))
            }
            "hoi4_technology_list" => Ok(json!({"available_only": true,
                "technologies": TECHS,
                "start_years": TECHS.iter().map(|t| (t.to_string(), json!(1939))).collect::<serde_json::Map<_, _>>(),
                "details": TECHS.iter().map(|t| (t.to_string(), json!({
                    "effects": {"x_factor": if t.starts_with("t_big") { 1.0 } else { 0.05 }},
                    "enables": [], "research_cost": 1.0}))).collect::<serde_json::Map<_, _>>()})),
            "hoi4_research" => Ok(self.research()),
            // the listing opens the panel: it takes the lease (the slow path's read order)
            // the pure read (no window, no lease): the same rows with the game's first reason
            // and the power held
            "hoi4_decisions_state" if self.decisions_state => {
                let taken = self.decided.borrow();
                let row = |k: &str, cost: f64, effects: Value| {
                    let done = taken.iter().any(|t| t == k);
                    json!({"decision": k, "cost": cost, "enabled": !done,
                        "blocked": if done { json!("in_effect") } else if cost > 100.0 { json!("political_power") } else { Value::Null },
                        "effects": effects})
                };
                Ok(
                    json!({"political_power": 100.0, "player_only": true, "decisions": [
                    row("d_bad", 25.0, json!({"once": {"stability": -0.1}})),
                    row("d_rule", 10.0, json!({})),
                    row("d_dear", 500.0, json!({"once": {"building:industrial_complex": 9.0}})),
                    row("d_good", 50.0, json!({"once": {"building:industrial_complex": 2.0}}))]}),
                )
            }
            "hoi4_decisions_list" => {
                assert!(args["lease_token"].is_string(), "{args}");
                let taken = self.decided.borrow();
                let row = |k: &str, cost: f64, effects: Value| {
                    json!({"decision": k, "cost": cost,
                    "enabled": !taken.iter().any(|t| t == k), "effects": effects})
                };
                Ok(json!({"decisions": [
                    row("d_bad", 25.0, json!({"once": {"stability": -0.1}})),
                    row("d_rule", 10.0, json!({})),
                    row("d_dear", 500.0, json!({"once": {"building:industrial_complex": 9.0}})),
                    row("d_good", 50.0, json!({"once": {"building:industrial_complex": 2.0}}))]}))
            }
            // the officer corps read as the live server answers it (officer_state::assemble_named)
            "hoi4_officer_corps_state" => {
                let taken = self.spirits.borrow();
                let slot = |key: &str, branch: &str, offered: Value| {
                    let keys: Vec<String> = offered
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|o| o["spirit"].as_str().unwrap().to_string())
                        .collect();
                    json!({"slot": key, "branch": branch, "offered": offered,
                        "taken": taken.iter().filter(|t| keys.contains(t)).collect::<Vec<_>>()})
                };
                let sp = |k: &str, name: &str, cost: f64, m: Value| {
                    json!({"spirit": k, "name": name, "cost": cost,
                    "modifiers": m, "conditional": false})
                };
                Ok(
                    json!({"experience": {"army": 60.0 - 50.0 * taken.len() as f64, "navy": 0.0, "air": 10.0},
                    "slots": [
                        slot("academy_spirit", "army", json!([sp("a_loyal", "Political Loyalty", 20.0, json!({"stability_factor": 0.01})),
                            sp("a_custom", "Custom", 20.0, json!({}))])),
                        slot("army_spirit", "army", json!([sp("s_cheap", "Cheap", 35.0, json!({"army_org": 0.02}))])),
                        slot("division_command_spirit", "army", json!([sp("d_big", "Big", 50.0, json!({"army_attack_factor": 0.05, "land_reinforce_rate": 0.02}))])),
                        slot("air_force_academy_spirit", "air", json!([sp("air_one", "Air One", 50.0, json!({"air_ace_generation_chance_factor": 0.5}))]))]}),
                )
            }
            // the pick (the window route: the slow path runs it with the lease)
            "hoi4_officer_corps" => {
                assert!(args["lease_token"].is_string(), "{args}");
                let k = args["spirit"].as_str().unwrap_or("").to_string();
                self.spirits.borrow_mut().push(k);
                Ok(json!({"status": "Verified", "slot": args["slot"]}))
            }
            "hoi4_division_templates" => Ok(json!({"templates": [
                {"template": "Tank", "queued_lines": 0}, {"template": "Inf", "queued_lines": *self.lines.borrow()}]})),
            "hoi4_template_get" => Ok(json!({"templates": [
                {"template": "Inf", "divisions_using_template": 3, "totals": {"training_days": 90.0,
                    "manpower": 10000.0, "equipment_need": {"eq_rifle": 1000.0}}},
                {"template": "Tank", "divisions_using_template": 1, "totals": {"training_days": 120.0,
                    "manpower": 5000.0, "equipment_need": {"eq_tank": 100.0}}}]})),
            "hoi4_economy" => {
                let idle = self.idle_civ();
                Ok(json!({"player": "ZZA", "civilian_factories_idle": idle,
                    "political_power": {"raw_signed": 100.0 * 100_000.0},
                    "civilian_factories_available_for_projects": idle,
                    "factory_trigger_count": {"military": 27}}))
            }
            // the state table (owned_only, min_free_slots 1): rows with room only
            "hoi4_states" => {
                assert_eq!(args["owned_only"], true, "{args}");
                // the table answers a country tag query only
                if args["query"] != "ZZA" {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Filters and sorting need a country tag as the query",
                    ));
                }
                let row = |id: i64, infra: i64, free: i64| {
                    json!({"state_id": id, "owner": "ZZA",
                    "controller": "ZZA", "tag_queried": "ZZA", "buildings": {"infrastructure": infra},
                    "slots": {"free": free}})
                };
                let rows: Vec<Value> = [
                    (1, 2, (3 - *self.taken.borrow()).max(0)),
                    (2, 5, 0),
                    (3, 9, 5),
                ]
                .into_iter()
                .filter(|r| r.2 > 0)
                .map(|(i, f, n)| row(i, f, n))
                .collect();
                Ok(json!({"states": rows}))
            }
            // an input tool: it takes the lease and is never a core read
            "hoi4_state_slots" => Err(Error::new("invalid_arguments", "lease_token required")),
            _ => Err(Error::new("unknown_tool", name)),
        }
    }
}

fn skeleton() -> Value {
    json!({"executor": {"core": true}, "focus_path": ["f_path"], "manage": {},
        "_targets": [{"id": "t_land", "kind": "force.land", "weight": 0.3, "expect": "1940.5.10"}]})
}

#[test]
fn the_core_fills_every_research_slot_on_the_first_day_and_resends_no_refusal() {
    let start = crate::plan_predicate::date_hour("1939.8.14").unwrap();
    let g = Game::new(start, true);
    let mut core = Core::new("r", None);
    for lane in lanes() {
        core.add_lane(lane);
    }
    let plan = skeleton();
    let mut filled_at = None;
    for h in 0..24 {
        *g.hour.borrow_mut() = start + h;
        if let Some(rep) = core.hour(&g, &plan, "l").unwrap() {
            let _ = rep;
        }
        if filled_at.is_none() && g.slots.borrow().iter().all(Option::is_some) {
            filled_at = Some(h);
        }
    }
    assert!(filled_at.is_some(), "slots {:?}", g.slots.borrow());
    // the idle civilian factories: the first line in the fastest unexposed state with room (state
    // 1: state 2 is full, state 3 borders an enemy and comes only when nothing else has room)
    let built: Vec<Value> = g
        .sent
        .borrow()
        .iter()
        .filter(|o| o["tool"] == "hoi4_construction_add")
        .cloned()
        .collect();
    assert!(!built.is_empty(), "no construction");
    assert_eq!(
        built[0]["args"],
        json!({"building": "arms_factory", "count": 3, "state_id": 1}),
        "{built:?}"
    );
    // the exposed state only once no other state has room
    assert!(
        built[1..].iter().all(|o| o["args"]["state_id"] == 3),
        "{built:?}"
    );
    assert!(owned_by_core(&plan, "construction"));
    // military factories: a plan with no production rows gives them to the core. The rifle stock
    // (2400) covers the fielded shortfall (900): nothing lacks, so the 12 idle go to the line at
    // the highest efficiency (the gun line, 80%), once
    assert_eq!(g.calls("hoi4_state_slots"), 0);
    let set: Vec<Value> = g
        .sent
        .borrow()
        .iter()
        .filter(|o| o["tool"] == "hoi4_production_set")
        .map(|o| o["args"].clone())
        .collect();
    assert_eq!(
        set,
        vec![json!({"line": 1, "equipment": "eq_gun_1", "factories": 17})],
        "{set:?}"
    );
    assert!(owned_by_core(&plan, "factories"));
    assert!(owned_by_core(
        &json!({"executor": {"core": true}, "production": [{"equipment": "x"}]}),
        "factories"
    ));
    // the plan's construction rows are a prior of the core's lane, never a hand-back to the tick
    assert!(owned_by_core(
        &json!({"executor": {"core": true}, "construction": [{"building": "x"}]}),
        "construction"
    ));
    let sent = g.sent.borrow();
    for o in sent.iter() {
        let n = sent
            .iter()
            .filter(|x| x["tool"] == o["tool"] && x["args"] == o["args"])
            .count();
        assert_eq!(n, 1, "{o} sent {n} times");
    }
    // one writer: with the core on, the tick lane of research stays off
    assert!(owned_by_core(&plan, "research"));
    assert!(!owned_by_core(&json!({}), "research"));
}

/// The full plan of a campaign: research, construction and production rows, the core on.
fn full_plan() -> Value {
    json!({"executor": {"core": true}, "focus_path": ["f_path"],
        "research_path": [{"year": 1936, "techs": ["t_3", "t_4"]}],
        "research_priority": ["t_2"],
        "construction": [{"building": "industrial_complex", "count": 1, "states": [1]}],
        "production": [{"equipment": "eq_rifle_1", "factories": 4, "from": "1936.1.1"}],
        "production_priority": ["eq_rifle_1"],
        "training": [{"template": "Inf", "queue": 2, "deploy_state": 7, "when": "date >= 1939.1.1",
            "only_if_stockpile": {"infantry_equipment": 100}}],
        "decision_rules": [{"decision": "d_rule", "when": "date >= 1939.1.1", "max": 1}]})
}

/// Both live plans on the live image (the research section is the bonuses, the slots are
/// hoi4_research, the alerts section carries the game's idle alerts): every pool the ownership
/// function knows has exactly one writer, named in the row written at start; the research slots
/// fill within the first game day; a pool the tick writes sees no core order and no core read.
#[test]
fn every_pool_has_exactly_one_writer_on_the_full_and_the_skeleton_plan() {
    let core_lanes: Vec<&str> = std::iter::once("units")
        .chain(lanes().iter().map(|l| l.name()))
        .collect();
    let mut plans = vec![
        ("full".to_string(), full_plan()),
        ("skeleton".to_string(), skeleton()),
    ];
    plans.extend(battery_plans());
    for (label, plan) in plans {
        let label = label.as_str();
        let rows = crate::plan_run::pool_writer_rows(&plan, &core_lanes);
        eprintln!("[owners] {label}: {}", rows[0]);
        assert_eq!(rows.len(), 1, "{label}: fault rows {rows:?}");
        let ticks = crate::plan_run::tick_lane_names(&plan);
        for pool in POOLS {
            let core = owned_by_core(&plan, pool) && core_lanes.contains(&pool);
            let tick = ticks.contains(&pool);
            assert!(
                core ^ tick,
                "{label}: pool {pool}: core {core}, tick {tick}"
            );
            assert_eq!(
                rows[0]["writers"][pool],
                json!(if core { "core" } else { "tick" }),
                "{label}"
            );
        }
        let start = crate::plan_predicate::date_hour("1939.8.14").unwrap();
        let g = Game::new(start, false);
        let mut core = Core::new("r", None);
        for lane in lanes() {
            core.add_lane(lane);
        }
        let mut filled_at = None;
        for h in 0..24 {
            *g.hour.borrow_mut() = start + h;
            core.hour(&g, &plan, "l").unwrap();
            if filled_at.is_none() && g.slots.borrow().iter().all(Option::is_some) {
                filled_at = Some(h);
            }
        }
        assert!(filled_at.is_some(), "{label}: slots {:?}", g.slots.borrow());
        // the plan's own rows first: the due research_path, then research_priority
        let picks: Vec<Value> = g
            .sent
            .borrow()
            .iter()
            .filter(|o| o["tool"] == "hoi4_research_start")
            .map(|o| o["args"]["technology"].clone())
            .collect();
        if label == "full" {
            assert_eq!(
                picks[..3],
                [json!("t_3"), json!("t_4"), json!("t_2")],
                "{picks:?}"
            );
        }
        let built = g
            .sent
            .borrow()
            .iter()
            .filter(|o| o["tool"] == "hoi4_construction_add")
            .count();
        assert_eq!(g.calls("hoi4_state_slots"), 0, "{label}");
        if owned_by_core(&plan, "construction") {
            assert!(
                built > 0,
                "{label}: the core owns construction and placed nothing"
            );
        } else {
            assert_eq!(built, 0, "{label}: the tick owns construction");
            assert_eq!(
                g.calls("hoi4_states"),
                0,
                "{label}: a dormant lane read the state table"
            );
            // the economy is the decisions lane's read (political power): once a game day and
            // after a listing, never every hour
            assert!(
                g.calls("hoi4_economy") <= 2,
                "{label}: {} economy reads",
                g.calls("hoi4_economy")
            );
        }
        // military factories: the core's (rows or not), never a free one
        let set = g
            .sent
            .borrow()
            .iter()
            .filter(|o| o["tool"] == "hoi4_production_set")
            .count();
        assert_eq!(
            set,
            usize::from(owned_by_core(&plan, "factories")),
            "{label}"
        );
        // officer corps: one spirit on the first day, from the read alone (no window read); the
        // army's best value per experience (d_big, the command slot: index 2) unless a plan row
        // names an offered spirit (Political Loyalty in the Saturday plan: army:0); the air
        // academy saves (10 of 50 air experience)
        assert!(g.calls("hoi4_officer_corps_state") >= 1, "{label}");
        let picked = g.spirits.borrow().clone();
        let names_loyalty = plan["officer_corps"]
            .as_array()
            .is_some_and(|r| r.iter().any(|x| x["spirit"] == "Political Loyalty"));
        assert_eq!(
            picked,
            vec![if names_loyalty { "a_loyal" } else { "d_big" }.to_string()],
            "{label}"
        );
        if !matches!(label, "full" | "skeleton") {
            continue;
        }
        // training: the plan's row where it has one, else by need (the most fielded template, as
        // many lines as its equipment allows: 1500 after the shortfall + 10 a day over its 90
        // training days, 1000 a division), deployed toward the danger or the capital
        let train: Vec<Value> = g
            .sent
            .borrow()
            .iter()
            .filter(|o| o["tool"] == "hoi4_train")
            .map(|o| o["args"].clone())
            .collect();
        let want = if label == "full" {
            json!({"template": "Inf", "count": 2, "deploy_state_id": 7})
        } else {
            json!({"template": "Inf", "count": 2, "deploy_state_id": 9})
        };
        assert_eq!(train, vec![want], "{label}");
        // decisions: the plan's rule first; else by value per power (d_good: two factories for
        // 50; d_bad loses stability; d_dear is worth more but the power does not pay it), on
        // the pure read made every hour the alert stands (the full plan's rule, then d_good by
        // value the same day)
        let want: Vec<String> = if label == "full" {
            vec!["d_rule".into(), "d_good".into()]
        } else {
            vec!["d_good".into()]
        };
        assert_eq!(*g.decided.borrow(), want, "{label}");
        // the pure read every hour the alert stands; the panel never
        assert_eq!(g.calls("hoi4_decisions_list"), 0, "{label}");
        assert!(g.calls("hoi4_decisions_state") >= 1, "{label}");
    }
}

/// An owner that cannot place says why once a game day: the state table never answers.
#[test]
fn a_construction_owner_without_its_room_read_says_why_each_game_day() {
    struct NoTable(Game);
    impl Tools for NoTable {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_states" {
                return Err(Error::new("not_available", "no table"));
            }
            self.0.call(name, args)
        }
    }
    let start = crate::plan_predicate::date_hour("1939.8.14").unwrap();
    let g = NoTable(Game::new(start, false));
    let dir = std::env::temp_dir().join(format!("owners-quiet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut core = Core::new("r", Some(dir.join("decision_record.jsonl")));
    for lane in lanes() {
        core.add_lane(lane);
    }
    for h in 0..49 {
        *g.0.hour.borrow_mut() = start + h;
        core.hour(&g, &skeleton(), "l").unwrap();
    }
    let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap_or_default();
    let quiet = text
        .lines()
        .filter(|l| l.contains("\"hold\"") && l.contains("pool:construction"))
        .count();
    let faults = text
        .lines()
        .filter(|l| l.contains("\"fault\"") && l.contains("free_civilian_factories"))
        .count();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(quiet, 3, "one row a game day over 49 hours: {text}");
    assert!(
        faults >= 1,
        "the alert standing a day is a fault row: {text}"
    );
}

fn inf(days: f64) -> Value {
    json!({"template": "Inf", "totals": {"training_days": days, "manpower": 10000.0,
        "equipment_need": {"infantry_equipment": 1000.0}}})
}

fn goal(est: u64, at: &str) -> Value {
    json!({"kind": "force.land", "need": {"attack_divisions": {"est": est}}, "expect": at, "weight": 0.1})
}

/// Equipment binds: the stock left after the fielded divisions' shortfall and the line output by
/// the date equip no division, so no line opens and the record names the equipment and that
/// reinforcing the fielded divisions comes first.
#[test]
fn training_opens_no_line_the_equipment_cannot_fill_and_names_it() {
    let now = crate::plan_predicate::date_hour("1939.1.1").unwrap();
    let plan = json!({"_targets": [goal(80, "1939.9.1")]});
    let stock = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 1000.0,
        "fielded_short": 700.0, "cover_after_shortfall": 300.0, "produced_per_day": 2.0}),
    ];
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e6),
        40,
        0,
        &HashMap::new(),
        None,
        now,
    );
    // 300 + 2 a day over its 90 training days = 480 < 1000 a division (the output until the
    // goal's date equips later lines, not this one)
    assert_eq!(n.lines, 0, "{}", n.why);
    assert!(
        n.why.contains("infantry_equipment equips 0") && n.why.contains("made good first"),
        "{}",
        n.why
    );
    // with the lines making 20 a day its training days equip 2 (300 + 1800)
    let stock = vec![
        json!({"archetype": "infantry_equipment", "cover_after_shortfall": 300.0, "produced_per_day": 20.0}),
    ];
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e6),
        40,
        0,
        &HashMap::new(),
        None,
        now,
    );
    assert_eq!(n.lines, 2, "{}", n.why);
    // manpower binds below the equipment
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(15000.0),
        40,
        0,
        &HashMap::new(),
        None,
        now,
    );
    assert_eq!(n.lines, 1, "{}", n.why);
    assert!(n.why.contains("manpower"), "{}", n.why);
}

/// The date binds: a theatre nearer than the template's training time gets nothing started now;
/// the next reachable theatre sets the goal and the horizon; with none ahead reachable, no line.
#[test]
fn training_takes_the_first_theatre_a_division_started_now_can_reach() {
    let now = crate::plan_predicate::date_hour("1939.1.1").unwrap();
    let stock = vec![
        json!({"archetype": "infantry_equipment", "cover_after_shortfall": 100000.0, "produced_per_day": 0.0}),
    ];
    // only a theatre 10 days away, training takes 90 days
    let plan = json!({"_targets": [goal(80, "1939.1.11")]});
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e7),
        40,
        0,
        &HashMap::new(),
        None,
        now,
    );
    assert_eq!(n.lines, 0, "{}", n.why);
    assert!(n.why.contains("date binds"), "{}", n.why);
    // a later theatre is reachable: the gap to its goal decides (95 - 40 fielded - 5 queued)
    let plan = json!({"_targets": [goal(80, "1939.1.11"), goal(95, "1939.9.1")]});
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e7),
        40,
        5,
        &HashMap::new(),
        None,
        now,
    );
    assert_eq!(
        n.lines, 24,
        "the train order's bound below the gap of 50: {}",
        n.why
    );
    let plan = json!({"_targets": [goal(50, "1939.1.11"), goal(60, "1939.9.1")]});
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e7),
        40,
        5,
        &HashMap::new(),
        None,
        now,
    );
    assert_eq!(n.lines, 15, "{}", n.why);
    assert!(
        n.why.contains("date binds the 50-division goal") && n.why.contains("the gap of 15"),
        "{}",
        n.why
    );
    // past every date the largest goal stays a goal, not a gate: the spare equipment trains
    let later = crate::plan_predicate::date_hour("1940.1.1").unwrap();
    let n = training_need(
        &plan,
        &inf(90.0),
        &stock,
        Some(1e7),
        70,
        0,
        &HashMap::new(),
        None,
        later,
    );
    assert_eq!(n.lines, 24, "{}", n.why);
    assert!(
        n.why.contains("only the spare equipment trains"),
        "{}",
        n.why
    );
}

/// A picture of one hour: the alerts section and the extra reads given (tool, body).
fn pic_of(hour: GameHour, alerts: &[&str], extra: &[(&str, Value)]) -> Picture {
    let mut p = Picture {
        hour,
        ..Default::default()
    };
    let body = json!({"alerts": alerts.iter().map(|a| json!({"alert": a})).collect::<Vec<_>>()});
    p.sections.insert(
        "alerts".into(),
        crate::exec_core::Section {
            counter: hour as u64,
            body: std::sync::Arc::new(body),
            hour,
            error: None,
        },
    );
    for (tool, body) in extra {
        p.extra.insert(
            crate::exec_core::extra_key(tool, &json!({})),
            std::sync::Arc::new(body.clone()),
        );
    }
    p
}

fn outcome(id: &str, result: Result_, hour: GameHour) -> Outcome {
    Outcome {
        id: id.into(),
        lane: "decisions",
        tool: "hoi4_decision_take".into(),
        hour,
        result,
    }
}

/// Decisions hold by state, never by the clock: a taken decision is offered again as soon as a
/// listing after the take shows it enabled (the old rest was 30 days); a refused one is never
/// sent again while its rows and the open events stand unchanged, and at once when an event
/// opens or closes; a refusal for power waits for the power to reach the cost.
#[test]
fn decisions_are_held_by_what_refused_them_and_offered_again_when_it_changes() {
    let plan = json!({"executor": {"core": true}});
    let econ =
        |pp: f64| json!({"player": "ZZA", "political_power": {"raw_signed": pp * 100_000.0}});
    let row = |k: &str, enabled: bool, cost: f64| {
        json!({"decision": k, "enabled": enabled, "cost": cost,
        "active_timer": false, "effects": {"once": {"building:industrial_complex": 2.0}}})
    };
    let no_events = json!({"events": []});
    // the panel fallback (the pure read is the default: see the test after the next)
    let mut lane = DecisionsLane {
        state_failed: Some(GameHour::MAX / 2),
        ..Default::default()
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    let a = ["decisions_available"];
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    // hour 0: the listing is asked
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_economy", econ(100.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    let read = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decisions_list")
        .expect("listing asked")
        .id
        .clone();
    // hour 1: the answer: both offered; d_a taken first (alphabetical tie on value per power)
    mem.insert(
        format!("answer:{read}"),
        json!({"decisions": [row("d_a", true, 50.0), row("d_b", true, 50.0)]}),
    );
    let d = lane.decide(
        &pic_of(h0 + 1, &a, &[("hoi4_economy", econ(100.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    mem.clear();
    let take = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decision_take")
        .expect("a take");
    let first = take.args["decision"].as_str().unwrap().to_string();
    let take_id = take.id.clone();
    // hour 2: applied: the listing is due at once, the decision held until it shows enabled again
    let d = lane.decide(
        &pic_of(h0 + 2, &a, &[("hoi4_events", no_events.clone())]),
        &mem,
        &plan,
        &[outcome(&take_id, Result_::Applied, h0 + 2)],
        &[],
    );
    let read = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decisions_list")
        .expect("listing after the take")
        .id
        .clone();
    let other = if first == "d_a" { "d_b" } else { "d_a" };
    // the listing after the take: the taken one disabled (cooldown); the other is taken now
    mem.insert(
        format!("answer:{read}"),
        json!({"decisions": [row(&first, false, 50.0), row(other, true, 50.0)]}),
    );
    let d = lane.decide(
        &pic_of(h0 + 3, &a, &[("hoi4_economy", econ(100.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    mem.clear();
    let take = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decision_take")
        .expect("the other take");
    assert_eq!(take.args["decision"], json!(other));
    let refused_id = take.id.clone();
    // the other one is refused (the game disables it): held on its rows and the open events
    let mut sent_other = 0;
    let d = lane.decide(
        &pic_of(h0 + 4, &a, &[("hoi4_events", no_events.clone())]),
        &mem,
        &plan,
        &[outcome(
            &refused_id,
            Result_::Refused("invalid_target".into()),
            h0 + 4,
        )],
        &[],
    );
    assert!(d.orders.iter().all(|o| o.tool != "hoi4_decision_take"));
    // five game days of unchanged listings: nothing is sent again (the taken one stays disabled)
    for day in 1..=5 {
        let hour = h0 + 4 + day * DAY;
        let d = lane.decide(
            &pic_of(
                hour,
                &a,
                &[
                    ("hoi4_economy", econ(100.0)),
                    ("hoi4_events", no_events.clone()),
                ],
            ),
            &mem,
            &plan,
            &[],
            &[],
        );
        if let Some(r) = d.orders.iter().find(|o| o.tool == "hoi4_decisions_list") {
            mem.insert(
                format!("answer:{}", r.id),
                json!({"decisions": [row(&first, false, 50.0), row(other, true, 50.0)]}),
            );
        }
        let d2 = lane.decide(
            &pic_of(hour + 1, &a, &[("hoi4_events", no_events.clone())]),
            &mem,
            &plan,
            &[],
            &[],
        );
        mem.clear();
        sent_other += d
            .orders
            .iter()
            .chain(d2.orders.iter())
            .filter(|o| o.tool == "hoi4_decision_take")
            .count();
    }
    assert_eq!(
        sent_other, 0,
        "a refusal is never re-sent while its facts stand"
    );
    // an event opens: the refused decision is offered again at once
    let hour = h0 + 4 + 5 * DAY + 2;
    let d = lane.decide(
        &pic_of(
            hour,
            &a,
            &[("hoi4_events", json!({"events": [{"event": "x.1"}]}))],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let take = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decision_take")
        .expect("released by the event");
    assert_eq!(take.args["decision"], json!(other));
    assert!(
        d.records
            .iter()
            .any(|r| r["kind"] == "release" && r["why"].as_str().unwrap().contains("open events")),
        "{:?}",
        d.records
    );
    let id = take.id.clone();
    // the taken one comes back enabled in the next listing: offered again on that listing (not 30 days)
    let d = lane.decide(
        &pic_of(hour + 1, &a, &[("hoi4_events", no_events.clone())]),
        &mem,
        &plan,
        &[outcome(
            &id,
            Result_::Refused("insufficient_political_power".into()),
            hour + 1,
        )],
        &[],
    );
    let read = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decisions_list")
        .map(|o| o.id.clone());
    let read = match read {
        Some(r) => r,
        None => {
            let d = lane.decide(
                &pic_of(hour + DAY, &a, &[("hoi4_economy", econ(10.0))]),
                &mem,
                &plan,
                &[],
                &[],
            );
            d.orders
                .iter()
                .find(|o| o.tool == "hoi4_decisions_list")
                .expect("daily listing")
                .id
                .clone()
        }
    };
    mem.insert(
        format!("answer:{read}"),
        json!({"decisions": [row(&first, true, 50.0), row(other, true, 50.0)]}),
    );
    let d = lane.decide(
        &pic_of(hour + DAY + 1, &a, &[("hoi4_economy", econ(60.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    let takes: Vec<&Value> = d
        .orders
        .iter()
        .filter(|o| o.tool == "hoi4_decision_take")
        .map(|o| &o.args["decision"])
        .collect();
    assert_eq!(
        takes,
        vec![&json!(first)],
        "the taken one is offered again on the listing that shows it enabled: {:?}",
        d.records
    );
    // a refusal for power is released when the power reaches the cost
    let hold = DecisionHold::Refused {
        code: "insufficient_political_power".into(),
        at: 0,
        rows: 0,
        pp: 10.0,
        cost: Some(50.0),
        events: None,
    };
    assert!(hold
        .released(other, &json!({}), 1, Some(49.0), None)
        .is_none());
    assert!(hold
        .released(other, &json!({}), 1, Some(50.0), None)
        .is_some());
}

/// The officer corps read as the live server answers it: two army slots empty (academy, command),
/// one air slot; experience army 60, air 10.
fn officer_read(army_xp: f64) -> Value {
    let sp = |k: &str, name: &str, cost: f64, m: Value| json!({"spirit": k, "name": name, "cost": cost, "modifiers": m, "conditional": false});
    json!({"experience": {"army": army_xp, "navy": 0.0, "air": 10.0}, "slots": [
        {"slot": "academy_spirit", "branch": "army", "taken": [], "offered": [
            sp("a_loyal", "Political Loyalty", 20.0, json!({"stability_factor": 0.01})), sp("a_custom", "Custom", 20.0, json!({}))]},
        {"slot": "army_spirit", "branch": "army", "taken": ["s_old"], "offered": [sp("s_old", "Old", 35.0, json!({"x": 1.0}))]},
        {"slot": "division_command_spirit", "branch": "army", "taken": [], "offered": [
            sp("d_big", "Big", 50.0, json!({"army_attack_factor": 0.05, "land_reinforce_rate": 0.02}))]},
        {"slot": "air_force_academy_spirit", "branch": "air", "taken": [], "offered": [
            sp("air_one", "Air One", 50.0, json!({"air_ace_generation_chance_factor": 0.5}))]}]})
}

/// Officer corps by value: the best spirit per experience point of each branch is ordered in its
/// window slot (the category's place in the branch); a spirit with nothing valued is never
/// taken; the reserve the tick holds is kept back (the branch then saves for its best); a plan
/// row (by the name the window shows) ranks first; too little experience holds the spirit until
/// the experience grows.
#[test]
fn officer_corps_spends_experience_on_spirits_by_value() {
    let plan = json!({"executor": {"core": true}});
    let a = ["modify_officer_corps"];
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let mut lane = OfficerCorpsLane::default();
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(60.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    let orders: Vec<Value> = d
        .orders
        .iter()
        .map(|o| json!({"tool": o.tool, "args": o.args}))
        .collect();
    assert_eq!(
        orders,
        vec![json!({"tool": "hoi4_officer_corps", "args": {"slot": "army:2", "spirit": "d_big"}})],
        "{:?}",
        d.records
    );
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .unwrap_or("")
            .contains("air: saves for air_one")),
        "{:?}",
        d.records
    );
    let id = d.orders[0].id.clone();
    // too little experience after all: held, not re-sent on the same experience
    let d = lane.decide(
        &pic_of(
            h0 + 1,
            &a,
            &[("hoi4_officer_corps_state", officer_read(60.0))],
        ),
        &mem,
        &plan,
        &[Outcome {
            id,
            lane: "officer_corps",
            tool: "hoi4_officer_corps".into(),
            hour: h0 + 1,
            result: Result_::Refused("insufficient_experience".into()),
        }],
        &[],
    );
    assert!(d.orders.is_empty(), "an outcome waits for the next read");
    assert_eq!(lane.extra_reads(&pic_of(h0 + 2, &a, &[]), &mem).len(), 3, "the read (and the doctrines it is weighed with, and the economy the value model prices by) is due at once after an outcome");
    let d = lane.decide(
        &pic_of(
            h0 + 2,
            &a,
            &[("hoi4_officer_corps_state", officer_read(60.0))],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let sent: Vec<&Value> = d.orders.iter().map(|o| &o.args["spirit"]).collect();
    assert_eq!(
        sent,
        vec![&json!("a_loyal")],
        "the next best while d_big is held: {:?}",
        d.records
    );
    // more experience frees it
    let mut lane = OfficerCorpsLane::default();
    lane.held.insert(
        "d_big".into(),
        (
            "insufficient_experience".into(),
            SpiritHold::Experience(60.0),
        ),
    );
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(61.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert_eq!(
        d.orders[0].args["spirit"],
        json!("d_big"),
        "{:?}",
        d.records
    );
    // the tick's reserve is kept back: 60 - 30 pays no 50, so the army saves for its best
    let mut lane = OfficerCorpsLane::default();
    let mut held = mem.clone();
    held.insert(
        "xp:reserve".into(),
        json!({"army": 30.0, "navy": 0.0, "air": 0.0}),
    );
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(60.0))]),
        &held,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.is_empty(),
        "{:?}",
        d.orders.iter().map(|o| &o.args).collect::<Vec<_>>()
    );
    // a plan row by its shown name ranks first, in the row's slot
    let mut lane = OfficerCorpsLane::default();
    let plan = json!({"executor": {"core": true}, "officer_corps": [{"slot": "army:0", "spirit": "Political Loyalty",
        "when": {"all": ["focus_completed:x", "xp:army >= 20"]}}]});
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(60.0))]),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert_eq!(
        d.orders[0].args,
        json!({"slot": "army:0", "spirit": "a_loyal"}),
        "{:?}",
        d.records
    );
    // without the alert nothing is read or decided
    let lane = OfficerCorpsLane::default();
    assert!(lane.extra_reads(&pic_of(h0, &[], &[]), &mem).is_empty());
}

/// A spirit the doctrine points do not see (a lower training time sums negative there) is priced
/// by the decisions' value model from the factories read, and bought when no doctrine is offered;
/// without the economy read it is named unpriced, never a silent zero (record c10b-e646c24c: 1377
/// officer corps holds "nothing in its script is valued" with army experience banked).
#[test]
fn a_spirit_the_doctrine_points_miss_is_priced_by_the_value_model() {
    let plan = json!({"executor": {"core": true}});
    let a = ["modify_officer_corps"];
    let h0 = crate::plan_predicate::date_hour("1938.11.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let read = json!({"experience": {"army": 80.0, "navy": 0.0, "air": 0.0}, "slots": [
        {"slot": "army_spirit", "branch": "army", "taken": ["s_old"], "offered": [
            {"spirit": "s_old", "name": "Old", "cost": 35.0, "modifiers": {"x": 1.0}, "conditional": false},
            {"spirit": "s_train", "name": "Train", "cost": 50.0, "modifiers": {"training_time_factor": -0.1}, "conditional": false},
            {"spirit": "s_tip", "name": "Tip", "cost": 50.0, "modifiers": {}, "conditional": false}]},
        {"slot": "academy_spirit", "branch": "army", "taken": [], "offered": [
            {"spirit": "s_train", "name": "Train", "cost": 50.0, "modifiers": {"training_time_factor": -0.1}, "conditional": false},
            {"spirit": "s_tip", "name": "Tip", "cost": 50.0, "modifiers": {}, "conditional": false}]}]});
    let economy = json!({"factory_trigger_count": {"military": 30, "civilian": 40, "naval": 5}});
    let mut lane = OfficerCorpsLane::default();
    let d = lane.decide(
        &pic_of(
            h0,
            &a,
            &[
                ("hoi4_officer_corps_state", read.clone()),
                ("hoi4_economy", economy),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let sent: Vec<&Value> = d.orders.iter().map(|o| &o.args["spirit"]).collect();
    assert_eq!(sent, vec![&json!("s_train")], "{:?}", d.records);
    let why = d
        .records
        .iter()
        .find(|r| r["kind"] == json!("choose"))
        .map(|r| r["why"].to_string())
        .unwrap_or_default();
    assert!(
        why.contains("factory-years for 50 army experience"),
        "{why}"
    );
    // no economy read: the spirit is named unpriced, nothing is bought blind
    let mut lane = OfficerCorpsLane::default();
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_officer_corps_state", read)]),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.is_empty(),
        "{:?}",
        d.orders.iter().map(|o| &o.args).collect::<Vec<_>>()
    );
    assert!(d.records.iter().any(|r| r["why"].as_str().unwrap_or("").contains("s_train: nothing in its script is valued (-0.100 doctrine points; factory-years unknown: no economy read)")), "{:?}", d.records);
}

/// The battery's 1936 start on the live picture's shape (German templates, a stock below the
/// plan's threshold, the decision rules timed for later), on the plan files OWNERS_PLANS names
/// (skipped without them). Within three game days a training line is queued (the plan's row with
/// its stock threshold overruled by the computation, or the computation alone) and the decisions
/// lane has taken a decision or written why none, with its numbers.
#[test]
fn the_battery_plans_train_and_decide_within_three_days_of_a_1936_start() {
    struct Start(Game);
    impl Tools for Start {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let lines = *self.0.lines.borrow();
            match name {
                "hoi4_division_templates" => Ok(json!({"templates": [
                    {"template": "Infanterie-Division", "queued_lines": lines},
                    {"template": "Kavallerie-Division", "queued_lines": 0}]})),
                "hoi4_template_get" => Ok(json!({"templates": [
                    {"template": "Infanterie-Division", "divisions_using_template": 40, "totals": {"training_days": 90.0,
                        "manpower": 10500.0, "equipment_need": {"infantry_equipment": 1100.0, "support_equipment": 20.0}}},
                    {"template": "Kavallerie-Division", "divisions_using_template": 2, "totals": {"training_days": 90.0,
                        "manpower": 8000.0, "equipment_need": {"infantry_equipment": 900.0}}}]})),
                // the live module read of the first 1936 row: rows with the game's blocked
                // reason, source module, no player_only (it listed other countries' decisions)
                "hoi4_decisions_state" => {
                    let _ = self.0.call(name, args);
                    Ok(
                        json!({"source": "module", "political_power": 1.0, "decisions": [
                        {"decision": "GER_import_tariffs", "category": "economy_decisions", "enabled": true, "blocked": null, "cost": 25.0,
                         "effects": {"once": {"building:industrial_complex": 1.0}}},
                        {"decision": "GRE_put_the_king_under_house_arrest", "category": "x", "enabled": true, "blocked": null, "cost": 25.0,
                         "effects": {"once": {"stability": -0.05}}}]}),
                    )
                }
                "hoi4_decisions_list" => {
                    let _ = self.0.call(name, args);
                    // a taken decision is gone from the offer (as the game's view shows it)
                    let tariffs = !self
                        .0
                        .decided
                        .borrow()
                        .iter()
                        .any(|d| d == "GER_import_tariffs");
                    Ok(json!({"decisions": [
                        {"decision": "GER_import_tariffs", "enabled": tariffs, "cost": 25.0, "active_timer": false,
                         "effects": {"once": {"building:industrial_complex": 1.0}}},
                        {"decision": "GER_mefo_small", "enabled": true, "cost": 400.0, "active_timer": false,
                         "effects": {"once": {"building:industrial_complex": 3.0}}}]}))
                }
                "hoi4_snapshot" => {
                    let mut v = self.0.call(name, args)?;
                    if v["sections"].get("stockpile").is_some() {
                        v["sections"]["stockpile"]["body"] = json!({"equipment": [
                            {"archetype": "infantry_equipment", "stockpile": 52.0, "fielded_short": 0.0,
                             "cover_after_shortfall": 52.0, "produced_per_day": 25.0},
                            {"archetype": "support_equipment", "stockpile": 10.0, "cover_after_shortfall": 10.0, "produced_per_day": 2.0}]});
                    }
                    // the live country read gave no manpower figure (the top bar unread)
                    if v["sections"].get("country").is_some() {
                        v["sections"]["country"]["body"] = json!({"fields": {"manpower": {"value": null, "reason": "text_unreadable"}}});
                    }
                    Ok(v)
                }
                _ => self.0.call(name, args),
            }
        }
    }
    for (path, plan) in battery_plans() {
        let path = path.as_str();
        let start = crate::plan_predicate::date_hour("1936.1.1").unwrap();
        let g = Start(Game::new(start, false));
        let dir =
            std::env::temp_dir().join(format!("owners-1936-{}-{}", std::process::id(), path.len()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut core = Core::new("r", Some(dir.join("decision_record.jsonl")));
        for lane in lanes() {
            core.add_lane(lane);
        }
        for h in 0..72 {
            *g.0.hour.borrow_mut() = start + h;
            core.hour(&g, &plan, "l").unwrap();
        }
        let text = std::fs::read_to_string(dir.join("decision_record.jsonl")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let train: Vec<Value> =
            g.0.sent
                .borrow()
                .iter()
                .filter(|o| o["tool"] == "hoi4_train")
                .map(|o| o["args"].clone())
                .collect();
        assert!(
            !train.is_empty() && train[0]["count"].as_u64().unwrap_or(0) > 0,
            "{path}: no line in three days: {text}"
        );
        let chose = text
            .lines()
            .find(|l| l.contains("pool:training") && l.contains("\"choose\""))
            .unwrap_or("");
        eprintln!("[1936] {path}: train {train:?}\n  {chose}");
        // the live shape: manpower unread and a goal years ahead: the equipment over the
        // training days binds (52 + 25 a day over 90 days at 1100 a division: 2 lines), never
        // the order's own bound of 24
        assert!(
            train[0]["count"].as_u64().unwrap_or(99) <= 2,
            "{path}: {train:?} {chose}"
        );
        assert!(
            chose.contains("training days") && !chose.contains("the train order's bound"),
            "{path}: {chose}"
        );
        let decided = g.0.decided.borrow().clone();
        let said = text
            .lines()
            .find(|l| l.contains("pool:decisions") && l.contains("no decision taken"))
            .unwrap_or("");
        eprintln!("  decided {decided:?} {said}");
        // the live module read offered other countries' decisions: until it vouches player_only
        // every take is held, with the reason
        assert!(decided.is_empty(), "{path}: {decided:?}");
        assert!(said.contains("player_only"), "{path}: {text}");
    }
}

/// Live 1939 start: names with spaces or umlauts in an order id made the request id invalid
/// (two train orders refused invalid_arguments); the core's request id keeps valid ids and makes
/// the others valid and distinct.
#[test]
fn order_ids_with_shown_names_make_valid_distinct_request_ids() {
    let ok = |id: &str| {
        id.len() <= 96
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    };
    assert_eq!(
        crate::exec_core::request_id("r:7:train:SS-Regiment"),
        "r:7:train:SS-Regiment"
    );
    let a = crate::exec_core::request_id("r:7:train:Leichte Division");
    let b = crate::exec_core::request_id("r:7:train:Leichte_Division");
    let c = crate::exec_core::request_id(&format!(
        "r:7:train:Fallschirmjäger-Division (mot.){}",
        "x".repeat(120)
    ));
    assert!(ok(&a) && ok(&b) && ok(&c), "{a} {b} {c}");
    assert_ne!(a, b);
}

/// The training lane on the live shape: an events_open refusal holds every order until the events
/// read shows none open (the template is not held: no next template tried meanwhile); another
/// refusal holds that template until the template reads change; the equipment the queued lines
/// of every template still draw is counted once for all of them.
#[test]
fn training_waits_for_an_event_window_and_counts_every_queued_line() {
    let plan = json!({"executor": {"core": true},
        "_targets": [{"kind": "force.land", "need": {"attack_divisions": {"est": 200}}, "expect": "1940.6.1", "weight": 0.2}]});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h0 = crate::plan_predicate::date_hour("1939.8.14").unwrap();
    let templates = |inf: u64| json!({"templates": [{"template": "Inf A", "queued_lines": inf}, {"template": "Inf B", "queued_lines": 0}]});
    let details = json!({"templates": [
        {"template": "Inf A", "divisions_using_template": 50, "totals": {"training_days": 90.0, "manpower": 1000.0, "equipment_need": {"infantry_equipment": 1000.0}}},
        {"template": "Inf B", "divisions_using_template": 10, "totals": {"training_days": 90.0, "manpower": 1000.0, "equipment_need": {"infantry_equipment": 1000.0}}}]});
    let pic = |h: GameHour, inf: u64, events: Option<Value>| {
        let mut extra = vec![
            ("hoi4_division_templates", templates(inf)),
            ("hoi4_template_get", details.clone()),
        ];
        if let Some(e) = events {
            extra.push(("hoi4_events", e));
        }
        let mut p = pic_of(h, &["no_divisions_in_training"], &extra);
        for (k, body) in [
            (
                "wars",
                json!({"borders": [], "capital_land": {"capital_state": 9}}),
            ),
            (
                "stockpile",
                json!({"equipment": [{"archetype": "infantry_equipment", "stockpile": 0.0,
            "fielded_short": 8000.0, "cover_after_shortfall": -8000.0, "produced_per_day": 300.0}]}),
            ),
            ("country", json!({"fields": {"manpower": {"value": 1e7}}})),
        ] {
            p.sections.insert(
                k.into(),
                crate::exec_core::Section {
                    counter: h as u64,
                    body: std::sync::Arc::new(body),
                    hour: h,
                    error: None,
                },
            );
        }
        p
    };
    // live 1936: the one order ended never_ran at a run call's end: not the game's word, so the
    // same line goes again at the next decision (no hold of the kind)
    for code in [
        "never_ran:run_call_ended",
        "no_receipt",
        "never_seen",
        "input_busy",
    ] {
        let mut lane = TrainingLane::default();
        let d = lane.decide(&pic(h0, 0, None), &mem, &plan, &[], &[]);
        let o = d
            .orders
            .iter()
            .find(|o| o.tool == "hoi4_train")
            .expect("a line");
        let gone = Outcome {
            id: o.id.clone(),
            lane: "training",
            tool: "hoi4_train".into(),
            hour: h0 + 1,
            result: Result_::Diverged(code.into()),
        };
        let d = lane.decide(&pic(h0 + 1, 0, None), &mem, &plan, &[gone], &[]);
        assert!(
            d.orders.iter().any(|o| o.tool == "hoi4_train"),
            "{code}: due again within the hour: {:?}",
            d.records
        );
        assert!(
            d.records.iter().any(|r| r["kind"] == "retry"),
            "{code}: {:?}",
            d.records
        );
        assert!(lane.refused_block.is_none(), "{code}");
    }
    let mut lane = TrainingLane::default();
    let d = lane.decide(&pic(h0, 0, None), &mem, &plan, &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .expect("a line");
    // -8000 after the shortfall + 300 a day over its 90 training days: 19 lines, bound by the equipment
    assert_eq!(o.args["template"], json!("Inf A"));
    let why = d.records.iter().find(|r| r["kind"] == "choose").unwrap()["why"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        why.contains("shortfall of 8000 is made good first"),
        "{why}"
    );
    let id = o.id.clone();
    let refused = |r: &str| Outcome {
        id: id.clone(),
        lane: "training",
        tool: "hoi4_train".into(),
        hour: h0 + 1,
        result: Result_::Refused(r.into()),
    };
    let d = lane.decide(
        &pic(h0 + 1, 0, None),
        &mem,
        &plan,
        &[refused("events_open")],
        &[],
    );
    assert!(
        d.orders.is_empty(),
        "no next template while the event stands"
    );
    assert_eq!(
        lane.extra_reads(&pic(h0 + 2, 0, None), &mem)
            .iter()
            .filter(|(t, _)| t == "hoi4_events")
            .count(),
        1
    );
    let d = lane.decide(
        &pic(h0 + 2, 0, Some(json!({"events": [{"event": "x.1"}]}))),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty());
    let d = lane.decide(
        &pic(h0 + 3, 0, Some(json!({"events": []}))),
        &mem,
        &plan,
        &[],
        &[],
    );
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .expect("again once the window closed");
    assert_eq!(
        o.args["template"],
        json!("Inf A"),
        "the same template: it was not at fault"
    );
    // another refusal holds the template while the reads stand
    let id = o.id.clone();
    let d = lane.decide(
        &pic(h0 + 4, 0, None),
        &mem,
        &plan,
        &[Outcome {
            id,
            lane: "training",
            tool: "hoi4_train".into(),
            hour: h0 + 4,
            result: Result_::Refused("invalid_arguments".into()),
        }],
        &[],
    );
    assert!(
        d.orders
            .iter()
            .all(|o| o.args["template"] != json!("Inf A")),
        "held"
    );
    // 16 lines queued draw 16000: what is left equips 3 more
    let mut lane = TrainingLane::default();
    let d = lane.decide(&pic(h0, 16, None), &mem, &plan, &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .expect("a line");
    assert_eq!(o.args["count"], json!(3), "{:?}", d.records);
}

/// Military factories go to what the divisions lack: the fielded shortfall plus what the queued
/// training lines draw, less the stock; a lacking equipment no line makes gets a new line; the
/// plan's logistics asks a train line; what no need takes goes to the most efficient line, so no
/// factory stays free. A refused new line is held until the lines change.
#[test]
fn idle_military_factories_go_to_what_the_fielded_and_queued_divisions_lack() {
    let rows = vec![
        // rifles: short 300, the queue draws 2000, stock 1000: lacks 1300 (1300 / (20/10) = 650 factory-days)
        json!({"archetype": "infantry_equipment", "stockpile": 1000.0, "fielded_short": 300.0,
               "produced_per_day": 20.0, "factories": 10}),
        // guns: short 100, the queue draws 400, stock 100: lacks 400 (400 / (2/2) = 400 factory-days)
        json!({"archetype": "artillery_equipment", "stockpile": 100.0, "fielded_short": 100.0,
               "produced_per_day": 2.0, "factories": 2}),
        // support: lacks 50 and no line makes it
        json!({"archetype": "support_equipment", "stockpile": 0.0, "fielded_short": 50.0}),
        // trucks: enough
        json!({"archetype": "motorized_equipment", "stockpile": 900.0, "fielded_short": 0.0,
               "produced_per_day": 3.0, "factories": 1}),
        json!({"archetype": "train_equipment", "stockpile": 50.0}),
    ];
    let draw: HashMap<String, f64> = [
        ("infantry_equipment".to_string(), 2000.0),
        ("artillery_equipment".to_string(), 400.0),
    ]
    .into();
    let lines = vec![
        (0, "infantry_equipment_1".to_string(), 10, 60.0),
        (1, "artillery_equipment_1".to_string(), 2, 50.0),
        (2, "motorized_equipment_1".to_string(), 1, 90.0),
    ];
    let plan = json!({"executor": {"core": true}});
    let needs = factory_needs(&rows, &draw, &Value::Null, &lines, &plan);
    let order: Vec<&str> = needs.iter().map(|n| n.archetype.as_str()).collect();
    assert_eq!(
        order,
        [
            "support_equipment",
            "train_equipment",
            "infantry_equipment",
            "artillery_equipment"
        ],
        "{needs:?}"
    );
    assert!(
        (needs[2].lack - 1300.0).abs() < 1e-6
            && (needs[2].factory_days.unwrap() - 650.0).abs() < 1e-6,
        "{needs:?}"
    );
    assert!(
        needs[2].why.contains("queued lines draw 2000"),
        "{}",
        needs[2].why
    );
    // the force goal ahead is demand months before the divisions exist: 10 divisions short of
    // the 100-division goal in 30 days at 1100 rifles each want 11000; the 1000 spare and 600
    // made by then leave 9400 (4700 factory-days at 2 a factory a day)
    let calm = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 1000.0, "fielded_short": 0.0,
        "produced_per_day": 20.0, "factories": 10}),
    ];
    let goal = json!({"goal": 100, "short": 10, "days": 30.0, "template": "Inf", "need": {"infantry_equipment": 11000.0}});
    let g = factory_needs(
        &calm,
        &HashMap::new(),
        &goal,
        &lines,
        &json!({"logistics": {"trains": false}}),
    );
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(
        (
            g[0].rank,
            g[0].lack.round(),
            g[0].factory_days.map(f64::round)
        ),
        (2, 9400.0, Some(4700.0)),
        "{g:?}"
    );
    assert!(
        g[0].why.contains("100-division goal in 30 days"),
        "{}",
        g[0].why
    );
    // a plan that declines trains opens none
    let off = json!({"executor": {"core": true}, "logistics": {"trains": false}});
    assert!(!factory_needs(&rows, &draw, &Value::Null, &lines, &off)
        .iter()
        .any(|n| n.archetype == "train_equipment"));

    // the lane: 20 idle (33 military, 13 on lines)
    let h0 = crate::plan_predicate::date_hour("1939.8.14").unwrap();
    let pic = |h: GameHour, counter: u64| {
        let mut p = pic_of(
            h,
            &["no_production"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 33}}),
            )],
        );
        let lines_body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
            "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
        for (name, body) in [
            ("production", lines_body),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter,
                    body: std::sync::Arc::new(body),
                    hour: h,
                    error: None,
                },
            );
        }
        p
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(TRAINING_DRAW.into(), json!({"hour": h0, "draw": draw}));
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h0, 1), &mem, &plan, &[], &[]);
    let sent: Vec<(String, Value)> = d
        .orders
        .iter()
        .map(|o| (o.tool.clone(), o.args.clone()))
        .collect();
    // support takes an equal share of the 20 (20 / 4 = 5), the train line the one factory of the
    // standing rule; the 14 left go by factory-days: rifles ceil(14 x 650/1050) = 9, guns the 5 left
    assert_eq!(
        sent,
        vec![
            (
                "hoi4_production_add".to_string(),
                json!({"equipment": "support_equipment", "factories": 5})
            ),
            (
                "hoi4_production_add".to_string(),
                json!({"equipment": "train_equipment", "factories": 1})
            ),
            (
                "hoi4_production_set".to_string(),
                json!({"line": 0, "equipment": "infantry_equipment_1", "factories": 19})
            ),
            (
                "hoi4_production_set".to_string(),
                json!({"line": 1, "equipment": "artillery_equipment_1", "factories": 7})
            ),
        ],
        "{:?}",
        d.records
    );
    let why = d.records.iter().find(|r| r["kind"] == "choose").unwrap()["why"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        why.contains("20 idle military factories") && why.contains("no line makes it"),
        "{why}"
    );
    // the game refuses the support line: held while the lines stand; the same picture sends nothing
    let refused = Outcome {
        id: d.orders[0].id.clone(),
        lane: "factories",
        tool: "hoi4_production_add".into(),
        hour: h0 + 1,
        result: Result_::Refused("no_design".into()),
    };
    let d = lane.decide(&pic(h0 + DAY, 1), &mem, &plan, &[refused], &[]);
    assert!(
        d.orders
            .iter()
            .all(|o| o.args["equipment"] != "support_equipment"),
        "{:?}",
        d.orders
    );
    assert!(
        d.records
            .iter()
            .any(|r| r["kind"] == "hold" && r["why"].as_str().unwrap().contains("no_design")),
        "{:?}",
        d.records
    );
    // the supply hubs' trucks (the tick's logistics judgement in the core memory) are drawn like
    // the divisions': 2,000 hub trucks against 900 in stock put factories on the truck line
    let mut hub = mem.clone();
    hub.insert(
        crate::exec_owner_lanes::HUB_TRUCKS.into(),
        json!({"trucks": 2000.0, "hour": h0}),
    );
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h0, 1), &hub, &plan, &[], &[]);
    assert!(
        d.orders.iter().any(|o| o.args["equipment"]
            .as_str()
            .is_some_and(|e| e.starts_with("motorized_equipment"))),
        "{:?}",
        d.records
    );
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h0, 1), &mem, &plan, &[], &[]);
    assert!(
        d.orders.iter().all(|o| !o.args["equipment"]
            .as_str()
            .unwrap_or("")
            .starts_with("motorized_equipment")),
        "no hub need, no trucks"
    );
    // a production row is a prior need, not a second writer: the core lane still places the idle
    let rows_plan = json!({"executor": {"core": true}, "production": [{"equipment": "infantry_equipment", "factories": 10}]});
    let mut lane = FactoriesLane::default();
    assert!(!lane
        .decide(&pic(h0, 1), &mem, &rows_plan, &[], &[])
        .orders
        .is_empty());
}

/// A decision whose priced part is a cost (factories it occupies) and whose gain the value model
/// lacks is not judged worthless: the record names it unpriced with its effects; one whose every
/// effect is priced and negative is worthless.
#[test]
fn a_priced_cost_against_an_unpriced_gain_is_recorded_unpriced_with_its_effects() {
    let plan = json!({"executor": {"core": true}});
    let econ = json!({"player": "ZZA", "political_power": {"raw_signed": 100.0 * 100_000.0}, "factory_trigger_count": {"civilian": 30, "military": 20}});
    let dev = json!({"decision": "d_dev", "enabled": true, "cost": 50.0, "active_timer": false,
        "effects": {"parts": [{"modifiers": {"civilian_factory_use": 3.0}, "days": 30.0}],
                    "unread": ["add_extra_state_shared_building_slots"]}});
    let bad = json!({"decision": "d_bad", "enabled": true, "cost": 50.0, "active_timer": false,
        "effects": {"parts": [{"modifiers": {"civilian_factory_use": 3.0}, "days": 30.0}]}});
    let mut lane = DecisionsLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let a = ["decisions_available"];
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    // the pure read: asked at hour 0 (no panel order), answered at hour 1
    let d = lane.decide(
        &pic_of(h0, &a, &[("hoi4_economy", econ.clone())]),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty(), "{:?}", d.orders);
    assert!(lane
        .extra_reads(&pic_of(h0, &a, &[]), &mem)
        .iter()
        .any(|(t, _)| t == "hoi4_decisions_state"));
    // a read that does not vouch for the player's own rows: every take held
    let unvouched = json!({"political_power": 100.0, "decisions": [{"decision": "d_x", "enabled": true, "blocked": null, "cost": 10.0,
        "effects": {"once": {"building:industrial_complex": 2.0}}}]});
    let mut other = DecisionsLane::default();
    let _ = other.decide(
        &pic_of(h0, &a, &[("hoi4_economy", econ.clone())]),
        &mem,
        &plan,
        &[],
        &[],
    );
    let d = other.decide(
        &pic_of(
            h0 + 1,
            &a,
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_decisions_state", unvouched),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.iter().all(|o| o.tool != "hoi4_decision_take"),
        "{:?}",
        d.orders
    );
    assert!(
        d.records
            .iter()
            .any(|r| r["why"].as_str().is_some_and(|w| w.contains("player_only"))),
        "{:?}",
        d.records
    );
    let state = json!({"political_power": 100.0, "player_only": true, "decisions": [dev, bad]});
    let d = lane.decide(
        &pic_of(
            h0 + 1,
            &a,
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_decisions_state", state),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.iter().all(|o| o.tool != "hoi4_decision_take"),
        "{:?}",
        d.orders
    );
    let text = d
        .records
        .iter()
        .map(|r| r["why"].to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        text.contains("d_dev: unpriced: its priced part -0.2 factory-years"),
        "{text}"
    );
    assert!(
        text.contains("add_extra_state_shared_building_slots"),
        "{text}"
    );
    assert!(
        text.contains("civilian_factory_use 3.0 for 30 days"),
        "{text}"
    );
    assert!(text.contains("d_bad: worth -0.2 factory-years"), "{text}");
    // the pure read asked and not answered: the panel listing stands in, said once
    let mut lane = DecisionsLane::default();
    let _ = lane.decide(
        &pic_of(h0, &a, &[("hoi4_economy", econ.clone())]),
        &mem,
        &plan,
        &[],
        &[],
    );
    let d = lane.decide(
        &pic_of(h0 + 1, &a, &[("hoi4_economy", econ)]),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.iter().any(|o| o.tool == "hoi4_decisions_list"),
        "{:?}",
        d.orders
    );
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("panel listing stands in"))),
        "{:?}",
        d.records
    );
    assert!(!lane
        .extra_reads(&pic_of(h0 + 2, &a, &[]), &mem)
        .iter()
        .any(|(t, _)| t == "hoi4_decisions_state"));
}

/// A pool owner's order with an in-process route is never sent alone by the input route: the
/// batch's ui_route_only is its refusal; the officer corps pick (input only) goes one at a time;
/// the choose records name the route.
#[test]
fn owner_orders_never_fall_back_to_input_and_input_picks_go_one_at_a_time() {
    assert!(no_input_fallback("training", "hoi4_train"));
    assert!(no_input_fallback("decisions", "hoi4_decision_take"));
    assert!(!no_input_fallback("officer_corps", "hoi4_officer_corps"));
    assert!(!no_input_fallback("units", "hoi4_train"));
    assert_eq!(route_of("hoi4_production_add"), "in_process");
    assert_eq!(route_of("hoi4_officer_corps"), "input");
    // training: the refusal holds the kind for a game day, with no input order
    let mut lane = TrainingLane::default();
    lane.sent.insert("train:x".into(), "Inf".into());
    let o = Outcome {
        id: "train:x".into(),
        lane: "training",
        tool: "hoi4_train".into(),
        hour: 10,
        result: Result_::Refused("ui_route_only".into()),
    };
    let plan = json!({"executor": {"core": true}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &pic_of(10, &["no_divisions_in_training"], &[]),
        &mem,
        &plan,
        &[o],
        &[],
    );
    assert!(d.orders.is_empty());
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("no input fallback"))),
        "{:?}",
        d.records
    );
    assert_eq!(lane.route_block, Some(10));
}

/// Live 1939 (33 days): a standing-alert fault row every game day for pools the battery measured
/// idle 0.3-2.4 days: the alerts section was kept from one read on almost every picture, and a
/// lane decided only while due never saw the alert fall. A fault row now means the alert was
/// seen up on reads no more than a few hours apart and the pool's own read agrees.
#[test]
fn a_standing_alert_fault_needs_the_pools_own_read_and_unbroken_sightings() {
    let mut w = IdleWatch::default();
    let up = |h| pic_of(h, &["free_military_factories"], &[]);
    // the alert stands a day but the pool's own read says nothing is free: no fault
    for h in 0..30 {
        assert!(w
            .see(
                &up(h),
                "free_military_factories",
                "factories",
                true,
                Some(false)
            )
            .iter()
            .all(|r| r["kind"] != "fault"));
    }
    // sightings a day apart (the lane not due between them) are not one stand
    let mut w = IdleWatch::default();
    for h in [0, 24, 48, 72] {
        assert!(
            w.see(
                &up(h),
                "free_military_factories",
                "factories",
                true,
                Some(true)
            )
            .iter()
            .all(|r| r["kind"] != "fault"),
            "{h}"
        );
    }
    // seen every hour for a day with the own read agreeing: the fault, naming both
    let mut w = IdleWatch::default();
    let rows: Vec<Value> = (0..=24)
        .flat_map(|h| {
            w.see(
                &up(h),
                "free_military_factories",
                "factories",
                true,
                Some(true),
            )
        })
        .filter(|r| r["kind"] == "fault")
        .collect();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0]["why"].as_str().unwrap().contains("own read agrees"),
        "{}",
        rows[0]
    );
    // no own read (decisions, officer corps): the alert alone, said so
    let mut w = IdleWatch::default();
    let rows: Vec<Value> = (0..=24)
        .flat_map(|h| w.see(&up(h), "free_military_factories", "decisions", true, None))
        .filter(|r| r["kind"] == "fault")
        .collect();
    assert!(
        rows[0]["why"].as_str().unwrap().contains("only read"),
        "{}",
        rows[0]
    );
}

/// Live 1939 (33 days): free dockyards idle 28.4 days on a plan without production rows. The core
/// owns the pool: the plan's naval programme first, convoys when short, and convoys so that no
/// dockyard stays free; a refused family rests until the lines change.
#[test]
fn idle_dockyards_go_to_the_programme_then_convoys_and_none_stays_free() {
    let plan = json!({"executor": {"core": true}, "navy": {"programme": [{"role": "raid", "equipment": "ship_hull_submarine_2", "dockyards": 6}]}});
    assert!(owned_by_core(&plan, "dockyards"));
    // the core owns the dockyards with production rows too (a 1939 campaign: rows gave the pool to
    // the tick lane, which ran 85 times in 442 days: 3,070 idle dockyard-days)
    assert!(owned_by_core(
        &json!({"executor": {"core": true}, "production": [{"equipment": "x"}]}),
        "dockyards"
    ));
    let h = 1000;
    let econ = json!({"player": "GER", "factory_trigger_count": {"naval": 10}});
    let opts = json!({"designs": [{"equipment": "convoy_1", "design_id": 1, "name": "Convoy"},
        {"equipment": "ship_hull_submarine_2", "design_id": 7, "name": "Sub"}]});
    let convoys = json!({"convoys": {"total": 100.0, "free": 40.0, "needed": 50.0}});
    let pic = |h, lines: Value| {
        let mut p = pic_of(
            h,
            &["free_dockyards"],
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_naval_production_options", opts.clone()),
                ("hoi4_convoys", convoys.clone()),
            ],
        );
        p.sections.insert(
            "production".into(),
            crate::exec_core::Section {
                counter: h as u64,
                body: std::sync::Arc::new(json!({"lines": lines})),
                hour: h,
                error: None,
            },
        );
        p
    };
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let mut lane = DockyardsLane::default();
    let d = lane.decide(&pic(h, json!([])), &mem, &plan, &[], &[]);
    let o = d.orders.first().expect("an order");
    assert_eq!(
        (o.tool.as_str(), &o.args["equipment"], &o.args["factories"]),
        (
            "hoi4_production_add",
            &json!("ship_hull_submarine_2"),
            &json!(10)
        ),
        "{:?}",
        d.records
    );
    // the programme's line holds its 6: the 4 left go to a convoy line
    let lines = json!([{"line_kind": "naval", "entry_index": 0, "equipment_id": "ship_hull_submarine_2", "factory_counters": {"requested_factories_raw_signed": 6}}]);
    let mut lane = DockyardsLane::default();
    let d = lane.decide(&pic(h, lines.clone()), &mem, &plan, &[], &[]);
    let o = d.orders.first().expect("an order");
    assert_eq!(
        (&o.args["equipment"], &o.args["factories"]),
        (&json!("convoy_1"), &json!(4)),
        "{:?}",
        d.records
    );
    let why = d.records.iter().find(|r| r["kind"] == "choose").unwrap()["why"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(why.contains("no dockyard stays free"), "{why}");
    // refused: convoys rest until the lines change, and the lane says what is left
    let id = o.id.clone();
    let out = Outcome {
        id,
        lane: "dockyards",
        tool: "hoi4_production_add".into(),
        hour: h + 1,
        result: Result_::Refused("x".into()),
    };
    let d = lane.decide(&pic(h, lines), &mem, &plan, &[out], &[]);
    assert!(
        d.orders
            .iter()
            .all(|o| o.args["equipment"] != json!("convoy_1")),
        "{:?}",
        d.orders
    );
    assert!(
        d.records.iter().any(|r| r["kind"] == "hold"),
        "{:?}",
        d.records
    );
    // the plan's due hull rows are the core lane's wants (their dockyards), before the programme
    let rows = json!({"executor": {"core": true}, "production": [{"equipment": "ship_hull_submarine_2", "factories": 3, "from": "1936.1.1"}]});
    let mut lane = DockyardsLane::default();
    let d = lane.decide(
        &pic(
            crate::plan_predicate::date_hour("1939.8.14").unwrap(),
            json!([]),
        ),
        &mem,
        &rows,
        &[],
        &[],
    );
    let o = d.orders.first().expect("an order");
    assert_eq!(
        &o.args["equipment"],
        &json!("ship_hull_submarine_2"),
        "{:?}",
        d.records
    );
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("the plan's production row"))),
        "{:?}",
        d.records
    );
    // no family can take them (none offered): an idle dockyard-day is a fault row, one a day
    let bare = |h| {
        pic_of(
            h,
            &["free_dockyards"],
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_naval_production_options", json!({"designs": []})),
                ("hoi4_convoys", convoys.clone()),
            ],
        )
    };
    let mut lane = DockyardsLane::default();
    let d = lane.decide(&bare(h), &mem, &plan, &[], &[]);
    assert!(
        d.records
            .iter()
            .any(|r| r["kind"] == "fault" && r["fault"] == "idle_dockyards"),
        "{:?}",
        d.records
    );
    let d = lane.decide(&bare(h + 2), &mem, &plan, &[], &[]);
    assert!(
        !d.records.iter().any(|r| r["fault"] == "idle_dockyards"),
        "one a day: {:?}",
        d.records
    );
}

/// Live: 20 political power left in a batch with a take whose script costs 0 (cause unfound).
/// The read cost is the price; the power before and after each applied take is recorded, and a
/// spend beyond the read cost is a fault row.
#[test]
fn the_power_across_a_take_is_recorded_and_a_spend_beyond_its_cost_is_a_fault() {
    let plan = json!({"executor": {"core": true}});
    let econ = json!({"player": "ZZA", "political_power": {"raw_signed": 76.69 * 100_000.0}, "factory_trigger_count": {"civilian": 30, "military": 20}});
    let row = json!({"decision": "d_mill", "enabled": true, "blocked": null, "cost": 0.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 2.0}}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let a = ["decisions_available"];
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let read =
        |pp: f64| json!({"political_power": pp, "player_only": true, "decisions": [row.clone()]});
    let mut lane = DecisionsLane::default();
    let _ = lane.decide(
        &pic_of(h0, &a, &[("hoi4_economy", econ.clone())]),
        &mem,
        &plan,
        &[],
        &[],
    );
    // a cost of 0 is the script's: taken by value
    let d = lane.decide(
        &pic_of(
            h0 + 1,
            &a,
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_decisions_state", read(76.69)),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_decision_take")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert_eq!(lane.sent_pp.get(&o.id), Some(&(76.69, 0.0)));
    let applied = Outcome {
        id: o.id.clone(),
        lane: "decisions",
        tool: "hoi4_decision_take".into(),
        hour: h0 + 2,
        result: Result_::Applied,
    };
    let _ = lane.decide(
        &pic_of(h0 + 2, &a, &[("hoi4_economy", econ.clone())]),
        &mem,
        &plan,
        &[applied],
        &[],
    );
    let d = lane.decide(
        &pic_of(
            h0 + 3,
            &a,
            &[
                ("hoi4_economy", econ.clone()),
                ("hoi4_decisions_state", read(56.69)),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let f = d
        .records
        .iter()
        .find(|r| r["kind"] == "fault" && r["by"] == "pool:decisions")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert!(f["why"].as_str().unwrap().contains("76.69 -> 56.69"), "{f}");
}

/// Every pool lane: an order that never reached the game (dropped at a run call's end, no
/// receipt, a failed route) holds nothing and is due again; the game's own refusal of the same
/// order holds it (so the check below runs the lane's outcome path).
#[test]
fn every_lane_treats_never_ran_as_due_again_and_only_the_games_refusal_as_a_hold() {
    let plan = json!({"executor": {"core": true}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h = 5000;
    let mut p = pic_of(
        h,
        &[
            "research_slot_available",
            "decisions_available",
            "modify_officer_corps",
        ],
        &[],
    );
    p.sections.insert(
        "research".into(),
        crate::exec_core::Section {
            counter: 1,
            body: std::sync::Arc::new(json!({"slots": []})),
            hour: h,
            error: None,
        },
    );
    let out = |id: &str, lane: &'static str, r: Result_| Outcome {
        id: id.into(),
        lane,
        tool: "t".into(),
        hour: h,
        result: r,
    };
    let gone = || Result_::Diverged("never_ran:run_call_ended".into());
    let refused = || Result_::Refused("refused_by_game_check".into());
    for (r, held) in [(gone(), false), (refused(), true)] {
        let mut l = ResearchLane::default();
        l.sent.insert("research:0:x".into(), "x".into());
        l.decide(
            &p,
            &mem,
            &plan,
            &[out("research:0:x", "research", r.clone())],
            &[],
        );
        assert_eq!(l.refusals.is_held("x"), held, "research {r:?}");
        let mut l = ConstructionLane::default();
        l.sent.insert("c:1".into(), "k".into());
        l.decide(
            &p,
            &mem,
            &plan,
            &[out("c:1", "construction", r.clone())],
            &[],
        );
        assert_eq!(l.refusals.is_held("k"), held, "construction {r:?}");
        let mut l = FactoriesLane::default();
        l.sent.insert("f:1".into(), 3);
        l.decide(&p, &mem, &plan, &[out("f:1", "factories", r.clone())], &[]);
        assert_eq!(l.held.contains_key(&3), held, "factories {r:?}");
        let mut l = DockyardsLane::default();
        l.sent.insert("d:1".into(), "convoy".into());
        l.decide(&p, &mem, &plan, &[out("d:1", "dockyards", r.clone())], &[]);
        assert_eq!(l.resting.contains_key("convoy"), held, "dockyards {r:?}");
        let mut l = DecisionsLane::default();
        l.sent.insert("take:k".into(), ("k".into(), None));
        l.decide(
            &p,
            &mem,
            &plan,
            &[out("take:k", "decisions", r.clone())],
            &[],
        );
        assert_eq!(l.held.contains_key("k"), held, "decisions {r:?}");
        let mut l = OfficerCorpsLane::default();
        l.sent
            .insert("o:1".into(), ("s".into(), "army".into(), 0.0));
        l.decide(
            &p,
            &mem,
            &plan,
            &[out("o:1", "officer_corps", r.clone())],
            &[],
        );
        assert_eq!(l.held.contains_key("s"), held, "officer corps {r:?}");
    }
}

/// Live 1936: the game refused sub-technologies the read offered as open, one sibling after
/// another. A sub-technology the game's check refuses holds its siblings under the same parent
/// (the read's sub_of, from the tree's structure) until the researched set changes; a never-ran
/// outcome holds none.
#[test]
fn a_refused_sub_technology_holds_its_siblings_under_the_same_parent() {
    let plan = json!({"executor": {"core": true}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h = 5000;
    let mut p = pic_of(h, &["research_slot_available"], &[]);
    p.sections.insert(
        "research".into(),
        crate::exec_core::Section {
            counter: 1,
            body: std::sync::Arc::new(json!({"slots": []})),
            hour: h,
            error: None,
        },
    );
    let offer = json!({"technologies": ["sa", "sb", "sc", "other"], "sub_of": {"sa": "tank", "sb": "tank", "sc": "tank"}});
    for (r, held) in [
        (Result_::Refused("refused_by_game_check".into()), true),
        (Result_::Diverged("never_ran:run_call_ended".into()), false),
    ] {
        let mut l = ResearchLane {
            offer: Some((h, 0, offer.clone())),
            ..Default::default()
        };
        l.sent.insert("research:0:sa".into(), "sa".into());
        let o = Outcome {
            id: "research:0:sa".into(),
            lane: "research",
            tool: "hoi4_research_start".into(),
            hour: h,
            result: r.clone(),
        };
        let d = l.decide(&p, &mem, &plan, &[o], &[]);
        assert_eq!(
            l.held.contains_key("sb") && l.held.contains_key("sc"),
            held,
            "{r:?} {:?}",
            d.records
        );
        assert!(!l.held.contains_key("other"));
    }
}

/// Live 1936: 550 political power held for the plan's picks at about 2 a day kept every decision
/// unaffordable for most of a year. The reserve is by date and value: a decision the power pays
/// is taken when its value beats what its delay costs the picks (their value where the row
/// carries it), and the row says the delay; a decision judged not worth it is declined once per
/// change of the rows, and the standing alert is a fault only while a worthwhile, paid-for
/// decision sits untaken.
#[test]
fn the_reserve_is_a_delay_weighed_by_value_and_a_declined_decision_is_no_fault() {
    let plan = json!({"executor": {"core": true}});
    let econ = |pp: f64| json!({"player": "ZZA", "political_power": {"raw_signed": pp * 100_000.0}, "factory_trigger_count": {"civilian": 30, "military": 20}});
    let good = json!({"decision": "d_good", "enabled": true, "blocked": null, "cost": 25.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 2.0}}});
    let bad = json!({"decision": "d_bad", "enabled": true, "blocked": null, "cost": 25.0, "active_timer": false,
        "effects": {"parts": [{"modifiers": {"civilian_factory_use": 3.0}, "days": 30.0}]}});
    let a = ["decisions_available"];
    let h0 = crate::plan_predicate::date_hour("1936.3.1").unwrap();
    let read = |pp: f64, rows: Vec<Value>| json!({"political_power": pp, "player_only": true, "decisions": rows});
    let run = |reserve: Value, rows: Vec<Value>| {
        let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
        mem.insert("politics:reserve".into(), reserve);
        let mut lane = DecisionsLane::default();
        let _ = lane.decide(
            &pic_of(h0, &a, &[("hoi4_economy", econ(28.0))]),
            &mem,
            &plan,
            &[],
            &[],
        );
        // two reads a day apart with no take: the income is 2 a day
        let _ = lane.decide(
            &pic_of(
                h0 + 1,
                &a,
                &[
                    ("hoi4_economy", econ(28.0)),
                    ("hoi4_decisions_state", read(28.0, vec![])),
                ],
            ),
            &mem,
            &plan,
            &[],
            &[],
        );
        let d = lane.decide(
            &pic_of(
                h0 + 25,
                &a,
                &[
                    ("hoi4_economy", econ(30.0)),
                    ("hoi4_decisions_state", read(30.0, rows)),
                ],
            ),
            &mem,
            &plan,
            &[],
            &[],
        );
        (lane, d)
    };
    // the picks' value unread is not zero: the decision waits for the read, the row says so
    let (_, d) = run(
        json!({"pp": 550.0, "picks": ["law holds 550"]}),
        vec![good.clone()],
    );
    assert!(
        d.orders.iter().all(|o| o.tool != "hoi4_decision_take"),
        "{:?}",
        d.records
    );
    let quiet = format!("{:?}", d.records);
    assert!(quiet.contains("the picks' value is being read"), "{quiet}");
    // the picks worth 1 factory-year: 12 days of them (0.03) are less than two factories: taken,
    // the row naming the delay (25 of the 550, 12 days at 2 a day, measured)
    let (_, d) = run(
        json!({"pp": 550.0, "picks": ["law holds 550"], "value": 1.0}),
        vec![good.clone()],
    );
    let c = d
        .records
        .iter()
        .find(|r| r["kind"] == "choose")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    let why = c["why"].as_str().unwrap();
    assert!(
        why.contains(
            "delays the plan's next pick by 12 days at 2.00 a day, income measured between reads"
        ),
        "{why}"
    );
    // a decision the free power pays without touching the reserve is not affected by it
    let (_, d) = run(json!({"pp": 0.0, "picks": []}), vec![good.clone()]);
    assert!(
        d.orders.iter().any(|o| o.tool == "hoi4_decision_take"),
        "{:?}",
        d.records
    );
    // picks worth 100 factory-years: 12 days of them (3.4) outweigh two factories (1.0): held,
    // and that untaken worthwhile decision is what the fault row is for
    let (lane, d) = run(
        json!({"pp": 550.0, "picks": ["law holds 550"], "value": 100.0}),
        vec![good.clone()],
    );
    assert!(
        d.orders.iter().all(|o| o.tool != "hoi4_decision_take"),
        "{:?}",
        d.records
    );
    assert_eq!(lane.worth_untaken, Some(true));
    // a decision worth less than nothing: declined once, no fault
    let (mut lane, d) = run(json!({"pp": 0.0}), vec![bad.clone()]);
    let dec: Vec<&Value> = d
        .records
        .iter()
        .filter(|r| r["kind"] == "decline")
        .collect();
    assert_eq!(dec.len(), 1, "{:?}", d.records);
    assert!(
        dec[0]["why"]
            .as_str()
            .unwrap()
            .contains("declined: d_bad: worth -0.2 factory-years against its cost of 25"),
        "{}",
        dec[0]
    );
    assert_eq!(lane.worth_untaken, Some(false));
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &pic_of(
            h0 + 26,
            &a,
            &[
                ("hoi4_economy", econ(30.0)),
                ("hoi4_decisions_state", read(30.0, vec![bad])),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.records.iter().all(|r| r["kind"] != "decline"),
        "once per change of the rows"
    );
}

/// The read of the plan's picks' value that does not answer: the decision that would eat into
/// the reserve waits a game day, then the plan stands as the prior (still waiting) and a fault
/// row names the read; with no income measured, a daily gain an economy read carries is used and
/// named.
#[test]
fn an_unanswered_picks_value_read_holds_then_faults_and_an_unmeasured_income_comes_from_a_read() {
    let plan = json!({"executor": {"core": true}});
    let econ = |pp: f64, gain: Value| {
        json!({"player": "ZZA", "political_power": {"raw_signed": pp * 100_000.0},
        "political_power_daily_gain": gain, "factory_trigger_count": {"civilian": 30, "military": 20}})
    };
    let good = json!({"decision": "d_good", "enabled": true, "blocked": null, "cost": 25.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 2.0}}});
    let a = ["decisions_available"];
    let h0 = crate::plan_predicate::date_hour("1936.3.1").unwrap();
    let read = |pp: f64, rows: Vec<Value>| json!({"political_power": pp, "player_only": true, "decisions": rows});
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(
        "politics:reserve".into(),
        json!({"pp": 550.0, "picks": ["law holds 550"], "value": null,
        "value_read_failed": "hoi4_politics_options government for law: timeout"}),
    );
    let mut lane = DecisionsLane::default();
    let pic = |h, pp| {
        pic_of(
            h,
            &a,
            &[
                ("hoi4_economy", econ(pp, Value::Null)),
                ("hoi4_decisions_state", read(pp, vec![good.clone()])),
            ],
        )
    };
    let d = lane.decide(&pic(h0, 30.0), &mem, &plan, &[], &[]);
    assert!(
        d.orders.is_empty() && d.records.iter().all(|r| r["kind"] != "fault"),
        "{:?}",
        d.records
    );
    assert!(format!("{:?}", d.records).contains("read again next hour"));
    let d = lane.decide(&pic(h0 + 25, 30.0), &mem, &plan, &[], &[]);
    assert!(
        d.orders.is_empty(),
        "the plan stands as the prior: {:?}",
        d.records
    );
    let f = d
        .records
        .iter()
        .find(|r| r["kind"] == "fault")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert_eq!(f["fault"], "picks_value_read_unanswered");
    assert!(f["reason"]
        .as_str()
        .unwrap()
        .contains("hoi4_politics_options government for law: timeout"));
    // the value read, the income not yet measured (one read): an economy read's gain is used
    mem.insert(
        "politics:reserve".into(),
        json!({"pp": 550.0, "picks": ["law holds 550"], "value": 1.0}),
    );
    let mut lane = DecisionsLane::default();
    let d = lane.decide(
        &pic_of(
            h0,
            &a,
            &[
                ("hoi4_economy", econ(30.0, Value::Null)),
                ("hoi4_decisions_state", read(30.0, vec![good.clone()])),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders.is_empty(),
        "income unmeasured holds: {:?}",
        d.records
    );
    assert!(format!("{:?}", d.records).contains("the power income is unmeasured"));
    let mut lane = DecisionsLane::default();
    let d = lane.decide(
        &pic_of(
            h0,
            &a,
            &[
                ("hoi4_economy", econ(30.0, json!({"value": 2.0}))),
                ("hoi4_decisions_state", read(30.0, vec![good])),
            ],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    let c = d
        .records
        .iter()
        .find(|r| r["kind"] == "choose")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert!(
        c["why"]
            .as_str()
            .unwrap()
            .contains("income the economy read's daily gain"),
        "{}",
        c["why"]
    );
}

/// One scale for the experience: a spirit chosen by value is weighed against the best doctrine
/// the same experience buys, per experience point. A doctrine worth more per point takes the
/// experience (the spirit waits, said in a hold row); a spirit worth more is written to
/// `xp:spirit_first` with its price, which the tick's doctrine fill keeps back.
#[test]
fn spirits_and_doctrines_share_one_value_per_experience_scale() {
    let plan = json!({"executor": {"core": true}});
    let a = ["modify_officer_corps"];
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let (tool, args) = crate::owners::doctrines_read();
    let doctrines = |per_mod: f64, cost: f64| {
        json!({"folders": [
        {"folder": "land", "grand_doctrine": null, "available_grand_doctrines": [
            {"id": "g_strong", "xp_cost": cost, "modifiers": {"army_attack_factor": per_mod}}]},
        {"folder": "air", "grand_doctrine": null, "available_grand_doctrines": []}]})
    };
    // d_big: 0.07 points for 50 (0.0014 a point); a grand doctrine of 0.5 for 100 (0.005): the
    // doctrine takes the army experience, the spirit waits
    let mut lane = OfficerCorpsLane::default();
    let mut pic = pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(60.0))]);
    pic.extra.insert(
        crate::exec_core::extra_key(tool, &args),
        std::sync::Arc::new(doctrines(0.5, 100.0)),
    );
    let d = lane.decide(&pic, &mem, &plan, &[], &[]);
    assert!(
        d.orders.iter().all(|o| o.args["spirit"] != json!("d_big")),
        "{:?}",
        d.records
    );
    let hold = d.records.iter().find(|r| {
        r["kind"] == "hold"
            && r["why"]
                .as_str()
                .unwrap_or("")
                .contains("the doctrine g_strong")
    });
    assert!(hold.is_some(), "{:?}", d.records);
    // a weak doctrine (0.01 for 100): the spirit is worth more and its price is kept back
    let mut lane = OfficerCorpsLane::default();
    let mut pic = pic_of(h0, &a, &[("hoi4_officer_corps_state", officer_read(60.0))]);
    pic.extra.insert(
        crate::exec_core::extra_key(tool, &args),
        std::sync::Arc::new(doctrines(0.01, 100.0)),
    );
    let d = lane.decide(&pic, &mem, &plan, &[], &[]);
    assert_eq!(
        d.orders[0].args["spirit"],
        json!("d_big"),
        "{:?}",
        d.records
    );
    let w = d
        .writes
        .iter()
        .find(|w| w.key == "xp:spirit_first")
        .expect("spirit_first written");
    assert_eq!(w.value["army"]["cost"], json!(50.0));
    assert_eq!(w.value["army"]["against"]["doctrine"], json!("g_strong"));
}

/// A 1936 start's records: 9 decisions offered, 1 enabled, and a hold row whose reason was empty
/// ("none enabled is affordable and unheld"): the one the game enabled (cost 0) is one the plan
/// never takes, passed over without a word, and the game's rows mark a decision short only of
/// power as not enabled, so the value never saw it. The row names the never-taken decision, and
/// a decision held back only by the power is valued and listed as worth taking when it pays.
#[test]
fn a_never_taken_decision_is_named_and_one_short_of_power_is_valued() {
    let plan = json!({"executor": {"core": true}, "decision_rules": [{"decision": "d_never", "never": true}]});
    let econ = json!({"player": "ZZA", "political_power": {"raw_signed": 41.0 * 100_000.0}, "factory_trigger_count": {"civilian": 30, "military": 20}});
    let never = json!({"decision": "d_never", "enabled": true, "blocked": null, "cost": 0.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 1.0}}});
    let short = json!({"decision": "d_short", "enabled": false, "blocked": "political_power", "cost": 50.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 2.0}}});
    let gated = json!({"decision": "d_gated", "enabled": false, "blocked": "trigger", "cost": 25.0, "active_timer": false,
        "effects": {"once": {"building:arms_factory": 2.0}}});
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert("politics:reserve".into(), json!({"pp": 100.0, "picks": ["adviser_k holds 100 (next in line by the plan's order)"], "value": null}));
    let h0 = crate::plan_predicate::date_hour("1936.1.2").unwrap();
    let read =
        json!({"political_power": 41.0, "player_only": true, "decisions": [never, short, gated]});
    let mut lane = DecisionsLane::default();
    let d = lane.decide(
        &pic_of(
            h0,
            &["decisions_available"],
            &[("hoi4_economy", econ), ("hoi4_decisions_state", read)],
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty(), "{:?}", d.records);
    let why = format!("{:?}", d.records);
    assert!(
        why.contains("d_never: never taken (the plan's rule)"),
        "{why}"
    );
    assert!(
        why.contains("worth taking when the power pays: d_short (50 power, +"),
        "{why}"
    );
    assert!(
        !why.contains("d_gated"),
        "a decision the game's trigger holds is not weighed: {why}"
    );
    assert!(
        !why.contains("none enabled is affordable and unheld"),
        "{why}"
    );
}

/// A recorded 150-day war bed: the research lane sent one slot's technology every game hour after
/// its route refused it (1,234 ui_route_only rows). A route refusal holds the technology like the
/// game's refusal, until the researched set changes or a game day passes; input_busy (it never
/// reached the game) holds nothing.
#[test]
fn a_route_refused_technology_is_held_a_day_not_resent_hourly() {
    let plan = json!({"executor": {"core": true}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h = 5000;
    let pic = |h| {
        let mut p = pic_of(h, &["research_slot_available"], &[]);
        p.sections.insert(
            "research".into(),
            crate::exec_core::Section {
                counter: 1,
                body: std::sync::Arc::new(json!({"slots": []})),
                hour: h,
                error: None,
            },
        );
        p
    };
    let o = |r: Result_| Outcome {
        id: "research:0:x".into(),
        lane: "research",
        tool: "hoi4_research_start".into(),
        hour: h,
        result: r,
    };
    let mut l = ResearchLane::default();
    l.sent.insert("research:0:x".into(), "x".into());
    let d = l.decide(
        &pic(h),
        &mem,
        &plan,
        &[o(Result_::Refused("ui_route_only".into()))],
        &[],
    );
    assert!(l.held.contains_key("x"), "{:?}", d.records);
    l.decide(&pic(h + 1), &mem, &plan, &[], &[]);
    assert!(l.held.contains_key("x"), "still held the next hour");
    l.decide(&pic(h + DAY), &mem, &plan, &[], &[]);
    assert!(!l.held.contains_key("x"), "asked again after a game day");
    let mut l = ResearchLane::default();
    l.sent.insert("research:0:x".into(), "x".into());
    l.decide(
        &pic(h),
        &mem,
        &plan,
        &[o(Result_::Refused("input_busy".into()))],
        &[],
    );
    assert!(
        !l.held.contains_key("x"),
        "input_busy never reached the game"
    );
    // its one try by the screen had: held until the researched set changes, not re-asked daily
    let mut l = ResearchLane::default();
    l.sent.insert("research:0:x".into(), "x".into());
    l.input_tried.insert("x".into());
    l.decide(
        &pic(h),
        &mem,
        &plan,
        &[o(Result_::Refused("ui_route_only".into()))],
        &[],
    );
    l.decide(&pic(h + DAY), &mem, &plan, &[], &[]);
    assert!(
        l.held.contains_key("x"),
        "held past the day after the screen's try"
    );
}

/// A research order its lane marked as the technology's first try goes once alone by the input
/// route when its in-process route is refused; unmarked (the next try) the refusal holds it.
#[test]
fn a_first_route_refusal_goes_once_by_the_screen_then_holds() {
    let mut o = Order::new(
        "research",
        "research:0:x",
        "hoi4_research_start",
        json!({"technology": "x"}),
    );
    assert!(no_input_fallback_of(&o), "unmarked: the refusal holds it");
    o.input_once = true;
    assert!(
        !no_input_fallback_of(&o),
        "the first try goes alone by the screen"
    );
}

/// The idle measure means idleness: a pool whose owner judged and declined by value is counted
/// apart from a pool whose owner decided nothing, in one row a game day with the best declined
/// option's value; a declined pool raises no fault.
#[test]
fn the_pool_day_row_splits_declined_by_value_from_nothing_decided() {
    let up = |h| pic_of(h, &["decisions_available"], &[]);
    let mut w = IdleWatch::default();
    let mut rows = Vec::new();
    for h in 0..12 {
        rows.extend(w.see(&up(h), "decisions_available", "decisions", true, None));
    }
    w.judged(Verdict::Declined(-1.5));
    for h in 12..=24 {
        rows.extend(w.see(&up(h), "decisions_available", "decisions", true, None));
    }
    assert!(rows.iter().all(|r| r["kind"] != "fault"), "{rows:?}");
    let day = rows
        .iter()
        .find(|r| r["kind"] == "pool_day")
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert_eq!(day["hours"]["nothing"], json!(12), "{day}");
    assert_eq!(day["hours"]["declined"], json!(12), "{day}");
    assert_eq!(day["best_declined_value"], json!(-1.5), "{day}");
    assert_eq!(worth_of("k: worth +2.5 factory-years against"), Some(2.5));
    assert_eq!(worth_of("k: nothing in its script"), None);
}

/// A new production line names the nearest existing own design of its kind (one on a line
/// first, then the newest; never an obsolete one), so the module has a route for it.
#[test]
fn a_new_line_names_the_nearest_existing_design_of_its_kind() {
    let r = json!({"designs": [
        {"design_id": 3, "hull_or_chassis": "medium_tank_chassis_1", "obsolete": false, "production_lines": []},
        {"design_id": 9, "hull_or_chassis": "medium_tank_chassis_2", "obsolete": true, "production_lines": []},
        {"design_id": 5, "hull_or_chassis": "medium_tank_chassis_1", "obsolete": false, "production_lines": [{"line_handle": 1}]},
        {"design_id": 7, "hull_or_chassis": "light_tank_chassis_1", "obsolete": false, "production_lines": []}]});
    assert_eq!(
        FactoriesLane::design_for(&r, "medium_tank_chassis"),
        Some(5)
    );
    assert_eq!(FactoriesLane::design_for(&r, "light_tank_chassis"), Some(7));
    assert_eq!(FactoriesLane::design_for(&r, "infantry_equipment"), None);
}

/// The officer corps read of the install (army 3 categories; air: an academy category with no
/// spirit, the air force spirits, the command spirits): the window indices skip the empty one,
/// as the view draws two air slots (war beds: independent_air_force_spirit sent to air:1 refused
/// spirit_unknown, home_defence_spirit sent to air:2 refused slot_missing).
#[test]
fn spirit_window_indices_skip_a_category_that_offers_no_spirit() {
    let cat = |key: &str, branch: &str, offered: Value| json!({"slot": key, "branch": branch, "offered": offered, "taken": []});
    let one = |k: &str| json!([{"spirit": k}]);
    let slots = vec![
        cat("academy_spirit", "army", one("a")),
        cat("army_spirit", "army", one("b")),
        cat("division_command_spirit", "army", one("c")),
        cat("air_force_academy_spirit", "air", json!([])),
        cat(
            "air_force_spirit",
            "air",
            one("independent_air_force_spirit"),
        ),
        cat(
            "air_force_command_spirit",
            "air",
            one("home_defence_spirit"),
        ),
    ];
    assert_eq!(
        super::spirit_window_indices(&slots),
        vec![Some(0), Some(1), Some(2), None, Some(0), Some(1)]
    );
}

/// A training picture: the alerts given, the template reads, the stock, the manpower and a capital.
fn train_pic(
    h: GameHour,
    alerts: &[&str],
    templates: &Value,
    details: &Value,
    stock: Value,
    manpower: f64,
) -> Picture {
    let mut p = pic_of(
        h,
        alerts,
        &[
            ("hoi4_division_templates", templates.clone()),
            ("hoi4_template_get", details.clone()),
        ],
    );
    for (k, body) in [
        (
            "wars",
            json!({"borders": [], "capital_land": {"capital_state": 9}}),
        ),
        ("stockpile", stock),
        (
            "country",
            json!({"fields": {"manpower": {"value": manpower}}}),
        ),
    ] {
        p.sections.insert(
            k.into(),
            crate::exec_core::Section {
                counter: h as u64,
                body: std::sync::Arc::new(body),
                hour: h,
                error: None,
            },
        );
    }
    p
}

/// CAMP39 (1940): training decided only while the game's no-training alert stood, so the queue
/// was refilled only when empty: 4 train orders in 441 days, 128 divisions for eight months with
/// 27,000 rifles and 1.4M men in stock against a 207-division goal. The lane now decides once a
/// game day with lines queued: the goal's gap, the stock less what the queued lines draw and the
/// manpower bound the new lines; with the goal met nothing more is queued while lines train.
#[test]
fn training_decides_daily_with_lines_queued_against_the_force_goal() {
    let plan = json!({"executor": {"core": true},
        "_targets": [{"kind": "force.land", "need": {"attack_divisions": {"est": 200}}, "expect": "1940.6.1", "weight": 0.2}]});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h0 = crate::plan_predicate::date_hour("1940.1.17").unwrap();
    let templates = json!({"templates": [{"template": "Inf A", "queued_lines": 10}]});
    let details = |fielded: u64| {
        json!({"templates": [{"template": "Inf A", "divisions_using_template": fielded,
        "totals": {"training_days": 90.0, "manpower": 10000.0, "equipment_need": {"infantry_equipment": 1000.0}}}]})
    };
    let stock = json!({"equipment": [{"archetype": "infantry_equipment", "stockpile": 27000.0, "cover_after_shortfall": 27000.0, "produced_per_day": 0.0}]});
    let mut lane = TrainingLane::default();
    let pic = train_pic(h0, &[], &templates, &details(120), stock.clone(), 1.42e6);
    assert!(
        lane.due(&pic, &mem),
        "due once a game day without the alert"
    );
    let d = lane.decide(&pic, &mem, &plan, &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .unwrap_or_else(|| panic!("a line with the alert down: {:?}", d.records));
    // 27000 in stock less the 10 queued lines' 10000: 17 divisions; the goal lacks 70
    assert_eq!(o.args["count"], json!(17), "{:?}", d.records);
    let rec = d.records.iter().find(|r| r["kind"] == "choose").unwrap();
    assert_eq!(rec["facts"]["no_training_alert"], json!(false));
    assert!(
        rec["why"]
            .as_str()
            .unwrap()
            .contains("70 short of the 200-division goal"),
        "{rec}"
    );
    // the order is out: nothing more until its outcome, then a template read made after it
    let id = o.id.clone();
    assert!(lane
        .decide(
            &train_pic(
                h0 + 1,
                &[],
                &templates,
                &details(120),
                stock.clone(),
                1.42e6
            ),
            &mem,
            &plan,
            &[],
            &[]
        )
        .orders
        .is_empty());
    let ok = Outcome {
        id,
        lane: "training",
        tool: "hoi4_train".into(),
        hour: h0 + 2,
        result: Result_::Applied,
    };
    let mut stale = train_pic(
        h0 + 2,
        &["no_divisions_in_training"],
        &templates,
        &details(120),
        stock.clone(),
        1.42e6,
    );
    stale.extra.clear();
    let d = lane.decide(&stale, &mem, &plan, &[ok], &[]);
    assert!(
        d.orders.is_empty(),
        "the read from before the order still shows its lines unqueued: {:?}",
        d.records
    );
    assert!(
        lane.extra_reads(&stale, &mem)
            .iter()
            .any(|(t, _)| t == "hoi4_division_templates"),
        "read again after the outcome"
    );
    // within the day, with the alert down and a fresh read: not due again
    let later = train_pic(
        h0 + 5,
        &[],
        &json!({"templates": [{"template": "Inf A", "queued_lines": 27}]}),
        &details(120),
        stock.clone(),
        1.42e6,
    );
    assert!(lane.decide(&later, &mem, &plan, &[], &[]).orders.is_empty());
    // the goal met (190 fielded + 10 queued of 200): nothing more while lines train
    let mut lane = TrainingLane::default();
    let d = lane.decide(
        &train_pic(h0, &[], &templates, &details(190), stock.clone(), 1.42e6),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty(), "{:?}", d.records);
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("force goal lacks no division"))),
        "{:?}",
        d.records
    );
    // a game day later the decision is due again
    assert!(lane.due(
        &train_pic(h0 + 24, &[], &templates, &details(190), stock, 1.42e6),
        &mem
    ));
}

/// CAMP39 (1939.12): the "by need" fallback trained 24 lines of a paratrooper template whose plan
/// row capped it at 1 and whose `when` nobody judged; the game took 6 (its own cap), and the
/// executor's already_stands refusal of the resent order was then held as the game's refusal. The
/// fallback now trains a template its plan rows name only within those rows (their when, their
/// cap), and an already_stands refusal holds nothing.
#[test]
fn the_by_need_fallback_keeps_a_rows_cap_and_when() {
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h0 = crate::plan_predicate::date_hour("1939.12.1").unwrap();
    let templates = json!({"templates": [{"template": "Inf A", "queued_lines": 0}, {"template": "Para", "queued_lines": 0}]});
    let details = |para: u64| {
        json!({"templates": [
        {"template": "Inf A", "divisions_using_template": 100, "totals": {"training_days": 90.0, "manpower": 10000.0, "equipment_need": {"infantry_equipment": 1000.0}}},
        {"template": "Para", "divisions_using_template": para, "totals": {"training_days": 150.0, "manpower": 10000.0, "equipment_need": {"support_equipment": 100.0}}}]})
    };
    // rifles bind the infantry; the paratroopers' equipment is plentiful
    let stock = json!({"equipment": [
        {"archetype": "infantry_equipment", "stockpile": 0.0, "cover_after_shortfall": 0.0, "produced_per_day": 0.0},
        {"archetype": "support_equipment", "stockpile": 100000.0, "cover_after_shortfall": 100000.0, "produced_per_day": 0.0}]});
    let alert = ["no_divisions_in_training"];
    let run = |row: Value, para: u64| {
        let plan = json!({"executor": {"core": true}, "training": [row]});
        let mut lane = TrainingLane::default();
        lane.decide(
            &train_pic(h0, &alert, &templates, &details(para), stock.clone(), 1e7),
            &mem,
            &plan,
            &[],
            &[],
        )
    };
    // its when unjudged: the fallback leaves it alone
    let d = run(
        json!({"template": "Para", "cap": 1, "queue": 24, "when": "tech_researched:paratroopers"}),
        0,
    );
    assert!(d.orders.is_empty(), "{:?}", d.records);
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("Para: by need only within its plan rows"))),
        "{:?}",
        d.records
    );
    // its when false: the same
    assert!(run(
        json!({"template": "Para", "cap": 1, "when": "date >= 1941.1.1"}),
        0
    )
    .orders
    .is_empty());
    // at its cap (1 fielded of 1): the row says so and the fallback does not train past it
    assert!(run(json!({"template": "Para", "cap": 1}), 1)
        .orders
        .is_empty());
    // its queue full (0) and the cap leaves 2: the fallback trains 2, never 24
    let d = run(json!({"template": "Para", "cap": 3, "queue": 0}), 1);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert_eq!(
        (o.args["template"].clone(), o.args["count"].clone()),
        (json!("Para"), json!(2)),
        "{:?}",
        d.records
    );
    // an already_stands refusal (the executor's rule, the order resent on an old read) holds nothing
    let plan = json!({"executor": {"core": true}});
    let mut lane = TrainingLane::default();
    let d = lane.decide(
        &train_pic(h0, &alert, &templates, &details(0), stock.clone(), 1e7),
        &mem,
        &plan,
        &[],
        &[],
    );
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train")
        .expect("the fallback without rows");
    let stands = Outcome {
        id: o.id.clone(),
        lane: "training",
        tool: "hoi4_train".into(),
        hour: h0 + 1,
        result: Result_::Refused(
            "already_stands: the same hoi4_train was read back applied".into(),
        ),
    };
    lane.decide(
        &train_pic(h0 + 1, &alert, &templates, &details(0), stock, 1e7),
        &mem,
        &plan,
        &[stands],
        &[],
    );
    assert!(
        lane.held.is_empty() && lane.refused_block.is_none(),
        "not the game's refusal"
    );
}

/// CAMP39 (head 18b95510): a Panzer-Division order the game refused by its own check was sent
/// again every game day, 83 times: the template's hold followed every template's reads and the
/// daily manpower and was dropped in the pass that set it. A refused template now waits until its
/// own rows change or the manpower pays one more division of it; other templates' queues moving
/// and the daily manpower do not free it.
#[test]
fn a_template_the_game_refused_waits_for_its_own_rows_or_its_manpower() {
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h0 = crate::plan_predicate::date_hour("1939.10.1").unwrap();
    let templates = |inf: u64| json!({"templates": [{"template": "Inf A", "queued_lines": inf}, {"template": "Pz", "queued_lines": 0}]});
    let details = |pz: u64| {
        json!({"templates": [
        {"template": "Inf A", "divisions_using_template": 100, "totals": {"training_days": 90.0, "manpower": 10000.0, "equipment_need": {"infantry_equipment": 1000.0}}},
        {"template": "Pz", "divisions_using_template": pz, "totals": {"training_days": 150.0, "manpower": 12000.0, "equipment_need": {"support_equipment": 100.0}}}]})
    };
    let stock = json!({"equipment": [
        {"archetype": "infantry_equipment", "stockpile": 0.0, "cover_after_shortfall": 0.0, "produced_per_day": 0.0},
        {"archetype": "support_equipment", "stockpile": 100000.0, "cover_after_shortfall": 100000.0, "produced_per_day": 0.0}]});
    let alert = ["no_divisions_in_training"];
    let plan = json!({"executor": {"core": true}});
    let mut lane = TrainingLane::default();
    let d = lane.decide(
        &train_pic(h0, &alert, &templates(0), &details(10), stock.clone(), 1e6),
        &mem,
        &plan,
        &[],
        &[],
    );
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_train" && o.args["template"] == json!("Pz"))
        .unwrap_or_else(|| panic!("{:?}", d.records));
    let refused = Outcome {
        id: o.id.clone(),
        lane: "training",
        tool: "hoi4_train".into(),
        hour: h0 + 1,
        result: Result_::Refused("refused_by_game_check".into()),
    };
    lane.decide(
        &train_pic(
            h0 + 1,
            &alert,
            &templates(0),
            &details(10),
            stock.clone(),
            1e6,
        ),
        &mem,
        &plan,
        &[refused],
        &[],
    );
    assert!(
        lane.held.contains_key("Pz"),
        "held after the game's refusal"
    );
    // ten game days: the other template's queue and the manpower move, less than one Pz division
    for day in 1..=10u64 {
        let pic = train_pic(
            h0 + day as i64 * 24,
            &alert,
            &templates(day),
            &details(10),
            stock.clone(),
            1e6 + day as f64 * 1000.0,
        );
        let d = lane.decide(&pic, &mem, &plan, &[], &[]);
        assert!(
            !d.orders
                .iter()
                .any(|o| o.tool == "hoi4_train" && o.args["template"] == json!("Pz")),
            "day {day}: re-sent unchanged: {:?}",
            d.records
        );
    }
    assert!(lane.held.contains_key("Pz"));
    // its own rows change (a Pz division fielded or lost): free again
    lane.decide(
        &train_pic(
            h0 + 11 * 24,
            &alert,
            &templates(11),
            &details(9),
            stock.clone(),
            1e6,
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(!lane.held.contains_key("Pz"), "its own rows changed");
    // manpower that pays one more division frees it too
    lane.held
        .insert("Pz".into(), (lane.own_sig("Pz"), Some(1e6 + 12000.0)));
    lane.decide(
        &train_pic(
            h0 + 12 * 24,
            &alert,
            &templates(11),
            &details(9),
            stock,
            1e6 + 12000.0,
        ),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        !lane.held.contains_key("Pz"),
        "the manpower pays one more division"
    );
}

/// Replay of a 1939 campaign's production deadlock (the record's reads on 1939.11.03, no factory
/// idle): rifles made 496 a day on 49 factories with 16,591 in stock against queued draws of
/// 30,550 (28 days to cover), trucks made 12.5 a day on 6 with 2,898 lacking (232 days) and guns
/// 3.3 a day on 4 with 542 lacking (164 days). The rifle line counted as a need and was never a
/// donor, so no factory moved for ten months while the rifle stock grew past 127,000. The
/// marginal rule: the longest wait (trucks) takes factories from the line that covers its own
/// deficits and draws soonest, down to the balance of the two waits.
#[test]
fn a_needed_line_that_covers_its_draws_soonest_gives_factories_to_the_longest_wait() {
    let rows = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 16591.0, "fielded_short": 156.0,
               "produced_per_day": 496.0, "factories": 49, "net_per_day": 480.0}),
        json!({"archetype": "motorized_equipment", "stockpile": 0.0, "fielded_short": 188.0,
               "produced_per_day": 12.5, "factories": 6}),
        json!({"archetype": "artillery_equipment", "stockpile": 0.0, "fielded_short": 242.0,
               "produced_per_day": 3.3, "factories": 4}),
    ];
    let draw: HashMap<String, f64> = [
        ("infantry_equipment".to_string(), 30550.0),
        ("motorized_equipment".to_string(), 2710.0),
        ("artillery_equipment".to_string(), 300.0),
    ]
    .into();
    let lines = vec![
        (0, "infantry_equipment_2".to_string(), 49, 100.0),
        (14, "motorized_equipment_1".to_string(), 6, 80.0),
        (2, "artillery_equipment_1".to_string(), 4, 100.0),
    ];
    let plan = json!({"executor": {"core": true}, "logistics": {"trains": false}});
    let needs = factory_needs(&rows, &draw, &Value::Null, &lines, &plan);
    assert!(
        needs
            .iter()
            .any(|n| n.archetype == "infantry_equipment" && n.rank == 1),
        "rifles stay nominally needed: {needs:?}"
    );
    // the balance: rifles 1,393 factory-days on 49, trucks 1,383 on 6: at most 21 move
    let inf = needs
        .iter()
        .find(|n| n.archetype == "infantry_equipment")
        .unwrap();
    let truck = needs
        .iter()
        .find(|n| n.archetype == "motorized_equipment")
        .unwrap();
    let (most, days) =
        needed_donor_gives(inf, 49, 496.0, false, truck.factory_days, 6, None).unwrap();
    assert_eq!(most, 21, "{days}");
    assert!(
        days < need_cover_days(truck, &rows),
        "the donor still covers sooner than the target"
    );
    // a draining stock, or a plan horizon the donor would overrun, gives nothing / less
    assert!(needed_donor_gives(inf, 49, 496.0, true, truck.factory_days, 6, None).is_err());
    let (capped, _) =
        needed_donor_gives(inf, 49, 496.0, false, truck.factory_days, 6, Some(40.0)).unwrap();
    assert!(capped < most, "{capped}");

    let h0 = crate::plan_predicate::date_hour("1939.11.3").unwrap();
    let pic = |h: GameHour, counter: u64, rows: &Vec<Value>| {
        let mut p = pic_of(
            h,
            &["no_production"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 59}}),
            )],
        );
        let lines_body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
            "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
        for (name, body) in [
            ("production", lines_body),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter,
                    body: std::sync::Arc::new(body),
                    hour: h,
                    error: None,
                },
            );
        }
        p
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(TRAINING_DRAW.into(), json!({"hour": h0, "draw": draw}));
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h0, 1, &rows), &mem, &plan, &[], &[]);
    let sent: Vec<(i64, i64)> = d
        .orders
        .iter()
        .map(|o| {
            (
                o.args["line"].as_i64().unwrap(),
                o.args["factories"].as_i64().unwrap(),
            )
        })
        .collect();
    // trucks wait longest (232 days): 8 factories (1,383 factory-days over the 180-day horizon) from rifles
    assert_eq!(sent, vec![(0, 41), (14, 14)], "{:?}", d.records);
    let why = d.records.iter().find(|r| r["kind"] == "choose").unwrap()["why"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        why.contains("covers its deficits and queued draws in"),
        "{why}"
    );

    // the next game day the same lines are judged again (the stocks move daily)
    let d = lane.decide(&pic(h0 + DAY + 1, 1, &rows), &mem, &plan, &[], &[]);
    assert!(
        d.records.iter().any(|r| r["by"] == "pool:factories"),
        "judged again a day later: {:?}",
        d.records
    );

    // a stock grown past its horizon while another is short and no factory moves: a fault row,
    // one a day
    let over = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 127943.0, "fielded_short": 0.0,
               "produced_per_day": 496.0, "factories": 49, "net_per_day": 480.0}),
        rows[1].clone(),
        rows[2].clone(),
    ];
    let mut lane = FactoriesLane::default();
    lane.moved_at.insert(0, h0);
    let d = lane.decide(&pic(h0, 2, &over), &mem, &plan, &[], &[]);
    assert!(
        d.records.iter().any(|r| r["kind"] == "fault"
            && r["fault"] == "stock_past_horizon"
            && r["chose"]["id"] == "infantry_equipment"),
        "{:?}",
        d.records
    );
    let d = lane.decide(&pic(h0 + 2, 3, &over), &mem, &plan, &[], &[]);
    assert!(
        !d.records.iter().any(|r| r["fault"] == "stock_past_horizon"),
        "one a day: {:?}",
        d.records
    );
}

/// chain36 (1936.07 -> 1939.08): the construction plan's 44 arms_factory items from 1937.6 never
/// reached the core lane (it read only the construction rows): 43 civilian orders, 0 arms
/// factories. A due item with its state goes first, once; one not due, or a railway (a path, no
/// state), waits; then the rows.
#[test]
fn due_construction_plan_items_reach_the_core_lane_before_its_rows() {
    let plan = json!({"executor": {"core": true},
        "construction": [{"building": "industrial_complex", "count": 1, "fallback_any_own_state": true, "states": [55, 42]}],
        "construction_plan": [
            {"building": "rail_way", "id": "cp_rail", "order": 1, "path": [1, 2], "priority": "top", "when": "1936.9.1"},
            {"building": "arms_factory", "id": "cp_arms_42", "order": 11, "state": 42, "when": "1937.6.1"},
            {"building": "arms_factory", "id": "cp_arms_55", "order": 12, "state": 55, "when": "1938.6.1"}]});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h = crate::plan_predicate::date_hour("1937.7.1").unwrap();
    let pic = |hour: GameHour| {
        let mut p = pic_of(
            hour,
            &["free_civilian_factories"],
            &[(
                "hoi4_economy",
                json!({"player": "ZZA", "civilian_factories_idle": 20}),
            )],
        );
        let row = |id: i64, free: i64| {
            json!({"state_id": id, "owner": "ZZA", "controller": "ZZA", "buildings": {"infrastructure": 5, "arms_factory": 1}, "slots": {"free": free, "queued": 0},
            "factories_start": {"civilian": 2, "military": 1}})
        };
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_states", &room_args("ZZA")),
            std::sync::Arc::new(json!({"states": [row(42, 8), row(55, 3)]})),
        );
        p
    };
    let mut lane = ConstructionLane::default();
    let d = lane.decide(&pic(h), &mem, &plan, &[], &[]);
    let sent: Vec<(String, Value)> = d
        .orders
        .iter()
        .map(|o| (o.tool.clone(), o.args.clone()))
        .collect();
    assert_eq!(
        sent,
        vec![
            (
                "hoi4_railway_build".to_string(),
                json!({"from_nearest_node": true, "from_province": 1, "to_province": 2})
            ),
            (
                "hoi4_construction_add".to_string(),
                json!({"building": "arms_factory", "state_id": 42, "count": 1})
            )
        ],
        "{:?}",
        d.records
    );
    let r = d
        .records
        .iter()
        .find(|r| r["kind"] == "choose" && r["chose"]["order"] == "hoi4_construction_add")
        .unwrap();
    assert!(
        r["why"]
            .as_str()
            .unwrap()
            .starts_with("the construction plan's item cp_arms_42"),
        "{r}"
    );
    // a day later the item is not queued again; the row's civilian factory follows
    let d = lane.decide(&pic(h + DAY), &mem, &plan, &[], &[]);
    let sent: Vec<Value> = d
        .orders
        .iter()
        .map(|o| o.args["building"].clone())
        .collect();
    let states: Vec<(Value, Value)> = d
        .orders
        .iter()
        .map(|o| (o.args["state_id"].clone(), o.args["count"].clone()))
        .collect();
    assert_eq!(
        sent,
        vec![json!("industrial_complex"), json!("industrial_complex")],
        "{:?}",
        d.records
    );
    assert_eq!(
        states,
        vec![(json!(55), json!(2)), (json!(42), json!(2))],
        "{:?}",
        d.records
    );
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_railway_build" && o.args["building"] != "arms_factory"),
        "{:?}",
        d.orders
    );
    // the railway (a path, no state) has its writer: the core lays it from the path's two ends
    let (jobs, _) = construction_plan_jobs(&plan, &Default::default(), None, |_| Some(true));
    let rail = jobs
        .iter()
        .find(|j| j["item"] == "cp_rail")
        .unwrap_or_else(|| panic!("{jobs:?}"));
    assert_eq!(
        rail["args"],
        json!({"from_nearest_node": true, "from_province": 1, "to_province": 2})
    );
    // a when the core cannot judge is UNKNOWN: the item waits and is named
    let (jobs, waits) = construction_plan_jobs(&plan, &Default::default(), None, |_| None);
    assert!(
        jobs.is_empty()
            && waits
                .iter()
                .any(|w| w.contains("cp_arms_42") && w.contains("UNKNOWN")),
        "{waits:?}"
    );
    // chain36 DR:17146: the judgment said military factories and a civilian row was built: the
    // civilian row waits behind the military factories the judgment names
    assert!(owners::pays_back_too_late(
        Some(&json!("arms_factory")),
        "industrial_complex"
    ));
    // after a restart (nothing remembered) the read decides: state 42 started with 2 military
    // factories and reads 3 built: cp_arms_42 is done and not sent again
    let row = json!({"states": [{"state_id": 42, "buildings": {"arms_factory": 3}, "slots": {"queued": 0, "free": 5}, "factories_start": {"military": 2}}]});
    let (jobs, _) = construction_plan_jobs(&plan, &Default::default(), Some(&row), |_| Some(true));
    assert!(jobs.iter().all(|j| j["item"] != "cp_arms_42"), "{jobs:?}");
    let row = json!({"states": [{"state_id": 42, "buildings": {"arms_factory": 2}, "slots": {"queued": 0, "free": 5}, "factories_start": {"military": 2}}]});
    let (jobs, _) = construction_plan_jobs(&plan, &Default::default(), Some(&row), |_| Some(true));
    assert!(jobs.iter().any(|j| j["item"] == "cp_arms_42"), "{jobs:?}");
    // a read without the start factories is UNKNOWN: the item waits
    let row = json!({"states": [{"state_id": 42, "buildings": {"arms_factory": 2}, "slots": {"free": 5}}]});
    let (jobs, waits) =
        construction_plan_jobs(&plan, &Default::default(), Some(&row), |_| Some(true));
    assert!(
        jobs.iter().all(|j| j["item"] != "cp_arms_42")
            && waits.iter().any(|w| w.contains("UNKNOWN")),
        "{waits:?}"
    );
    assert!(!owners::pays_back_too_late(
        Some(&json!("industrial_complex")),
        "industrial_complex"
    ));
}

/// chain36 (1936.07 -> 1939.08): one pooled count against the route's land goal ("85 fielded meet
/// the 74-division goal", DR:17683): 0 of the 10 planned Panzer-Division (M) trained while rifles
/// piled up (139402 against a need of 82520). Each template the force design names is counted
/// alone against its own goal, cumulative by ready date.
#[test]
fn each_designed_template_trains_against_its_own_goal() {
    let plan = json!({"executor": {"core": true},
        "_targets": [{"id": "t_land", "kind": "force.land", "expect": "1939.9.1", "need": {"attack_divisions": {"est": 74}}}],
        "force_design": {"land": [
            {"template": "Panzer-Division (M)", "count": 10, "ready": "1939.9.1"},
            {"template": "Infanterie-Division", "count": 72, "ready": "1939.9.1"},
            {"template": "Infanterie-Division", "count": 36, "ready": "1939.9.1"},
            {"template": "Infanterie-Division", "count": 20, "ready": "1940.5.10"}]}});
    assert_eq!(
        template_goals(&plan, "Infanterie-Division"),
        vec![
            (108, crate::plan_predicate::date_hour("1939.9.1").unwrap()),
            (128, crate::plan_predicate::date_hour("1940.5.10").unwrap())
        ]
    );
    let h = crate::plan_predicate::date_hour("1939.3.1").unwrap();
    let lane = TrainingLane {
        details: Some((
            h,
            json!({"templates": [
            {"template": "Panzer-Division (M)", "divisions_using_template": 0, "totals": {"training_days": 90.0, "manpower": 12000.0,
                "equipment_need": {"medium_tank_chassis": 250.0}}},
            {"template": "Infanterie-Division", "divisions_using_template": 85, "totals": {"training_days": 90.0, "manpower": 10000.0,
                "equipment_need": {"infantry_equipment": 1000.0}}}]}),
        )),
        templates: Some((
            h,
            json!({"templates": [{"template": "Panzer-Division (M)", "queued_lines": 0}, {"template": "Infanterie-Division", "queued_lines": 0}]}),
        )),
        ..Default::default()
    };
    let mut p = Picture {
        hour: h,
        ..Default::default()
    };
    p.sections.insert("stockpile".into(), crate::exec_core::Section { counter: 1, hour: h, error: None, body: std::sync::Arc::new(json!({"equipment": [
        {"archetype": "medium_tank_chassis", "stockpile": 2600.0, "fielded_short": 0.0, "produced_per_day": 2.0, "factories": 1.0},
        {"archetype": "infantry_equipment", "stockpile": 139402.0, "fielded_short": 0.0, "produced_per_day": 49.0, "factories": 19.0}]}))});
    p.sections.insert(
        "country".into(),
        crate::exec_core::Section {
            counter: 1,
            hour: h,
            error: None,
            body: std::sync::Arc::new(json!({"manpower": 900000.0})),
        },
    );
    let tank = lane.need(&p, &plan, "Panzer-Division (M)", None).unwrap();
    assert_eq!(tank.short, Some(10), "{}", tank.why);
    assert!(
        tank.lines > 0 && tank.why.contains("force design"),
        "{tank:?}"
    );
    let inf = lane.need(&p, &plan, "Infanterie-Division", None).unwrap();
    assert_eq!(inf.short, Some(23), "{}", inf.why);
    // the factories' demand: each designed template's next goal at its own need
    let g = lane.goal_demand(&plan, h);
    assert_eq!(g["short"], 33, "{g}");
    assert_eq!(g["need"]["medium_tank_chassis"], 2500.0, "{g}");
}

/// A war bed (Poland, 24 attacking divisions below half supply on war day 1) cut the truck line
/// from 4 to 3 factories in the war: support equipment waited longer, and the trucks' need was
/// only the fielded shortfall and the queued draws, so the line "covered its deficits sooner" and
/// gave. The operations' shortfall (theatre's supply picture: what the fighting armies lack, the
/// starving hubs' trucks) now reaches the pool: a line whose stock is under the operations' need
/// is never a donor, the named shortfall is served first, and every named archetype gets an
/// answer row (met or refused with the cost weighed).
#[test]
fn a_line_the_running_operations_lack_is_never_cut_and_their_shortfall_is_answered() {
    let rows = vec![
        json!({"archetype": "support_equipment", "stockpile": 0.0, "fielded_short": 193.0,
               "produced_per_day": 6.9, "factories": 5}),
        json!({"archetype": "motorized_equipment", "stockpile": 0.0, "fielded_short": 300.0,
               "produced_per_day": 12.0, "factories": 4}),
    ];
    let draw: HashMap<String, f64> = [("support_equipment".to_string(), 920.0)].into();
    let lines = [
        (1, "support_equipment_1".to_string(), 5, 100.0),
        (4, "motorized_equipment_1".to_string(), 4, 100.0),
    ];
    let plan = json!({"executor": {"core": true}, "logistics": {"trains": false}});
    let h0 = crate::plan_predicate::date_hour("1939.9.2").unwrap();
    let supply = json!({"defines": {"LOW_SUPPLY": 0.99, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0},
        "divisions": [
            {"id": "1:1", "army": "Army 3", "province_id": 10, "supply_ratio": 0.31, "supply_need": 2.0, "in_combat": true,
             "province_supply": 1.2, "province_demand": 4.0,
             "equipment": [{"archetype": "motorized_equipment", "have": 20.0, "need": 100.0}]},
            {"id": "1:2", "army": "Army 3", "province_id": 10, "supply_ratio": 0.31, "supply_need": 2.0, "in_combat": false,
             "province_supply": 1.2, "province_demand": 4.0, "equipment": []}],
        "provinces": [{"province_id": 10, "supply": 1.2, "demand": 4.0,
            "flows": [{"node": 7, "flow": 1.2, "node_province": 3, "node_kind": "hub"}]}]});
    let pic = |with_supply: bool| {
        let mut p = pic_of(
            h0,
            &["no_production"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": 9}}),
            )],
        );
        if with_supply {
            p.extra.insert(
                crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
                std::sync::Arc::new(supply.clone()),
            );
        }
        let lines_body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
            "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
        for (name, body) in [
            ("production", lines_body),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: 1,
                    body: std::sync::Arc::new(body),
                    hour: h0,
                    error: None,
                },
            );
        }
        p
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(TRAINING_DRAW.into(), json!({"hour": h0, "draw": draw}));
    let lowers_trucks = |d: &Decision| {
        d.orders.iter().any(|o| {
            o.args["line"] == json!(4) && o.args["factories"].as_i64().is_some_and(|f| f < 4)
        })
    };
    // before: no military need reaches the pool and the truck line gives (the recorded cut)
    let d = FactoriesLane::default().decide(&pic(false), &mem, &plan, &[], &[]);
    assert!(
        lowers_trucks(&d),
        "the old cut reproduced: {:?} {:?}",
        d.orders,
        d.records
    );
    // with the operations' shortfall: the truck line is no donor, the shortfall row and its answer are written
    let d = FactoriesLane::default().decide(&pic(true), &mem, &plan, &[], &[]);
    assert!(!lowers_trucks(&d), "{:?}", d.orders);
    let short = d
        .records
        .iter()
        .find(|r| r["kind"] == "military_shortfall")
        .expect("shortfall row");
    assert_eq!(short["inputs"]["starving"], json!(2), "{short}");
    assert_eq!(
        short["inputs"]["hub_trucks"],
        json!(60.0),
        "one starving hub at the game's truck cost: {short}"
    );
    let ans = d
        .records
        .iter()
        .find(|r| r["kind"] == "shortfall_answer" && r["chose"]["id"] == "motorized_equipment")
        .expect("answer row");
    assert!(
        ans["answer"] == "met" || ans["answer"] == "refused",
        "{ans}"
    );
    assert_eq!(
        ans["chose"]["value"],
        json!(140.0),
        "80 lacking in the fighting army + 60 for the hub: {ans}"
    );
    let rej = d
        .records
        .iter()
        .filter_map(|r| r["rejected"].as_array())
        .flatten()
        .find(|x| x["id"] == "line:4")
        .map(|x| x["why"].to_string())
        .unwrap_or_default();
    assert!(
        rej.contains("running operations lack it")
            || d.orders.iter().all(|o| o.args["line"] != json!(4)),
        "{:?}",
        d.records
    );
}

/// The recorded Polish war day (53 of 80 fighting divisions under the game's low-supply line,
/// the starving hubs short of 420 trucks, truck stock 0): five idle military factories went to
/// the rifle line (46 -> 49) and "no idle factory left" refused the trucks, because the idle
/// factories were shared by factory-days and the rifles' queued training draw dwarfed every other
/// lack; the shortfall answer was written every game hour. Now while operations run a freed factory
/// goes first where a factory-day serves the most fighting divisions (trucks feed the starving
/// hubs), its share weighed by the divisions it serves, with the weighing in the row; the answer
/// is one row a game day per item.
#[test]
fn idle_factories_go_first_to_the_trucks_the_starving_hubs_lack_and_the_answer_is_daily() {
    let rows = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 0.0, "fielded_short": 6379.0,
               "produced_per_day": 456.0, "factories": 46}),
        json!({"archetype": "motorized_equipment", "stockpile": 0.0, "fielded_short": 135.0,
               "produced_per_day": 4.5, "factories": 3}),
    ];
    let draw: HashMap<String, f64> = [("infantry_equipment".to_string(), 27140.0)].into();
    let lines = [
        (0, "infantry_equipment_2".to_string(), 46, 100.0),
        (4, "motorized_equipment_1".to_string(), 3, 100.0),
    ];
    let plan = json!({"executor": {"core": true}, "logistics": {"trains": false}});
    let h0 = crate::plan_predicate::date_hour("1939.9.20").unwrap();
    let div = |id: &str, ratio: f64, eq: Value| {
        json!({"id": id, "army": "Army 3", "province_id": 10, "supply_ratio": ratio,
        "supply_need": 2.0, "in_combat": true, "province_supply": 1.2, "province_demand": 4.0, "equipment": eq})
    };
    let rifles = json!({"archetype": "infantry_equipment", "have": 900.0, "need": 1000.0});
    let trucks = json!({"archetype": "motorized_equipment", "have": 0.0, "need": 45.0});
    let supply = json!({"defines": {"LOW_SUPPLY": 0.99, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0},
        "divisions": [div("1:1", 0.3, json!([rifles.clone(), trucks.clone()])), div("1:2", 0.3, json!([rifles.clone()])),
                      div("1:3", 1.0, json!([rifles.clone()]))],
        "provinces": [{"province_id": 10, "supply": 1.2, "demand": 4.0,
            "flows": [{"node": 7, "flow": 1.2, "node_province": 3, "node_kind": "hub"}]}]});
    let pic = |h: GameHour, mil: i64| {
        let mut p = pic_of(
            h,
            &["no_production"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": mil}}),
            )],
        );
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
            std::sync::Arc::new(supply.clone()),
        );
        let lines_body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
            "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
        for (name, body) in [
            ("production", lines_body),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: 1,
                    body: std::sync::Arc::new(body),
                    hour: h,
                    error: None,
                },
            );
        }
        p
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(TRAINING_DRAW.into(), json!({"hour": h0, "draw": draw}));
    // five idle military factories
    let d = FactoriesLane::default().decide(&pic(h0, 54), &mem, &plan, &[], &[]);
    let raised = |line: i64, from: i64| {
        d.orders
            .iter()
            .find(|o| o.args["line"] == json!(line))
            .and_then(|o| o.args["factories"].as_i64())
            .map_or(0, |f| f - from)
    };
    assert_eq!(
        d.orders[0].args["line"],
        json!(4),
        "the trucks first: {:?}",
        d.orders
    );
    assert!(
        raised(4, 3) >= 2,
        "the trucks serve as many divisions as the rifles: an even share at least: {:?}",
        d.orders
    );
    assert_eq!(
        raised(4, 3) + raised(0, 46),
        5,
        "every idle factory placed: {:?}",
        d.orders
    );
    let choose = d
        .records
        .iter()
        .find(|r| r["kind"] == "choose" && r["by"] == "pool:factories")
        .expect("choose row");
    let w = choose["inputs"]["operations"]["weighing"]
        .as_array()
        .expect("weighing in the row");
    let truck_row = w
        .iter()
        .find(|x| x["archetype"] == "motorized_equipment")
        .expect("trucks weighed");
    assert_eq!(
        truck_row["serves"],
        json!(3),
        "1 lacking trucks + 2 starving, at most the 3 fighting: {choose}"
    );
    assert_eq!(
        choose["inputs"]["operations"]["starving"],
        json!(2),
        "{choose}"
    );
    let answer = d
        .records
        .iter()
        .find(|r| r["kind"] == "shortfall_answer" && r["chose"]["id"] == "motorized_equipment")
        .expect("answer");
    assert_eq!(answer["answer"], "met", "{answer}");
    // no idle factory: one answer row a game day per item, not one an hour
    let mut lane = FactoriesLane::default();
    let count = |d: &Decision| {
        d.records
            .iter()
            .filter(|r| r["kind"] == "shortfall_answer")
            .count()
    };
    let first = count(&lane.decide(&pic(h0, 49), &mem, &plan, &[], &[]));
    assert!(first >= 2, "rifles and trucks answered");
    assert_eq!(
        count(&lane.decide(&pic(h0 + 1, 49), &mem, &plan, &[], &[])),
        0,
        "the same answers the same day are not repeated"
    );
    assert_eq!(
        count(&lane.decide(&pic(h0 + DAY, 49), &mem, &plan, &[], &[])),
        first,
        "the next game day answers again"
    );
}

/// Every recorded war started with truck stock 0 and the starving hubs short of hundreds of trucks:
/// the trucks were asked for only once the operations ran. BEFORE THE WAR the plan's next
/// declaration dates the demand: the hubs feeding where the war's forces stand, at the game's
/// full-motorisation cost, and what their divisions lack, short by the stock; the idle factories
/// go to the truck line up to what meets it by the date (the factory-days over the days left),
/// in a daily `prewar_demand` row; with no declaration ahead nothing is dated.
#[test]
fn before_the_war_the_declaration_dates_the_trucks_its_hubs_take_and_the_factories_meet_it() {
    let rows = vec![
        json!({"archetype": "infantry_equipment", "stockpile": 0.0, "fielded_short": 900.0,
               "produced_per_day": 45.0, "factories": 5}),
        json!({"archetype": "motorized_equipment", "stockpile": 0.0, "fielded_short": 0.0,
               "produced_per_day": 3.0, "factories": 2}),
    ];
    let lines = [
        (0, "infantry_equipment_1".to_string(), 5, 100.0),
        (4, "motorized_equipment_1".to_string(), 2, 100.0),
    ];
    let h0 = crate::plan_predicate::date_hour("1939.8.20").unwrap();
    let plan = |expect: &str| {
        json!({"executor": {"core": true}, "logistics": {"trains": false},
        "diplomacy": [{"action": "declare", "target": "POL", "expect": expect}]})
    };
    let div = |id: &str, q: u64| {
        json!({"id": id, "army": "Army 3", "province_id": q, "supply_ratio": 1.0,
        "supply_need": 2.0, "in_combat": false, "province_supply": 6.0, "province_demand": 4.0, "equipment": []})
    };
    let supply = json!({"defines": {"LOW_SUPPLY": 0.5, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0},
        "divisions": [div("1:1", 10), div("1:2", 10), div("1:3", 11)],
        "provinces": [{"province_id": 10, "supply": 6.0, "demand": 4.0, "flows": [{"node": 7, "flow": 6.0, "node_province": 3, "node_kind": "hub"}]},
                      {"province_id": 11, "supply": 6.0, "demand": 4.0, "flows": [{"node": 8, "flow": 6.0, "node_province": 5, "node_kind": "hub"}]}]});
    let pic = |mil: i64| {
        let mut p = pic_of(
            h0,
            &["no_production"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": mil}}),
            )],
        );
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
            std::sync::Arc::new(supply.clone()),
        );
        let lines_body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
            "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
        for (name, body) in [
            ("production", lines_body),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: 1,
                    body: std::sync::Arc::new(body),
                    hour: h0,
                    error: None,
                },
            );
        }
        p
    };
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    // twelve days to the declaration, 20 idle military factories
    let d = FactoriesLane::default().decide(&pic(27), &mem, &plan("1939.9.1"), &[], &[]);
    let row = d
        .records
        .iter()
        .find(|r| r["kind"] == "prewar_demand")
        .unwrap_or_else(|| panic!("dated demand row: {:?}", d.records));
    assert_eq!(row["inputs"]["target"], "POL", "{row}");
    assert_eq!(row["inputs"]["hubs"], json!(2), "{row}");
    assert_eq!(
        row["inputs"]["hub_trucks"],
        json!(120.0),
        "two hubs at the game's full cost: {row}"
    );
    assert_eq!(row["inputs"]["divisions_fed"], json!(3), "{row}");
    let k = row["inputs"]["factories"]
        .as_i64()
        .unwrap_or_else(|| panic!("factories known: {row}"));
    let trucks = d
        .orders
        .iter()
        .find(|o| o.args["line"] == json!(4))
        .and_then(|o| o.args["factories"].as_i64());
    assert_eq!(
        trucks,
        Some(k.max(2)),
        "the truck line raised to what meets the date, no more: {:?} {row}",
        d.orders
    );
    assert!(
        k > 2 && k < 22,
        "a dated share, not every idle factory: {k} {row}"
    );
    // no declaration ahead: nothing dated
    let d = FactoriesLane::default().decide(
        &pic(27),
        &mem,
        &json!({"executor": {"core": true}, "logistics": {"trains": false}}),
        &[],
        &[],
    );
    assert!(
        d.records.iter().all(|r| r["kind"] != "prewar_demand"),
        "{:?}",
        d.records
    );
}

/// A supply stop opens a recovery that acts and closes by its effect (a recorded Polish war: 39
/// stops of a starving army, nothing restored its supply): the starving army's hubs are motorised
/// where free trucks cover a level, the raise is judged by the supply its starving provinces
/// receive a day later, a raise that moved nothing leaves the thinning and the shift to the army
/// whose supply carries spare divisions, a quiet day closes nothing, and the recovery closes only
/// when the attacking divisions are back at the game's LOW_SUPPLY.
#[test]
fn a_supply_stop_opens_a_recovery_that_motorises_and_closes_only_at_the_games_low_supply() {
    let h0 = crate::plan_predicate::date_hour("1939.9.5").unwrap();
    let supply = |ratio: f64, received: f64| {
        json!({"defines": {"LOW_SUPPLY": 0.99, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0},
        "divisions": [
            {"id": "1:1", "army": "Army 3", "province_id": 10, "supply_ratio": ratio, "supply_need": 2.0, "in_combat": true,
             "equipment": [{"archetype": "motorized_equipment", "have": 20.0, "need": 100.0}]},
            {"id": "1:2", "army": "Army 3", "province_id": 10, "supply_ratio": ratio, "supply_need": 2.0, "in_combat": true, "equipment": []},
            {"id": "1:3", "army": "Army 3", "province_id": 10, "supply_ratio": ratio, "supply_need": 2.0, "in_combat": false, "equipment": []},
            {"id": "2:1", "army": "Army 4", "province_id": 20, "supply_ratio": 1.0, "supply_need": 2.0, "in_combat": true, "equipment": []}],
        "provinces": [
            {"province_id": 10, "supply": received, "demand": 6.0, "flows": [{"node": 7, "flow": received, "node_kind": "hub"}]},
            {"province_id": 20, "supply": 10.0, "demand": 2.0, "flows": [{"node": 8, "flow": 10.0, "node_kind": "hub"}]}]})
    };
    let pic = |hour: GameHour, level: u64, ratio: f64, received: f64| {
        let mut p = pic_of(hour, &[], &[]);
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
            std::sync::Arc::new(supply(ratio, received)),
        );
        for (name, body) in [
            (
                "armies",
                json!({"armies": [{"army": "Army 3", "motorization": level}, {"army": "Army 4", "motorization": 0}]}),
            ),
            (
                "stockpile",
                json!({"equipment": [{"archetype": "motorized_equipment", "stockpile": 200.0}]}),
            ),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: hour as u64,
                    body: std::sync::Arc::new(body),
                    hour,
                    error: None,
                },
            );
        }
        p
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    let ops = |hour: GameHour| json!({"hour": hour, "ops": [{"op": "op1", "armies": ["Army 3", "Army 4"]}]});
    let kinds = |d: &Decision, k: &str| {
        d.records
            .iter()
            .filter(|r| r["kind"] == json!(k))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut lane = SupplyLane::default();
    // no operation running: nothing is read or decided
    assert!(!lane.due(&pic(h0, 0, 0.31, 1.2), &mem));
    mem.insert("units:operation".into(), ops(h0));
    // day 1: opened; one level motorised (30 trucks of the 120 free after the fighting divisions' 80)
    let p = pic(h0, 0, 0.31, 1.2);
    assert!(
        lane.due(&p, &mem)
            && lane
                .extra_reads(&p, &mem)
                .iter()
                .any(|(t, _)| t == "hoi4_supply")
    );
    let d = lane.decide(&p, &mem, &json!({}), &[], &[]);
    assert_eq!(
        kinds(&d, "supply_recovery_open").len(),
        1,
        "{:?}",
        d.records
    );
    assert_eq!(d.orders.len(), 1, "{:?}", d.records);
    assert_eq!(
        (d.orders[0].tool.as_str(), &d.orders[0].args),
        (
            "hoi4_army_motorization",
            &json!({"army": "Army 3", "level": 1})
        )
    );
    let step = &kinds(&d, "supply_recovery_step")[0];
    assert_eq!(step["chose"]["trucks"], json!(30.0), "{step}");
    assert_eq!(step["chose"]["free_trucks"], json!(120.0), "{step}");
    assert!(
        step["inputs"]["army"]["carry"].is_object() && step["inputs"]["low_supply"] == json!(0.99),
        "{step}"
    );
    // within the day nothing is decided again
    assert!(!lane.due(&pic(h0 + 1, 1, 0.31, 1.2), &mem));
    // day 2: the level reached and the starving province receives more: the raise worked, the next level is pulled
    let h1 = h0 + DAY;
    mem.insert("units:operation".into(), ops(h1));
    let d = lane.decide(&pic(h1, 1, 0.6, 2.0), &mem, &json!({}), &[], &[]);
    let eff = &kinds(&d, "supply_recovery_effect")[0];
    assert_eq!(eff["effect"], json!("supply_moved"), "{eff}");
    assert_eq!(d.orders[0].args, json!({"army": "Army 3", "level": 2}));
    assert!(kinds(&d, "supply_recovery_closed").is_empty());
    // day 3: the full level moved nothing: no further raise; the thinning (3 divisions where the
    // supply keeps 1 at the game's line) and the shift to Army 4 (10 supply keeps 5, it holds 1)
    let h2 = h1 + DAY;
    mem.insert("units:operation".into(), ops(h2));
    let d = lane.decide(&pic(h2, 2, 0.6, 2.0), &mem, &json!({}), &[], &[]);
    assert_eq!(
        kinds(&d, "supply_recovery_effect")[0]["effect"],
        json!("no_supply_moved")
    );
    // the spent raise is replaced the same day by the next action the cause asks: a railway
    // toward the starving province (hub capacity; build days unread, so it acts at no known day)
    assert_eq!(d.orders.len(), 1, "{:?}", d.orders);
    assert_eq!(
        (d.orders[0].tool.as_str(), &d.orders[0].args),
        (
            "hoi4_railway_build",
            &json!({"to_province": 10, "from_nearest_node": true})
        )
    );
    let levers: Vec<Value> = kinds(&d, "supply_recovery_step")
        .iter()
        .map(|r| r["chose"].clone())
        .collect();
    assert!(
        levers
            .iter()
            .any(|l| l["lever"] == "thin" && l["carry"] == json!(1) && l["divisions"] == json!(3)),
        "{levers:?}"
    );
    assert!(
        levers
            .iter()
            .any(|l| l["lever"] == "shift" && l["to"] == "Army 4" && l["spare"] == json!(4)),
        "{levers:?}"
    );
    assert!(
        levers
            .iter()
            .any(|l| l["action"] == "rail" && l["days"] == json!("UNKNOWN:days_to_effect")),
        "{levers:?}"
    );
    let day = &kinds(&d, "supply_army_day")[0]["row"];
    assert_eq!(
        (
            day["cause"].clone(),
            day["action"].clone(),
            day["helps"].clone()
        ),
        (json!("hub_capacity"), json!("rail"), json!(false)),
        "{day}"
    );
    assert_eq!(
        kinds(&d, "supply_recovery_no_help").len(),
        1,
        "an action with no known day to effect is said not to help: {:?}",
        d.records
    );
    // a quiet day still below the line closes nothing; the railway is not sent twice
    let h3 = h2 + DAY;
    mem.insert("units:operation".into(), ops(h3));
    let d = lane.decide(&pic(h3, 2, 0.6, 2.0), &mem, &json!({}), &[], &[]);
    assert!(
        kinds(&d, "supply_recovery_closed").is_empty(),
        "{:?}",
        d.records
    );
    assert!(d.orders.is_empty(), "{:?}", d.orders);
    assert_eq!(
        kinds(&d, "supply_recovery_effect")[0]["effect"],
        json!("pending"),
        "{:?}",
        d.records
    );
    // day 5: the attacking divisions back at the game's low-supply line: closed as restored, steps named
    let h4 = h3 + DAY;
    mem.insert("units:operation".into(), ops(h4));
    let d = lane.decide(&pic(h4, 2, 0.995, 6.0), &mem, &json!({}), &[], &[]);
    let closed = &kinds(&d, "supply_recovery_closed")[0];
    assert_eq!(closed["outcome"], json!("restored"), "{closed}");
    assert!(
        closed["steps"]
            .as_array()
            .is_some_and(|s| s.iter().filter(|x| x[0] == "motorize").count() == 2),
        "{closed}"
    );
    assert!(lane.open.is_empty());
}

/// Low supply at an attacking army orders the best corrective action the same day, reads its
/// effect back and replaces one that did not act, and publishes what each axis' supply carries
/// (the mobile arm read 0-11 % supply all war in every war of two days while stock was not the
/// limit: distribution was). The day row names the cause; while an action ordered acts inside the
/// operation the units lane's supply stop does not hold the army (it keeps fighting).
#[test]
fn low_supply_at_an_attacking_army_orders_the_best_action_the_same_day_and_publishes_axis_supply() {
    let h0 = crate::plan_predicate::date_hour("1939.9.5").unwrap();
    let supply = json!({"defines": {"LOW_SUPPLY": 0.5, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0, "SUPPLY_HUB_FULL_MOTORIZATION_BONUS": 0.5},
        "divisions": [
            {"id": "1:1", "army": "Army 3", "province_id": 10, "supply_ratio": 0.1, "supply_need": 2.0, "in_combat": true, "equipment": []},
            {"id": "1:2", "army": "Army 3", "province_id": 10, "supply_ratio": 0.1, "supply_need": 2.0, "in_combat": true, "equipment": []},
            {"id": "2:1", "army": "Army 4", "province_id": 20, "supply_ratio": 1.0, "supply_need": 2.0, "in_combat": true, "equipment": []}],
        "provinces": [
            {"province_id": 10, "state_id": 5, "supply": 1.2, "demand": 4.0, "flows": [{"node": 7, "flow": 1.2, "node_province": 3, "node_kind": "hub"}]},
            {"province_id": 20, "state_id": 6, "supply": 10.0, "demand": 2.0, "flows": [{"node": 8, "flow": 10.0, "node_province": 4, "node_kind": "hub"}]}],
        "supply_nodes": [{"node": 7, "kind": "hub", "province_id": 3, "railway_level": 0}, {"node": 8, "kind": "hub", "province_id": 4, "railway_level": 2}]});
    let pic = |hour: GameHour, level: u64| {
        let mut p = pic_of(hour, &[], &[]);
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
            std::sync::Arc::new(supply.clone()),
        );
        for (name, body) in [
            (
                "armies",
                json!({"armies": [{"army": "Army 3", "motorization": level}, {"army": "Army 4", "motorization": 0}]}),
            ),
            (
                "stockpile",
                json!({"equipment": [{"archetype": "motorized_equipment", "stockpile": 200.0}]}),
            ),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: hour as u64,
                    body: std::sync::Arc::new(body),
                    hour,
                    error: None,
                },
            );
        }
        p
    };
    let ops = |hour: GameHour| json!({"hour": hour, "ops": [{"op": "op1", "armies": ["Army 3", "Army 4"], "deadline": h0 + 10 * DAY, "border": [5, 6]}]});
    let kinds = |d: &Decision, k: &str| {
        d.records
            .iter()
            .filter(|r| r["kind"] == json!(k))
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert("units:operation".into(), ops(h0));
    let mut lane = SupplyLane::default();
    // day 1: the cause named (the feeding hub stands on railway 0: cut), the best action by gain a
    // day (a motorisation level, one day to effect) ordered the same day, the railway ranked after it
    let d = lane.decide(&pic(h0, 0), &mem, &json!({}), &[], &[]);
    assert_eq!(d.orders.len(), 1, "{:?}", d.records);
    assert_eq!(d.orders[0].tool, "hoi4_army_motorization");
    let day = kinds(&d, "supply_army_day")
        .into_iter()
        .find(|r| r["army"] == "Army 3")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    let row = &day["row"];
    assert_eq!(row["cause"], json!("cut_line"), "{row}");
    assert_eq!(row["action"], json!("motorize"), "{row}");
    assert_eq!(
        row["expected"],
        json!(0.3),
        "received 1.2 x bonus 0.5 over two levels: {row}"
    );
    assert_eq!(row["helps"], json!(true), "{row}");
    assert_eq!(day["inputs"]["cause"]["hub_rail"], json!(0.0), "{day}");
    let ranked = kinds(&d, "supply_recovery_step")[0]["ranked"].clone();
    assert_eq!(
        (ranked[0]["action"].clone(), ranked[1]["action"].clone()),
        (json!("motorize"), json!("rail")),
        "{ranked}"
    );
    assert!(
        kinds(&d, "supply_recovery_no_help").is_empty(),
        "{:?}",
        d.records
    );
    // the shared rows: the army's day row and what each axis' supply carries
    for w in &d.writes {
        mem.insert(w.key.clone(), w.value.clone());
    }
    let axes = mem[SUPPLY_AXES_ROW]["axes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let carry = |s: u64| {
        axes.iter()
            .find(|a| a["from_state"] == json!(s))
            .map(|a| a["carries"].clone())
    };
    assert_eq!(
        (carry(5), carry(6)),
        (Some(json!(1)), Some(json!(10))),
        "1.2 over 2 x 0.5 keeps 1; 10 keeps 10: {axes:?}"
    );
    let answered = crate::exec_units::core_lane::supply_answered(&mem, h0 + 1);
    assert!(
        answered.contains_key("Army 3") && !answered.contains_key("Army 4"),
        "{answered:?}"
    );
    // day 2: the level was not applied: the effect read back, the raise spent and replaced the
    // same day by a railway to the cut hub's province
    let h1 = h0 + DAY;
    mem.insert("units:operation".into(), ops(h1));
    let d = lane.decide(&pic(h1, 0), &mem, &json!({}), &[], &[]);
    assert_eq!(
        kinds(&d, "supply_recovery_effect")[0]["effect"],
        json!("not_applied"),
        "{:?}",
        d.records
    );
    assert_eq!(d.orders.len(), 1, "{:?}", d.records);
    assert_eq!(
        (d.orders[0].tool.as_str(), &d.orders[0].args),
        (
            "hoi4_railway_build",
            &json!({"to_province": 3, "from_nearest_node": true})
        )
    );
    let row = &kinds(&d, "supply_army_day")
        .into_iter()
        .find(|r| r["army"] == "Army 3")
        .unwrap()["row"];
    assert_eq!(
        (row["action"].clone(), row["measured"]["effect"].clone()),
        (json!("rail"), json!("not_applied")),
        "{row}"
    );
}

/// The construction room agrees with the game's free civilian factories: a 1936-39 run read no
/// room 12 months with an empty queue while the game's free_civilian_factories alert stood 404
/// days. While the alert stands a read of none is wrong: a project goes in and an
/// economy_crosscheck row names both inputs; without the alert the read stands.
#[test]
fn construction_room_agrees_with_the_games_free_civilian_factories() {
    let plan = json!({"executor": {"core": true}});
    let h0 = crate::plan_predicate::date_hour("1938.8.1").unwrap();
    let econ = json!({"player": "GER", "civilian_factories_idle": 0, "civilian_factories_available_for_projects": 0,
        "civilian_factories_on_construction": 0, "construction_projects_queued": 0, "factory_trigger_count": {"civilian": 48}});
    let states = json!({"states": [{"state_id": 64, "owner": "GER", "controller": "GER", "slots": {"free": 3},
        "buildings": {"infrastructure": 6}}]});
    let pic = |h: GameHour, alerts: &[&str]| {
        let mut p = pic_of(h, alerts, &[("hoi4_economy", econ.clone())]);
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_states", &room_args("GER")),
            std::sync::Arc::new(states.clone()),
        );
        p
    };
    // no alert: the read's "no room" stands, nothing is placed
    let mut lane = ConstructionLane::default();
    let d = lane.decide(
        &pic(h0, &[]),
        &BTreeMap::<String, Value>::new(),
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty(), "{:?}", d.orders);
    // the alert stands: the game's judgement wins
    let mut lane = ConstructionLane::default();
    let d = lane.decide(
        &pic(h0, &[CIV_ALERT]),
        &BTreeMap::<String, Value>::new(),
        &plan,
        &[],
        &[],
    );
    let add = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_construction_add")
        .expect("a project while the alert stands");
    assert_eq!(add.args["state_id"], json!(64), "{:?}", add.args);
    let row = d
        .records
        .iter()
        .find(|r| r["kind"] == "economy_crosscheck")
        .expect("the disagreement is a row");
    assert_eq!(row["inputs"]["read_idle"], json!(0), "{row}");
    assert_eq!(row["inputs"]["projects_queued"], json!(0), "{row}");
    assert_eq!(row["inputs"]["alert"], json!(CIV_ALERT), "{row}");
    // the next queue change places one more while the alert still stands; one row a day
    let mut p = pic(h0 + 1, &[CIV_ALERT]);
    p.sections.insert(
        "construction".into(),
        crate::exec_core::Section {
            counter: 7,
            body: std::sync::Arc::new(json!({})),
            hour: h0 + 1,
            error: None,
        },
    );
    let d = lane.decide(&p, &BTreeMap::<String, Value>::new(), &plan, &[], &[]);
    assert!(
        d.orders.iter().any(|o| o.tool == "hoi4_construction_add"),
        "{:?}",
        d.records
    );
    assert!(
        !d.records.iter().any(|r| r["kind"] == "economy_crosscheck"),
        "one crosscheck row a day"
    );
}

/// A row is matched to the pool the game builds it in: a submarine row never draws military
/// factories (1936-39: 559 submarine lines opened from the military pool, each a naval line the
/// pool never counted), neither from idle factories nor as a move's target; the game's own line
/// class or its naval production window says so, in a daily other_pool row.
#[test]
fn a_naval_row_never_draws_military_factories() {
    let plan = json!({"executor": {"core": true}, "production": [
        {"equipment": "ship_hull_submarine_2", "factories": 10, "from": "1936.1.1"},
        {"equipment": "motorized_equipment_1", "factories": 4, "from": "1936.1.1"}]});
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let rows = vec![
        json!({"archetype": "motorized_equipment", "stockpile": 1845.0, "fielded_short": 0.0,
        "produced_per_day": 4.5, "net_per_day": 4.5, "factories": 4}),
    ];
    let pic = |h: GameHour, mil: i64| {
        let mut p = pic_of(
            h,
            &["free_military_factories"],
            &[(
                "hoi4_economy",
                json!({"factory_trigger_count": {"military": mil}}),
            )],
        );
        let lines = json!({"lines": [
            {"entry_index": 4, "equipment_id": "motorized_equipment_1", "line_kind": "military",
             "factory_counters": {"requested_factories_raw_signed": 4}, "output": {"efficiency": 80.0}},
            {"entry_index": 9, "equipment_id": "ship_hull_submarine_2", "line_kind": "naval",
             "factory_counters": {"requested_factories_raw_signed": 0}}]});
        for (name, body) in [
            ("production", lines),
            ("stockpile", json!({"equipment": rows.clone()})),
        ] {
            p.sections.insert(
                name.into(),
                crate::exec_core::Section {
                    counter: 1,
                    body: std::sync::Arc::new(body),
                    hour: h,
                    error: None,
                },
            );
        }
        p
    };
    let mem: BTreeMap<String, Value> = Default::default();
    let ships = |d: &Decision| {
        d.orders
            .iter()
            .any(|o| o.args.to_string().contains("submarine"))
    };
    // six idle military factories: none to the submarines
    let d = FactoriesLane::default().decide(&pic(h0, 10), &mem, &plan, &[], &[]);
    assert!(!ships(&d), "{:?}", d.orders);
    let row = d
        .records
        .iter()
        .find(|r| r["kind"] == "other_pool")
        .expect("other_pool row");
    assert!(
        row["rejected"][0]["why"]
            .as_str()
            .unwrap()
            .contains("naval line"),
        "{row}"
    );
    // none idle: the submarines are no move's target either (the motorised line keeps its 4)
    let d = FactoriesLane::default().decide(&pic(h0, 4), &mem, &plan, &[], &[]);
    assert!(
        !ships(&d) && d.orders.iter().all(|o| o.args["line"] != json!(4)),
        "{:?}",
        d.orders
    );
    // the game's naval window alone also says so (a ship with no line yet)
    let opts = json!({"designs": [{"equipment": "ship_hull_cruiser_1", "design_id": 3}]});
    let found = other_pool_archetypes(None, Some(&opts));
    assert_eq!(found[0].0, "ship_hull_cruiser", "{found:?}");
}

/// A line the plan still wants is adjusted, never emptied and refilled: the 1936-39 run set its
/// motorised line 318 times (4 -> 1 -> 2 -> 3 -> 4) as a donor while the plan's row asked 4 on
/// it. A move takes only the factories above the row's standing demand.
#[test]
fn a_line_with_open_demand_is_not_reset() {
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let plan = |mot: i64| {
        json!({"executor": {"core": true}, "production": [
        {"equipment": "light_tank_chassis_2", "factories": 6, "from": "1936.1.1"},
        {"equipment": "motorized_equipment_1", "factories": mot, "from": "1936.1.1"}]})
    };
    let rows = vec![
        json!({"archetype": "motorized_equipment", "stockpile": 1845.0, "fielded_short": 0.0,
        "produced_per_day": 4.5, "net_per_day": 4.5, "factories": 4}),
    ];
    let mut p = pic_of(
        h0,
        &[],
        &[(
            "hoi4_economy",
            json!({"factory_trigger_count": {"military": 4}}),
        )],
    );
    let lines = json!({"lines": [{"entry_index": 4, "equipment_id": "motorized_equipment_1", "line_kind": "military",
        "factory_counters": {"requested_factories_raw_signed": 4}, "output": {"efficiency": 80.0}}]});
    for (name, body) in [
        ("production", lines),
        ("stockpile", json!({"equipment": rows})),
    ] {
        p.sections.insert(
            name.into(),
            crate::exec_core::Section {
                counter: 1,
                body: std::sync::Arc::new(body),
                hour: h0,
                error: None,
            },
        );
    }
    let mem: BTreeMap<String, Value> = Default::default();
    let set_on_4 = |d: &Decision| {
        d.orders
            .iter()
            .find(|o| o.tool == "hoi4_production_set" && o.args["line"] == json!(4))
            .and_then(|o| o.args["factories"].as_i64())
    };
    // the row asks all 4: the line gives nothing, the record says why
    let d = FactoriesLane::default().decide(&p, &mem, &plan(4), &[], &[]);
    assert_eq!(set_on_4(&d), None, "{:?}", d.orders);
    let hold = d
        .records
        .iter()
        .find(|r| r["kind"] == "hold" && r["by"] == "pool:factories")
        .expect("hold row");
    assert!(
        hold.to_string().contains("adjusted, never emptied"),
        "{hold}"
    );
    // the row asks 2: at most the 2 above it move (4 -> 2, never 4 -> 1)
    let d = FactoriesLane::default().decide(&p, &mem, &plan(2), &[], &[]);
    let left = set_on_4(&d).expect("the factories above the row move");
    assert_eq!(left, 2, "{:?}", d.orders);
}

/// The closing arm's `arm_supply_need` (published by the units lane in its operation row) is a
/// starving-army input: an arm whose divisions read fed but whose targets no stretch's supply
/// carries ("short") opens a recovery the same day, read even when no axis of the operation row
/// names it; an unread need ("unknown") is named in the row and opens nothing. The axes the
/// supply lane publishes are what the units lane's reader hands the arm's aim.
#[test]
fn the_closing_arms_supply_need_opens_a_recovery_and_the_axes_reach_the_units_reader() {
    let h0 = crate::plan_predicate::date_hour("1939.9.5").unwrap();
    let supply = json!({"defines": {"LOW_SUPPLY": 0.5, "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0, "SUPPLY_HUB_FULL_MOTORIZATION_BONUS": 0.5},
        "divisions": [
            {"id": "1:1", "army": "Army 3", "province_id": 20, "supply_ratio": 1.0, "supply_need": 2.0, "in_combat": true, "equipment": []},
            {"id": "2:1", "army": "Army 4", "province_id": 20, "supply_ratio": 0.9, "supply_need": 2.0, "in_combat": true, "equipment": []}],
        "provinces": [
            {"province_id": 10, "state_id": 5, "supply": 1.0, "demand": 4.0, "flows": []},
            {"province_id": 20, "state_id": 6, "supply": 10.0, "demand": 4.0, "flows": [{"node": 8, "flow": 10.0, "node_province": 4, "node_kind": "hub"}]}],
        "supply_nodes": [{"node": 8, "kind": "hub", "province_id": 4, "railway_level": 2}]});
    let mut p = pic_of(h0, &[], &[]);
    p.extra.insert(
        crate::exec_core::extra_key("hoi4_supply", &json!({"summary": false})),
        std::sync::Arc::new(supply),
    );
    for (name, body) in [
        (
            "armies",
            json!({"armies": [{"army": "Army 3", "motorization": 0}, {"army": "Army 4", "motorization": 0}]}),
        ),
        (
            "stockpile",
            json!({"equipment": [{"archetype": "motorized_equipment", "stockpile": 200.0}]}),
        ),
    ] {
        p.sections.insert(
            name.into(),
            crate::exec_core::Section {
                counter: h0 as u64,
                body: std::sync::Arc::new(body),
                hour: h0,
                error: None,
            },
        );
    }
    let need = |choice: &str| {
        json!({"kind": "arm_supply_need", "by": "lane:units", "operation": "op1", "army": "Army 4", "targets": [1005],
        "own_states": [5], "own_provinces": [10], "supply_read": [["s5", 0.1]], "min_supply": 0.5, "choice": choice})
    };
    let ops = |choice: &str| json!({"hour": h0, "ops": [{"op": "op1", "armies": ["Army 3"], "deadline": h0 + 10 * DAY, "border": [5, 6]}], "arm_needs": [need(choice)]});
    let kinds = |d: &Decision, k: &str| {
        d.records
            .iter()
            .filter(|r| r["kind"] == json!(k))
            .cloned()
            .collect::<Vec<_>>()
    };
    // an unread need: named, never acted on
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert("units:operation".into(), ops("unknown"));
    let d = SupplyLane::default().decide(&p, &mem, &json!({}), &[], &[]);
    assert!(
        kinds(&d, "supply_recovery_open").is_empty(),
        "{:?}",
        d.records
    );
    let day = kinds(&d, "supply_army_day")
        .into_iter()
        .find(|r| r["army"] == "Army 4")
        .unwrap_or_else(|| panic!("the arm is read: {:?}", d.records));
    assert_eq!(day["row"]["starving"], json!(false), "{day}");
    // a short need: the arm (fed itself, unlisted) opens a recovery, the facing province joins its starving ones
    mem.insert("units:operation".into(), ops("short"));
    let d = SupplyLane::default().decide(&p, &mem, &json!({}), &[], &[]);
    let open = kinds(&d, "supply_recovery_open")
        .into_iter()
        .find(|r| r["army"] == "Army 4")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert_eq!(
        open["inputs"]["starving_by_arm_need"],
        json!(true),
        "{open}"
    );
    assert_eq!(
        open["inputs"]["arm_need"]["choice"],
        json!("short"),
        "{open}"
    );
    let day = kinds(&d, "supply_army_day")
        .into_iter()
        .find(|r| r["army"] == "Army 4")
        .expect("day row");
    assert_eq!(
        (
            day["row"]["starving"].clone(),
            day["row"]["by_arm_need"].clone()
        ),
        (json!(true), json!(true)),
        "{day}"
    );
    assert_ne!(
        day["row"]["cause"],
        json!("none"),
        "the facing province is starving: {day}"
    );
    assert!(
        kinds(&d, "supply_recovery_open")
            .iter()
            .all(|r| r["army"] != "Army 3"),
        "a fed army with no need opens nothing"
    );
    // the axes reach the units lane's reader (op -> own border state -> spare)
    for w in &d.writes {
        mem.insert(w.key.clone(), w.value.clone());
    }
    let axes = crate::exec_units::core_lane::supply_axes(&mem, h0 + 1);
    assert_eq!(
        axes.get("op1")
            .map(|a| a.keys().copied().collect::<Vec<_>>()),
        Some(vec![5, 6]),
        "{axes:?}"
    );
    assert!(
        axes["op1"][&6].is_some_and(|s| s >= 0),
        "state 6 carries its divisions: {axes:?}"
    );
    assert!(
        crate::exec_units::core_lane::supply_axes(&mem, h0 + 2 * DAY).is_empty(),
        "a stale row is UNKNOWN"
    );
}

/// The doctrines read with land filled, the naval folder's submarine track empty (two options) and
/// the air folder's fighter track empty (one option, too dear); navy 120, air 40, army 90.
fn doctrines_read_three_folders(priced: bool) -> Value {
    let opt = |id: &str, cost: f64| {
        let mut o = json!({"id": id, "modifiers": {"naval_damage_factor": 0.05}});
        if priced {
            o["estimated_cost_after_reduction"] = json!(cost);
        }
        o
    };
    json!({"experience": {"army": {"value": 90.0}, "navy": {"value": 120.0}, "air": {"value": 40.0}}, "folders": [
        {"folder": "land", "experience": 90.0, "grand_doctrine": {"id": "g_land"},
         "tracks": [{"track": "infantry", "subdoctrine": {"id": "inf"}}]},
        {"folder": "naval", "experience": 120.0, "grand_doctrine": {"id": "g_sea"},
         "tracks": [{"track": "submarines", "subdoctrine": null, "available_subdoctrines": [opt("wolfpacks", 100.0), opt("capital_hunters", 100.0)]}]},
        {"folder": "air", "experience": 40.0, "grand_doctrine": {"id": "g_air"},
         "tracks": [{"track": "fighter_aircraft", "subdoctrine": null, "available_subdoctrines": [opt("flex", 100.0)]}]}]})
}

fn doctrine_pic(hour: GameHour, read: &Value) -> Picture {
    let mut p = pic_of(hour, &["doctrines_available"], &[]);
    let (tool, args) = crate::owners::doctrines_read();
    p.extra.insert(
        crate::exec_core::extra_key(tool, &args),
        std::sync::Arc::new(read.clone()),
    );
    p
}

/// The core experience owner adopts doctrines in every folder, not only land: on the game's
/// doctrines alert alone (no spirit slot open) the naval folder's plan row is adopted, the air
/// folder that cannot pay writes why it waits, the full land folder says it is full; one adoption
/// at a time; a refusal holds that option and the slot takes its next one; the ownership table
/// gives the adoption to this lane (the tick's fill stands down).
#[test]
fn the_core_experience_owner_adopts_doctrines_in_every_folder_and_holds_a_refusal() {
    let plan = json!({"executor": {"core": true}, "doctrines": [{"folder": "navy", "subdoctrine": "capital_hunters", "track": "submarines"}]});
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let mut lane = OfficerCorpsLane::default();
    let read = doctrines_read_three_folders(true);
    // the lane has learnt once that the core owns its pool (the tick's first ask), as before any extra read
    assert!(lane.gate.set(&plan, "officer_corps", h0));
    assert!(
        lane.due(&doctrine_pic(h0, &read), &mem),
        "the doctrines alert alone wakes the experience owner"
    );
    // the officer corps read, the doctrines read and the economy the value model prices spirits by
    assert_eq!(lane.extra_reads(&doctrine_pic(h0, &read), &mem).len(), 3);
    let d = lane.decide(&doctrine_pic(h0, &read), &mem, &plan, &[], &[]);
    let orders: Vec<Value> = d
        .orders
        .iter()
        .map(|o| json!({"tool": o.tool, "lane": o.lane, "args": o.args}))
        .collect();
    assert_eq!(
        orders,
        vec![
            json!({"tool": "hoi4_doctrine_adopt", "lane": "officer_corps",
        "args": {"doctrine": "capital_hunters", "track": "submarines"}})
        ],
        "the plan's row first: {:?}",
        d.records
    );
    let rows: Vec<(&str, &str)> = d
        .records
        .iter()
        .filter(|r| r["by"] == "pool:doctrines")
        .map(|r| (r["kind"].as_str().unwrap(), r["why"].as_str().unwrap_or("")))
        .collect();
    assert!(
        rows.iter()
            .any(|(k, w)| *k == "hold" && w.starts_with("land: every slot holds")),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|(k, w)| *k == "hold" && w.starts_with("air: waits for experience")),
        "{rows:?}"
    );
    assert!(rows.iter().any(|(k, _)| *k == "choose"), "{rows:?}");
    // the order's family is this lane's under the hosted core: the gate passes it
    let facts = crate::ownership::Facts::of(&plan, true);
    let (pass, refused) = crate::exec_loop::ownership_gate(d.orders.clone(), facts);
    assert_eq!((pass.len(), refused.len()), (1, 0), "{refused:?}");
    assert!(crate::plan_run::doctrines_core_owned(&plan));
    // refused by the game: held, the slot takes its next option on the next read
    let id = d.orders[0].id.clone();
    let d = lane.decide(
        &doctrine_pic(h0 + 1, &read),
        &mem,
        &plan,
        &[Outcome {
            id,
            lane: "officer_corps",
            tool: "hoi4_doctrine_adopt".into(),
            hour: h0 + 1,
            result: Result_::Refused("not_available".into()),
        }],
        &[],
    );
    assert!(d.orders.is_empty(), "an outcome waits for the next read");
    assert!(
        d.records.iter().any(|r| r["by"] == "pool:doctrines"
            && r["kind"] == "hold"
            && r["chose"]["id"] == "capital_hunters"),
        "{:?}",
        d.records
    );
    // the refusal made the lane's read stale: it decides again on the fresh officer read (the extra read it asks for)
    assert_eq!(
        lane.extra_reads(&doctrine_pic(h0 + 2, &read), &mem).len(),
        3,
        "a stale lane asks for both reads (and the economy, not read yet)"
    );
    let mut fresh = doctrine_pic(h0 + 2, &read);
    fresh.extra.insert(
        crate::exec_core::extra_key(OFFICER_READ, &json!({})),
        std::sync::Arc::new(json!({"slots": []})),
    );
    let d = lane.decide(&fresh, &mem, &plan, &[], &[]);
    let sent: Vec<&Value> = d.orders.iter().map(|o| &o.args["doctrine"]).collect();
    assert_eq!(
        sent,
        vec![&json!("wolfpacks")],
        "the refused option is not sent again: {:?}",
        d.records
    );
}

/// A folder with an empty slot and options none of which the read prices is a fault row, never
/// a silent skip.
#[test]
fn a_doctrine_folder_that_cannot_be_scored_is_a_fault_row() {
    let plan = json!({"executor": {"core": true}});
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let mut lane = OfficerCorpsLane::default();
    let d = lane.decide(
        &doctrine_pic(h0, &doctrines_read_three_folders(false)),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty());
    let faults: Vec<&str> = d
        .records
        .iter()
        .filter(|r| r["by"] == "pool:doctrines" && r["kind"] == "fault")
        .map(|r| r["why"].as_str().unwrap())
        .collect();
    assert_eq!(faults.len(), 2, "naval and air: {:?}", d.records);
    assert!(
        faults.iter().all(|w| w.contains("cannot be scored")),
        "{faults:?}"
    );
}

/// The plan's row that replaces the land folder's start grand doctrine goes first once the army
/// experience pays the row's price, with `replace`; while it does not, the row waits with a row.
#[test]
fn the_plans_grand_doctrine_replacement_is_adopted_by_the_core_owner() {
    let plan = json!({"executor": {"core": true}, "doctrines": [{"folder": "land", "grand_doctrine": "g_plan", "replace": true, "xp": 100}]});
    let h0 = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let mut lane = OfficerCorpsLane::default();
    let mut read = doctrines_read_three_folders(true);
    let d = lane.decide(&doctrine_pic(h0, &read), &mem, &plan, &[], &[]);
    assert!(
        d.records
            .iter()
            .any(|r| r["chose"]["id"] == "g_plan" && r["kind"] == "hold"),
        "90 < 100: waits {:?}",
        d.records
    );
    assert!(d.orders.iter().all(|o| o.args["doctrine"] != "g_plan"));
    read["folders"][0]["experience"] = json!(120.0);
    let mut lane = OfficerCorpsLane::default();
    let d = lane.decide(&doctrine_pic(h0, &read), &mem, &plan, &[], &[]);
    assert_eq!(d.orders.len(), 1, "{:?}", d.records);
    assert_eq!(
        d.orders[0].args,
        json!({"doctrine": "g_plan", "replace": true})
    );
}

/// A building the game refused because its unlocking technology is not researched waits on that
/// technology in every state (not on the queue, which moves every hour), the technology is
/// published for the research lane, and the building is released the hour the unlock reads
/// researched.
#[test]
fn a_refused_building_waits_on_its_unlocking_technology_in_every_state() {
    let plan = json!({"executor": {"core": true}});
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let h = 5000;
    let with_unlock = |hour: GameHour, researched: bool| {
        let mut p = pic_of(hour, &[], &[]);
        let read = json!({"technologies": [], "enabling": {"b": {"by": ["t"], "researched": researched, "toward": if researched { json!([]) } else { json!(["t0", "t"]) }}}});
        p.extra.insert(
            crate::exec_core::extra_key(
                TECH_READ,
                &ConstructionLane::enabling_args(&["b".to_string()]),
            ),
            std::sync::Arc::new(read),
        );
        p
    };
    let mut l = ConstructionLane::default();
    l.sent.insert("c:1".into(), "b:1".into());
    let refused = Outcome {
        id: "c:1".into(),
        lane: "construction",
        tool: "hoi4_construction_add".into(),
        hour: h,
        result: Result_::Refused("refused_by_game_check".into()),
    };
    let d = l.decide(&pic_of(h, &[], &[]), &mem, &plan, &[refused], &[]);
    assert!(l.refusals.is_held("b:1"), "{:?}", d.records);
    assert!(
        d.records.iter().any(|r| r["kind"] == "refusal"),
        "the lane is told the cause at once"
    );
    // the unlock is asked for the held building
    let asks = l.extra_reads(&pic_of(h + 1, &[], &[]), &mem);
    assert!(
        asks.iter()
            .any(|(t, a)| t == TECH_READ && a["enabling"] == json!(["b"])),
        "{asks:?}"
    );
    let d = l.decide(&with_unlock(h + 1, false), &mem, &plan, &[], &[]);
    assert_eq!(
        l.waits_on_tech("b").as_deref(),
        Some("t"),
        "{:?}",
        d.records
    );
    let need = d
        .writes
        .iter()
        .find(|w| w.key == RESEARCH_NEEDS)
        .expect("published for the research lane");
    assert_eq!(need.value["needs"][0]["tech"], "t");
    // the queue moves for a month: still held, never resent
    for hour in (h + 2..h + 24 * 30).step_by(7) {
        l.decide(&with_unlock(hour, false), &mem, &plan, &[], &[]);
        assert!(l.refusals.is_held("b:1"));
    }
    assert_eq!(l.refusals.resent_unchanged, 0);
    let d = l.decide(&with_unlock(h + 24 * 30, true), &mem, &plan, &[], &[]);
    assert!(
        !l.refusals.is_held("b:1"),
        "released the hour it reads researched: {:?}",
        d.records
    );
    assert!(d.records.iter().any(|r| r["kind"] == "release"));
    assert!(
        d.writes
            .iter()
            .any(|w| w.key == RESEARCH_NEEDS && w.value["needs"] == json!([])),
        "the need is withdrawn"
    );
}
