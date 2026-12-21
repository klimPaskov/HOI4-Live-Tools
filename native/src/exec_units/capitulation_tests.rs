//! An enemy capitulates with two fronts open (synthetic line: own states 1-4 face E, 5-8 face F;
//! group G0 of armies A0, A1 has a front plan on E's border; an operation against E owns them).
//! Within a game day its plans are deleted and the operation ends; no order targets E's border
//! afterwards; the armies are free; within seven game days at least half of the freed divisions
//! have orders to F's border and the guard passes them; no operation against E restarts in a year.

use serde_json::{json, Value};
use std::collections::BTreeSet;

use super::core_draft::{Outcome, OutcomeResult, Picture, DAY};
use super::lane::UnitsLane;
use super::synth;

const T0: i64 = 60_791_000;
/// own states facing E (1-4) and F (5-8); E's states 1001-1004, F's 1005-1008
fn e_state(s: u64) -> bool {
    (1001..=1004).contains(&s)
}

fn bed(hour: i64, capitulated: bool, g0_plan: bool) -> Picture {
    let base = synth::line_picture(8, 96, 2.0);
    let mut armies = base.body("armies").unwrap().clone();
    for a in armies["armies"].as_array_mut().unwrap() {
        let n: usize = a["army"].as_str().unwrap()[1..].parse().unwrap();
        a["army_group"] = json!(if n < 2 { "G0" } else { "G1" });
    }
    let plan = if g0_plan {
        json!([{"id": 1, "kind": "front", "executing": true, "divisions": 48, "states": [1, 2, 3, 4]}])
    } else {
        json!([])
    };
    armies["army_groups"] = json!([
        {"army_group": "G0", "army_limit": 5, "field_marshal": "M0", "plan": plan},
        {"army_group": "G1", "army_limit": 5, "field_marshal": "M1", "plan": []}]);
    let mut wars = base.body("wars").unwrap().clone();
    let mut held = Vec::new();
    for r in wars["enemy_held_adjacent_states"].as_array().unwrap() {
        let s = r["state_id"].as_u64().unwrap();
        let mut r = r.clone();
        if e_state(s) {
            if capitulated {
                // the capitulated enemy's land is no longer held against us
                continue;
            }
        } else {
            r["controller"] = json!("F");
            r["owner"] = json!("F");
            r["enemy_divisions"] = json!(8.0);
        }
        held.push(r);
    }
    wars["enemy_held_adjacent_states"] = json!(held);
    wars["hostile_tags"] = json!([{"tag": "E"}, {"tag": "F"}]);
    wars["wars"] = json!({"enemies": ["E", "F"], "capitulated": if capitulated { json!(["E"]) } else { json!([]) },
        "wars": [{"enemy": {"tag": "E"}, "enemy_capitulated": capitulated}, {"enemy": {"tag": "F"}, "enemy_capitulated": false}]});
    let extra: Vec<(&str, Value, Value)> = ["hoi4_supply", "hoi4_province_graph"]
        .iter()
        .map(|t| {
            let args = if *t == "hoi4_province_graph" {
                json!({"all": true})
            } else {
                json!({})
            };
            (*t, args, base.extra_of(t).next().unwrap().clone())
        })
        .collect();
    Picture::from_bodies(
        hour,
        &[
            ("clock", json!({"player": synth::PLAYER})),
            ("armies", armies),
            ("wars", wars),
            ("battles", json!({"list": []})),
        ],
        &extra,
    )
}

fn plan() -> Value {
    json!({"operations": [{"id": "op_e", "enemies": ["E"], "group": "G0", "formations": [{"army": "A0"}, {"army": "A1"}],
        "front": {"own_states": [1, 2, 3, 4]}}]})
}

/// The states an order's arguments name.
fn states_named(a: &Value) -> Vec<u64> {
    let mut out: Vec<u64> = ["state_id", "to_state", "target_state", "from_state"]
        .iter()
        .filter_map(|k| a[*k].as_u64())
        .collect();
    for k in ["states", "own_states", "from_states", "against"] {
        out.extend(
            a[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64),
        );
    }
    out
}

#[test]
fn a_capitulation_releases_its_plans_and_armies_to_the_front_in_need() {
    let plan = plan();
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    // two game days at war with both
    for h in 0..48 {
        let r = lane.decide(&bed(T0 + h, false, true), &plan, &outcomes);
        outcomes = r
            .orders
            .iter()
            .map(|o| Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            })
            .collect();
    }
    assert!(
        lane.mem.ops.iter().any(|o| o.id == "op_e" && o.owns()),
        "the operation against E owns its armies before"
    );
    // E capitulates at T1; the read shows G0's front until the delete is applied
    let t1 = T0 + 48;
    let mut deleted_at = None;
    let mut rows = Vec::new();
    let mut after: Vec<(i64, super::core_draft::Order)> = Vec::new();
    let mut blocked = Vec::new();
    for h in 0..(7 * DAY) {
        let hour = t1 + h;
        let r = lane.decide(&bed(hour, true, deleted_at.is_none()), &plan, &outcomes);
        if deleted_at.is_none()
            && r.orders.iter().any(|o| {
                o.tool == "hoi4_army_plan" && o.args["army"] == "G0" && o.args["delete_order"] == 1
            })
        {
            deleted_at = Some(hour);
        }
        rows.extend(
            r.records
                .iter()
                .filter(|x| x["kind"] == "enemy_capitulated" || x["kind"] == "group_plan_released")
                .cloned(),
        );
        blocked.extend(
            r.records
                .iter()
                .filter(|x| x["fault"] == "blocked_beside_group_plan")
                .cloned(),
        );
        after.extend(r.orders.iter().map(|o| (hour, o.clone())));
        outcomes = r
            .orders
            .iter()
            .map(|o| Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            })
            .collect();
    }
    // within one game day: the plan deleted, the operation ended, one row naming what was released
    let d = deleted_at.expect("G0's front against E is deleted");
    assert!(
        d - t1 < DAY,
        "deleted {} hours after the capitulation",
        d - t1
    );
    let cap: Vec<&Value> = rows
        .iter()
        .filter(|x| x["kind"] == "enemy_capitulated")
        .collect();
    assert_eq!(cap.len(), 1, "{rows:?}");
    assert_eq!(cap[0]["enemy"], "E");
    assert!(
        cap[0]["operations_ended"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "op_e"),
        "{}",
        cap[0]
    );
    assert!(
        cap[0]["groups_released"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "G0"),
        "{}",
        cap[0]
    );
    assert!(
        lane.mem.ops.iter().all(|o| o.id != "op_e" || !o.owns()),
        "op_e no longer owns armies"
    );
    // zero orders aim at E's border afterwards
    for (h, o) in &after {
        assert!(
            !states_named(&o.args).iter().any(|s| e_state(*s)),
            "order at {h} aims at E: {} {}",
            o.tool,
            o.args
        );
    }
    // the guard passes the released armies
    assert!(blocked.iter().all(|b| b["group"] != "G0"), "{blocked:?}");
    // the freed armies are free: no division of A0/A1 is claimed by an operation
    let a = lane.mem.alloc.as_ref().expect("allocation");
    let claimed = a
        .task
        .iter()
        .filter(|(d, t)| {
            d[1..].parse::<usize>().is_ok_and(|i| i < 48) && matches!(t, super::alloc::Task::Op(..))
        })
        .count();
    assert_eq!(claimed, 0);
    // within seven game days at least half the freed divisions have orders to F's border
    let f_border: BTreeSet<u64> = (5..=8).collect();
    let mut to_f: BTreeSet<String> = BTreeSet::new();
    for (_, o) in &after {
        if !states_named(&o.args)
            .iter()
            .any(|s| f_border.contains(s) || (1005..=1008).contains(s))
        {
            continue;
        }
        if let Some(ds) = o.args["divisions"].as_array() {
            to_f.extend(
                ds.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .filter(|x| x[1..].parse::<usize>().is_ok_and(|i| i < 48)),
            );
        } else if let Some(army) = o.args["army"].as_str() {
            if army == "A0" || army == "A1" {
                let n: usize = army[1..].parse().unwrap();
                to_f.extend((n * 24..n * 24 + 24).map(|i| format!("d{i}")));
            }
        }
    }
    let tools: BTreeSet<String> = after.iter().map(|(_, o)| o.tool.clone()).collect();
    assert!(
        to_f.len() * 2 >= 48,
        "{} of 48 freed divisions ordered to F's border; tools {tools:?}",
        to_f.len()
    );
}

#[test]
fn no_operation_against_a_capitulated_enemy_restarts_in_a_year() {
    let plan = plan();
    let mut lane = UnitsLane::default();
    for h in 0..24 {
        lane.decide(&bed(T0 + h, false, false), &plan, &[]);
    }
    let mut restarted = Vec::new();
    // a simulated year in daily passes after the capitulation
    for d in 0..365 {
        let hour = T0 + 24 + d * DAY;
        let r = lane.decide(&bed(hour, true, false), &plan, &[]);
        restarted.extend(
            r.records
                .iter()
                .filter(|x| {
                    x["kind"] == "operation_phase"
                        && x["operation"] == "op_e"
                        && x["chosen"] != "Release"
                        && x["chosen"] != "Done"
                })
                .cloned(),
        );
        assert!(
            lane.mem
                .ops
                .iter()
                .all(|o| !(o.enemies == ["E"] && o.owns())),
            "day {d}: an operation against E owns armies"
        );
    }
    assert!(restarted.is_empty(), "{restarted:?}");
}

#[test]
fn a_capitulation_is_released_once_and_its_operation_never_wakes_on_a_past_declaration() {
    // the plan also dates its declaration on E (before the capitulation): past, it stays in the plan
    let mut plan = plan();
    plan["diplomacy"] = json!([{"action": "declare", "target": "E", "expect": "1939.8.1"}]);
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    for h in 0..48 {
        let r = lane.decide(&bed(T0 + h, false, true), &plan, &outcomes);
        outcomes = r
            .orders
            .iter()
            .map(|o| Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            })
            .collect();
    }
    assert!(lane.mem.ops.iter().any(|o| o.id == "op_e" && o.owns()));
    let t1 = T0 + 48;
    let mut released = 0;
    let mut woken = Vec::new();
    let mut capitulated = 0;
    // the read keeps showing G0's plan for three days (a delete the game did not carry out at once)
    for h in 0..(120 * DAY) {
        let hour = t1 + h;
        if h > 3 * DAY && h % 6 != 0 {
            continue;
        }
        let r = lane.decide(&bed(hour, true, h < 3 * DAY), &plan, &outcomes);
        released += r
            .records
            .iter()
            .filter(|x| x["kind"] == "group_plan_released" && x["group"] == "G0")
            .count();
        capitulated += r
            .records
            .iter()
            .filter(|x| x["kind"] == "enemy_capitulated")
            .count();
        woken.extend(
            r.records
                .iter()
                .filter(|x| x["kind"] == "operation_due" && x["operation"] == "op_e")
                .cloned(),
        );
        outcomes = r
            .orders
            .iter()
            .map(|o| Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            })
            .collect();
    }
    assert_eq!(capitulated, 1);
    assert_eq!(released, 1, "one release row for G0's plan");
    assert!(woken.is_empty(), "{woken:?}");
}
