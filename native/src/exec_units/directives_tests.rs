use super::*;
use crate::exec_units::front::{Coverage, Front, Relation, Segment};
use crate::exec_units::odds::Odds;
use crate::exec_units::ops::Axis;

fn seg(tag: &str, own_state: u32, attack: f64, defend: f64) -> Segment {
    let o = |p: f64| Odds {
        p,
        ratio: 1.0,
        route: "test",
    };
    Segment {
        key: format!("{own_state}:{tag}"),
        own_state,
        tag: tag.into(),
        relation: Relation::War,
        enemy_states: vec![own_state + 100],
        own_provinces: vec![],
        enemy_provinces: vec![],
        rear: None,
        frontage: 2.0,
        own: vec![0, 1],
        own_value: 2.0,
        enemy: Some(2.0),
        enemy_seen: Some(2.0),
        enemy_attack: Some(2.0),
        terrain: 0.0,
        river: 0.0,
        enemy_forts: 0.0,
        own_forts: 0.0,
        own_supply: None,
        enemy_supply: None,
        air_share: None,
        weather: 0.0,
        planning: 0.2,
        plan_stands: false,
        offensive_moving: false,
        enemy_pinned: 0.0,
        relief_days: None,
        need_by_time: None,
        attack: o(attack),
        attack_mean: o(attack),
        defend: o(defend),
        need: 2,
        need_if_war: 2,
        need_by_odds: 2,
        need_by_odds_seen: 2,
        need_by_odds_worst: 2,
        enemy_worst: None,
        enemy_expected: None,
        own_terrain: 0.0,
        coverage: Coverage::Held,
        value: 1.0,
        battles: vec![],
    }
}

fn model(tag: &str, attack: f64) -> FrontModel {
    let mut m = FrontModel::default();
    m.segments.push(seg(tag, 1, attack, 0.8));
    m.fronts.push(Front {
        tag: tag.into(),
        relation: Relation::War,
        segments: vec![0],
    });
    m
}

fn world(at_war: &[&str], hour: GameHour) -> World {
    World {
        hour,
        player: Some("OWN".into()),
        enemies: at_war.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

fn op(enemy: &str, hour: GameHour) -> Operation {
    let axes = vec![Axis {
        group: None,
        armies: vec!["a1".into()],
        from_states: vec![1],
        objectives: vec![101, 102, 103],
    }];
    Operation::new(&format!("op_{enemy}"), vec![enemy.into()], axes, hour)
}

fn acks(rows: &[Value]) -> Vec<&Value> {
    rows.iter()
        .filter(|r| r["kind"] == "directive_ack" || r["kind"] == "directive_overruled")
        .map(|r| &r["ack"])
        .collect()
}

#[test]
fn dates_round_trip_and_match_the_planner_day() {
    let h = hour_of_date("1939.9.1").unwrap();
    assert_eq!(date_of_hour(h), (1939, 9, 1));
    assert_eq!(hour_of_date("date >= 1939.9.1"), Some(h));
    // python: datetime.date(1939, 9, 1).toordinal() - 1
    assert_eq!(planner_day(h), 708_082);
    assert_eq!(planner_day(hour_of_date("1936.1.1").unwrap()), 706_743);
}

#[test]
fn conditions_decide_which_directives_are_in_force() {
    let h = hour_of_date("1939.6.1").unwrap();
    let w = world(&["ENE"], h);
    let plan = json!({"strategy": {"directives": [
        {"id": "a", "kind": "posture", "posture": "hold", "enemy": "ENE", "when": "at_war_with:ENE"},
        {"id": "b", "kind": "posture", "posture": "attack", "enemy": "ENE", "until": "date >= 1939.1.1"},
        {"id": "c", "kind": "reserve", "share": 0.3, "unless": {"not": "at_war_with:ENE"}},
        {"id": "d", "kind": "reserve", "share": 0.5, "when": "some_unknown_atom > 3"}
    ]}});
    let d = Directives::from_plan(&plan, &w, h);
    let active: Vec<&str> = d
        .list
        .iter()
        .filter(|x| x.active)
        .map(|x| x.id.as_str())
        .collect();
    assert_eq!(active, vec!["a", "c", "d"], "{:?}", d.list);
    assert_eq!(d.posture("ENE").unwrap().posture, "hold");
    assert_eq!(d.reserve_share(), Some(0.5));
}

#[test]
fn the_judge_follows_the_prior_within_the_margin_and_overrules_past_it() {
    assert_eq!(judge(0.65, 0.7, 0.15, 1.0), Verdict::Applied);
    assert!(matches!(judge(0.65, 0.55, 0.15, 1.0), Verdict::Adapted(_)));
    assert!(matches!(
        judge(0.65, 0.40, 0.15, 1.0),
        Verdict::Overruled(_)
    ));
    // a lighter weight tolerates less
    assert!(matches!(
        judge(0.65, 0.55, 0.15, 0.5),
        Verdict::Overruled(_)
    ));
}

#[test]
fn an_attack_prior_against_low_odds_is_overruled_with_both_values() {
    let h = hour_of_date("1940.5.10").unwrap();
    let w = world(&["ENE"], h);
    let m = model("ENE", 0.3);
    let mut ops = [op("ENE", h)];
    let plan = json!({"strategy": {"directives": [{"id": "west", "kind": "operation", "enemy": "ENE", "shape": "broad", "intent": "push"}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut ops,
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    let a = acks(&out);
    assert_eq!(a.len(), 1, "{out:?}");
    assert_eq!(a[0]["status"], "overruled");
    assert_eq!(a[0]["values"]["attack_odds"], json!(0.3));
    assert_eq!(a[0]["values"]["line"], json!(0.65));
    assert_eq!(a[0]["alternative"]["chosen"], "wait in Prepare");
    assert!(s.waits("op_ENE"));
    // the same outcome next hour is not said again
    let mut out2 = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut ops,
        &Picture::default(),
        h + 1,
        0.65,
        &mut out2,
    );
    assert!(acks(&out2).is_empty());
}

#[test]
fn an_operation_prior_with_good_odds_sets_shape_objectives_and_not_before() {
    let h = hour_of_date("1940.5.1").unwrap();
    let w = world(&["ENE"], h);
    let m = model("ENE", 0.8);
    let mut ops = [op("ENE", h)];
    let plan = json!({"strategy": {"directives": [{"id": "west", "kind": "operation", "enemy": "ENE", "shape": "broad",
        "objectives": [103, 999], "not_before": "1940.5.10"}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut ops,
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    assert_eq!(ops[0].method, "broad");
    assert_eq!(ops[0].axes[0].objectives, vec![103, 101, 102]);
    assert!(s.waits("op_ENE"));
    let a = acks(&out);
    assert_eq!(a[0]["status"], "applied", "{a:?}");
    assert!(a[0]["why"].as_str().unwrap().contains("1940.5.10"));
    // past not_before nothing holds it
    let later = hour_of_date("1940.5.11").unwrap();
    s.hour(
        &plan,
        &world(&["ENE"], later),
        &m,
        &mut ops,
        &Picture::default(),
        later,
        0.65,
        &mut out,
    );
    assert!(!s.waits("op_ENE"));
}

#[test]
fn concentration_and_reserve_reach_the_allocator() {
    let h = hour_of_date("1940.5.1").unwrap();
    let w = world(&["ENE"], h);
    let m = model("ENE", 0.8);
    let plan = json!({"strategy": {"directives": [
        {"id": "c", "kind": "concentration", "target": "ENE", "of": ["divisions", "air"]},
        {"id": "r", "kind": "reserve", "share": 0.25}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut [],
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    let mut ap = crate::exec_units::alloc::AllocParams::default();
    s.alloc(&mut ap);
    assert!(ap.focus.contains("ENE"));
    assert_eq!(ap.reserve_share, 0.25);
    let a = acks(&out);
    let c = a.iter().find(|x| x["id"] == "c").unwrap();
    assert_eq!(c["status"], "adapted");
    assert!(c["lacks"].as_str().unwrap().contains("air"));
    assert_eq!(
        a.iter().find(|x| x["id"] == "r").unwrap()["status"],
        "applied"
    );
}

#[test]
fn posture_hold_and_withdraw_hold_operations_and_withdraw_says_what_it_lacks() {
    let h = hour_of_date("1940.5.1").unwrap();
    let w = world(&["ENE", "TWO"], h);
    let mut m = model("ENE", 0.8);
    m.segments.push(seg("TWO", 2, 0.8, 0.8));
    m.fronts.push(Front {
        tag: "TWO".into(),
        relation: Relation::War,
        segments: vec![1],
    });
    let mut ops = [op("ENE", h), op("TWO", h)];
    let plan = json!({"strategy": {"directives": [
        {"id": "h", "kind": "posture", "posture": "hold", "enemy": "ENE"},
        {"id": "x", "kind": "posture", "posture": "withdraw", "enemy": "TWO", "line": [5, 6]}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut ops,
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    assert!(s.waits("op_ENE") && s.waits("op_TWO"));
    let a = acks(&out);
    assert_eq!(
        a.iter().find(|x| x["id"] == "h").unwrap()["status"],
        "applied"
    );
    let x = a.iter().find(|x| x["id"] == "x").unwrap();
    assert_eq!(x["status"], "cannot_express");
    assert!(x["lacks"].as_str().unwrap().contains("fall-back line"));
}

#[test]
fn queries_are_answered_once_and_unknown_kinds_say_cannot_express() {
    let h = hour_of_date("1940.5.1").unwrap();
    let w = world(&["ENE"], h);
    let m = model("ENE", 0.7);
    let plan = json!({"strategy": {"queries": [
        {"id": "q1", "kind": "query", "ask": "odds", "subject": "ENE", "asked": "1940.4.30"},
        {"id": "q2", "kind": "query", "ask": "compare_shapes", "subject": "ENE"},
        {"id": "q3", "kind": "query", "ask": "weather_forecast"},
        {"id": "q4", "kind": "query", "ask": "landing_needs", "subject": 7}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut [],
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    let ans: Vec<&Value> = out
        .iter()
        .filter(|r| r["kind"] == "query_answer")
        .map(|r| &r["answer"])
        .collect();
    assert_eq!(ans.len(), 4);
    assert_eq!(ans[0]["answer"], "answered");
    assert_eq!(ans[0]["values"][0]["attack_odds"], json!(0.7));
    assert_eq!(ans[1]["answer"], "cannot_express: shape evaluator absent");
    assert!(ans[2]["answer"]
        .as_str()
        .unwrap()
        .starts_with("cannot_express"));
    assert!(ans[3]["answer"]
        .as_str()
        .unwrap()
        .starts_with("cannot_express"));
    let mut again = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut [],
        &Picture::default(),
        h + 1,
        0.65,
        &mut again,
    );
    assert!(!again.iter().any(|r| r["kind"] == "query_answer"));
}

#[test]
fn the_picture_carries_fronts_operations_and_surrender() {
    let h = hour_of_date("1940.5.1").unwrap();
    let mut w = world(&["ENE"], h);
    w.surrender.insert("ENE".into(), (0.4, 0.8));
    let mut m = model("ENE", 0.7);
    m.segments.push(seg("NEI", 2, 0.6, 0.9));
    m.fronts.push(Front {
        tag: "NEI".into(),
        relation: Relation::Peace,
        segments: vec![1],
    });
    let ops = [op("ENE", h)];
    let plan = json!({"diplomacy": [{"action": "declare", "target": "NEI"}, {"action": "declare", "target": "FAR"}]});
    let p = picture(&w, &m, &ops, &Picture::default(), &plan, h);
    let pic = &p["picture"];
    assert_eq!(pic["fronts"][0]["enemy"], "ENE");
    assert_eq!(pic["fronts"][0]["attack_odds"], json!(0.7));
    assert_eq!(pic["operations"][0]["phase"], "Prepare");
    assert_eq!(pic["enemy_surrender"]["ENE"]["progress"], json!(0.4));
    assert_eq!(pic["enemies"], json!(["ENE"]));
    // a planned target before the war: its border's force, odds and our fill
    let nei = pic["fronts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["enemy"] == "NEI")
        .unwrap();
    assert_eq!(nei["declare_planned"], json!(true));
    assert_eq!(nei["at_war"], json!(false));
    assert_eq!(nei["attack_odds"], json!(0.6));
    assert_eq!(nei["own"], json!(2));
    let far = pic["fronts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["enemy"] == "FAR")
        .unwrap();
    assert_eq!(far["border"], json!(false));
}

/// Writes the shared fixture tests/fixtures/strategy_acks/ (RUN/full/decision_record.jsonl's
/// layout) through `mirror`, the way the core writes it; tests/test_strategy_runtime_acks.py
/// reads it with strategic.py. The fixture is checked in: this test keeps it in step.
#[test]
fn mirror_writes_the_files_the_planner_reads() {
    let h = hour_of_date("1940.5.10").unwrap();
    let w = world(&["ENE"], h);
    let m = model("ENE", 0.3);
    let mut ops = [op("ENE", h)];
    let plan = json!({"strategy": {"directives": [
        {"id": "west", "kind": "operation", "enemy": "ENE", "shape": "broad", "intent": "push"},
        {"id": "r", "kind": "reserve", "share": 0.2}],
        "queries": [{"id": "q1", "kind": "query", "ask": "odds", "subject": "ENE"}]}});
    let mut s = Steer::default();
    let mut out = Vec::new();
    s.hour(
        &plan,
        &w,
        &m,
        &mut ops,
        &Picture::default(),
        h,
        0.65,
        &mut out,
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("strategy_acks");
    let strat = root.join("planner").join("strategy");
    let _ = std::fs::remove_dir_all(&strat);
    std::fs::create_dir_all(root.join("full")).unwrap();
    mirror(&root.join("full").join("decision_record.jsonl"), &out);
    let acks = std::fs::read_to_string(strat.join("acks.jsonl")).unwrap();
    assert_eq!(acks.lines().count(), 2, "{acks}");
    assert!(acks.contains("\"status\":\"overruled\""));
    assert!(std::fs::read_to_string(strat.join("answers.jsonl"))
        .unwrap()
        .contains("\"query\":\"q1\""));
    assert!(std::fs::read_to_string(strat.join("picture.json"))
        .unwrap()
        .contains("\"fronts\""));
    // a record at RUN/decision_record.jsonl (the executor's layout) mirrors into RUN itself
    let flat = std::env::temp_dir().join(format!("directives_mirror_flat_{}", std::process::id()));
    std::fs::create_dir_all(&flat).unwrap();
    mirror(&flat.join("decision_record.jsonl"), &out);
    assert!(flat
        .join("planner")
        .join("strategy")
        .join("acks.jsonl")
        .exists());
    let _ = std::fs::remove_dir_all(&flat);
    // rows without strategy kinds write nothing
    let empty = std::env::temp_dir().join(format!("directives_mirror_{}", std::process::id()));
    mirror(
        &empty.join("full").join("decision_record.jsonl"),
        &[json!({"kind": "allocation"})],
    );
    assert!(!empty.exists());
}

/// EVERY ANSWER NAMES ITS DECISION (9de596bb: the runtime's acks carried "update": null, so no
/// answer could be tied to the planner update whose directive it judged): the ack carries the
/// update stamped on the directive.
#[test]
fn an_ack_names_the_update_that_wrote_the_directive() {
    let d = Directive {
        id: "posture:AAA".into(),
        kind: "posture".into(),
        raw: json!({"kind": "posture", "posture": "attack", "enemy": "AAA", "update": 22}),
        active: true,
        why_not: String::new(),
        weight: 1.0,
    };
    let row = ack(&d, "overruled", "odds", Value::Null, Value::Null, None, 0);
    assert_eq!(row["ack"]["update"], json!(22));
    assert_eq!(row["directive"], json!("posture:AAA"));
}

/// NEAR OBJECTIVES FIRST (campaign game 6: one 71-division arrow at the capital-pulled state four
/// rows deep stood at progress 0 of 1 for 45 days): on a chain of enemy states 101..104 behind our
/// state 1, the group's objective is the state within the rows its odds carry nearest the deep one;
/// better odds carry it deeper; a deep state within reach stays the objective.
#[test]
fn a_group_objective_lies_within_the_rows_its_attack_carries() {
    use crate::exec_units::world::{Prov, StateId, StateInfo, World};
    use std::collections::BTreeSet;
    let mut w = World {
        player: Some("GER".into()),
        ..Default::default()
    };
    let chain = [1u32, 101, 102, 103, 104];
    for (i, s) in chain.iter().enumerate() {
        let tag = if *s == 1 { "GER" } else { "POL" };
        w.states.insert(
            *s,
            StateInfo {
                id: *s,
                owner: Some(tag.into()),
                controller: Some(tag.into()),
                ..Default::default()
            },
        );
        w.state_centre.insert(*s, (i as f64 * 100.0, 0.0));
        let mut nb = Vec::new();
        if i > 0 {
            nb.push((chain[i - 1] * 10, 0.0));
        }
        if i + 1 < chain.len() {
            nb.push((chain[i + 1] * 10, 0.0));
        }
        w.provs.insert(
            *s * 10,
            Prov {
                id: *s * 10,
                state: *s,
                neighbours: nb,
                ..Default::default()
            },
        );
    }
    let own: BTreeSet<StateId> = [1].into_iter().collect();
    let enemies = vec!["POL".to_string()];
    let step = |p: f64, deep: StateId| {
        let mut s = seg("POL", 1, p, 0.5);
        s.enemy_states = vec![101];
        let m = FrontModel {
            segments: vec![s],
            ..Default::default()
        };
        crate::exec_units::lines::near_step(&w, &m, &enemies, Some(&own), deep)
    };
    assert_eq!(
        step(0.55, 104),
        101,
        "odds near even carry one row: the first state on the way"
    );
    assert_eq!(
        step(0.75, 104),
        102,
        "a sixth and more above even carries a row more"
    );
    assert_eq!(step(0.95, 104), 103);
    assert_eq!(
        step(0.75, 102),
        102,
        "a deep state within reach stays the objective"
    );
    // no segment of the group's own border read: the chosen state as it was
    let m = FrontModel::default();
    assert_eq!(
        crate::exec_units::lines::near_step(&w, &m, &enemies, Some(&own), 104),
        104
    );
}

fn approved_op(enemy: &str, go: Value, hour: GameHour) -> Operation {
    let mut o = op(enemy, hour);
    o.id = format!("op_{}", enemy.to_lowercase());
    o.source = format!("plan operations[{}]", o.id);
    o.go = go;
    o
}

fn steer_hour(
    s: &mut Steer,
    plan: &Value,
    w: &World,
    m: &FrontModel,
    ops: &mut [Operation],
    h: GameHour,
) -> Vec<Value> {
    let mut out = Vec::new();
    s.hour(plan, w, m, ops, &Picture::default(), h, 0.65, &mut out);
    out
}

/// Campaign CAMP39 (plan.cut.json strategy.directives posture_0, ack decision_record:17373): the
/// planner model wrote a hold on the western enemy, two border states named, no `until`; the
/// approved plan's operation latched at odds 0.99 (decision_record:69585, 69592) and never left
/// Prepare. The hour after the latch it starts: the hold names states, it is no wait for the
/// war, and the latched operation ends it with `overruled` naming the operation.
#[test]
fn the_hour_after_the_latch_the_approved_operation_starts_under_the_planners_hold() {
    let h = hour_of_date("1939.10.23").unwrap();
    let mut m = model("ENE", 0.99);
    m.segments[0].own_state = 42;
    let mut ops = [approved_op("ENE", json!("at_war_with:LOW"), h)];
    let plan = json!({"strategy": {"directives": [
        {"id": "posture_0", "kind": "posture", "posture": "hold", "enemy": "ENE", "line": [42, 978], "rationale": "cover"}]}});
    let mut s = Steer::default();
    // the phoney war: the hold is a hold on its two states, the operation is not held by it
    let out = steer_hour(&mut s, &plan, &world(&["ENE"], h), &m, &mut ops, h);
    assert!(
        !s.waits("op_ene"),
        "a hold with a line is no wait for the war"
    );
    let a = acks(&out);
    assert_eq!(a[0]["status"], "applied");
    assert!(
        a[0]["why"].as_str().unwrap().contains("not held by it"),
        "{a:?}"
    );
    assert_eq!(a[0]["values"]["states"][0]["state"], 42);
    // the declaration on the low countries: the condition holds and latches
    let h2 = hour_of_date("1940.5.13").unwrap();
    ops[0].execute_latched = true;
    let out = steer_hour(
        &mut s,
        &plan,
        &world(&["ENE", "LOW"], h2),
        &m,
        &mut ops,
        h2 + 1,
    );
    assert!(
        !s.waits("op_ene"),
        "the hour after the latch nothing holds it"
    );
    let a = acks(&out);
    assert_eq!(a[0]["status"], "overruled", "{a:?}");
    assert!(
        a[0]["why"].as_str().unwrap().contains("op_ene"),
        "the answer names the operation: {a:?}"
    );
    // ended for good: a later hour with the same text stays ended (and says nothing new)
    let out = steer_hour(
        &mut s,
        &plan,
        &world(&["ENE", "LOW"], h2),
        &m,
        &mut ops,
        h2 + 2,
    );
    assert!(acks(&out).is_empty() && !s.waits("op_ene"));
}

#[test]
fn the_approved_plan_overrules_a_theatre_hold_a_computed_operation_still_waits() {
    let h = hour_of_date("1940.5.1").unwrap();
    let m = model("ENE", 0.8);
    let w = world(&["ENE"], h);
    let plan = json!({"strategy": {"directives": [{"id": "h", "kind": "posture", "posture": "hold", "enemy": "ENE"}]}});
    // a computed operation: the hold stands, with what ends it
    let mut ops = [op("ENE", h)];
    let mut s = Steer::default();
    steer_hour(&mut s, &plan, &w, &m, &mut ops, h);
    let (rule, ends) = s.wait_of("op_ENE").expect("held");
    assert!(
        rule.contains("directive h") && ends.contains("capitulation"),
        "{rule} / {ends}"
    );
    // the approved plan's due operation whose condition holds: overruled, not held, named
    let mut ops = [approved_op("ENE", json!("at_war_with:ENE"), h)];
    let mut s = Steer::default();
    let out = steer_hour(&mut s, &plan, &w, &m, &mut ops, h);
    assert!(!s.waits("op_ene"));
    let a = acks(&out);
    assert_eq!(a[0]["status"], "overruled");
    assert!(
        a[0]["why"].as_str().unwrap().contains("op_ene")
            && a[0]["alternative"]["chosen"] == "start",
        "{a:?}"
    );
    // its condition does not hold yet: the hold is moot and kept
    let mut ops = [approved_op("ENE", json!("at_war_with:OTH"), h)];
    let mut s = Steer::default();
    steer_hour(&mut s, &plan, &w, &m, &mut ops, h);
    assert!(s.waits("op_ene"));
}

#[test]
fn a_hold_without_until_ends_when_its_situation_changes_never_by_days() {
    let h = hour_of_date("1940.1.1").unwrap();
    let m = model("ENE", 0.8);
    let plan = json!({"strategy": {"directives": [{"id": "h", "kind": "posture", "posture": "hold", "enemy": "ENE"}]}});
    // a year later with nothing changed it still holds the computed operation
    let mut ops = [
        op("ENE", h),
        approved_op("ENE", json!("at_war_with:OTH"), h),
    ];
    ops[1].due = false;
    let mut s = Steer::default();
    steer_hour(&mut s, &plan, &world(&["ENE"], h), &m, &mut ops, h);
    steer_hour(
        &mut s,
        &plan,
        &world(&["ENE"], h),
        &m,
        &mut ops,
        h + 365 * DAY,
    );
    assert!(s.waits("op_ENE"), "no end by a count of days");
    // the approved operation against its enemy becomes due: ended
    ops[1].due = true;
    let out = steer_hour(
        &mut s,
        &plan,
        &world(&["ENE"], h),
        &m,
        &mut ops,
        h + 366 * DAY,
    );
    assert!(!s.waits("op_ENE"));
    assert!(acks(&out)[0]["why"]
        .as_str()
        .unwrap()
        .contains("became due"));
    // a newer directive on the same subject replaces an older one; a capitulation ends one
    let plan2 = json!({"strategy": {"directives": [
        {"id": "a", "kind": "posture", "posture": "hold", "enemy": "TWO"},
        {"id": "b", "kind": "posture", "posture": "attack", "enemy": "TWO"},
        {"id": "c", "kind": "posture", "posture": "hold", "enemy": "THR"}]}});
    let mut w = world(&["TWO", "THR"], h);
    w.capitulated.insert("THR".into());
    let mut ops = [op("TWO", h), op("THR", h)];
    let mut s = Steer::default();
    let out = steer_hour(&mut s, &plan2, &w, &m, &mut ops, h);
    assert!(!s.waits("op_TWO") && !s.waits("op_THR"));
    let a = acks(&out);
    assert!(
        a.iter()
            .any(|x| x["id"] == "a" && x["why"].as_str().unwrap().contains("newer directive b")),
        "{a:?}"
    );
    assert!(
        a.iter()
            .any(|x| x["id"] == "c" && x["why"].as_str().unwrap().contains("capitulated")),
        "{a:?}"
    );
}

/// A hold on one state mans that state: facing an enemy at peace, its border's war need stands
/// in the allocation (the war-due interface); tags only, so a renamed country is the same subject.
#[test]
fn a_hold_on_one_state_still_mans_that_state() {
    let h = hour_of_date("1939.10.1").unwrap();
    let mut m = model("RNM", 0.5);
    m.segments[0].relation = Relation::Peace;
    m.segments[0].own_state = 7;
    let plan = json!({"strategy": {"directives": [{"id": "p", "kind": "posture", "posture": "hold", "enemy": "RNM", "line": ["7"]}]}});
    let mut ops: [Operation; 0] = [];
    let mut s = Steer::default();
    let out = steer_hour(&mut s, &plan, &world(&[], h), &m, &mut ops, h);
    let mut ap = crate::exec_units::alloc::AllocParams::default();
    s.alloc(&mut ap);
    assert!(
        ap.war_due.contains("RNM"),
        "the held state's border need stands"
    );
    let a = acks(&out);
    assert_eq!(a[0]["values"]["states"][0]["need"], 2);
    assert_eq!(a[0]["values"]["states"][0]["on_border"], true);
}

#[test]
fn every_wait_speaks_once_a_change_and_a_day_and_a_due_wait_is_a_fault() {
    let h = 1000 * DAY;
    let mut o = approved_op("ENE", json!("at_war_with:ENE"), h);
    o.enemy_fighting = true;
    o.execute_latched = true;
    let mut s = Steer::default();
    let w = |r: &str| {
        Some((
            r.to_string(),
            format!("held by {r}"),
            "it clears".to_string(),
        ))
    };
    let r = s.speak_wait(&o, w("ground"), Some(true), h);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["rule"], "ground");
    assert_eq!(r[0]["ends_when"], "it clears");
    assert!(
        s.speak_wait(&o, w("ground"), Some(true), h + 1).is_empty(),
        "same rule, same day: silent"
    );
    let r = s.speak_wait(&o, w("directive h: posture hold"), Some(true), h + 2);
    assert_eq!(r.len(), 1, "a change speaks");
    assert_eq!(r[0]["since"], h, "the wait runs on");
    let r = s.speak_wait(&o, w("directive h: posture hold"), Some(true), h + DAY + 3);
    assert!(
        r.iter().any(|x| x["kind"] == "fault"
            && x["code"] == "due_operation_waits"
            && x["rule"] == "directive h: posture hold"),
        "{r:?}"
    );
    let r = s.speak_wait(&o, None, Some(true), h + DAY + 4);
    assert_eq!(r[0]["chosen"], "ended");
    // undecided input is named UNKNOWN
    let r = s.speak_wait(&o, w("execute_on UNKNOWN"), None, h + 2 * DAY);
    assert_eq!(r[0]["inputs"]["execute_on_read"], "UNKNOWN");
}
