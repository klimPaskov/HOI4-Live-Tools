//! The factories pool's one line rule: every idle military factory placed, production rows as
//! prior needs, moves priced by the efficiency they lose (no flips).
use super::*;

/// A picture of the factories pool: `mil` military factories, military `lines` (index,
/// equipment, factories, efficiency %) and the stock rows, at production counter `counter`.
fn factories_pic(
    h: GameHour,
    counter: u64,
    mil: i64,
    lines: &[(i64, &str, i64, f64)],
    rows: &Value,
) -> Picture {
    let mut p = Picture {
        hour: h,
        ..Default::default()
    };
    p.extra.insert(
        crate::exec_core::extra_key("hoi4_economy", &json!({})),
        std::sync::Arc::new(json!({"factory_trigger_count": {"military": mil}})),
    );
    let body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
        "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
    for (name, body) in [
        ("production", body),
        ("stockpile", json!({"equipment": rows})),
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
}

/// The full rehearsal's 1943.04 picture: 45 military factories, 7 on lines, while the rifles the
/// divisions lack were short. Every idle factory is placed in one decision, no line is lowered.
#[test]
fn every_idle_military_factory_is_placed_and_no_line_is_lowered() {
    let h = crate::plan_predicate::date_hour("1943.4.17").unwrap();
    let plan = json!({"executor": {"core": true}, "production": [{"equipment": "support_equipment_1", "factories": 9, "from": "1936.1.1"}]});
    let rows = json!([
        {"archetype": "infantry_equipment", "fielded_short": 2000.0, "stockpile": 0.0, "produced_per_day": 8.0, "factories": 4.0},
        {"archetype": "support_equipment", "fielded_short": 0.0, "stockpile": 9000.0, "produced_per_day": 3.0, "factories": 3.0}]);
    let lines = [
        (0, "infantry_equipment_1", 4, 50.0),
        (1, "support_equipment_1", 3, 60.0),
    ];
    let mut lane = FactoriesLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &factories_pic(h, 1, 45, &lines, &rows),
        &mem,
        &plan,
        &[],
        &[],
    );
    let added: i64 = d
        .orders
        .iter()
        .map(|o| {
            let before = lines
                .iter()
                .find(|l| json!(l.0) == o.args["line"])
                .map_or(0, |l| l.2);
            o.args["factories"].as_i64().unwrap() - before
        })
        .sum();
    assert_eq!(added, 38, "{:?}", d.orders);
    assert!(
        d.orders.iter().all(|o| o.tool != "hoi4_production_remove"),
        "{:?}",
        d.orders
    );
    // the rifles the divisions lack come before the support row's prior
    assert_eq!(
        d.orders[0].args["equipment"], "infantry_equipment_1",
        "{:?}",
        d.orders
    );
    let r = d.records.iter().find(|r| r["kind"] == "choose").unwrap();
    assert!(
        r["rejected"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == "support_equipment"),
        "{r}"
    );
}

/// A production row is a prior need capped at its gap; the rest goes on, no factory stays free.
#[test]
fn a_production_row_asks_its_gap_and_the_rest_is_placed() {
    let h = crate::plan_predicate::date_hour("1937.3.1").unwrap();
    let plan = json!({"executor": {"core": true}, "production": [
        {"equipment": "artillery_equipment_1", "factories": 6, "from": "1936.1.1"},
        {"equipment": "anti_air_equipment_1", "factories": 4, "from": "1939.1.1"},
        {"equipment": "convoy_1", "remove": true}]});
    let rows = json!([{"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 9000.0, "produced_per_day": 8.0, "factories": 4.0}]);
    let lines = [(0, "infantry_equipment_1", 4, 50.0)];
    let mut lane = FactoriesLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &factories_pic(h, 1, 20, &lines, &rows),
        &mem,
        &plan,
        &[],
        &[],
    );
    let sent: Vec<(String, Value)> = d
        .orders
        .iter()
        .map(|o| (o.tool.clone(), o.args.clone()))
        .collect();
    assert_eq!(
        sent,
        vec![
            (
                "hoi4_production_add".to_string(),
                json!({"equipment": "artillery_equipment", "factories": 6})
            ),
            (
                "hoi4_production_set".to_string(),
                json!({"line": 0, "equipment": "infantry_equipment_1", "factories": 14})
            ),
        ],
        "{:?}",
        d.records
    );
}

/// The rehearsal's support line went 9 -> 0 86 times between two rules. One rule now: with no
/// factory idle, factories move off an overstocked line only when the move pays its efficiency
/// loss, and a line that just received factories gives none back inside its ramp.
#[test]
fn a_move_pays_its_efficiency_loss_and_never_flips_back() {
    let plan = json!({"executor": {"core": true}});
    let (pays, gain, loss) = move_pays(&plan, 12, 0.6, Some(0.5), Some(2000.0));
    assert!(
        pays && (loss - 90.0).abs() < 1e-9 && (gain - 2000.0).abs() < 1e-9,
        "{gain} {loss}"
    );
    // a small lack does not pay a ramp from a high efficiency to a new line
    assert!(!move_pays(&plan, 10, 0.8, None, Some(300.0)).0);
    let strict = json!({"production_rules": {"move_margin": 100.0}});
    assert!(!move_pays(&strict, 12, 0.6, Some(0.5), Some(2000.0)).0);

    let h = crate::plan_predicate::date_hour("1941.8.11").unwrap();
    let rows = json!([
        {"archetype": "infantry_equipment", "fielded_short": 4000.0, "stockpile": 0.0, "produced_per_day": 40.0, "factories": 20.0},
        {"archetype": "support_equipment", "fielded_short": 0.0, "stockpile": 10000.0, "produced_per_day": 25.0, "factories": 25.0}]);
    let lines = [
        (0, "infantry_equipment_1", 20, 50.0),
        (1, "support_equipment_1", 25, 60.0),
    ];
    let mut lane = FactoriesLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &factories_pic(h, 1, 45, &lines, &rows),
        &mem,
        &plan,
        &[],
        &[],
    );
    let sent: Vec<Value> = d.orders.iter().map(|o| o.args.clone()).collect();
    assert_eq!(
        sent,
        vec![
            json!({"line": 1, "equipment": "support_equipment_1", "factories": 13}),
            json!({"line": 0, "equipment": "infantry_equipment_1", "factories": 32})
        ],
        "{:?}",
        d.records
    );
    let r = d.records.iter().find(|r| r["kind"] == "choose").unwrap();
    assert!(r["chose"]["value"].as_f64().unwrap() > 0.0, "{r}");
    // the same lines judged again: nothing
    assert!(lane
        .decide(
            &factories_pic(h + 1, 1, 45, &lines, &rows),
            &mem,
            &plan,
            &[],
            &[]
        )
        .orders
        .is_empty());
    // the war turns: support now lacks, rifles overstock; the rifle line received factories inside
    // its ramp, so it gives none back (no flip)
    let after = [
        (0, "infantry_equipment_1", 32, 30.0),
        (1, "support_equipment_1", 13, 60.0),
    ];
    let turned = json!([
        {"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 50000.0, "produced_per_day": 64.0, "factories": 32.0},
        {"archetype": "support_equipment", "fielded_short": 500.0, "stockpile": 0.0, "produced_per_day": 13.0, "factories": 13.0}]);
    let d = lane.decide(
        &factories_pic(h + 10 * DAY, 2, 45, &after, &turned),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(d.orders.is_empty(), "{:?}", d.orders);
    let hold = d.records.iter().find(|r| r["kind"] == "hold").unwrap();
    assert!(
        hold["rejected"].to_string().contains("inside its ramp"),
        "{hold}"
    );
}

/// campaign39 (1939.09 -> 1940.05): the light tank line went 5 -> 82 factories while its output
/// fell 2.8 -> 2.46 a day (steel and chromium short), and the target stayed the light tanks. A
/// raise is judged by what it added: flat output caps the line with its cause, the factories it
/// was given go back to the next need.
#[test]
fn a_raise_that_adds_no_output_is_capped_and_gives_back() {
    let h = crate::plan_predicate::date_hour("1939.9.1").unwrap();
    let plan = json!({"executor": {"core": true}});
    let rows = json!([
        {"archetype": "light_tank_chassis", "fielded_short": 500.0, "stockpile": 0.0, "produced_per_day": 2.8, "factories": 5.0},
        {"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 139402.0, "produced_per_day": 49.0, "factories": 19.0}]);
    let lines = [
        (0, "light_tank_chassis_2", 5, 50.0),
        (1, "infantry_equipment_1", 19, 60.0),
    ];
    let mut lane = FactoriesLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &factories_pic(h, 1, 101, &lines, &rows),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders
            .iter()
            .any(|o| o.args["line"] == 0 && o.args["factories"] == 82),
        "{:?}",
        d.orders
    );
    // two days later: 82 factories make 2.46 a day, steel and chromium read short; artillery lacks
    let after = [
        (0, "light_tank_chassis_2", 82, 12.0),
        (1, "infantry_equipment_1", 19, 60.0),
        (2, "artillery_equipment_1", 12, 50.0),
    ];
    let rows = json!([
        {"archetype": "light_tank_chassis", "fielded_short": 500.0, "stockpile": 0.0, "produced_per_day": 2.46, "factories": 82.0},
        {"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 139402.0, "produced_per_day": 49.0, "factories": 19.0},
        {"archetype": "artillery_equipment", "fielded_short": 300.0, "stockpile": 0.0, "produced_per_day": 3.0, "factories": 12.0}]);
    let mut p = factories_pic(h + 2 * DAY, 2, 113, &after, &rows);
    p.extra.insert(crate::exec_core::extra_key("hoi4_resources", &json!({})), std::sync::Arc::new(json!({"resources": {
        "steel": {"shortage": {"short": true}}, "chromium": {"shortage": {"short": true}}, "oil": {"shortage": {"short": false}}}})));
    let d = lane.decide(&p, &mem, &plan, &[], &[]);
    let f = d
        .records
        .iter()
        .find(|r| r["fault"] == "line_output_flat")
        .unwrap_or_else(|| panic!("{:?}", d.records));
    assert_eq!(f["chose"]["id"], "light_tank_chassis", "{f}");
    assert!(
        f["why"]
            .as_str()
            .unwrap()
            .contains("resource shortage: chromium, steel"),
        "{f}"
    );
    assert_eq!(f["inputs"]["before"]["factories"], 5.0, "{f}");
    let sent: Vec<Value> = d.orders.iter().map(|o| o.args.clone()).collect();
    assert_eq!(sent.len(), 2, "{sent:?} {:?}", d.records);
    assert!(
        sent[0]["line"] == 0 && sent[0]["factories"].as_i64().unwrap() < 82,
        "{sent:?}"
    );
    assert!(
        sent[1]["line"] == 2 && sent[1]["factories"].as_i64().unwrap() > 12,
        "{sent:?}"
    );
    // the cause cleared (no resource short): the cap lifts
    let mut p = factories_pic(h + 4 * DAY, 3, 113, &after, &rows);
    p.extra.insert(
        crate::exec_core::extra_key("hoi4_resources", &json!({})),
        std::sync::Arc::new(json!({"resources": {
        "steel": {"shortage": {"short": false}}, "chromium": {"shortage": {"short": false}}}})),
    );
    let d = lane.decide(&p, &mem, &plan, &[], &[]);
    assert!(
        d.records.iter().any(|r| r["why"]
            .as_str()
            .is_some_and(|w| w.contains("the cap is lifted"))),
        "{:?}",
        d.records
    );
}

/// campaign39: fighters 1 -> 0 factories while the plan's rows asked 16 (1939.9.1) and 21
/// (1940.5.10); the oldest row (3, 1936.07.01) was the one kept and rank-2 rows never moved a
/// factory. The newest due row asks, and with nothing lacking now it is a move target.
#[test]
fn the_newest_due_production_row_moves_factories_when_nothing_lacks() {
    let plan = json!({"executor": {"core": true}, "production": [
        {"equipment": "small_plane_airframe_1", "factories": 3, "from": "1936.07.01"},
        {"equipment": "small_plane_airframe_1", "factories": 16, "from": "1939.9.1"},
        {"equipment": "small_plane_airframe_1", "factories": 21, "from": "1940.5.10"}]});
    let lines = [
        (0, "infantry_equipment_1", 19, 80.0),
        (1, "small_plane_airframe_1", 1, 50.0),
    ];
    let h = crate::plan_predicate::date_hour("1939.11.28").unwrap();
    let owned: Vec<(i64, String, i64, f64)> = lines
        .iter()
        .map(|l| (l.0, l.1.to_string(), l.2, l.3))
        .collect();
    let asks = row_needs(&plan, h, &owned, &[]);
    assert_eq!(
        asks.iter().map(|n| n.want).collect::<Vec<_>>(),
        vec![Some(15)]
    );
    let later = row_needs(
        &plan,
        crate::plan_predicate::date_hour("1940.6.1").unwrap(),
        &owned,
        &[],
    );
    assert_eq!(later[0].want, Some(20));
    let rows = json!([
        {"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 139402.0, "produced_per_day": 49.0, "factories": 19.0, "net_per_day": 0.0},
        {"archetype": "small_plane_airframe", "fielded_short": 0.0, "stockpile": 40.0, "produced_per_day": 0.5, "factories": 1.0}]);
    let mut lane = FactoriesLane::default();
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let d = lane.decide(
        &factories_pic(h, 1, 20, &lines, &rows),
        &mem,
        &plan,
        &[],
        &[],
    );
    let sent: Vec<Value> = d.orders.iter().map(|o| o.args.clone()).collect();
    assert_eq!(
        sent,
        vec![
            json!({"line": 0, "equipment": "infantry_equipment_1", "factories": 4}),
            json!({"line": 1, "equipment": "small_plane_airframe_1", "factories": 16})
        ],
        "{:?}",
        d.records
    );
}
