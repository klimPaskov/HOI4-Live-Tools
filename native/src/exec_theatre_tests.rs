use super::*;
use crate::exec_core::Section;
use std::sync::Arc;

fn state(id: i64, tag: &str, x: f64, region: i64, port_vp: Option<f64>) -> Value {
    let provinces = match port_vp {
        Some(vp) => {
            json!([{"province": id * 10, "is_port": true, "victory_points": vp, "controller": tag}])
        }
        None => json!([{"province": id * 10, "is_port": false}]),
    };
    json!({"state_id": id, "owner": tag, "controller": tag, "x": x, "z": 0.0, "region": region, "provinces": provinces})
}

fn wars() -> Value {
    json!({"player": "GER",
        "wars": {"at_war": true, "enemies": ["ENG", "FRA"], "no_land_front": ["ENG"]},
        "borders": [{"neighbour_tag": "FRA", "hostile": true, "neighbour_states": [16, 17], "own_border_states": [51]}],
        "enemy_divisions_by_province": {"126": {"1001": 2.0}}})
}

fn eng() -> Value {
    json!({"states": [state(126, "ENG", 100.0, 1, Some(5.0)), state(127, "ENG", 120.0, 1, Some(10.0)), state(130, "ENG", 140.0, 2, None)]})
}

fn geo() -> BTreeMap<i64, Geo> {
    let mut g = geo_of(&eng());
    g.extend(geo_of(
        &json!({"states": [state(51, "GER", 0.0, 9, None), state(16, "FRA", 10.0, 8, None)]}),
    ));
    g
}

#[test]
fn a_sea_only_enemy_is_reached_by_sea_and_air_and_gets_a_proposed_landing() {
    let states: BTreeMap<String, Value> = [("ENG".to_string(), eng())].into();
    let reach: BTreeMap<i64, f64> = [(1, 400.0), (2, 900.0)].into();
    let list = theatres(&wars(), &json!({}), &states, &geo(), &reach, 600.0);
    let eng = list.iter().find(|t| t.tag == "ENG").unwrap();
    assert_eq!(eng.land, 0);
    assert!(eng.sea);
    assert_eq!(eng.regions, vec![1, 2]);
    assert_eq!(
        eng.air_reach,
        vec![1],
        "region 2 lies beyond the longest wing's range"
    );
    // the port with the most victory points per region, the proposal targets the best port
    assert_eq!(eng.port_regions, vec![(1, 127)]);
    let l = eng.landing.as_ref().unwrap();
    assert_eq!(
        (l.target, l.planned, l.id.as_str()),
        (127, false, "proposed:ENG")
    );
    let fra = list.iter().find(|t| t.tag == "FRA").unwrap();
    assert_eq!((fra.land, fra.sea, fra.landing.is_none()), (2, false, true));
}

#[test]
fn a_plan_landing_against_the_enemy_is_assessed_with_its_route_and_air() {
    let plan = json!({"invasions": [{"id": "inv_a", "target_state": 126, "from_state": 51, "route_regions": ["Channel"],
        "air_regions": [1], "armies": ["Landing"]}]});
    let states: BTreeMap<String, Value> = [("ENG".to_string(), eng())].into();
    let list = theatres(&wars(), &plan, &states, &geo(), &BTreeMap::new(), 0.0);
    let t = list.iter().find(|t| t.tag == "ENG").unwrap();
    let l = t.landing.as_ref().unwrap();
    assert_eq!((l.id.as_str(), l.target, l.planned), ("inv_a", 126, true));
    let armies = json!({"armies": [{"army": "Landing", "division_count": 10}, {"army": "Front", "division_count": 20, "plan_executing": true}]});
    let fleets =
        json!({"sea_regions": [{"region_id": 7, "name": "Channel", "own_dominance": 0.2}]});
    let air =
        json!({"air_superiority": [{"region_id": 1, "shown": true, "superiority_pct": 30.0}]});
    let i = inputs(
        l,
        &wars(),
        Some(&armies),
        Some(&fleets),
        Some(&air),
        states.get("ENG"),
        Some(true),
    );
    assert_eq!(i.defenders_seen, Ok(Some(2.0)));
    assert_eq!(i.landable, 10, "only the landing's named army");
    assert_eq!(i.worth, Some((5.0, true)));
    let v = assess::assess(
        &i,
        &assess::Thresholds::from_plan(&plan),
        assess::Stage::Execute,
    );
    assert!(!v.go);
    let kinds: Vec<&str> = v.acts.iter().map(|(k, _)| *k).collect();
    assert!(
        kinds.contains(&"dominance") && kinds.contains(&"air"),
        "{v:?}"
    );
    assert!(
        work(t, &v).iter().all(|w| w["kind"] != json!("plan")),
        "a planned landing asks no plan row"
    );
}

#[test]
fn the_lane_writes_a_row_per_enemy_a_day_and_the_memory_row() {
    let mut p = Picture {
        hour: 500,
        ..Default::default()
    };
    let sec = |b: Value| Section {
        counter: 1,
        body: Arc::new(b),
        hour: 500,
        error: None,
    };
    p.sections.insert("wars".into(), sec(wars()));
    p.extra.insert(
        crate::exec_core::extra_key(STATES, &json!({"query": "ENG", "limit": 300})),
        Arc::new(eng()),
    );
    p.changed.insert("wars".into());
    let mut lane = TheatreLane::default();
    let mem: BTreeMap<String, Value> = BTreeMap::new();
    assert!(lane.due(&p, &mem));
    let d = lane.decide(&p, &mem, &json!({}), &[], &[]);
    let rows: Vec<&Value> = d
        .records
        .iter()
        .filter(|r| r["kind"] == json!("theatre"))
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let assessed: Vec<&Value> = d
        .records
        .iter()
        .filter(|r| r["kind"] == json!("invasion_assessment"))
        .collect();
    assert_eq!(assessed.len(), 1, "the sea enemy alone is assessed");
    assert_eq!(
        (assessed[0]["enemy"].clone(), assessed[0]["target"].clone()),
        (json!("ENG"), json!(127))
    );
    let eng = rows.iter().find(|r| r["enemy"] == json!("ENG")).unwrap();
    assert_eq!(eng["reach"]["sea"], json!(true));
    assert_eq!(eng["decision"], json!("not yet"));
    assert!(eng["work"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["kind"] == json!("plan") && w["proposed_target"] == json!(127)));
    let w = d.writes.iter().find(|w| w.key == THEATRE_ROW).unwrap();
    assert_eq!(w.value["enemies"][0]["tag"], json!("ENG"));
    // the same hour again: no repeated row
    let d = lane.decide(&p, &mem, &json!({}), &[], &[]);
    assert!(d.records.is_empty());
}
