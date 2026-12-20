//! What each line builds and the factories its need asks: a switch to a researched design only
//! when it pays inside the horizon, no new line on an older tier, the mix follows a build-up.
use super::*;

/// The factories pool's picture: `mil` military factories, military lines (index, equipment,
/// factories, efficiency %, handle), the stock rows and (when given) the designs read.
fn pic(
    h: GameHour,
    mil: i64,
    lines: &[(i64, &str, i64, f64, u64)],
    rows: &Value,
    designs: Option<&Value>,
) -> Picture {
    let mut p = Picture {
        hour: h,
        ..Default::default()
    };
    p.extra.insert(
        crate::exec_core::extra_key("hoi4_economy", &json!({})),
        std::sync::Arc::new(json!({"factory_trigger_count": {"military": mil}})),
    );
    if let Some(dz) = designs {
        p.extra.insert(
            crate::exec_core::extra_key("hoi4_designs", &json!({"detail": true})),
            std::sync::Arc::new(dz.clone()),
        );
    }
    let body = json!({"lines": lines.iter().map(|l| json!({"entry_index": l.0, "equipment_id": l.1, "line_kind": "military",
        "line_handle": format!("0x{:016x}", l.4),
        "factory_counters": {"requested_factories_raw_signed": l.2}, "output": {"efficiency": l.3}})).collect::<Vec<_>>()});
    for (name, body) in [
        ("production", body),
        ("stockpile", json!({"equipment": rows})),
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
}

/// The install's rifles (common/units/equipment/infantry.txt): the 1936 rifle builds on line 0,
/// the 1939 rifle is researched; the defines keep 30% of a line on a parent<->child change.
fn rifles() -> Value {
    json!({"line_change": {"variant_pct": 90.0, "parent_pct": 30.0, "family_pct": 70.0, "archetype_pct": 20.0},
        "designs": [
            {"design_id": 1, "hull_or_chassis": "infantry_equipment_1", "archetype": "infantry_equipment", "parent_type": "infantry_equipment_0",
             "default_design": true, "obsolete": false, "production_lines": [{"line_handle": 16, "requested_factories": 12}],
             "stats": {"defense": 22.0, "breakthrough": 3.0, "soft_attack": 6.0, "hard_attack": 1.0, "ap_attack": 4.0, "build_cost_ic": 0.5}},
            {"design_id": 2, "hull_or_chassis": "infantry_equipment_2", "archetype": "infantry_equipment", "parent_type": "infantry_equipment_1",
             "default_design": true, "obsolete": false, "production_lines": [],
             "stats": {"defense": 28.0, "breakthrough": 4.0, "soft_attack": 9.0, "hard_attack": 1.5, "ap_attack": 5.0, "build_cost_ic": 0.58}}]})
}

/// The stream's 1939.05 lines: rifles of 1936 on 12 factories three years on. The switch keeps
/// 30% of the line and climbs back over the ramp: it pays over a long horizon, not before a war
/// 60 days out, and the hold row names the price.
#[test]
fn an_outdated_line_switches_when_it_pays_and_not_before() {
    let h = crate::plan_predicate::date_hour("1937.5.1").unwrap();
    let rows = json!([{"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 20000.0, "produced_per_day": 60.0, "factories": 12.0}]);
    let lines = [(0, "infantry_equipment_1", 12, 50.0, 16)];
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let ds = rifles();
    // a war declared in 60 days: the switch loses more output than the better rifle repays by then
    let soon = json!({"executor": {"core": true}, "diplomacy": [{"action": "declare", "target": "XXA", "expect": "1937.6.30"}],
        "production_rules": {"horizon_days": 365}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h, 12, &lines, &rows, Some(&ds)), &mem, &soon, &[], &[]);
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_design_set_production"),
        "{:?}",
        d.orders
    );
    let hold = d
        .records
        .iter()
        .find(|r| r["chose"]["id"] == "variants")
        .expect("a variants hold row");
    assert!(
        hold["rejected"]
            .to_string()
            .contains("infantry_equipment_2"),
        "{hold}"
    );
    // a 180-day horizon still does not repay it (0.83 of the output at 1.37x quality for 1.16x cost)
    let short = json!({"executor": {"core": true}, "production_rules": {"horizon_days": 180}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(
        &pic(h, 12, &lines, &rows, Some(&ds)),
        &mem,
        &short,
        &[],
        &[],
    );
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_design_set_production"),
        "{:?}",
        d.orders
    );
    // a year: it pays, one switch order, the price in the row
    let long = json!({"executor": {"core": true}, "production_rules": {"horizon_days": 365}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h, 12, &lines, &rows, Some(&ds)), &mem, &long, &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_design_set_production")
        .expect("a switch");
    assert_eq!(
        o.args,
        json!({"line": 0, "design": 2, "accept_progress_loss": true})
    );
    let r = d.records.iter().find(|r| r["kind"] == "choose").unwrap();
    assert_eq!(r["inputs"]["relation"], "parent", "{r}");
    assert!(
        (r["inputs"]["keep"].as_f64().unwrap() - 0.3).abs() < 1e-9,
        "{r}"
    );
    // read back: the line builds the new rifle -> an effect row, nothing sent again
    let mut after = rifles();
    after["designs"][0]["production_lines"] = json!([]);
    after["designs"][1]["production_lines"] =
        json!([{"line_handle": 16, "requested_factories": 12}]);
    let moved = [(0, "infantry_equipment_2", 12, 15.0, 16)];
    let d = lane.decide(
        &pic(h + DAY + 1, 12, &moved, &rows, Some(&after)),
        &mem,
        &long,
        &[],
        &[],
    );
    assert!(
        d.records.iter().any(|r| r["kind"] == "effect"),
        "{:?}",
        d.records
    );
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_design_set_production"),
        "{:?}",
        d.orders
    );
}

/// A refused switch holds that pair with its cause and is never sent again unchanged.
#[test]
fn a_refused_switch_is_held_with_its_cause() {
    let h = crate::plan_predicate::date_hour("1937.5.1").unwrap();
    let rows = json!([{"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 20000.0, "produced_per_day": 60.0, "factories": 12.0}]);
    let lines = [(0, "infantry_equipment_1", 12, 50.0, 16)];
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let long = json!({"executor": {"core": true}, "production_rules": {"horizon_days": 365}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(
        &pic(h, 12, &lines, &rows, Some(&rifles())),
        &mem,
        &long,
        &[],
        &[],
    );
    let id = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_design_set_production")
        .unwrap()
        .id
        .clone();
    let refused = Outcome {
        id,
        lane: "factories",
        tool: "hoi4_design_set_production".into(),
        hour: h + 1,
        result: Result_::Refused("design_wrong_type: not in the family".into()),
    };
    let d = lane.decide(
        &pic(h + 2, 12, &lines, &rows, Some(&rifles())),
        &mem,
        &long,
        &[refused],
        &[],
    );
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_design_set_production"),
        "{:?}",
        d.orders
    );
    assert!(
        d.records.iter().any(|r| r["kind"] == "hold"
            && r["why"]
                .as_str()
                .unwrap_or("")
                .contains("design_wrong_type")),
        "{:?}",
        d.records
    );
}

/// A new line never takes the interwar chassis while a newer researched one of its kind exists;
/// the order names the newer design and its type.
#[test]
fn no_new_line_on_an_obsolete_item() {
    let ds = json!({"line_change": {"parent_pct": 30.0},
        "designs": [
            {"design_id": 10, "hull_or_chassis": "medium_tank_chassis_0", "archetype": "medium_tank_chassis", "default_design": true,
             "obsolete": false, "production_lines": [], "stats": {"soft_attack": 8.0, "hard_attack": 4.0, "build_cost_ic": 3.5}},
            {"design_id": 11, "hull_or_chassis": "medium_tank_chassis_1", "archetype": "medium_tank_chassis", "parent_type": "medium_tank_chassis_0",
             "default_design": true, "obsolete": false, "production_lines": [], "stats": {"soft_attack": 10.0, "hard_attack": 6.0, "build_cost_ic": 3.75}}]});
    assert_eq!(new_line_design(&ds, "medium_tank_chassis"), Some(11));
    assert_eq!(
        newer_exists(&ds, "medium_tank_chassis_0").as_deref(),
        Some("medium_tank_chassis_1")
    );
    let h = crate::plan_predicate::date_hour("1938.3.1").unwrap();
    let rows = json!([{"archetype": "medium_tank_chassis", "fielded_short": 120.0, "stockpile": 0.0, "produced_per_day": 0.0, "factories": 0.0}]);
    let mem: std::collections::BTreeMap<String, Value> = Default::default();
    let plan = json!({"executor": {"core": true}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h, 6, &[], &rows, Some(&ds)), &mem, &plan, &[], &[]);
    let add = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_production_add")
        .expect("a new line");
    assert_eq!(add.args["design"], 11, "{:?}", add.args);
    assert_eq!(
        add.args["equipment"], "medium_tank_chassis_1",
        "{:?}",
        add.args
    );
}

/// The plan's armoured build-up: the force goal wants 400 medium chassis in 120 days, one factory
/// makes them; the support line holds 25 factories no need asks for. The surplus moves to the
/// tanks and the daily line_mix row names the over-build.
#[test]
fn the_mix_follows_a_planned_armoured_build_up() {
    let h = crate::plan_predicate::date_hour("1938.9.1").unwrap();
    let rows = json!([
        {"archetype": "support_equipment", "fielded_short": 0.0, "stockpile": 3000.0, "produced_per_day": 25.0, "factories": 25.0},
        {"archetype": "medium_tank_chassis", "fielded_short": 0.0, "stockpile": 0.0, "produced_per_day": 1.0, "factories": 1.0}]);
    let lines = [
        (0, "support_equipment_1", 25, 60.0, 1),
        (1, "medium_tank_chassis_1", 1, 30.0, 2),
    ];
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    mem.insert(
        TRAINING_DRAW.into(),
        json!({"draw": {}, "goal": {"need": {"medium_tank_chassis": 400.0}, "days": 120.0,
        "goal": 10, "short": 10, "template": "armoured"}}),
    );
    let plan = json!({"executor": {"core": true}});
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&pic(h, 26, &lines, &rows, None), &mem, &plan, &[], &[]);
    let sent: Vec<Value> = d.orders.iter().map(|o| o.args.clone()).collect();
    assert_eq!(sent.len(), 2, "{:?} {:?}", sent, d.records);
    assert_eq!(sent[0]["line"], 0, "{sent:?}");
    assert!(sent[0]["factories"].as_i64().unwrap() < 25, "{sent:?}");
    assert_eq!(sent[1]["line"], 1, "{sent:?}");
    assert!(sent[1]["factories"].as_i64().unwrap() > 1, "{sent:?}");
    let mix = d
        .records
        .iter()
        .find(|r| r["kind"] == "line_mix")
        .expect("a line_mix row");
    let support = &mix["lines"][0];
    assert_eq!(support["over_build"], 25.0, "{mix}");
    assert!(
        mix["lines"][1]["over_build"].as_f64().unwrap() < 0.0,
        "{mix}"
    );
    assert_eq!(
        mix["lines"][0]["newer_researched"], "UNKNOWN:designs",
        "{mix}"
    );
}

/// The live stream (bundle5, 22:17): hoi4_design_set_production to a design the game marks invalid
/// (design_invalid: it lacks required modules) was sent 56 times, every 12-15 game hours, each
/// refused: the hold was dropped whenever the production counter moved. Now: one order, the
/// refusal holds that pair until the designs change, across hours and a core restart; the invalid
/// design is never a candidate again; the same refusal a second time is a fault row.
#[test]
fn a_design_the_game_marks_invalid_is_sent_once_then_held() {
    let h = crate::plan_predicate::date_hour("1937.5.1").unwrap();
    let rows = json!([{"archetype": "infantry_equipment", "fielded_short": 0.0, "stockpile": 20000.0, "produced_per_day": 60.0, "factories": 12.0}]);
    let lines = [(17, "infantry_equipment_1", 12, 50.0, 16)];
    let long = json!({"executor": {"core": true}, "production_rules": {"horizon_days": 365}});
    let mut mem: std::collections::BTreeMap<String, Value> = Default::default();
    let at = |hour: GameHour, counter: u64| {
        let mut p = pic(hour, 12, &lines, &rows, Some(&rifles()));
        p.sections.get_mut("production").unwrap().counter = counter;
        p
    };
    let mut lane = FactoriesLane::default();
    let d = lane.decide(&at(h, 1), &mem, &long, &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.tool == "hoi4_design_set_production")
        .expect("one switch");
    assert_eq!(o.args["design"], 2);
    let refusal = |hour: GameHour| {
        Outcome { id: format!("run:{hour}:{}", o.id), lane: "factories", tool: "hoi4_design_set_production".into(), hour,
        result: Result_::Refused("design_invalid: The game marks design 2 invalid (it lacks required modules, e.g. a battery)".into()) }
    };
    let d = lane.decide(&at(h + 3, 2), &mem, &long, &[refusal(h + 2)], &[]);
    assert!(
        d.records
            .iter()
            .any(|r| r["kind"] == "hold"
                && r["why"].as_str().unwrap_or("").contains("design_invalid")),
        "{:?}",
        d.records
    );
    for w in d.writes {
        mem.insert(w.key, w.value);
    }
    assert!(mem.contains_key(VARIANT_HOLDS));
    // two game days of hours, the production counter moving every hour: nothing sent again
    let mut sent = 0;
    for i in 0..48u64 {
        let d = lane.decide(&at(h + 4 + i as GameHour, 3 + i), &mem, &long, &[], &[]);
        sent += d
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_design_set_production")
            .count();
    }
    assert_eq!(sent, 0);
    // a core restart: the lane is rebuilt from the memory row, still nothing
    let mut fresh = FactoriesLane::default();
    let d = fresh.decide(&at(h + 60, 99), &mem, &long, &[], &[]);
    assert!(
        d.orders
            .iter()
            .all(|o| o.tool != "hoi4_design_set_production"),
        "{:?}",
        d.orders
    );
    // the same refusal again (an order still in flight) is a fault row
    let d = lane.decide(&at(h + 61, 100), &mem, &long, &[refusal(h + 61)], &[]);
    assert!(
        d.records
            .iter()
            .any(|r| r["fault"] == "variant_switch_refused_again"),
        "{:?}",
        d.records
    );
    // the invalid design is no candidate for a new line either
    let mut ds = rifles();
    mark_invalid(&mut ds, &[2].into_iter().collect());
    assert_eq!(new_line_design(&ds, "infantry_equipment"), Some(1));
}
