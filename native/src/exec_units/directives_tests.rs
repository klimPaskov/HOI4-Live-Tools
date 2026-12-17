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
    // rows without strategy kinds write nothing
    let empty = std::env::temp_dir().join(format!("directives_mirror_{}", std::process::id()));
    mirror(
        &empty.join("full").join("decision_record.jsonl"),
        &[json!({"kind": "allocation"})],
    );
    assert!(!empty.exists());
}

/// NEAR OBJECTIVES FIRST (campaign game 6: one 71-division arrow at the capital-pulled state four
/// rows deep stood at progress 0 of 1 for 45 days): on a chain of enemy states 101..104 behind our
/// state 1, the group's objective is the state within the rows its odds carry nearest the deep one;
/// better odds carry it deeper; a deep state within reach stays the objective.
#[test]
fn a_group_objective_lies_within_the_rows_its_attack_carries() {
    use crate::exec_units::world::{Prov, StateId, StateInfo, World};
    use std::collections::BTreeSet;
    let mut w = World { player: Some("GER".into()), ..Default::default() };
    let chain = [1u32, 101, 102, 103, 104];
    for (i, s) in chain.iter().enumerate() {
        let tag = if *s == 1 { "GER" } else { "POL" };
        w.states.insert(*s, StateInfo { id: *s, owner: Some(tag.into()), controller: Some(tag.into()), ..Default::default() });
        w.state_centre.insert(*s, (i as f64 * 100.0, 0.0));
        let mut nb = Vec::new();
        if i > 0 {
            nb.push((chain[i - 1] * 10, 0.0));
        }
        if i + 1 < chain.len() {
            nb.push((chain[i + 1] * 10, 0.0));
        }
        w.provs.insert(*s * 10, Prov { id: *s * 10, state: *s, neighbours: nb, ..Default::default() });
    }
    let own: BTreeSet<StateId> = [1].into_iter().collect();
    let enemies = vec!["POL".to_string()];
    let step = |p: f64, deep: StateId| {
        let mut s = seg("POL", 1, p, 0.5);
        s.enemy_states = vec![101];
        let m = FrontModel { segments: vec![s], ..Default::default() };
        crate::exec_units::lines::near_step(&w, &m, &enemies, Some(&own), deep)
    };
    assert_eq!(step(0.55, 104), 101, "odds near even carry one row: the first state on the way");
    assert_eq!(step(0.75, 104), 102, "a sixth and more above even carries a row more");
    assert_eq!(step(0.95, 104), 103);
    assert_eq!(step(0.75, 102), 102, "a deep state within reach stays the objective");
    // no segment of the group's own border read: the chosen state as it was
    let m = FrontModel::default();
    assert_eq!(crate::exec_units::lines::near_step(&w, &m, &enemies, Some(&own), 104), 104);
}
