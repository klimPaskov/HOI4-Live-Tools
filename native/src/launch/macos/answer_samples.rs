//! D14 READ-SHAPE CONTRACT (coordinator 9, 10 Dec 02:43): every read the executor consumes, answered by the server's
//! own serializer from a small fixed in-memory input (no game, no session). The gate seat loads these in its replay
//! tests, so a renamed or moved field fails the gate. Variants after a dot carry the null and fallback forms.
//!
//! Where the handler composes the answer, the sample goes through the same pure functions the handler calls:
//! reach::reach_one + reach::answer; wars::analyse + wars::finish; supply::assemble + attach_division_orders +
//! supply::defines_in; armies::army_json / group_json / unassigned_json / view_json with orders::rows_from,
//! armies::division_order_rows, armies::threat and armies_extras; states::head_row + place_detail;
//! province_graph_answer; battles::choose + answer; inproc_armies::state_answer / fallback_answer.
//! Not produced here (game reads only): the readers that fill those inputs, and the module's own C serializer of
//! the armies reply (the sample uses a reply recorded live in w18a, cut down, and the Rust checks run on it).

use super::{armies, battles, inproc_armies, reach, states, supply, wars};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Every sample name: the tool name, then variants after a dot.
pub const ANSWER_SAMPLES: &[&str] = &[
    "hoi4_reach",
    "hoi4_wars",
    "hoi4_wars.unread",
    "hoi4_supply",
    "hoi4_supply.supply_unavailable",
    "hoi4_armies",
    "hoi4_armies.unread",
    "hoi4_states.exact",
    "hoi4_province_graph",
    "hoi4_province_graph.no_terrain",
    "hoi4_battles",
    "hoi4_army_state",
    "hoi4_army_state.retried",
    "hoi4_army_state.fallback",
    "hoi4_army_move",
    "hoi4_army_move.already_ordered",
    "hoi4_army_move.not_moved",
    "hoi4_army_move.hold",
    "hoi4_army_plan.plan_order_without_divisions",
    "hoi4_army_front.army_cannot_reach",
    "hoi4_army_front.divisions",
    "hoi4_army_detach",
    "hoi4_army_detach.return",
    "hoi4_army_front.group_replaced",
    "hoi4_army_front.wider_than_asked",
    "hoi4_army_offensive",
    "hoi4_army_offensive.army_group_not_army",
    "hoi4_army_offensive.army_has_no_front",
    "hoi4_air_mission",
    "hoi4_air_mission.region_out_of_range",
    "hoi4_air_mission.events_open",
];

/// The answer of `name` (one of `ANSWER_SAMPLES`) as the server writes it; None for any other name.
pub fn answer_sample(name: &str) -> Option<Value> {
    Some(match name {
        "hoi4_reach" => reach::shape_sample(),
        "hoi4_wars" => wars::shape_sample(true),
        "hoi4_wars.unread" => wars::shape_sample(false),
        "hoi4_supply" => supply_sample(true),
        "hoi4_supply.supply_unavailable" => supply_sample(false),
        "hoi4_armies" => armies_sample(true),
        "hoi4_armies.unread" => armies_sample(false),
        "hoi4_states.exact" => states::shape_sample(),
        "hoi4_province_graph" => graph_sample(true),
        "hoi4_province_graph.no_terrain" => graph_sample(false),
        "hoi4_battles" => battles::shape_sample(),
        "hoi4_army_state" => inproc_armies::shape_sample(false, None),
        "hoi4_army_state.retried" => inproc_armies::shape_sample(true, None),
        "hoi4_army_state.fallback" => inproc_armies::shape_sample(false, Some(armies_sample(true))),
        name if name.starts_with("hoi4_army_") || name.starts_with("hoi4_air_") => {
            return order_sample(name)
        }
        _ => return None,
    })
}

fn orders_sample() -> BTreeMap<String, Value> {
    let at: BTreeMap<String, Option<i32>> = [
        ("33:17".to_string(), Some(6402)),
        ("33:18".to_string(), Some(6402)),
        ("33:19".to_string(), None),
    ]
    .into_iter()
    .collect();
    let headings: BTreeMap<String, i32> = [("33:17".to_string(), 6332)].into_iter().collect();
    let assigned: BTreeMap<String, i32> = [("33:17".to_string(), 385)].into_iter().collect();
    let combat: BTreeSet<String> = ["33:18".to_string()].into_iter().collect();
    armies::division_order_rows(at.keys(), &at, &headings, Some(&assigned), Some(&combat))
}

/// hoi4_supply as the handler answers it without `summary`: division rows with the READ 1 fields, the defines.
fn supply_sample(supply_read: bool) -> Value {
    let mut out = supply::shape_sample(supply_read);
    let orders = orders_sample();
    if let Some(rows) = out["divisions"].as_array_mut() {
        super::attach_division_orders(rows, Some(&orders));
    }
    out["defines"] = supply::defines_in(std::path::Path::new("/nonexistent-game-dir"));
    out
}

/// hoi4_armies: one army with a front and an offensive (division ids, progress), its army group, an unassigned
/// division; `read`: false = the plan and division orders unread (null).
fn armies_sample(read: bool) -> Value {
    use armies::orders::{rows_from, List, OrderNode};
    let offensive = OrderNode {
        kind: 1,
        id: 386,
        executing: true,
        provinces: vec![6332],
        states: vec![763],
        divisions: 1,
        children: vec![],
    };
    let front = OrderNode {
        kind: 2,
        id: 385,
        executing: true,
        provinces: vec![6402, 11245],
        states: vec![5],
        divisions: 2,
        children: vec![offensive],
    };
    let state_of = |p: i32| match p {
        6402 | 11245 => Some(5),
        6332 => Some(763),
        _ => None,
    };
    let standing: BTreeMap<i32, usize> = [(6402, 2)].into_iter().collect();
    let ids: BTreeMap<i32, Vec<String>> = [
        (385, vec!["33:17".to_string(), "33:18".to_string()]),
        (386, vec!["33:17".to_string()]),
    ]
    .into_iter()
    .collect();
    let ours = |p: i32| Some(p != 6332);
    let plan = if read {
        json!(rows_from(
            &[(List::Top, front)],
            &state_of,
            &standing,
            Some(&ids),
            &ours
        ))
    } else {
        Value::Null
    };
    let division_ids = vec!["33:17".to_string(), "33:18".to_string()];
    let standing_states: serde_json::Map<String, Value> =
        [("5".to_string(), json!(2))].into_iter().collect();
    let mut army = armies::army_json(&armies::ArmyFacts {
        name: "Armee Nord".into(),
        army_group: Some("Heeresgruppe Nord".into()),
        commander: Some("Georg von Küchler".into()),
        orders: 2,
        defensive: 0,
        executing: Some(true),
        exercise: Some((false, false)),
        planning: json!(0.3),
        ids: &division_ids,
        limit: Some(24),
        fuel_use_base: Some(0.0),
        fuel_burning: Some(0),
        plan,
        standing: standing_states,
        main_state: Some(5),
        motorization: 2,
    });
    let held = vec![(6332, "POL".to_string()), (6403, "GER".to_string())];
    let enemies: BTreeSet<String> = ["POL".to_string()].into_iter().collect();
    army["threat"] = armies::threat(&held, "GER", Some(&enemies));
    let group = armies::group_json(
        "Heeresgruppe Nord",
        Some("Fedor von Bock"),
        Some(5),
        if read { json!([]) } else { Value::Null },
    );
    let loose = "33:19".to_string();
    let shared: BTreeMap<String, usize> = [("Armee Nord".to_string(), 1)].into_iter().collect();
    let by_state = vec![armies::unassigned_json(5, &[&loose], &shared)];
    let mut view = armies::view_json(
        vec![group],
        vec![army],
        std::slice::from_ref(&loose),
        by_state,
    );
    let orders = orders_sample();
    super::armies_extras(&mut view, false, read.then_some(&orders));
    view
}

/// hoi4_province_graph over two provinces of state 763 and one of state 5; `terrain`: false = the terrain files
/// did not read (terrain_error, no terrain facts or borders).
fn graph_sample(terrain: bool) -> Value {
    use super::terrain::{Border, Category, Fort, MapTerrain, Special};
    let neighbours: HashMap<i32, Vec<i32>> = [
        (6332, vec![6402, 6333]),
        (6333, vec![6332]),
        (6402, vec![6332]),
    ]
    .into_iter()
    .collect();
    let provinces = |s: i32| match s {
        763 => Some(vec![6332, 6333]),
        5 => Some(vec![6402]),
        _ => None,
    };
    let mut t = MapTerrain::default();
    t.terrain.insert(6332, "plains".into());
    t.terrain.insert(6333, "forest".into());
    t.terrain.insert(6402, "plains".into());
    t.coastal.insert(6332);
    t.borders.insert(
        (6332, 6402),
        Border {
            pixels: 40,
            river_pixels: 30,
            river_index_max: Some(5),
        },
    );
    t.special.insert(
        (6332, 9000),
        vec![Special {
            kind: "sea".into(),
            through: Some(9100),
            rule: None,
        }],
    );
    t.forts.insert(
        6332,
        vec![Fort {
            building: "bunker".into(),
            level: 1.0,
            from: None,
        }],
    );
    t.categories.insert(
        "plains".into(),
        Category {
            combat_width: Some(90.0),
            combat_support_width: Some(45.0),
            attack: Some(0.0),
            movement_cost: Some(1.0),
            attrition: Some(0.0),
            supply_flow_penalty: Some(0.0),
            is_water: false,
        },
    );
    let err = json!({"code": "map_data_unavailable", "message": "common/terrain unreadable"});
    super::province_graph_answer(
        &[763, 5, 4095],
        &provinces,
        &neighbours,
        if terrain { Ok(&t) } else { Err(&err) },
    )
}

/// The receipt as an order tool answers it (journal::Receipt's fields the executor reads).
fn receipt(status: &str, action: Value, detail: Value) -> Value {
    json!({"receipt": {"version": 1, "id": "sample-1", "epoch": {"campaign": "sample"},
        "action": action, "status": status, "detail": detail, "unix_ms": 0}})
}

/// The order tools' answers (round 20, coordinator 9, 03:42), through the handlers' own pure builders.
fn order_sample(name: &str) -> Option<Value> {
    let ids: Vec<String> = ["33:17", "33:18", "33:19", "33:20", "33:21"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let headings: BTreeMap<String, i32> = [
        ("33:17".into(), 6332),
        ("33:19".into(), 6400),
        ("33:20".into(), 6400),
    ]
    .into();
    let error = |e: crate::error::Error| json!({"error": e});
    Some(match name {
        "hoi4_army_move" => receipt(
            "Verified",
            super::move_action(
                "Armee Nord",
                763,
                Some(6332),
                json!({"province": 6332, "why": "victory_point"}),
            ),
            json!({"army": "Armee Nord", "state_id": 763, "divisions": 24, "divisions_heading": 24}),
        ),
        "hoi4_army_move.already_ordered" => {
            let action = json!({"kind":"army_move","army":"Armee Nord","state_id":763,
                "province_id":6332,"divisions":&ids[..1]});
            super::already_ordered(action, "Armee Nord", &ids[..1], (1, 0), &headings)
        }
        "hoi4_army_move.not_moved" => {
            let at: BTreeMap<String, Option<i32>> = [
                ("33:17".into(), Some(6402)),
                ("33:18".into(), None),
                ("33:19".into(), Some(6402)),
                ("33:20".into(), Some(6402)),
                ("33:21".into(), Some(6402)),
            ]
            .into();
            let orders: BTreeMap<String, Value> = [
                ("33:19".to_string(), json!({"in_combat": true})),
                (
                    "33:20".to_string(),
                    json!({"in_combat": false, "plan_order": 67}),
                ),
            ]
            .into();
            let mut detail = json!({"army":"Armee Nord","state_id":763,"province_id":6332,
                "divisions":ids.len(),"divisions_heading":1,"divisions_there":0});
            detail["not_moved"] = super::not_moved(&ids, 6332, &headings, &at, Some(&orders));
            let action = json!({"kind":"army_move","army":"Armee Nord","state_id":763,
                "province_id":6332,"divisions":ids});
            receipt("NotApplied", action, detail)
        }
        "hoi4_army_move.hold" => {
            let before: BTreeMap<String, Value> = [
                ("33:17".to_string(), json!({"plan_order": 81})),
                ("33:18".to_string(), json!({"plan_order": 81})),
            ]
            .into();
            let after: BTreeMap<String, Value> = [
                ("33:17".to_string(), json!({"plan_order": 0})),
                ("33:18".to_string(), json!({"plan_order": 0})),
            ]
            .into();
            let named = &ids[..2];
            let held = super::held_by_order(named, &before);
            let action = json!({"kind":"army_move","army":"Armee West Nord","state_id":61,
                "province_id":11305,"divisions":named,"hold":true});
            let mut v = receipt(
                "Verified",
                action,
                json!({"army":"Armee West Nord","state_id":61,"province_id":11305,
                    "divisions":2,"divisions_heading":2,"divisions_there":0}),
            );
            v["unassigned"] = super::unassign_report(&held, &after);
            // F61: the army's area defence 40 takes them back within a game day
            v["unassigned"]["will_be_retaken"] =
                armies::area_defence_retake(&json!([{"id": 40, "kind": "area_defense"}]), None);
            v
        }
        "hoi4_army_plan.plan_order_without_divisions" => receipt(
            "Verified",
            json!({"kind":"army_plan","army":"Armee Nord","execute":true}),
            super::plan_detail("Armee Nord", true, &[], &[71, 72]),
        ),
        // D17 (07:33): containment divisions into a temporary army, and back home (the emptied army is dropped)
        "hoi4_army_detach" => {
            let named = vec!["33:17".to_string(), "33:18".to_string()];
            let now = vec![Some("Army 1".to_string()), Some("Army 1".to_string())];
            receipt(
                "Verified",
                json!({"kind":"army_detach","army":"Armee Pommern","divisions":named,"into":null}),
                super::detach_detail("Armee Pommern", &named, &now, Some(Some(20))),
            )
        }
        "hoi4_army_detach.return" => {
            let named = vec!["33:17".to_string(), "33:18".to_string()];
            let now = vec![
                Some("Armee Pommern".to_string()),
                Some("Armee Pommern".to_string()),
            ];
            receipt(
                "Verified",
                json!({"kind":"army_detach","army":"Army 1","divisions":named,"into":"Armee Pommern"}),
                super::detach_detail("Army 1", &named, &now, Some(None)),
            )
        }
        // coordinator 9, 06:53: a front for named divisions (containment on the border toward state 61)
        "hoi4_army_front.divisions" => {
            let named = vec!["33:17".to_string(), "33:18".to_string()];
            let before = json!([{"id": 40, "kind": "area_defense",
                "division_ids": ["33:17", "33:18", "33:19", "33:20"]}]);
            let after = json!([{"id": 40, "kind": "area_defense", "division_ids": ["33:19", "33:20"]},
                {"id": 91, "kind": "front", "division_ids": ["33:17", "33:18"]}]);
            let (_, taken) = armies::partial_front(&before, &after, &named);
            receipt(
                "Verified",
                json!({"kind":"army_front","army":"Armee West Nord","state_id":61,"by_state":true,
                       "divisions":named}),
                json!({"army":"Armee West Nord","orders":2,"order_ids":[40, 91],"taken":taken,
                    "line": {"ids": [11444, 3207], "states": [62], "ends": [11444, 3207]},
                    "will_be_retaken": armies::area_defence_retake(&before, None)}),
            )
        }
        // round 24 (w25g): what a group front replaced in its armies
        "hoi4_army_front.group_replaced" => {
            let mut r = receipt(
                "Verified",
                json!({"kind":"army_front","army":"Army Group 1","state_id":85,"by_state":true}),
                json!({"army":"Army Group 1","orders":1,"order_ids":[70]}),
            );
            r["replaced"] = armies::front_replaced(
                &[
                    (
                        "Armee Pommern".to_string(),
                        json!([{"id": 61, "kind": "front", "divisions": 12}]),
                    ),
                    (
                        "Armee Mitte".to_string(),
                        json!([{"id": 40, "kind": "area_defense", "divisions": 20}]),
                    ),
                ],
                &[
                    (
                        "Armee Pommern".to_string(),
                        json!([{"id": 61, "kind": "front", "divisions": 0}]),
                    ),
                    ("Armee Mitte".to_string(), json!([])),
                ],
            );
            r
        }
        "hoi4_army_front.army_cannot_reach" => error(super::cannot_reach_error(
            "Armee Nord",
            188,
            "LIT",
            &[(763, 1.0), (5, 2.0)],
            json!({"army": "Armee Nord", "land_route": false, "distance": null}),
        )),
        "hoi4_army_front.wider_than_asked" => {
            let plan = json!([{"id":356,"kind":"front","line":{"states":[5, 9, 74, 75]}}]);
            let mut detail = json!({"army":"Armee Nord","orders":2,"order_ids":[352, 356]});
            detail["wider_than_asked"] = super::stretch_wider(&[352], &[352, 356], &plan, &[5])?;
            receipt(
                "Verified",
                json!({"kind":"army_front","army":"Armee Nord","state_id":763}),
                detail,
            )
        }
        "hoi4_army_offensive" => receipt(
            "Verified",
            super::offensive_action(&super::OffensiveAction {
                army: "Armee Nord",
                state: 763,
                parent_chosen: Some(356),
                through: None,
                chosen: Some(6332),
                by_line: false,
                across: None,
                spearhead: false,
            }),
            json!({"army": "Armee Nord", "orders": 3}),
        ),
        "hoi4_army_offensive.army_group_not_army" => error(armies::army_group_refusal(
            "Heeresgruppe Nord",
            "group_front_split_1",
            &[78],
            &[
                ("Armee Nord".to_string(), vec![69]),
                ("3. Armee".to_string(), vec![]),
            ],
            &[(
                "3. Armee".to_string(),
                vec![json!({"state_id": 85, "controller": "POL", "borders": 64, "divisions": 6})],
            )]
            .into(),
        )),
        "hoi4_army_offensive.army_has_no_front" => error(armies::no_front_refusal("3. Armee")),
        // coordinator 9, 05:58 (w24e2): every tool refused behind one of the player's own event windows
        "hoi4_air_mission.events_open" => error(crate::error::Error::events_open(
            &["germany_mefo_bills.1".to_string()],
            "Answer the open event(s) first: germany_mefo_bills.1",
        )),
        "hoi4_air_mission" | "hoi4_air_mission.region_out_of_range" => {
            let positions: std::sync::Arc<HashMap<i32, (f64, f64)>> = std::sync::Arc::new(
                [
                    (1, (1000.0, 0.0)),
                    (2, (1010.0, 0.0)),
                    (10, (0.0, 0.0)),
                    (11, (900.0, 0.0)),
                ]
                .into_iter()
                .collect(),
            );
            let regions: HashMap<i32, i32> =
                [(1, 37), (2, 37), (10, 7), (11, 8)].into_iter().collect();
            let g = super::aircover::build(&positions, &regions, &Default::default(), 1.0);
            let near = name == "hoi4_air_mission";
            let wings = [
                super::aircover::ReachWing {
                    name: "Stukageschwader 1",
                    base_state: Some(if near { 6 } else { 5 }),
                    base_province: Some(if near { 11 } else { 10 }),
                    range_km: Some(300.0),
                    planes: 40,
                },
                super::aircover::ReachWing {
                    name: "Schlachtgeschwader 1",
                    base_state: Some(5),
                    base_province: Some(10),
                    range_km: Some(300.0),
                    planes: 40,
                },
            ];
            let bases = [
                super::aircover::ReachBase {
                    state: Some(5),
                    province: 10,
                    level: 5,
                    free: 100,
                },
                super::aircover::ReachBase {
                    state: Some(6),
                    province: 11,
                    level: 3,
                    free: 50,
                },
            ];
            let mut reach = super::aircover::mission_reach(&g, 37, &wings, &bases);
            reach["region_name"] = json!("Baltic States");
            if !near {
                return Some(error(super::out_of_range_error(37, reach)));
            }
            let action = json!({"kind":"air_mission","mission":"cas","region":37,"state_id":188,
                "wings":["Stukageschwader 1","Schlachtgeschwader 1"]});
            let after = vec![
                json!({"wing":"Stukageschwader 1","aircraft":100,"air_base_state":6,"missions":["cas"],
                    "standing_by":false,"region_id":37,"region":"Baltic States"}),
                json!({"wing":"Schlachtgeschwader 1","aircraft":100,"air_base_state":5,"missions":[],
                    "standing_by":true,"region_id":null,"region":null}),
            ];
            let r = receipt(
                "Diverged",
                action,
                json!({"changed": 1, "unchanged": ["Schlachtgeschwader 1"]}),
            );
            super::air_answer(r["receipt"].clone(), json!("in_process"), after, reach)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(v: &Value, path: &str) -> bool {
        let mut cur = v;
        for k in path.split('.') {
            cur = match k.parse::<usize>() {
                Ok(i) => match cur.get(i) {
                    Some(x) => x,
                    None => return false,
                },
                Err(_) => match cur.get(k) {
                    Some(x) => x,
                    None => return false,
                },
            };
        }
        true
    }

    /// D14: the fields the executor and the gate read, per sample; a renamed or moved field fails here first.
    #[test]
    fn every_consumed_read_has_a_sample_with_the_fields_the_executor_reads() {
        let want: &[(&str, &[&str])] = &[
            (
                "hoi4_reach",
                &[
                    "states.0.state_id",
                    "states.0.armies.0.army",
                    "states.0.armies.0.division_ids",
                    "states.0.armies.0.distance",
                    "states.0.armies.0.path.states",
                    "states.0.armies.0.path.provinces",
                    "states.0.armies.0.path.crosses",
                    "states.0.armies.0.land_route",
                    "states.0.ports.0.province",
                    "states.0.ports.0.state_id",
                    "states.0.own_border_provinces",
                    "elapsed_ms",
                    "states.0.armies.1.path.crosses.0.controller",
                    "states.0.armies.2.path_missing",
                ],
            ),
            (
                "hoi4_wars",
                &[
                    "enemy_divisions_by_province",
                    "capital_land",
                    "freshness.elapsed_ms",
                ],
            ),
            ("hoi4_wars.unread", &["capital_land_reason"]),
            (
                "hoi4_supply",
                &[
                    "divisions.0.id",
                    "divisions.0.moving_to",
                    "divisions.0.plan_order",
                    "divisions.0.in_combat",
                    "divisions.0.supply_percent",
                    "divisions.0.supply_ratio",
                    "divisions.0.supply_band",
                    "divisions.0.organisation",
                    "divisions.0.organisation_max_template",
                    "divisions.0.organisation_ratio",
                    "divisions.0.hp_percent",
                    "divisions.0.heading_province",
                    "armies.0.army",
                    "provinces.0.flows.0.node",
                    "supply_available",
                    "defines",
                ],
            ),
            ("hoi4_supply.supply_unavailable", &["supply_error.code"]),
            (
                "hoi4_armies",
                &[
                    "armies.0.army",
                    "armies.0.plan.0.id",
                    "armies.0.plan.0.division_ids",
                    "armies.0.threat",
                    "division_orders.33:17.moving_to",
                    "division_orders.33:17.plan_order",
                    "division_orders.33:17.in_combat",
                    "army_source",
                    "unassigned_by_state.0.division_ids",
                ],
            ),
            ("hoi4_armies.unread", &["division_orders", "armies.0.plan"]),
            (
                "hoi4_states.exact",
                &[
                    "states.0.controller",
                    "states.0.victory_points.0.province",
                    "states.0.victory_points.0.value",
                    "states.0.victory_points.0.controller",
                    "states.0.provinces.0.is_port",
                    "states.0.provinces.0.controller",
                    "states.0.provinces.0.x",
                    "states.0.provinces.0.terrain",
                ],
            ),
            (
                "hoi4_province_graph",
                &["provinces.0.neighbours", "provinces.0.borders", "rules"],
            ),
            ("hoi4_province_graph.no_terrain", &["terrain_error"]),
            (
                "hoi4_battles",
                &["list.0.province", "summary.divisions_engaged", "battles"],
            ),
            (
                "hoi4_army_state",
                &["divisions.0.id", "groups.0.name", "epoch", "gen", "source"],
            ),
            ("hoi4_army_state.retried", &["tries.count", "tries.causes"]),
            (
                "hoi4_army_state.fallback",
                &["fallback_cause.code", "source", "full", "armies.0.army"],
            ),
            (
                "hoi4_battles",
                &["list.0.attacker.engaged_ids", "list.0.defender.reserve_ids"],
            ),
            (
                "hoi4_army_move",
                &[
                    "receipt.status",
                    "receipt.action.province_chosen.province",
                    "receipt.action.province_chosen.why",
                ],
            ),
            (
                "hoi4_army_move.already_ordered",
                &[
                    "receipt.detail.already_ordered",
                    "receipt.detail.moving_to.33:17",
                ],
            ),
            (
                "hoi4_army_move.not_moved",
                &[
                    "receipt.detail.not_moved.0.id",
                    "receipt.detail.not_moved.0.why",
                    "receipt.detail.not_moved.0.moving_to",
                ],
            ),
            (
                "hoi4_army_move.hold",
                &[
                    "receipt.action.hold",
                    "unassigned.orders.0.order",
                    "unassigned.orders.0.divisions.0",
                    "unassigned.orders.0.plan_order_after.33:17",
                    "unassigned.count",
                    "unassigned.still_held",
                    "unassigned.will_be_retaken.order",
                    "unassigned.will_be_retaken.within_game_hours",
                    "unassigned.will_be_retaken.alternative.tool",
                ],
            ),
            (
                "hoi4_army_plan.plan_order_without_divisions",
                &[
                    "receipt.detail.plan_order_without_divisions.orders.0",
                    "receipt.detail.unexecuted",
                ],
            ),
            (
                "hoi4_army_detach",
                &[
                    "receipt.detail.now_in.0",
                    "receipt.detail.joined",
                    "receipt.detail.source_left",
                    "receipt.detail.source_gone",
                ],
            ),
            (
                "hoi4_army_detach.return",
                &[
                    "receipt.action.into",
                    "receipt.detail.joined",
                    "receipt.detail.source_gone",
                ],
            ),
            (
                "hoi4_army_front.divisions",
                &[
                    "receipt.action.divisions.0",
                    "receipt.detail.taken.taken_from.0.order",
                    "receipt.detail.taken.taken_from.0.divisions.0",
                    "receipt.detail.taken.new_order",
                    "receipt.detail.taken.holds.0",
                    "receipt.detail.taken.missing",
                    "receipt.detail.taken.extra",
                    "receipt.detail.taken.old_orders_standing.0",
                    "receipt.detail.taken.old_orders_gone",
                    "receipt.detail.line.ids.0",
                    "receipt.detail.will_be_retaken.order",
                ],
            ),
            (
                "hoi4_army_front.group_replaced",
                &[
                    "replaced.0.army",
                    "replaced.0.emptied.0.order",
                    "replaced.1.removed.0.kind",
                ],
            ),
            (
                "hoi4_army_front.army_cannot_reach",
                &[
                    "error.code",
                    "error.data.nearest_reachable_border_states.0.state_id",
                    "error.data.reach",
                ],
            ),
            (
                "hoi4_army_front.wider_than_asked",
                &[
                    "receipt.detail.wider_than_asked.span_states",
                    "receipt.detail.wider_than_asked.outside",
                    "receipt.detail.wider_than_asked.asked",
                ],
            ),
            (
                "hoi4_army_offensive",
                &[
                    "receipt.action.parent_chosen",
                    "receipt.action.objective_chosen",
                ],
            ),
            (
                "hoi4_army_offensive.army_group_not_army",
                &[
                    "error.code",
                    "error.data.army_group",
                    "error.data.armies.0",
                    "error.data.why",
                    "error.data.group_fronts",
                    "error.data.army_fronts.0.fronts",
                    "error.data.alternative.0.tool",
                    "error.data.alternative.1.state_id",
                    "error.data.alternative.1.candidates.0.controller",
                    "error.data.army_fronts.1.front_states.0.borders",
                ],
            ),
            (
                "hoi4_air_mission.events_open",
                &[
                    "error.code",
                    "error.data.blocked_by",
                    "error.data.events.0",
                    "error.data.transient",
                    "error.data.retry",
                    "error.data.answer_with",
                ],
            ),
            (
                "hoi4_army_offensive.army_has_no_front",
                &[
                    "error.code",
                    "error.data.army",
                    "error.data.alternative.0.tool",
                ],
            ),
            (
                "hoi4_air_mission",
                &[
                    "reach.region_id",
                    "reach.region_name",
                    "reach.in_range.0",
                    "reach.out_of_range.0",
                    "reach.wings.0.coverage",
                    "reach.wings.0.nearest_km",
                    "reach.rebase_to.0.state_id",
                    "reach.rebase_to.0.covers.0",
                    "receipt.status",
                    "wings_after.0.region_id",
                ],
            ),
            (
                "hoi4_air_mission.region_out_of_range",
                &[
                    "error.code",
                    "error.data.region_id",
                    "error.data.rebase_to.0.state_id",
                    "error.data.range_unknown",
                ],
            ),
        ];
        for (name, paths) in want {
            let v = answer_sample(name).unwrap_or_else(|| panic!("{name}: no sample"));
            assert!(v.get("sample_error").is_none(), "{name}: {v}");
            for p in *paths {
                assert!(has(&v, p), "{name}: no {p} in {v}");
            }
        }
        for name in ANSWER_SAMPLES {
            assert!(answer_sample(name).is_some_and(|v| v.is_object()), "{name}");
        }
        assert!(answer_sample("hoi4_nothing").is_none());
        let codes = [
            ("hoi4_army_front.army_cannot_reach", "army_cannot_reach"),
            (
                "hoi4_army_offensive.army_group_not_army",
                "army_group_not_army",
            ),
            (
                "hoi4_air_mission.region_out_of_range",
                "region_out_of_range",
            ),
        ];
        for (name, code) in codes {
            assert_eq!(
                answer_sample(name).unwrap()["error"]["code"],
                json!(code),
                "{name}"
            );
        }
        let why: Vec<Value> = answer_sample("hoi4_army_move.not_moved").unwrap()["receipt"]
            ["detail"]["not_moved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["why"].clone())
            .collect();
        assert_eq!(
            why,
            json!(["unplaced", "in_combat", "heading_elsewhere", "not_ordered"])
                .as_array()
                .unwrap()
                .clone()
        );
    }

    #[test]
    fn the_null_and_fallback_variants_say_null_not_zero() {
        let r = answer_sample("hoi4_reach").unwrap();
        let cut = &r["states"][0]["armies"][1];
        assert_eq!(cut["land_route"], json!(false));
        assert_eq!(cut["distance"], Value::Null);
        assert_eq!(r["states"][0]["armies"][0]["land_route"], json!(true));
        let w = answer_sample("hoi4_wars.unread").unwrap();
        assert!(w.to_string().contains("\"enemy_divisions\":null"), "{w}");
        let a = answer_sample("hoi4_armies.unread").unwrap();
        assert_eq!(a["division_orders"], Value::Null);
        let s = answer_sample("hoi4_supply.supply_unavailable").unwrap();
        assert_eq!(s["supply_available"], json!(false));
        assert_eq!(s["divisions"][0]["supply_percent"], Value::Null);
        let f = answer_sample("hoi4_army_state.fallback").unwrap();
        assert_eq!(f["full"], json!(true));
    }
}
