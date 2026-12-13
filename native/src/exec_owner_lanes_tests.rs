//! Replays of a clean start under a plan with no rows (targets and a focus path only), the pools
//! owned by core lanes.
use super::*;
use crate::error::{Error, Result};
use crate::exec_loop::Core;
use crate::plan_run::Tools;
use std::cell::RefCell;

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
}

const NOT_TAKEN: [&str; 4] = ["t_big_a", "t_big_b", "t_big_c", "t_big_d"];
const TECHS: [&str; 8] = ["t_big_a", "t_big_b", "t_big_c", "t_big_d", "t_1", "t_2", "t_3", "t_4"];

impl Game {
    fn research(&self) -> Value {
        json!({"researched_count": 1, "researched": [{"id": "t_done"}],
            "slots": self.slots.borrow().iter().enumerate()
                .map(|(i, s)| json!({"slot": i, "researching": s})).collect::<Vec<_>>()})
    }
}

impl Tools for Game {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let h = *self.hour.borrow();
        match name {
            "hoi4_snapshot" => {
                let mut sections = json!({"clock": {"counter": h, "changed": true,
                    "body": {"speed": 5, "paused": false}}});
                for want in args["sections"].as_array().into_iter().flatten() {
                    let body = match want.as_str().unwrap_or("") {
                        "research" => self.research(),
                        "construction" => json!({"queue_length": *self.queued.borrow()}),
                        "wars" => json!({"borders": [{"hostile": true, "own_border_states": [3]}], "enemies": []}),
                        "production" => json!({"lines": [
                            {"entry_index": 0, "equipment_id": "eq_rifle_1", "line_kind": "military",
                             "factory_counters": {"requested_factories_raw_signed": 10 + *self.given.borrow()},
                             "output": {"efficiency": 50.0}},
                            {"entry_index": 1, "equipment_id": "eq_gun_1", "line_kind": "military",
                             "factory_counters": {"requested_factories_raw_signed": 5}, "output": {"efficiency": 80.0}}]}),
                        "stockpile" => json!({"equipment": [{"archetype": "eq_rifle", "fielded_short": 900.0}]}),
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
                        "hoi4_production_set" => {
                            if o["args"]["line"] == 0 {
                                *self.given.borrow_mut() = o["args"]["factories"].as_i64().unwrap_or(10) - 10;
                            }
                            true
                        }
                        "hoi4_construction_add" => {
                            *self.queued.borrow_mut() += 1;
                            if o["args"]["state_id"] == 1 {
                                *self.taken.borrow_mut() += o["args"]["count"].as_i64().unwrap_or(1);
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
            "hoi4_economy" => {
                let idle = (30 - 15 * *self.queued.borrow()).max(0);
                Ok(json!({"player": "ZZA", "civilian_factories_idle": idle,
                    "civilian_factories_available_for_projects": idle,
                    "factory_trigger_count": {"military": 27}}))
            }
            "hoi4_states" => Ok(json!({"states": [
                {"state_id": 1, "owner": "ZZA", "controller": "ZZA", "infrastructure": 2},
                {"state_id": 2, "owner": "ZZA", "controller": "ZZA", "infrastructure": 5},
                {"state_id": 3, "owner": "ZZA", "controller": "ZZA", "infrastructure": 9}]})),
            "hoi4_state_slots" => Ok(json!({"states": [
                {"state_id": 1, "free_slots": (3 - *self.taken.borrow()).max(0)}, {"state_id": 2, "free_slots": 0},
                {"state_id": 3, "free_slots": 5}]})),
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
    let g = Game {
        hour: RefCell::new(start),
        slots: RefCell::new(vec![None, None, None]),
        sent: RefCell::new(Vec::new()),
        queued: RefCell::new(0),
        taken: RefCell::new(0),
        given: RefCell::new(0),
    };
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
    let built: Vec<Value> = g.sent.borrow().iter().filter(|o| o["tool"] == "hoi4_construction_add").cloned().collect();
    assert!(!built.is_empty(), "no construction");
    assert_eq!(built[0]["args"], json!({"building": "arms_factory", "count": 3, "state_id": 1}), "{built:?}");
    // the exposed state only once no other state has room
    assert!(built[1..].iter().all(|o| o["args"]["state_id"] == 3), "{built:?}");
    assert!(owned_by_core(&plan, "construction"));
    // the 12 idle military factories went to the line whose equipment the divisions lack
    let set: Vec<Value> = g.sent.borrow().iter().filter(|o| o["tool"] == "hoi4_production_set").cloned().collect();
    assert_eq!(set.len(), 1, "{set:?}");
    assert_eq!(set[0]["args"], json!({"line": 0, "equipment": "eq_rifle_1", "factories": 22}));
    assert!(owned_by_core(&plan, "factories"));
    assert!(!owned_by_core(&json!({"executor": {"core": true}, "construction": [{"building": "x"}]}), "construction"));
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
