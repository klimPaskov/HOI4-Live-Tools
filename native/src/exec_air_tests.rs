//! The air lane on reads cut from a live 1939 war bed (wars and the target's states of the bed,
//! the own states and wings of the same country on the same build): see the fixture's `source`.
use super::*;
use crate::exec_core::Section;
use std::sync::Arc;

const FIXTURE: &str = include_str!("exec_air_fixtures/q73_poland.json");

fn fx() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

const PEACE: &str = "1939.09.06.05";
const WAR0: &str = "1939.09.07.02";
const MOVED: &str = "1939.10.07.20";

fn geo_all(f: &Value) -> BTreeMap<i64, Geo> {
    let mut g = geo_of(&json!({"states": f["states"]["POL"]}));
    g.extend(geo_of(&json!({"states": f["states"]["GER"]})));
    g
}

fn own(f: &Value) -> BTreeSet<i64> {
    geo_of(&json!({"states": f["states"]["GER"]}))
        .keys()
        .copied()
        .collect()
}

/// The operation as the units lane's row names it today: the objective alone.
fn op(f: &Value) -> Vec<Operation> {
    vec![Operation {
        id: "computed:POL".into(),
        objective: f["objective"].as_i64(),
        ..Default::default()
    }]
}

struct Run {
    axis: Vec<AxisRegion>,
    planned: Planned,
}

fn run(
    f: &Value,
    date: &str,
    phase: Phase,
    air: &Value,
    sup: &BTreeMap<i64, f64>,
    refused: &BTreeSet<(String, i64, i64)>,
) -> Run {
    let geo = geo_all(f);
    let axis = axis(&f["wars"][date], &op(f), &geo, sup);
    let pending = BTreeSet::new();
    let base_refused = BTreeSet::new();
    let s = Situation {
        phase,
        axis: &axis,
        geo: &geo,
        km_per_unit: air["km_per_pixel"].as_f64(),
        pending: &pending,
        refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let planned = plan_wings(&s, &wings_of(air), &bases_of(air, &own(f)));
    Run { axis, planned }
}

fn ordered(p: &Planned) -> BTreeSet<String> {
    p.wants.iter().flat_map(|w| w.wings.clone()).collect()
}

/// The air body with every wing given `f(wing) -> Some((mission, region))` flying.
fn flying(air: &Value, f: impl Fn(&Value) -> Option<(&'static str, i64)>) -> Value {
    let mut a = air.clone();
    for w in a["wings"].as_array_mut().unwrap() {
        if let Some((m, r)) = f(w) {
            w["missions"] = json!([m]);
            w["region"] = json!({"id": r});
            w["standing_by"] = json!(false);
        }
    }
    a
}

#[test]
fn the_axis_is_the_contact_with_the_target_nearest_its_objective_by_region() {
    let f = fx();
    let r = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let regions: Vec<i64> = r.axis.iter().map(|a| a.region).collect();
    // the objective's region first (the contact states nearest Warsaw lie in it), then the
    // others of the border; every contact state counted once
    assert_eq!(regions[0], geo_all(&f)[&10].region.unwrap());
    assert_eq!(r.axis.iter().map(|a| a.contact).sum::<usize>(), 8);
    assert!(regions.len() >= 2);
    // the units lane's enemies, when its row gives them, choose the same border
    let geo = geo_all(&f);
    let named = vec![Operation {
        enemies: vec!["POL".into()],
        ..op(&f)[0].clone()
    }];
    assert_eq!(
        axis(&f["wars"][WAR0], &named, &geo, &BTreeMap::new()),
        r.axis
    );
}

#[test]
fn at_war_hour_zero_every_wing_with_a_role_is_ordered_over_the_axis_or_to_a_base_in_its_range() {
    let f = fx();
    let r = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let wings = wings_of(&f["air"]);
    let roles: BTreeSet<String> = wings
        .iter()
        .filter(|w| w.role.is_some())
        .map(|w| w.name.clone())
        .collect();
    let got = ordered(&r.planned);
    let faulted: BTreeSet<String> = r
        .planned
        .faults
        .iter()
        .filter_map(|x| x["wing"].as_str().map(str::to_string))
        .collect();
    // the bed: one wing ordered in 58 days; here every wing with a role is ordered or named idle
    // with its reason
    assert_eq!(&got | &faulted, roles, "faults: {:?}", r.planned.faults);
    assert!(
        got.len() * 10 >= roles.len() * 9,
        "{} of {} ordered; faults {:?}",
        got.len(),
        roles.len(),
        r.planned.faults
    );
    let axis_regions: BTreeSet<i64> = r.axis.iter().map(|a| a.region).collect();
    for w in r.planned.wants.iter().filter(|w| w.tool == MISSION) {
        assert!(axis_regions.contains(&w.region.unwrap()));
        assert!(matches!(
            w.mission,
            Some("air_superiority" | "cas" | "port_strike" | "strategic_bombing")
        ));
    }
    // fighters cover every axis region; close support flies where the cover is
    let fighter_regions: BTreeSet<i64> = r
        .planned
        .wants
        .iter()
        .filter(|w| w.mission == Some("air_superiority"))
        .filter_map(|w| w.region)
        .collect();
    assert_eq!(fighter_regions, axis_regions);
    // a wing whose base is out of range goes to an own base: never to another country's
    let own = own(&f);
    for w in r.planned.wants.iter().filter(|w| w.tool == REBASE) {
        assert!(own.contains(&w.state.unwrap()));
    }
    // one order per mission and region (batched), not one per wing
    assert!(r.planned.wants.len() < got.len());
}

#[test]
fn before_the_declaration_the_prepared_operation_gets_the_same_air() {
    let f = fx();
    let peace = run(
        &f,
        PEACE,
        Phase::Prepare,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let war = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    assert_eq!(peace.axis, war.axis);
    assert_eq!(ordered(&peace.planned), ordered(&war.planned));
}

#[test]
fn wings_flying_over_the_axis_are_left_alone_and_a_region_the_axis_left_is_followed() {
    let f = fx();
    let first = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    // every mission taken as ordered
    let mut taken: BTreeMap<String, (&'static str, i64)> = BTreeMap::new();
    for w in first.planned.wants.iter().filter(|w| w.tool == MISSION) {
        for n in &w.wings {
            taken.insert(n.clone(), (w.mission.unwrap(), w.region.unwrap()));
        }
    }
    let air = flying(&f["air"], |w| {
        taken.get(w["wing"].as_str().unwrap()).copied()
    });
    let again = run(
        &f,
        WAR0,
        Phase::War,
        &air,
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let re: BTreeSet<String> = ordered(&again.planned)
        .intersection(&taken.keys().cloned().collect())
        .cloned()
        .collect();
    assert!(re.is_empty(), "re-ordered while flying: {re:?}");
    // the front moved (three contact states taken): the regions still on the axis keep their wings
    let moved = run(
        &f,
        MOVED,
        Phase::War,
        &air,
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let kept: BTreeSet<i64> = moved.axis.iter().map(|a| a.region).collect();
    for n in ordered(&moved.planned).intersection(&taken.keys().cloned().collect()) {
        assert!(
            !kept.contains(&taken[n].1),
            "{n} re-ordered over a region still on the axis"
        );
    }
    // a wing over a region the axis no longer has follows the front
    let stray = taken
        .iter()
        .find(|(_, (m, _))| *m == "air_superiority")
        .unwrap()
        .0
        .clone();
    let off = flying(&air, |w| {
        (w["wing"] == json!(stray)).then_some(("air_superiority", 9999))
    });
    let follow = run(
        &f,
        MOVED,
        Phase::War,
        &off,
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let w = follow
        .planned
        .wants
        .iter()
        .find(|w| w.wings.contains(&stray))
        .expect("the stray wing is ordered");
    assert!(w.tool == REBASE || kept.contains(&w.region.unwrap()));
}

#[test]
fn a_region_the_enemy_holds_draws_the_fighters_first_and_close_support_leaves_it() {
    let f = fx();
    let base = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let main = base.axis[0].region;
    let lost: BTreeMap<i64, f64> = [(main, 30.0)].into();
    let r = run(&f, WAR0, Phase::War, &f["air"], &lost, &BTreeSet::new());
    let first_fighters = r
        .planned
        .wants
        .iter()
        .find(|w| w.mission == Some("air_superiority"))
        .unwrap();
    assert_eq!(first_fighters.region, Some(main));
    assert!(!r
        .planned
        .wants
        .iter()
        .any(|w| w.mission == Some("cas") && w.region == Some(main)));
    // close support already over it moves to a held region
    let cas = flying(&f["air"], |w| {
        (crate::plan_run::war_mission(w["aircraft_type"].as_str().unwrap()) == Some("cas"))
            .then_some(("cas", main))
    });
    let moved = run(&f, WAR0, Phase::War, &cas, &lost, &BTreeSet::new());
    assert!(moved
        .planned
        .wants
        .iter()
        .any(|w| w.mission == Some("cas") && w.region != Some(main)));
    // every axis region lost: close support over it is held, and says why
    let all: BTreeMap<i64, f64> = base.axis.iter().map(|a| (a.region, 20.0)).collect();
    let held = run(&f, WAR0, Phase::War, &cas, &all, &BTreeSet::new());
    assert!(held.planned.wants.iter().any(|w| w.tool == HOLD));
    assert!(!held.planned.wants.iter().any(|w| w.mission == Some("cas")));
    assert!(held
        .planned
        .faults
        .iter()
        .any(|x| x["reason"].as_str().unwrap().contains("close support held")));
}

#[test]
fn a_refused_region_is_not_asked_again_from_the_same_base() {
    let f = fx();
    let r = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let w = r
        .planned
        .wants
        .iter()
        .find(|w| w.tool == MISSION && w.mission == Some("air_superiority"))
        .unwrap();
    let name = w.wings[0].clone();
    let base = wings_of(&f["air"])
        .into_iter()
        .find(|x| x.name == name)
        .unwrap()
        .base_id;
    let refused: BTreeSet<(String, i64, i64)> = r
        .axis
        .iter()
        .map(|a| (name.clone(), a.region, base))
        .collect();
    let again = run(&f, WAR0, Phase::War, &f["air"], &BTreeMap::new(), &refused);
    // refused over every axis region from its base: rebased (or named idle), never asked again there
    let mine: Vec<&Want> = again
        .planned
        .wants
        .iter()
        .filter(|x| x.wings.contains(&name))
        .collect();
    assert!(mine.iter().all(|x| x.tool == REBASE), "{mine:?}");
    assert!(
        !mine.is_empty()
            || again
                .planned
                .faults
                .iter()
                .any(|x| x["wing"] == json!(name))
    );
}

#[test]
fn in_peace_wings_train_while_the_fuel_covers_a_deadline() {
    let f = fx();
    let geo = geo_all(&f);
    let wings = wings_of(&f["air"]);
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut s = Situation {
        phase: Phase::Peace,
        axis: &[],
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &[]);
    assert!(p.wants.iter().all(|w| w.mission == Some("training")));
    assert_eq!(
        ordered(&p).len(),
        wings.iter().filter(|w| w.standing_by).count()
    );
    s.fuel_ok = false;
    assert!(plan_wings(&s, &wings, &[]).wants.is_empty());
}

fn picture(f: &Value, date: &str, hour: GameHour, air: &Value) -> Picture {
    let mut p = Picture {
        hour,
        ..Default::default()
    };
    let sec = |b: Value| Section {
        counter: hour as u64,
        body: Arc::new(b),
        hour,
        error: None,
    };
    p.sections
        .insert("wars".into(), sec(f["wars"][date].clone()));
    p.sections.insert("air".into(), sec(air.clone()));
    p.sections
        .insert("clock".into(), sec(json!({"player": "GER"})));
    p.sections.insert(
        "country".into(),
        sec(json!({"fields": {"fuel": {"value": 90.0, "unit": "days"}}})),
    );
    p.extra.insert(
        crate::exec_core::extra_key(STATES, &own_args("GER")),
        Arc::new(json!({"states": f["states"]["GER"]})),
    );
    p.extra.insert(
        crate::exec_core::extra_key(STATES, &enemy_args("POL")),
        Arc::new(json!({"states": f["states"]["POL"]})),
    );
    p.changed.insert("air".into());
    p
}

#[test]
fn the_lane_orders_from_the_units_lanes_row_and_writes_the_war_hour_row() {
    let f = fx();
    let mut lane = AirLane::default();
    let mut mem: BTreeMap<String, Value> = BTreeMap::new();
    // no operation, peace: training only
    let pic = picture(&f, PEACE, 100, &f["air"]);
    let d = lane.decide(&pic, &mem, &json!({}), &[], &[]);
    assert!(d
        .orders
        .iter()
        .all(|o| o.args["mission"] == json!("training")));
    // the units lane publishes its operation: the next turn bases and flies for it
    mem.insert(OPERATION_ROW.into(), json!({"hour": 120, "ops": [{"op": "computed:POL", "group": "Army Group 1", "objective": 10}]}));
    let mut lane = AirLane::default();
    let pic = picture(&f, PEACE, 120, &f["air"]);
    assert!(lane.due(&pic, &mem));
    let reads = lane.extra_reads(&pic, &mem);
    assert!(reads.iter().any(|(t, a)| t == REGIONS && a == &json!({})));
    let d = lane.decide(&pic, &mem, &json!({}), &[], &[]);
    assert!(d
        .orders
        .iter()
        .any(|o| o.tool == MISSION && o.args["mission"] == json!("air_superiority")));
    assert!(d.orders.iter().all(|o| o.lane == "air"
        && !o.objects.is_empty()
        && o.objects.iter().all(|x| x.starts_with("wing:"))));
    assert!(d
        .records
        .iter()
        .any(|r| r["kind"] == "air_day" && r["phase"] == "Prepare"));
    // the sent wings wait for their verdict; a refused mission is recorded and not repeated
    let first = d.orders.iter().find(|o| o.tool == MISSION).unwrap().clone();
    let out = vec![Outcome {
        id: first.id.clone(),
        lane: "air",
        tool: first.tool.clone(),
        hour: 121,
        result: Result_::Refused("action_not_applied".into()),
    }];
    let pic = picture(&f, WAR0, 121, &f["air"]);
    let d2 = lane.decide(&pic, &mem, &json!({}), &out, &[]);
    assert!(d2
        .records
        .iter()
        .any(|r| r["kind"] == "verdict" && r["order"] == json!(first.id)));
    assert!(d2.records.iter().any(|r| r["kind"] == "air_war_hour0"));
    assert!(
        !d2.orders.iter().any(|o| o.args == first.args),
        "the refused order went again unchanged"
    );
}

/// A live 1939 war bed: KG 3 'Blitz' sent close support over state 87, verified, flying over region 38;
/// the states read gave state 87 no region (the axis keyed it -87), so the wing was never seen as
/// over the axis and was sent the same mission at six hours. Learned from the wing, state 87 lies
/// in region 38 and the wing flying there is left alone; a read region is never replaced.
#[test]
fn the_region_of_a_state_is_learned_from_a_wing_flying_the_mission_sent_over_it() {
    let mut geo = BTreeMap::from([
        (
            87,
            Geo {
                x: 1.0,
                z: 1.0,
                region: None,
                owner: "POL".into(),
                controller: "POL".into(),
            },
        ),
        (
            98,
            Geo {
                x: 2.0,
                z: 2.0,
                region: Some(39),
                owner: "POL".into(),
                controller: "POL".into(),
            },
        ),
    ]);
    let wing = |name: &str, region: Option<i64>| Wing {
        name: name.into(),
        kind: String::new(),
        role: Some("cas"),
        planes: 50,
        base_id: 1,
        base_state: 63,
        range_km: 550.0,
        region,
        missions: vec!["cas".into()],
        standing_by: region.is_none(),
        attached: false,
        transferring: false,
    };
    let mut learned = BTreeMap::new();
    let flown = BTreeMap::from([("KG 3 'Blitz'".to_string(), 87), ("KG 2".to_string(), 98)]);
    learn_regions(
        &mut geo,
        &mut learned,
        &[wing("KG 3 'Blitz'", Some(38)), wing("KG 2", Some(40))],
        &flown,
    );
    assert_eq!(geo[&87].region, Some(38));
    assert_eq!(geo[&98].region, Some(39), "a read region stands");
    // the next day's states read has no region again: the learned one fills it
    geo.insert(
        87,
        Geo {
            x: 1.0,
            z: 1.0,
            region: None,
            owner: "POL".into(),
            controller: "POL".into(),
        },
    );
    learn_regions(&mut geo, &mut learned, &[], &BTreeMap::new());
    assert_eq!(geo[&87].region, Some(38));
}

const BASES: &str = include_str!("exec_air_fixtures/q81_r39s_bases.json");

/// q81 R39S: the operation was published with its enemy named while the lane's states read was a
/// day old and held the own states only. Every contact state became a region of its own (-72, -85,
/// ...): fighters already over region 38 were sent over -85, -86, ... and refused each time (50
/// refusals by the game's check, 14 out of range from western bases, in 33 game hours). The enemy is
/// read at once and nothing is planned over it before the read lands; then every mission names a
/// region of the read.
#[test]
fn no_mission_goes_over_an_enemy_before_its_states_are_read_and_then_only_over_read_regions() {
    let f = fx();
    let mut lane = AirLane::default();
    let mut mem: BTreeMap<String, Value> = BTreeMap::new();
    // the own states are read, the enemy's are not
    mem.insert(
        OPERATION_ROW.into(),
        json!({"hour": 110, "ops": [{"op": "computed:POL", "enemies": ["POL"], "border": []}]}),
    );
    let mut pic = picture(&f, PEACE, 110, &f["air"]);
    pic.extra
        .remove(&crate::exec_core::extra_key(STATES, &enemy_args("POL")));
    let reads = lane.extra_reads(&pic, &mem);
    assert!(
        reads
            .iter()
            .any(|(t, a)| t == STATES && a == &enemy_args("POL")),
        "the enemy is read the same hour: {reads:?}"
    );
    let d = lane.decide(&pic, &mem, &json!({}), &[], &[]);
    assert!(
        d.orders.is_empty(),
        "{:?}",
        d.orders.iter().map(|o| &o.args).collect::<Vec<_>>()
    );
    assert!(d.records.iter().any(|r| r["kind"] == "wait"));
    assert!(lane.due(&pic, &mem));
    // the read lands: missions over read regions only, never a state taken for a region
    let pic = picture(&f, PEACE, 111, &f["air"]);
    let d = lane.decide(&pic, &mem, &json!({}), &[], &[]);
    let missions: Vec<&Value> = d
        .records
        .iter()
        .filter(|r| r["kind"] == "choose" && r["chose"]["order"] == MISSION)
        .collect();
    assert!(
        !missions.is_empty(),
        "{:?}",
        d.records
            .iter()
            .map(|r| (
                r["kind"].clone(),
                r["chose"]["order"].clone(),
                r["why"].clone(),
                r["reason"].clone()
            ))
            .collect::<Vec<_>>()
    );
    assert!(
        missions
            .iter()
            .all(|r| r["chose"]["region"].as_i64().is_some_and(|x| x > 0)),
        "{missions:?}"
    );
}

/// q81 R39S: the transport LG 'Greifswald' was sent training 464 times in peace: the game's check
/// refused it, a mission over no region left no refusal behind, and the core answered every copy
/// `unchanged_cause`. The refusal now stands while the wing keeps its base; a module handback is
/// asked again a game day on, not before; an order that already stands is taken as flown.
#[test]
fn a_refused_training_is_not_sent_again_and_a_handback_waits_a_day() {
    let b: Value = serde_json::from_str(BASES).unwrap();
    let air = json!({"wings": [b["transport"].clone()], "air_bases": b["air_bases"].clone(), "km_per_pixel": 7.114});
    let f = fx();
    let mem: BTreeMap<String, Value> = BTreeMap::new();
    let mut lane = AirLane::default();
    let d = lane.decide(&picture(&f, PEACE, 100, &air), &mem, &json!({}), &[], &[]);
    let o = d
        .orders
        .iter()
        .find(|o| o.args["mission"] == json!("training"))
        .unwrap()
        .clone();
    let refused = |id: &str, code: &str, hour| {
        vec![Outcome {
            id: id.into(),
            lane: "air",
            tool: MISSION.into(),
            hour,
            result: Result_::Refused(code.into()),
        }]
    };
    let d = lane.decide(
        &picture(&f, PEACE, 101, &air),
        &mem,
        &json!({}),
        &refused(&o.id, "refused_by_game_check", 101),
        &[],
    );
    assert!(d.orders.is_empty());
    for h in [102, 130, 200, 500] {
        assert!(
            lane.decide(&picture(&f, PEACE, h, &air), &mem, &json!({}), &[], &[])
                .orders
                .is_empty(),
            "sent again at {h}"
        );
    }
    // a handback from the module: not the same hour, again a day on
    let mut lane = AirLane::default();
    let d = lane.decide(&picture(&f, PEACE, 100, &air), &mem, &json!({}), &[], &[]);
    let o = d.orders[0].clone();
    assert!(lane
        .decide(
            &picture(&f, PEACE, 101, &air),
            &mem,
            &json!({}),
            &refused(&o.id, "mouse_declined", 101),
            &[]
        )
        .orders
        .is_empty());
    assert!(lane
        .decide(&picture(&f, PEACE, 110, &air), &mem, &json!({}), &[], &[])
        .orders
        .is_empty());
    assert!(!lane
        .decide(
            &picture(&f, PEACE, 101 + DAY, &air),
            &mem,
            &json!({}),
            &[],
            &[]
        )
        .orders
        .is_empty());
    // an order the game says already stands is flown: no refusal is kept for it
    let mut lane = AirLane::default();
    let d = lane.decide(&picture(&f, PEACE, 100, &air), &mem, &json!({}), &[], &[]);
    lane.decide(
        &picture(&f, PEACE, 101, &air),
        &mem,
        &json!({}),
        &refused(&d.orders[0].id, "already_stands", 101),
        &[],
    );
    assert!(lane.refused.is_empty());
}

/// q81 R39S, the air read at the declaration: base 66 covers all of region 38 at 823 km. A wing of
/// 900 km there reaches it whatever the lane's centre-to-centre estimate says.
#[test]
fn the_read_full_cover_range_of_a_base_is_reach_without_the_estimate() {
    let b: Value = serde_json::from_str(BASES).unwrap();
    let bases = bases_of(&json!({"air_bases": b["air_bases"]}), &BTreeSet::new());
    let base = bases.iter().find(|x| x.state == 66).unwrap();
    assert_eq!(base.full_km.get(&38), Some(&823.0));
    let geo = BTreeMap::from([
        (
            66,
            Geo {
                x: 0.0,
                z: 0.0,
                ..Default::default()
            },
        ),
        (
            98,
            Geo {
                x: 1000.0,
                z: 0.0,
                region: Some(38),
                ..Default::default()
            },
        ),
    ]);
    let axis = vec![AxisRegion {
        region: 38,
        target: 98,
        contact: 1,
        our_pct: None,
        fight: 0,
        power: None,
        ..Default::default()
    }];
    let wing = |range_km: f64| Wing {
        name: "KG 1".into(),
        kind: String::new(),
        role: Some("cas"),
        planes: 84,
        base_id: 13,
        base_state: 66,
        range_km,
        region: None,
        missions: vec![],
        standing_by: true,
        attached: false,
        transferring: false,
    };
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: Some(1.0),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &[wing(900.0)], std::slice::from_ref(base));
    assert!(
        p.wants
            .iter()
            .any(|w| w.tool == MISSION && w.region == Some(38)),
        "{:?}",
        p.wants
    );
    // 800 km: short of the full cover and of the estimate: no mission from there
    let p = plan_wings(&s, &[wing(800.0)], std::slice::from_ref(base));
    assert!(!p.wants.iter().any(|w| w.tool == MISSION), "{:?}", p.wants);
}

const DENNOR: &str = include_str!("exec_air_fixtures/q81_dennor.json");

/// q81 LW-DENNOR-1940-03: at war with France, Germany went to war on Norway (no land front) with the
/// plan's rows for the crossing (fighters and naval strike over sea region 173, cover over 275 from
/// the base in state 58). The lane read no plan row and flew region 19 alone for 58 game days. Each
/// row whose condition the picture shows holding takes the wings it asks first; the rest fly the
/// standing front; a row waiting on a state never read names it and the state is read.
#[test]
fn a_new_war_at_sea_flies_the_plans_rows_beside_the_standing_front() {
    let f: Value = serde_json::from_str(DENNOR).unwrap();
    let plan = json!({"air_plan": f["rows"]});
    let now = crate::plan_predicate::date_hour("1940.4.11").unwrap();
    let mut geo = BTreeMap::new();
    let (rows, unread) = plan_rows(&plan, &f["wars"], &geo, "GER", now);
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["ap_weser_cover"],
        "the rows that name Norway's ports wait for their states"
    );
    assert!(
        unread
            .iter()
            .any(|(id, c)| id == "ap_weser_navstrike" && named_states(c).contains(&110)),
        "{unread:?}"
    );
    for st in [110, 142] {
        geo.insert(
            st,
            Geo {
                controller: "NOR".into(),
                owner: "NOR".into(),
                ..Default::default()
            },
        );
    }
    let (rows, unread) = plan_rows(&plan, &f["wars"], &geo, "GER", now);
    assert!(unread.is_empty(), "{unread:?}");
    assert!(rows
        .iter()
        .any(|r| r.id == "ap_weser_navstrike" && r.mission == "naval_strike" && r.region == 173));
    // the date in the row ends the sea cover
    let later = crate::plan_predicate::date_hour("1940.5.11").unwrap();
    assert!(!plan_rows(&plan, &f["wars"], &geo, "GER", later)
        .0
        .iter()
        .any(|r| r.id == "ap_weser_sea_cover"));
    // the wings: every row gets its wings (over its region, or to its base first); the rest the front
    let axis = vec![AxisRegion {
        region: 19,
        target: 28,
        contact: 1,
        our_pct: None,
        fight: 0,
        power: None,
        ..Default::default()
    }];
    let wings: Vec<Wing> = wings_of(&f["air"])
        .into_iter()
        .map(|mut w| {
            w.missions.clear();
            w.region = None;
            w.standing_by = true;
            w
        })
        .collect();
    let bases = bases_of(&f["air"], &BTreeSet::new());
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: f["air"]["km_per_pixel"].as_f64(),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &rows,
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &bases);
    for row in &rows {
        let served = p
            .wants
            .iter()
            .any(|w| w.why.starts_with(&format!("plan row {}:", row.id)));
        assert!(
            served
                || row
                    .base_state
                    .is_some_and(|b| !bases.iter().any(|x| x.state == b)),
            "{} got no wing: {:?}",
            row.id,
            p.wants
        );
    }
    let naval: Vec<&Want> = p
        .wants
        .iter()
        .filter(|w| {
            w.mission == Some("naval_strike")
                || (w.tool == REBASE && w.why.contains("ap_weser_nav"))
        })
        .collect();
    assert!(!naval.is_empty());
    assert!(
        p.wants
            .iter()
            .any(|w| w.tool == MISSION && w.region == Some(19)),
        "the standing front keeps wings"
    );
    let mut seen = BTreeSet::new();
    assert!(
        p.wants
            .iter()
            .flat_map(|w| w.wings.clone())
            .all(|n| seen.insert(n)),
        "a wing in two orders"
    );
}

/// A war beside the operations (Denmark beside the French front): its land contact joins the axis.
#[test]
fn a_war_no_operation_fights_joins_the_axis_after_the_operations() {
    let wars = json!({"wars": {"at_war": true, "enemies": ["FRA", "DEN"], "no_land_front": []},
        "borders": [{"neighbour_tag": "FRA", "hostile": true, "neighbour_states": [28], "own_border_states": [42]},
                    {"neighbour_tag": "DEN", "hostile": true, "neighbour_states": [99], "own_border_states": [7]}]});
    let geo = BTreeMap::from([
        (
            28,
            Geo {
                region: Some(19),
                ..Default::default()
            },
        ),
        (
            99,
            Geo {
                region: Some(275),
                ..Default::default()
            },
        ),
    ]);
    let ops = vec![Operation {
        id: "west".into(),
        enemies: vec!["FRA".into()],
        ..Default::default()
    }];
    let a = axis(&wars, &ops, &geo, &BTreeMap::new());
    assert_eq!(
        a.iter().map(|r| r.region).collect::<Vec<_>>(),
        vec![19, 275]
    );
}

const BATTLES: &str = include_str!("exec_air_fixtures/q81_r39h_battles.json");

/// The war hour-zero axis weighed by the battles of a live war bed (the same map's states).
fn run_fought(f: &Value, air: &Value) -> Run {
    let geo = geo_all(f);
    let mut axis = axis(&f["wars"][WAR0], &op(f), &geo, &BTreeMap::new());
    let b: Value = serde_json::from_str(BATTLES).unwrap();
    weigh(
        &mut axis,
        &attacks_of(&b["battles"]),
        &geo,
        &BTreeMap::new(),
    );
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: air["km_per_pixel"].as_f64(),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let planned = plan_wings(&s, &wings_of(air), &bases_of(air, &own(f)));
    Run { axis, planned }
}

/// Planes per region the planner sends for `mission`.
fn planes_by_region(f: &Value, air: &Value, p: &Planned, mission: &str) -> BTreeMap<i64, i64> {
    let size: BTreeMap<String, i64> = wings_of(air)
        .into_iter()
        .map(|w| (w.name, w.planes.max(1)))
        .collect();
    let mut out = BTreeMap::new();
    let _ = f;
    for w in p.wants.iter().filter(|w| w.mission == Some(mission)) {
        *out.entry(w.region.unwrap()).or_default() += w.wings.iter().map(|n| size[n]).sum::<i64>();
    }
    out
}

#[test]
fn the_wings_go_where_our_attacks_fight_and_close_support_only_there() {
    let f = fx();
    let b: Value = serde_json::from_str(BATTLES).unwrap();
    let attacks = attacks_of(&b["battles"]);
    // the bed's read: only the battles we attack count, each by the divisions it engages
    assert_eq!(attacks.values().sum::<usize>(), 22);
    let plain = run(
        &f,
        WAR0,
        Phase::War,
        &f["air"],
        &BTreeMap::new(),
        &BTreeSet::new(),
    );
    let r = run_fought(&f, &f["air"]);
    let main = geo_all(&f)[&85].region.unwrap();
    let fight: BTreeMap<i64, usize> = r.axis.iter().map(|a| (a.region, a.fight)).collect();
    assert_eq!(fight[&main], 21, "{:?}", r.axis);
    assert_eq!(fight.values().sum::<usize>(), 22);
    // close support flies only over regions our attacks fight in, the most over the main one
    let cas = planes_by_region(&f, &f["air"], &r.planned, "cas");
    assert!(!cas.is_empty());
    assert!(cas.keys().all(|reg| fight[reg] > 0), "{cas:?} {fight:?}");
    let most = cas.iter().max_by_key(|(_, n)| **n).map(|(r, _)| *r);
    assert_eq!(most, Some(main), "{cas:?}");
    // the fighters weigh the attacks too: the main region keeps at least what contact alone gave it
    let fighters = |p: &Planned| {
        planes_by_region(&f, &f["air"], p, "air_superiority")
            .get(&main)
            .copied()
            .unwrap_or(0)
    };
    assert!(
        fighters(&r.planned) >= fighters(&plain.planned),
        "{} vs {}",
        fighters(&r.planned),
        fighters(&plain.planned)
    );
    // close support by contact alone went over regions with no battle; weighed, none does
    let plain_cas = planes_by_region(&f, &f["air"], &plain.planned, "cas");
    assert!(
        plain_cas
            .keys()
            .any(|reg| fight.get(reg).copied().unwrap_or(0) == 0),
        "{plain_cas:?}"
    );
    // with no battle read the lane decides as before
    let mut same = plain.axis.clone();
    weigh(&mut same, &BTreeMap::new(), &geo_all(&f), &BTreeMap::new());
    assert_eq!(same, plain.axis);
}

#[test]
fn close_support_over_a_region_without_attacks_moves_to_one_with_them() {
    let f = fx();
    let r0 = run_fought(&f, &f["air"]);
    let quiet = r0
        .axis
        .iter()
        .find(|a| a.fight == 0)
        .expect("a region without attacks")
        .region;
    let air = flying(&f["air"], |w| {
        (crate::plan_run::war_mission(w["aircraft_type"].as_str().unwrap_or("")) == Some("cas"))
            .then_some(("cas", quiet))
    });
    let moved: BTreeSet<String> = wings_of(&air)
        .into_iter()
        .filter(|w| w.region == Some(quiet))
        .map(|w| w.name)
        .collect();
    assert!(!moved.is_empty());
    let r = run_fought(&f, &air);
    // each is sent over a region the attacks fight in, or to a base in range of one
    let fought: BTreeSet<i64> = r
        .axis
        .iter()
        .filter(|a| a.fight > 0)
        .map(|a| a.region)
        .collect();
    let again: BTreeSet<String> = r
        .planned
        .wants
        .iter()
        .filter(|w| {
            (w.mission == Some("cas") && w.region.is_some_and(|g| fought.contains(&g)))
                || w.tool == REBASE
        })
        .flat_map(|w| w.wings.clone())
        .collect();
    // (or named idle with its reason: no base with room in range of a region the attacks fight in)
    let faulted: BTreeSet<String> = r
        .planned
        .faults
        .iter()
        .filter_map(|x| x["wing"].as_str().map(str::to_string))
        .collect();
    let left: BTreeSet<String> = moved.difference(&again).cloned().collect();
    assert!(
        left.is_subset(&faulted),
        "neither sent nor named: {:?}",
        left.difference(&faulted).collect::<Vec<_>>()
    );
    assert!(
        again.intersection(&moved).count() * 2 > moved.len(),
        "{} of {}",
        again.intersection(&moved).count(),
        moved.len()
    );
    assert!(!r
        .planned
        .wants
        .iter()
        .any(|w| w.mission == Some("cas") && w.region == Some(quiet)));
    // a region our attacks fight in that no border reaches joins the axis by its state
    let mut axis = vec![AxisRegion {
        region: quiet,
        target: 1,
        contact: 1,
        ..Default::default()
    }];
    weigh(
        &mut axis,
        &BTreeMap::from([(4000, 3)]),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert_eq!(
        axis[1],
        AxisRegion {
            region: -4000,
            target: 4000,
            contact: 0,
            our_pct: None,
            fight: 3,
            power: None,
            ..Default::default()
        }
    );
}

const LANDING: &str = include_str!("exec_air_fixtures/q81_sealion_landing.json");

/// The Sea Lion bed's picture: England's landing states, France's bases ours, Germany's states.
fn landing_geo(f: &Value) -> BTreeMap<i64, Geo> {
    let mut g = geo_all(&fx());
    g.extend(geo_of(&json!({"states": f["enemy"]})));
    g.extend(geo_of(&json!({"states": f["occupied"]})));
    g
}

/// q81 LW-SEALION-1940-07: a landing on England names its air region; the air lane flew nothing
/// over it (its axis is the land front alone). Before the landing: fighters over the landing
/// zone, from bases in range by the computed distance (none named), the rest on the front; a
/// row whose condition is shown false takes nothing; after the landing: close support over the
/// beachhead beside the fighters.
#[test]
fn a_landing_takes_fighters_over_its_zone_first_and_close_support_once_ashore() {
    let f: Value = serde_json::from_str(LANDING).unwrap();
    let mut geo = landing_geo(&f);
    let now = crate::plan_predicate::date_hour("1940.7.10").unwrap();
    let wings = wings_of(&f["air"]);
    let fighters: i64 = wings
        .iter()
        .filter(|w| w.role == Some("air_superiority"))
        .map(|w| w.planes)
        .sum();
    // the plan's condition names a war not fought (shown false): no cover
    let (rows, _) = invasion_rows(&f["plan"], &f["wars"], &geo, "GER", now, (fighters, 0), 0.5);
    assert!(rows.is_empty(), "{rows:?}");
    // its condition met (or one the picture cannot tell): the landing zone's air, once for both rows
    let mut plan = f["plan"].clone();
    for r in plan["invasions"].as_array_mut().unwrap() {
        r["when"] = Value::Null;
    }
    let (rows, unread) = invasion_rows(&plan, &f["wars"], &geo, "GER", now, (fighters, 0), 0.5);
    assert!(unread.is_empty());
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (
            rows[0].mission,
            rows[0].region,
            rows[0].base_state,
            rows[0].near
        ),
        ("air_superiority", 1, None, Some(127))
    );
    assert_eq!(rows[0].planes, (fighters as f64 * 0.5).ceil() as i64);
    let usable: BTreeSet<i64> = own(&fx())
        .into_iter()
        .chain(
            geo.iter()
                .filter(|(_, g)| g.controller == "GER")
                .map(|(s, _)| *s),
        )
        .collect();
    let bases = bases_of(&f["air"], &usable);
    let axis = vec![AxisRegion {
        region: 19,
        target: 28,
        contact: 1,
        ..Default::default()
    }];
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let km = f["air"]["km_per_pixel"].as_f64();
    let plan_with = |rows: &[PlanRow], geo: &BTreeMap<i64, Geo>| {
        let s = Situation {
            phase: Phase::War,
            axis: &axis,
            geo,
            km_per_unit: km,
            pending: &pending,
            refused: &refused,
            base_refused: &base_refused,
            fuel_ok: true,
            rows,
            hold_share: 0.6,
            bound: &BTreeMap::new(),
        };
        plan_wings(&s, &wings, &bases)
    };
    let p = plan_with(&rows, &geo);
    let landing: Vec<&Want> = p
        .wants
        .iter()
        .filter(|w| w.why.starts_with("plan row invasion"))
        .collect();
    let sent: i64 = landing
        .iter()
        .flat_map(|w| w.wings.iter())
        .map(|n| wings.iter().find(|w| &w.name == n).unwrap().planes)
        .sum();
    assert!(
        sent >= rows[0].planes,
        "{sent} of {} planes: {:?} {:?}",
        rows[0].planes,
        landing,
        p.faults
    );
    // a wing out of range moves to the nearest base in range by the computed distance, never one named
    for w in landing.iter().filter(|w| w.tool == REBASE) {
        let st = w.state.unwrap();
        let d = (geo[&st].x - geo[&127].x).hypot(geo[&st].z - geo[&127].z) * km.unwrap();
        assert!(d <= 550.0, "base {st} at {d} km");
    }
    assert!(
        landing.iter().any(|w| w.tool == REBASE),
        "the German bases are out of range of England: {landing:?}"
    );
    assert!(
        p.wants.iter().any(|w| w.region == Some(19)),
        "the front keeps the rest"
    );
    // ashore: the target ours, the war on: the fighters stay and close support takes the beachhead
    geo.get_mut(&127).unwrap().controller = "GER".into();
    let cas: i64 = wings
        .iter()
        .filter(|w| w.role == Some("cas"))
        .map(|w| w.planes)
        .sum();
    let (rows, _) = invasion_rows(&plan, &f["wars"], &geo, "GER", now, (fighters, cas), 0.5);
    assert!(
        rows.iter().any(|r| r.mission == "cas" && r.region == 1),
        "{rows:?}"
    );
    assert!(rows
        .iter()
        .any(|r| r.mission == "air_superiority" && r.region == 1));
    // no base in range at all: the wings stay on the front and the row says why
    let far: BTreeMap<i64, Geo> = geo
        .iter()
        .filter(|(s, _)| {
            !f["occupied"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["state_id"] == json!(s))
        })
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    let bases_far: Vec<Base> = bases
        .iter()
        .filter(|b| far.contains_key(&b.state))
        .cloned()
        .collect();
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &far,
        km_per_unit: km,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &rows[..1],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &bases_far);
    assert!(
        !p.wants
            .iter()
            .any(|w| w.why.starts_with("plan row invasion")),
        "{:?}",
        p.wants
    );
    assert!(
        p.faults
            .iter()
            .any(|x| x["reason"].as_str().is_some_and(|r| r.contains("none of"))),
        "{:?}",
        p.faults
    );
}

const POLAND_AIR: &str = include_str!("exec_air_fixtures/fbcd34ad_poland_air.json");

/// The record's axis at one Poland war day (regions, contact, fight, our share); the power is
/// not in that record: a shown region gets our share of a power of ten.
fn record_axis() -> Vec<AxisRegion> {
    let f: Value = serde_json::from_str(POLAND_AIR).unwrap();
    f["air_day"]["axis"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let pct = a["our_pct"].as_f64();
            AxisRegion {
                region: a["region"].as_i64().unwrap(),
                target: a["target"].as_i64().unwrap(),
                contact: a["contact"].as_u64().unwrap() as usize,
                fight: a["fight"].as_u64().unwrap() as usize,
                our_pct: pct,
                power: pct.map(|p| (p / 10.0, 10.0 - p / 10.0)),
                ..Default::default()
            }
        })
        .collect()
}

fn fighter(name: &str, planes: i64, over: Option<i64>) -> Wing {
    Wing {
        name: name.into(),
        kind: "small_plane_airframe_1".into(),
        role: Some("air_superiority"),
        planes,
        base_id: 13,
        base_state: 66,
        range_km: 1000.0,
        region: over,
        missions: if over.is_some() {
            vec!["air_superiority".into()]
        } else {
            vec![]
        },
        standing_by: over.is_none(),
        attached: false,
        transferring: false,
    }
}

/// REPLAY (the Poland war of campaign record fbcd34ad, hour 60792577): our attacks fought with 22
/// divisions under 12% ours over region 39 while the fighters stayed over region 38 at 69% ours
/// (4 divisions). Fighters beyond what keeps region 38 at the hold share now go to region 39; the
/// region keeps the planes that hold it, and nothing moves while no fought region is lost.
#[test]
fn replay_spare_fighters_over_a_held_region_go_where_our_attacks_fight_under_enemy_air() {
    let axis = record_axis();
    assert!(axis.iter().any(|a| a.region == 39 && a.short(0.6)));
    let wings: Vec<Wing> = (1..=6)
        .map(|i| fighter(&format!("JG {i}"), 40, Some(38)))
        .collect();
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let geo = BTreeMap::new();
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let spare = spare_fighters(&s, &wings, &|_| true);
    // 38: our 6.87 against 3.13; the hold share needs 4.695: 240 * 4.695 / 6.87 = 164.02 -> 165
    // planes kept, so one wing of 40 is spare (240 - 40 = 200 >= 165; 160 < 165)
    assert_eq!(spare.len(), 1, "{spare:?}");
    let p = plan_wings(&s, &wings, &[]);
    let to39: Vec<&Want> = p
        .wants
        .iter()
        .filter(|w| w.tool == MISSION && w.region == Some(39))
        .collect();
    assert_eq!(
        to39.iter().map(|w| w.wings.len()).sum::<usize>(),
        1,
        "{:?}",
        p.wants
    );
    assert!(
        !p.wants.iter().any(|w| w.region == Some(38)),
        "the kept wings are not re-ordered: {:?}",
        p.wants
    );
    assert!(p.faults.is_empty(), "{:?}", p.faults);
    // nothing lost under our attacks: no fighter is spare
    let calm: Vec<AxisRegion> = axis
        .iter()
        .cloned()
        .map(|mut a| {
            if a.region == 39 {
                a.our_pct = Some(65.0);
            }
            a
        })
        .collect();
    let s2 = Situation { axis: &calm, ..s };
    assert!(spare_fighters(&s2, &wings, &|_| true).is_empty());
}

/// REPLAY (the same record, the sea choice in force at the end of the Poland war): the escorts of
/// naval strikes took 1,189 fighter planes to sea regions while the land war's value was 1. With
/// the enemy holding the air over our attacks no fighter row leaves the land axis, and the
/// bombers' land value counts only regions where close support pays.
#[test]
fn replay_no_fighter_leaves_the_land_axis_while_the_enemy_holds_the_air_over_our_attacks() {
    let f: Value = serde_json::from_str(POLAND_AIR).unwrap();
    let axis = record_axis();
    let land = land_of(&axis, &[], 0.6);
    assert!(land.first);
    assert_eq!(
        land.bombers, 4.0,
        "region 38 alone pays close support: {land:?}"
    );
    let cands: Vec<sea::Candidate> = f["air_sea_axis"]["chosen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| sea::Candidate {
            mission: if c["mission"] == "air_superiority" {
                "air_superiority"
            } else {
                "naval_strike"
            },
            region: c["region"].as_i64().unwrap(),
            value: c["value"].as_f64().unwrap(),
            near: None,
            why: c["why"].as_str().unwrap().into(),
        })
        .collect();
    let mut nav = fighter("KFG 1", 30, None);
    nav.kind = "small_plane_naval_bomber_airframe_1".into();
    nav.role = Some("naval_strike");
    let wings = vec![fighter("JG 1", 300, Some(38)), nav];
    let w = sea::Weights::from_plan(&json!({}));
    let (sup, power, keep) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
    let air = sea::AirRead {
        sup: &sup,
        power: &power,
        keep: &keep,
    };
    let (rows, rec) = sea::rows(&cands, &wings, &[], land, &air, &w);
    assert!(
        rows.iter().all(|r| r.mission != "air_superiority"),
        "{rows:?}"
    );
    assert!(rows.is_empty(), "unescorted strikes are left too: {rows:?}");
    assert_eq!(rec["land_first"], json!(true));
    // the same choice before: fighters went to sea
    let (before, _) = sea::rows(
        &cands,
        &wings,
        &[],
        sea::Land::flat(f["air_sea_axis"]["land_value"].as_f64().unwrap()),
        &air,
        &w,
    );
    assert!(before.iter().any(|r| r.mission == "air_superiority"));
}

/// The day row's superiority per fought region: held, ahead, lost and unshown counted from the
/// region read; the record's day: one fought region lost (39), one ahead (38) short of the hold.
#[test]
fn the_day_row_counts_the_air_over_each_fought_region() {
    let v = superiority_day(&record_axis(), 0.6);
    assert_eq!(
        (
            v["fought_regions"].as_u64(),
            v["ahead"].as_u64(),
            v["lost"].as_u64(),
            v["held"].as_u64(),
            v["unshown"].as_u64()
        ),
        (Some(2), Some(1), Some(1), Some(1), Some(0)),
        "{v}"
    );
    assert_eq!(v["regions"][0]["region"], json!(39));
    assert!(v["regions"][0]["enemy_power"].as_f64().is_some());
}

/// A plan row's wing refused over its region with no base bringing it in range is left to the
/// front (the axis), never held idle by the row; the row's fault names the row, not a wing.
#[test]
fn a_wing_a_row_cannot_fly_flies_the_front_and_the_row_fault_names_the_row() {
    let axis = vec![AxisRegion {
        region: 38,
        target: 98,
        contact: 2,
        fight: 3,
        our_pct: Some(70.0),
        power: Some((7.0, 3.0)),
        ..Default::default()
    }];
    let row = PlanRow {
        id: "ap_cas".into(),
        mission: "air_superiority",
        region: 39,
        base_state: Some(77),
        airframe: None,
        planes: 100,
        near: None,
    };
    let w = fighter("JG 1", 40, None);
    let refused: BTreeSet<(String, i64, i64)> = [("JG 1".to_string(), 39, 13)].into();
    let (pending, base_refused) = (BTreeSet::new(), BTreeSet::new());
    let geo = BTreeMap::new();
    let rows = [row];
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &rows,
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &[w], &[]);
    assert!(
        p.wants.iter().any(|x| x.tool == MISSION
            && x.region == Some(38)
            && x.wings == vec!["JG 1".to_string()]),
        "{:?}",
        p.wants
    );
    assert!(
        p.faults
            .iter()
            .all(|f| f.get("wing").is_none() && f["row"] == json!("ap_cas")),
        "{:?}",
        p.faults
    );
}

/// The plan's `air.hold_share` is read, kept between one half and nearly all.
#[test]
fn the_hold_share_is_the_plans() {
    assert_eq!(hold_share(&json!({})), 0.6);
    assert_eq!(hold_share(&json!({"air": {"hold_share": 0.75}})), 0.75);
    assert_eq!(hold_share(&json!({"air": {"hold_share": 0.2}})), 0.5);
}

/// REPLAY (bed v1203-air-1 run 2, hour 60791906): our attacks fought in region 38 at 57% ours
/// (1138 against 853.1), below the hold share, while three sea escort rows took fighters by fixed
/// weights against the land value. With both sides' power read, the land axis takes the fighters
/// that bring it to the hold share first; the sea rows share only the rest.
#[test]
fn replay_the_land_axis_takes_its_hold_share_before_sea_rows() {
    let axis = vec![
        AxisRegion {
            region: 38,
            target: 87,
            contact: 5,
            fight: 31,
            our_pct: Some(57.2),
            power: Some((1138.0, 853.1)),
            ..Default::default()
        },
        AxisRegion {
            region: 22,
            target: 72,
            contact: 1,
            fight: 2,
            our_pct: None,
            power: None,
            ..Default::default()
        },
        AxisRegion {
            region: 19,
            target: 28,
            contact: 1,
            fight: 0,
            our_pct: Some(33.3),
            power: Some((95.0, 190.0)),
            ..Default::default()
        },
    ];
    let mut wings: Vec<Wing> = (0..10)
        .map(|i| fighter(&format!("JG {i}"), 100, Some(38)))
        .collect();
    wings.push(fighter("JG 77", 282, None));
    let land = land_of(&axis, &wings, 0.6);
    // 1000 planes give 1138 power over region 38; 60% there needs 853.1 * 1.5 power
    let need = (853.1f64 * 0.6 / 0.4 * 1000.0 / 1138.0).ceil() as i64;
    assert_eq!(land.fighter_need, Some(need), "{land:?}");
    let cands: Vec<sea::Candidate> = [1, 2, 3]
        .iter()
        .map(|r| sea::Candidate {
            mission: "air_superiority",
            region: *r,
            value: 2.0,
            near: None,
            why: format!("escort for naval_strike over region {r}"),
        })
        .collect();
    let w = sea::Weights::from_plan(&json!({}));
    let (sup, power, keep) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
    let air = sea::AirRead {
        sup: &sup,
        power: &power,
        keep: &keep,
    };
    let (rows, rec) = sea::rows(&cands, &wings, &[], land, &air, &w);
    let to_sea: i64 = rows.iter().map(|r| r.planes).sum();
    assert!(
        to_sea <= 1282 - need,
        "{to_sea} planes to sea leave the land axis short of its need {need}: {rec}"
    );
    assert_eq!(rec["land_fighter_need"], json!(need));
    // the old split (weights against the land value) left the land axis short
    let (before, _) = sea::rows(&cands, &wings, &[], sea::Land::flat(40.0), &air, &w);
    assert!(before.iter().map(|r| r.planes).sum::<i64>() > 1282 - need);
    // a sea region's enemy power caps its row at the planes it asks
    let power = BTreeMap::from([(1, (0.0, 10.0))]);
    let air = sea::AirRead {
        sup: &sup,
        power: &power,
        keep: &keep,
    };
    let (capped, _) = sea::rows(&cands, &wings, &[], land, &air, &w);
    let r1 = capped.iter().find(|r| r.region == 1).unwrap();
    assert_eq!(r1.planes, land.planes_for(10.0).unwrap().max(1));
}

/// A row whose order is out keeps its place among the best candidates (bed v1203-air-1: JG 77's
/// row flipped between sea regions 1, 8, 2 and 3 each decision while no order of it posted).
#[test]
fn a_row_whose_order_is_out_keeps_its_place() {
    let cands: Vec<sea::Candidate> = [(1, 4.0), (8, 3.9), (2, 3.8), (3, 3.7)]
        .iter()
        .map(|(r, v)| sea::Candidate {
            mission: "air_superiority",
            region: *r,
            value: *v,
            near: None,
            why: String::new(),
        })
        .collect();
    let wings = vec![fighter("JG 77", 100, None)];
    let w = sea::Weights::from_plan(&json!({}));
    let (sup, power) = (BTreeMap::new(), BTreeMap::new());
    let keep = BTreeSet::from([("air_superiority".to_string(), 3)]);
    let air = sea::AirRead {
        sup: &sup,
        power: &power,
        keep: &keep,
    };
    let (rows, _) = sea::rows(&cands, &wings, &[], sea::Land::flat(0.0), &air, &w);
    assert!(rows.iter().any(|r| r.region == 3), "{rows:?}");
    assert!(!rows.iter().any(|r| r.region == 2), "{rows:?}");
}

/// One standing refusal over a region from a base rules out every wing at that base with no
/// greater range; a wing of greater range, another base or a passing refusal is not ruled out.
#[test]
fn one_refusal_over_a_region_rules_out_the_base_for_wings_of_no_greater_range() {
    let mut short = fighter("JG 2", 50, None);
    short.range_km = 800.0;
    let mut long = fighter("JG 3", 50, None);
    long.range_km = 1200.0;
    let mut other = fighter("JG 4", 50, None);
    other.base_id = 14;
    let wings = vec![fighter("JG 1", 50, None), short, long, other];
    let refused = BTreeMap::from([
        (("JG 1".to_string(), 8, 13), (100, true)),
        (("JG 1".to_string(), 9, 13), (100, false)),
    ]);
    let out = widen_refusals(&refused, &wings);
    assert!(out.contains(&("JG 2".to_string(), 8, 13)));
    assert!(!out.contains(&("JG 3".to_string(), 8, 13)));
    assert!(!out.iter().any(|r| r.0 == "JG 4"));
    assert!(
        !out.contains(&("JG 2".to_string(), 9, 13)),
        "a passing refusal speaks for its wing alone"
    );
}

/// A core rule's hold (an equal order still pending) and the drop of an older copy of an order
/// are no answer of the game: the wing keeps its order (no refusal of the region, no new order).
#[test]
fn a_core_hold_or_an_older_copys_drop_keeps_the_wings_order() {
    let f = fx();
    let mut mem: BTreeMap<String, Value> = BTreeMap::new();
    mem.insert(OPERATION_ROW.into(), json!({"hour": 120, "ops": [{"op": "computed:POL", "group": "Army Group 1", "objective": 10}]}));
    let mut lane = AirLane::default();
    let pic = picture(&f, PEACE, 120, &f["air"]);
    let _ = lane.extra_reads(&pic, &mem);
    let d = lane.decide(&pic, &mem, &json!({}), &[], &[]);
    let first = d.orders.iter().find(|o| o.tool == MISSION).unwrap().clone();
    for result in [
        Result_::Refused("unchanged_cause".into()),
        Result_::Deferred("stale_at_post:110:121".into()),
    ] {
        let out = vec![Outcome {
            id: first.id.clone(),
            lane: "air",
            tool: first.tool.clone(),
            hour: 121,
            result,
        }];
        let pic = picture(&f, PEACE, 121, &f["air"]);
        let d2 = lane.decide(&pic, &mem, &json!({}), &out, &[]);
        assert!(lane.refused.is_empty(), "{:?}", lane.refused);
        assert!(lane.sent.contains_key(&first.id));
        assert!(
            !d2.orders
                .iter()
                .any(|o| o.objects.iter().any(|x| first.objects.contains(x))),
            "its wings were sent again"
        );
    }
}

/// An air order reaches the input up to a game day after its decision at speed: the core's post
/// tolerance for air is the lane's own hold on an order, a game day.
#[test]
fn an_air_order_is_posted_while_the_lane_still_holds_it() {
    assert_eq!(crate::exec_loop::post_tolerance(MISSION).1, DAY);
    assert_eq!(crate::exec_loop::post_tolerance(REBASE).1, DAY);
}

const R39H_CAS: &str = include_str!("exec_air_fixtures/r39h_1839_cas.json");

/// The record's close support wings, its state regions and one of its axes (fight, share).
fn cas_record(axis_key: &str) -> (Vec<Wing>, BTreeMap<i64, Geo>, Vec<AxisRegion>, Value) {
    let f: Value = serde_json::from_str(R39H_CAS).unwrap();
    let wings = wings_of(&json!({"wings": f["wings"]}));
    let geo: BTreeMap<i64, Geo> = f["regions"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(st, r)| {
            (
                st.parse().unwrap(),
                Geo {
                    region: r.as_i64(),
                    ..Default::default()
                },
            )
        })
        .collect();
    let axis = f[axis_key]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| AxisRegion {
            region: a["region"].as_i64().unwrap(),
            target: a["target"].as_i64().unwrap(),
            contact: a["contact"].as_u64().unwrap() as usize,
            fight: a["fight"].as_u64().unwrap() as usize,
            our_pct: a["our_pct"].as_f64(),
            ..Default::default()
        })
        .collect();
    (wings, geo, axis, f["battles"].clone())
}

fn cas_over(p: &Planned, region: i64) -> usize {
    p.wants
        .iter()
        .filter(|w| w.mission == Some("cas") && w.region == Some(region))
        .map(|w| w.wings.len())
        .sum()
}

/// REPLAY (battery record 6023c604 R39H Poland, hour 60791832): 18 of the 20 close support wings,
/// 1,329 of 1,474 planes, flew over region 38, whose battles let 684 close support planes in, while
/// our attacks in region 39 (6 divisions, 54 planes let in) had one wing and region 22 (4 divisions,
/// 162) one. Now region 38, the main effort (the most of our divisions attacking), keeps its wings
/// up to what its battles take and the surplus goes to the next attacked regions until their
/// battles are full; the rest stays over the main effort; the row carries its inputs.
#[test]
fn replay_close_support_fills_the_main_attack_up_to_its_battles_then_the_next() {
    let (wings, geo, mut axis, battles) = cas_record("war_axis");
    let caps = cas_caps_of(&battles);
    cap_regions(&mut axis, &caps, &geo);
    let cap = |r: i64| axis.iter().find(|a| a.region == r).and_then(|a| a.cas_cap);
    assert_eq!(
        (cap(38), cap(39), cap(22)),
        (Some(684), Some(54), Some(162))
    );
    // before: the record's wings
    let over = |r: i64| {
        wings
            .iter()
            .filter(|w| w.region == Some(r))
            .map(|w| w.planes)
            .sum::<i64>()
    };
    assert_eq!(
        (over(38), over(22), over(39)),
        (1402, 72, 0),
        "the recorded positions"
    );
    assert_eq!(
        mark_main(&mut axis, &[], &geo),
        "the most of our divisions attacking"
    );
    assert!(axis.iter().find(|a| a.region == 38).unwrap().main);
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &[]);
    // after: one wing to region 39 (74 planes, its battles take 54), two to region 22 (72 there + 77
    // is still under its 162; + 76 fills it)
    assert_eq!(cas_over(&p, 39), 1, "{:?}", p.wants);
    assert_eq!(cas_over(&p, 22), 2, "{:?}", p.wants);
    assert_eq!(
        cas_over(&p, 38),
        0,
        "the wings kept over the main effort take no order: {:?}",
        p.wants
    );
    let row = &p.records[0];
    assert_eq!(row["kind"], "cas_on_attack");
    assert_eq!(row["main_region"], 38);
    assert!(row["over_main"].as_i64().unwrap() >= 684, "{row}");
    let r = |reg: i64| {
        row["regions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["region"] == reg)
            .unwrap()
            .clone()
    };
    assert!(
        r(39)["cas"].as_i64().unwrap() >= 54 && r(22)["cas"].as_i64().unwrap() >= 162,
        "{row}"
    );
    assert_eq!(row["over_attacks"], json!(1474));
    // the enemy holding the air over the main effort: close support goes to the next attacked region
    let lost: Vec<AxisRegion> = axis
        .iter()
        .cloned()
        .map(|mut a| {
            if a.region == 38 {
                a.our_pct = Some(30.0);
            }
            a
        })
        .collect();
    let p2 = plan_wings(&Situation { axis: &lost, ..s }, &wings, &[]);
    assert!(
        cas_over(&p2, 38) == 0 && cas_over(&p2, 39) + cas_over(&p2, 22) >= 1,
        "{:?}",
        p2.wants
    );
}

/// REPLAY (the same record, before the war, hour 60791510): the close support went out by contact
/// states, 8 wings over region 38, 3 over region 22 and 5 over region 39 (its choose rows). The
/// first operation's contact nearest its objective is the main effort: every close support wing
/// goes there while no battle shows what it takes.
#[test]
fn replay_close_support_before_the_war_waits_over_the_main_effort() {
    let (mut wings, geo, mut axis, _) = cas_record("prepare_axis");
    for w in wings.iter_mut() {
        (w.region, w.missions, w.standing_by) = (None, vec![], true);
    }
    assert_eq!(
        mark_main(&mut axis, &[], &geo),
        "the first operation's contact nearest its objective"
    );
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::Prepare,
        axis: &axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &[]);
    assert_eq!(
        (cas_over(&p, 38), cas_over(&p, 39), cas_over(&p, 22)),
        (20, 0, 0),
        "{:?}",
        p.wants
    );
    assert!(
        p.records[0]["unread"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u == "cas_cap 38"),
        "{}",
        p.records[0]
    );
    // the units lane's main axis, when published, names the main effort
    let ops = vec![Operation {
        id: "computed:POL".into(),
        main_axis: vec![97],
        ..Default::default()
    }];
    let mut named = axis.clone();
    assert_eq!(mark_main(&mut named, &ops, &geo), "operation main_axis");
    let p = plan_wings(&Situation { axis: &named, ..s }, &wings, &[]);
    assert_eq!(cas_over(&p, 39), 20, "{:?}", p.wants);
}

#[test]
fn the_operation_row_carries_the_main_axis() {
    let mem: BTreeMap<String, Value> = BTreeMap::from([(
        OPERATION_ROW.to_string(),
        json!({"hour": 1, "ops": [{"op": "a", "main_axis": [97, 98]}, {"op": "b"}]}),
    )]);
    let ops = operations(&mem);
    assert_eq!(
        (ops[0].main_axis.clone(), ops[1].main_axis.clone()),
        (vec![97, 98], vec![])
    );
}

// ---- peace training: the fuel read's unit, the budget, the cap, the per-wing cause

fn tfuel(days: f64, stock: Option<f64>, net: Option<f64>) -> TrainFuel {
    TrainFuel {
        days: Ok(days),
        need_days: 30.0,
        stock,
        capacity: Some(371_500.0),
        net,
        reserve_share: Some(0.546),
        burn: Some(0.9),
        horizon: Some(42.9),
    }
}

/// Live run on b9f3fcdf (1936-1939): the top bar read "3.8 y", the lane compared 3.8 with a 30-day
/// deadline and no wing was sent to train for three years.
#[test]
fn the_fuel_field_counts_in_its_unit_and_an_unknown_unit_is_unknown() {
    assert_eq!(
        fuel_days(&json!({"value": 3.8, "unit": "years", "display": "3.8 y"}))
            .unwrap()
            .round(),
        1387.0
    );
    assert_eq!(
        fuel_days(&json!({"value": 358.0, "unit": "days"})).unwrap(),
        358.0
    );
    assert!(fuel_days(&json!({"value": 3.8}))
        .unwrap_err()
        .starts_with("UNKNOWN"));
    assert!(fuel_days(&Value::Null).is_err());
    let v = training_fuel(
        &TrainFuel {
            days: fuel_days(&json!({"value": 3.8, "unit": "years"})),
            ..tfuel(0.0, None, None)
        },
        0,
    );
    assert!(v.start, "{v:?}");
    let v = training_fuel(
        &TrainFuel {
            days: fuel_days(&json!({"value": 3.8})),
            ..tfuel(0.0, None, None)
        },
        0,
    );
    assert!(
        !v.start && !v.stand_down && v.row["unknown"].as_array().is_some_and(|u| !u.is_empty()),
        "{v:?}"
    );
}

#[test]
fn the_training_budget_is_the_stock_over_the_operations_reserve_at_the_burn_over_the_cap() {
    // 300,000 stock, reserve 0.546 x 371,500 = 202,839: room 97,161 at 0.9 x 42.9 = 2,516 planes
    let v = training_fuel(&tfuel(1000.0, Some(300_000.0), None), 0);
    assert!(
        v.start && v.planes_more.is_some_and(|p| (2400..2600).contains(&p)),
        "{v:?}"
    );
    // the measured net per day decides once read: a falling stock ends the cap under the reserve
    let v = training_fuel(&tfuel(1000.0, Some(210_000.0), Some(-400.0)), 500);
    assert!(!v.start && v.stand_down, "{v:?}");
    // under the operation's deadline at the present use: no start, the training wings stand down
    let v = training_fuel(&tfuel(20.0, Some(300_000.0), None), 100);
    assert!(!v.start && v.stand_down, "{v:?}");
    // the reserve unread counts against starting, never for it
    let v = training_fuel(
        &TrainFuel {
            reserve_share: None,
            ..tfuel(1000.0, Some(300_000.0), None)
        },
        0,
    );
    assert!(!v.start && !v.stand_down, "{v:?}");
    // the budget's room bounds the wings that start; the rest wait with its reason
    let wings = vec![
        fighter("A", 80, None),
        fighter("B", 80, None),
        fighter("C", 80, None),
    ];
    let want = Want {
        tool: MISSION,
        mission: Some("training"),
        state: Some(64),
        region: None,
        wings: vec!["A".into(), "B".into(), "C".into()],
        why: "peace".into(),
    };
    let budget = TrainVerdict {
        planes_more: Some(170),
        ..training_fuel(&tfuel(1000.0, Some(300_000.0), None), 0)
    };
    let (out, left) = shape_training(
        vec![want],
        &wings,
        &BTreeMap::new(),
        &BTreeSet::new(),
        &budget,
    );
    assert_eq!(out[0].wings, ["A", "B"]);
    assert_eq!(left.len(), 1);
    assert!(left[0].1.starts_with("fuel budget"), "{left:?}");
}

#[test]
fn a_group_training_the_game_did_not_take_is_asked_wing_by_wing_in_the_same_decision() {
    let f = fx();
    let mut air = f["air"].clone();
    let base = air["wings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["standing_by"] == json!(true))
        .unwrap()["air_base"]
        .clone();
    for w in air["wings"].as_array_mut().unwrap() {
        w["air_base"] = base.clone();
    }
    let mem: BTreeMap<String, Value> = BTreeMap::new();
    let mut lane = AirLane::default();
    let d = lane.decide(&picture(&f, PEACE, 100, &air), &mem, &json!({}), &[], &[]);
    let group = d
        .orders
        .iter()
        .find(|o| o.args["wings"].as_array().is_some_and(|w| w.len() > 1))
        .expect("one group order")
        .clone();
    let n = group.args["wings"].as_array().unwrap().len();
    let refused = vec![Outcome {
        id: group.id.clone(),
        lane: "air",
        tool: MISSION.into(),
        hour: 101,
        result: Result_::Refused("action_not_applied: mission_not_taken".into()),
    }];
    let d = lane.decide(
        &picture(&f, PEACE, 101, &air),
        &mem,
        &json!({}),
        &refused,
        &[],
    );
    let alone: Vec<&Order> = d
        .orders
        .iter()
        .filter(|o| o.args["mission"] == json!("training") && o.args["wing"].is_string())
        .collect();
    assert_eq!(alone.len(), n, "{:?}", d.orders);
    // the one the game refuses alone is not asked again from that base; the others trained
    let one = alone[0].id.clone();
    let refused = vec![Outcome {
        id: one,
        lane: "air",
        tool: MISSION.into(),
        hour: 102,
        result: Result_::Refused("action_not_applied: mission_not_taken".into()),
    }];
    lane.decide(
        &picture(&f, PEACE, 102, &air),
        &mem,
        &json!({}),
        &refused,
        &[],
    );
    for h in [102 + DAY, 102 + 5 * DAY] {
        let d = lane.decide(&picture(&f, PEACE, h, &air), &mem, &json!({}), &[], &[]);
        let named = |o: &Order| {
            o.args["wing"] == alone[0].args["wing"]
                || o.args["wings"]
                    .as_array()
                    .is_some_and(|w| w.contains(&alone[0].args["wing"]))
        };
        assert!(!d.orders.iter().any(named), "asked again at {h}");
    }
}

#[test]
fn a_wing_trained_to_the_cap_stands_down_and_trains_again_only_with_new_planes() {
    let f = fx();
    let mut air = f["air"].clone();
    let w0 = air["wings"][0].clone();
    let mut training = w0.clone();
    training["missions"] = json!(["training"]);
    training["standing_by"] = json!(false);
    training["region"] = Value::Null;
    air["wings"] = json!([training.clone()]);
    let name = training["wing"].as_str().unwrap().to_string();
    let plan = json!({"manage": {"air_training_days": 42.9}});
    let mem: BTreeMap<String, Value> = BTreeMap::new();
    let mut lane = AirLane::default();
    let d = lane.decide(&picture(&f, PEACE, 1000, &air), &mem, &plan, &[], &[]);
    assert!(
        !d.orders.iter().any(|o| o.tool == HOLD),
        "held before the cap"
    );
    let d = lane.decide(
        &picture(&f, PEACE, 1000 + 43 * DAY, &air),
        &mem,
        &plan,
        &[],
        &[],
    );
    let hold = d
        .orders
        .iter()
        .find(|o| o.tool == HOLD)
        .expect("held at the cap");
    assert_eq!(hold.args["wing"], json!(name));
    let row = d
        .records
        .iter()
        .find(|r| r["kind"] == json!("air_day"))
        .unwrap();
    assert!(
        row["not_training"][0]["why"]
            .as_str()
            .unwrap()
            .contains("cap"),
        "{row}"
    );
    // standing by at the cap with the same planes: not sent to train again, the day row says why
    let mut stood = w0.clone();
    stood["missions"] = json!([]);
    stood["standing_by"] = json!(true);
    stood["region"] = Value::Null;
    air["wings"] = json!([stood.clone()]);
    let outcome = vec![Outcome {
        id: hold.id.clone(),
        lane: "air",
        tool: HOLD.into(),
        hour: 1001 + 43 * DAY,
        result: Result_::Applied,
    }];
    let d = lane.decide(
        &picture(&f, PEACE, 1001 + 45 * DAY, &air),
        &mem,
        &plan,
        &outcome,
        &[],
    );
    assert!(
        !d.orders
            .iter()
            .any(|o| o.args["mission"] == json!("training")),
        "{:?}",
        d.orders
    );
    let row = d
        .records
        .iter()
        .find(|r| r["kind"] == json!("air_day"))
        .unwrap();
    assert_eq!(row["at_cap"], json!(1));
    // new planes joined: it trains again
    stood["aircraft"] = json!(stood["aircraft"].as_i64().unwrap() + 20);
    air["wings"] = json!([stood]);
    let d = lane.decide(
        &picture(&f, PEACE, 1001 + 47 * DAY, &air),
        &mem,
        &plan,
        &[],
        &[],
    );
    assert!(
        d.orders
            .iter()
            .any(|o| o.args["mission"] == json!("training")),
        "{:?}",
        d.orders
    );
}

/// Game-10 West rows (a live 1940 war bed): the axis as the day row read it, a plan row's
/// fighters or close support over the unattacked region, the attacked region beside it.
fn west_wing(name: &str, role: &'static str, planes: i64, region: i64) -> Wing {
    Wing {
        name: name.into(),
        kind: String::new(),
        role: Some(role),
        planes,
        base_id: 51,
        base_state: 51,
        range_km: 1000.0,
        region: Some(region),
        missions: vec![role.into()],
        standing_by: false,
        attached: false,
        transferring: false,
    }
}

fn west_row(id: &str, mission: &'static str, planes: i64) -> PlanRow {
    PlanRow {
        id: id.into(),
        mission,
        region: 5,
        base_state: Some(51),
        airframe: None,
        planes,
        near: None,
    }
}

fn west_plan(axis: &[AxisRegion], rows: &[PlanRow], wings: &[Wing]) -> Planned {
    let geo = BTreeMap::new();
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows,
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    plan_wings(&s, wings, &[])
}

/// Day 3 of the West war (air_day D:70492): region 19, where 18 attacking divisions fought, at
/// 22.8% (70 against 237); region 5 at 91.6% (1000 against 92) under the plan row's 547 fighter
/// planes. The row keeps the planes that hold region 5 at the hold share; of the rest, the planes
/// region 19 lacks to reach the hold share fly it (600 planes over 1000 power: 0.6 a unit; region
/// 19 needs 237 * 1.5 * 0.6 = 214 planes and has 42: 172 lacking, two wings of 100), the others
/// stay (no move nobody needs).
#[test]
fn a_plan_rows_fighters_beyond_its_hold_fly_the_attacked_region_under_the_line() {
    let axis = vec![
        AxisRegion {
            region: 19,
            target: 28,
            contact: 2,
            our_pct: Some(22.8),
            fight: 18,
            power: Some((70.0, 237.0)),
            due: false,
            ..Default::default()
        },
        AxisRegion {
            region: 5,
            target: 6,
            contact: 7,
            our_pct: Some(91.6),
            fight: 5,
            power: Some((1000.0, 92.0)),
            due: false,
            ..Default::default()
        },
    ];
    let wings: Vec<Wing> = (1..=6)
        .map(|i| west_wing(&format!("JG {i}"), "air_superiority", 100, 5))
        .collect();
    let rows = [west_row("ap_west_old_fighters", "air_superiority", 547)];
    let p = west_plan(&axis, &rows, &wings);
    let to19: usize = p
        .wants
        .iter()
        .filter(|w| w.tool == MISSION && w.region == Some(19))
        .map(|w| w.wings.len())
        .sum();
    assert_eq!(to19, 2, "{:?}", p.wants);
    assert!(
        !p.wants.iter().any(|w| w.region == Some(5)),
        "the kept wings keep their mission: {:?}",
        p.wants
    );
    assert_eq!(p.yielded.len(), 1, "{:?}", p.yielded);
    assert_eq!(p.yielded[0]["planes"], json!(200));
    assert_eq!(p.front.len(), 2);
    assert!(
        p.front
            .iter()
            .all(|m| m.spare && !m.rebase && m.from == Some(5) && m.region == 19),
        "{:?}",
        p.front
    );
    let row = front_support(&axis, &wings, &p, 0.6, json!({"battles": "read"}), &[]);
    assert_eq!(row["moves"].as_array().unwrap().len(), 2);
    assert_eq!(row["inputs"]["battles"], json!("read"));
    let r19 = row["regions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["region"] == json!(19))
        .unwrap();
    assert_eq!(r19["fighters"]["ordered"], json!(2));
    assert_eq!(r19["cas"]["why_none"], json!("no close-support wing"));
    // the attacked region held at the line: the row keeps all its fighters
    let held = vec![
        AxisRegion {
            our_pct: Some(61.0),
            power: Some((370.0, 237.0)),
            ..axis[0].clone()
        },
        axis[1].clone(),
    ];
    let p = west_plan(&held, &rows, &wings);
    assert!(
        p.wants.is_empty() && p.yielded.is_empty(),
        "{:?} {:?}",
        p.wants,
        p.yielded
    );
}

/// War day 0 of the West (D:69710 and the cas rows D:69722/69751): the plan's close-support row
/// over region 5, where no attack fought, while 18 divisions attacked in region 19. Once our share
/// over region 19 clears one half the close support flies it; under one half it waits.
#[test]
fn close_support_of_a_plan_row_follows_the_attacks_once_their_air_clears_the_line() {
    let axis = |pct: f64| {
        vec![
            AxisRegion {
                region: 5,
                target: 35,
                contact: 9,
                our_pct: Some(100.0),
                fight: 0,
                power: Some((570.0, 0.0)),
                due: false,
                ..Default::default()
            },
            AxisRegion {
                region: 19,
                target: 28,
                contact: 2,
                our_pct: Some(pct),
                fight: 18,
                power: Some((pct, 100.0 - pct)),
                due: false,
                ..Default::default()
            },
        ]
    };
    let wings: Vec<Wing> = (1..=3)
        .map(|i| west_wing(&format!("StG {i}"), "cas", 77, 5))
        .collect();
    let rows = [west_row("ap_west_old_cas", "cas", 231)];
    let p = west_plan(&axis(70.0), &rows, &wings);
    let to19: usize = p
        .wants
        .iter()
        .filter(|w| w.mission == Some("cas") && w.region == Some(19))
        .map(|w| w.wings.len())
        .sum();
    assert_eq!(to19, 3, "{:?}", p.wants);
    assert_eq!(p.yielded[0]["row"], json!("ap_west_old_cas"));
    // the attacked region's air lost: the row is not given up, the support waits
    let p = west_plan(&axis(0.0), &rows, &wings);
    assert!(
        p.yielded.is_empty() && !p.wants.iter().any(|w| w.region == Some(19)),
        "{:?}",
        p.wants
    );
    let row = front_support(&axis(0.0), &wings, &p, 0.6, json!({}), &[]);
    assert!(
        row["regions"][0]["cas"]["why_none"]
            .as_str()
            .unwrap()
            .contains("enemy holds the air"),
        "{row}"
    );
}

/// West war days 59-63 (D:88723, 90055): attacks fought again in region 5 at 62% then 48.9% while
/// the sea rows held the fighters. Under one half the sea candidates take no fighter; between one
/// half and the hold share the land axis takes its need first (and no row takes a wing flying over
/// the attack: a_row_over_another_region_never_strips_a_region_our_attacks_fight_in).
#[test]
fn the_sea_candidates_wait_while_the_enemy_holds_an_attacked_regions_air() {
    let axis = |pct: f64| {
        vec![AxisRegion {
            region: 5,
            target: 6,
            contact: 3,
            our_pct: Some(pct),
            fight: 22,
            power: Some((pct, 100.0 - pct)),
            due: false,
            ..Default::default()
        }]
    };
    assert!(land_of(&axis(48.9), &[], 0.6).first);
    let wings = vec![west_wing("JG 1", "air_superiority", 100, 5)];
    let land = land_of(&axis(55.0), &wings, 0.6);
    assert!(!land.first);
    assert!(land.fighter_need.is_some_and(|n| n > 100), "{land:?}");
}

/// West war day -1 (air_day D:69360): region 19, where the operation's attack was due, at 10.8%
/// (29 against 239), region 5 at 100% under the plan rows. Before any attack fights, the quiet
/// region's fighters beyond its hold go to the region where the attack is due; inside the band
/// between one half and the hold share nothing moves (no back and forth near the line).
#[test]
fn spare_fighters_go_where_an_attack_is_due_once_no_attack_fights_under_the_line() {
    let axis = |pct: f64| {
        vec![
            AxisRegion {
                region: 5,
                target: 35,
                contact: 9,
                our_pct: Some(100.0),
                fight: 0,
                power: Some((570.0, 0.0)),
                due: true,
                ..Default::default()
            },
            AxisRegion {
                region: 19,
                target: 28,
                contact: 1,
                our_pct: Some(pct),
                fight: 0,
                power: Some((pct, 100.0 - pct)),
                due: true,
                ..Default::default()
            },
        ]
    };
    let wings: Vec<Wing> = (1..=6)
        .map(|i| west_wing(&format!("JG {i}"), "air_superiority", 95, 5))
        .collect();
    let rows = [west_row("ap_west_old_fighters", "air_superiority", 547)];
    let p = west_plan(&axis(10.8), &rows, &wings);
    let to19: usize = p
        .wants
        .iter()
        .filter(|w| w.tool == MISSION && w.region == Some(19))
        .map(|w| w.wings.len())
        .sum();
    assert!(to19 >= 1, "{:?}", p.wants);
    assert!(
        p.front.iter().all(|m| m.region == 19 && m.spare),
        "{:?}",
        p.front
    );
    // 55%: under the hold share but over one half, no attack fights: nothing moves
    let p = west_plan(&axis(55.0), &rows, &wings);
    assert!(p.wants.is_empty() && p.front.is_empty(), "{:?}", p.wants);
    // a region no operation's border reaches is never a receiver
    let mut quiet = axis(10.8);
    quiet[1].due = false;
    assert!(west_plan(&quiet, &rows, &wings).front.is_empty());
}

/// West war days 47-63 (D:88723): the sea rows took the fighters over the attacked region. A row
/// over another region takes no wing that flies over a region our attacks fight in unless the
/// wing is spare; the row names the wings it left there.
#[test]
fn a_row_over_another_region_never_strips_a_region_our_attacks_fight_in() {
    let axis = vec![AxisRegion {
        region: 5,
        target: 6,
        contact: 3,
        our_pct: Some(62.0),
        fight: 29,
        power: Some((159.0, 97.0)),
        due: true,
        ..Default::default()
    }];
    let wings: Vec<Wing> = (1..=3)
        .map(|i| west_wing(&format!("JG {i}"), "air_superiority", 100, 5))
        .collect();
    let rows = [PlanRow {
        id: "sea_axis air_superiority 21".into(),
        mission: "air_superiority",
        region: 21,
        base_state: None,
        airframe: None,
        planes: 300,
        near: None,
    }];
    let p = west_plan(&axis, &rows, &wings);
    assert!(
        !p.wants
            .iter()
            .any(|w| w.region == Some(21) || w.tool == REBASE),
        "{:?}",
        p.wants
    );
    assert_eq!(
        p.yielded[0]["kept_over_attacks"],
        json!(3),
        "{:?}",
        p.yielded
    );
    // the same wings over a quiet region: the row takes them
    let calm = vec![AxisRegion {
        fight: 0,
        ..axis[0].clone()
    }];
    let p = west_plan(&calm, &rows, &wings);
    assert!(
        p.wants.iter().any(|w| w.region == Some(21)),
        "{:?}",
        p.wants
    );
}

/// A fought region under the line whose power the region read does not show is UNKNOWN: named
/// in the decision, and no spare fighter goes to it (an unread input counts against the move).
#[test]
fn an_unread_attacked_region_is_unknown_and_takes_no_spare_fighter() {
    let axis = vec![
        AxisRegion {
            region: 19,
            target: 28,
            contact: 2,
            our_pct: Some(20.0),
            fight: 18,
            power: None,
            due: true,
            ..Default::default()
        },
        AxisRegion {
            region: 5,
            target: 6,
            contact: 7,
            our_pct: Some(91.6),
            fight: 0,
            power: Some((1000.0, 92.0)),
            due: true,
            ..Default::default()
        },
    ];
    let wings: Vec<Wing> = (1..=6)
        .map(|i| west_wing(&format!("JG {i}"), "air_superiority", 100, 5))
        .collect();
    let p = west_plan(&axis, &[], &wings);
    assert!(
        p.front.is_empty() && !p.wants.iter().any(|w| w.region == Some(19)),
        "{:?}",
        p.wants
    );
    assert_eq!(p.unknown.len(), 1, "{:?}", p.unknown);
    assert_eq!(p.unknown[0]["power"], json!("UNKNOWN"));
}

/// A move is verified on the read a game day on: a wing over its region is kept; one that is not
/// (or that the read does not show) is re-decided from that base; a wing still transferring waits.
#[test]
fn a_front_move_is_verified_by_the_read_and_a_wing_that_did_not_arrive_is_re_decided() {
    let mut moves: BTreeMap<String, (i64, GameHour, i64)> = [
        ("JG 1".to_string(), (19, 100, 51)),
        ("JG 2".to_string(), (19, 100, 51)),
        ("JG 3".to_string(), (19, 100, 51)),
        ("JG 4".to_string(), (19, 120, 51)),
    ]
    .into();
    let mut moving = west_wing("JG 3", "air_superiority", 100, 5);
    moving.transferring = true;
    let wings = vec![
        west_wing("JG 1", "air_superiority", 100, 19),
        west_wing("JG 2", "air_superiority", 100, 5),
        moving,
    ];
    let (verified, missed) = verify_moves(&mut moves, &wings, 100 + DAY);
    assert_eq!(
        verified.len(),
        2,
        "JG 1 arrived, JG 2 did not: {verified:?}"
    );
    assert_eq!(missed, vec![("JG 2".to_string(), 19, 51)]);
    assert!(
        moves.contains_key("JG 3") && moves.contains_key("JG 4") && !moves.contains_key("JG 1")
    );
    // a wing the read does not show: UNKNOWN, counted as not arrived
    let (verified, missed) = verify_moves(&mut moves, &[], 120 + DAY);
    assert_eq!(missed.len(), 2, "{verified:?}");
    assert!(verified.iter().any(|v| v["over_now"] == json!("UNKNOWN")));
}

/// A geography on a line: state `st` at x = `x` (one map unit a km), in region `region`.
fn line_geo(points: &[(i64, f64, i64)]) -> BTreeMap<i64, Geo> {
    points
        .iter()
        .map(|(st, x, r)| {
            (
                *st,
                Geo {
                    x: *x,
                    z: 0.0,
                    region: Some(*r),
                    owner: String::new(),
                    controller: String::new(),
                },
            )
        })
        .collect()
}

fn cas_wing(name: &str, planes: i64, base_state: i64, over: Option<i64>) -> Wing {
    Wing {
        name: name.into(),
        kind: "small_plane_cas_airframe_1".into(),
        role: Some("cas"),
        planes,
        base_id: base_state,
        base_state,
        range_km: 300.0,
        region: over,
        missions: if over.is_some() {
            vec!["cas".into()]
        } else {
            vec![]
        },
        standing_by: over.is_none(),
        attached: false,
        transferring: false,
    }
}

/// CLOSE SUPPORT FOLLOWS THE ATTACKING ARMY: the attack left region 1 (no division fights there
/// now) for region 2; the wing over region 1 takes region 2 the same decision when its base
/// reaches it, else rebases to the own base with room nearest it (never past that base's room),
/// and the daily zone row shows region 2's air and the answer to its signal.
#[test]
fn close_support_follows_the_attacking_army_to_a_new_zone() {
    // bases: 10 at x 0, 20 at x 900 (room 50), 30 at x 1000 (room 200); region 1 at x 100, region 2 at x 1100
    let geo = line_geo(&[
        (10, 0.0, 9),
        (20, 900.0, 9),
        (30, 1000.0, 9),
        (101, 100.0, 1),
        (201, 1100.0, 2),
    ]);
    let axis = vec![
        AxisRegion {
            region: 1,
            target: 101,
            contact: 2,
            fight: 0,
            our_pct: Some(80.0),
            power: Some((8.0, 2.0)),
            ..Default::default()
        },
        AxisRegion {
            region: 2,
            target: 201,
            contact: 1,
            fight: 12,
            our_pct: Some(70.0),
            power: Some((7.0, 3.0)),
            main: true,
            ..Default::default()
        },
    ];
    let bases = vec![
        Base {
            state: 10,
            free: 0,
            full_km: BTreeMap::new(),
        },
        Base {
            state: 20,
            free: 50,
            full_km: BTreeMap::new(),
        },
        Base {
            state: 30,
            free: 200,
            full_km: BTreeMap::new(),
        },
    ];
    let wings = vec![cas_wing("StG 1", 80, 10, Some(1))];
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: Some(1.0),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &wings, &bases);
    // out of range from base 10 (1,100 km against 300): base 20 is nearer but has no room for 80
    let rebase: Vec<&Want> = p.wants.iter().filter(|w| w.tool == REBASE).collect();
    assert_eq!(rebase.len(), 1, "{:?}", p.wants);
    assert_eq!(rebase[0].state, Some(30));
    assert!(!p.wants.iter().any(|w| w.tool == MISSION), "{:?}", p.wants);
    let row = p
        .records
        .iter()
        .find(|r| r["kind"] == json!("cas_on_attack"))
        .unwrap();
    let sig = row["signal"].as_array().unwrap();
    assert_eq!(sig.len(), 1, "{row}");
    assert_eq!(sig[0]["region"], json!(2));
    assert!(
        sig[0]["answer"]
            .as_str()
            .is_some_and(|a| a.starts_with("UNANSWERED")),
        "a rebase is no answer the same day: {row}"
    );
    // next day the wing stands at base 30: close support over region 2, the signal answered
    let mut at30 = cas_wing("StG 1", 80, 30, None);
    at30.base_id = 30;
    let p = plan_wings(&s, &[at30], &bases);
    let m: Vec<&Want> = p.wants.iter().filter(|w| w.tool == MISSION).collect();
    assert_eq!(
        (m.len(), m[0].mission, m[0].region),
        (1, Some("cas"), Some(2)),
        "{:?}",
        p.wants
    );
    let row = p
        .records
        .iter()
        .find(|r| r["kind"] == json!("cas_on_attack"))
        .unwrap();
    assert_eq!(
        row["zones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["region"] == json!(2))
            .unwrap()["planes"]["cas"],
        json!(80),
        "{row}"
    );
    assert_eq!(row["signal"].as_array().unwrap().len(), 0, "{row}");
}

/// CLOSE SUPPORT UNDER A CONTESTED SKY: the enemy holds more of the air over the main attack but
/// our fighters fight there (our read power above none): close support flies it; where nobody of
/// ours contests the enemy's air it is held, with its reason.
#[test]
fn close_support_flies_where_our_fighters_contest_the_air_and_holds_where_none_do() {
    let geo = line_geo(&[(10, 0.0, 9), (101, 100.0, 1)]);
    let contested = vec![AxisRegion {
        region: 1,
        target: 101,
        contact: 1,
        fight: 50,
        our_pct: Some(27.0),
        power: Some((400.0, 1100.0)),
        main: true,
        ..Default::default()
    }];
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &contested,
        geo: &geo,
        km_per_unit: Some(1.0),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let wings = vec![cas_wing("KG 1", 90, 10, None)];
    let p = plan_wings(&s, &wings, &[]);
    assert!(
        p.wants
            .iter()
            .any(|w| w.tool == MISSION && w.mission == Some("cas") && w.region == Some(1)),
        "{:?}",
        p.wants
    );
    let open = vec![AxisRegion {
        power: Some((0.0, 1100.0)),
        our_pct: Some(0.0),
        ..contested[0].clone()
    }];
    let s2 = Situation { axis: &open, ..s };
    let p = plan_wings(&s2, &wings, &[]);
    assert!(
        !p.wants.iter().any(|w| w.mission == Some("cas")),
        "{:?}",
        p.wants
    );
    assert!(
        p.faults.iter().any(|f| f["reason"]
            .as_str()
            .unwrap_or("")
            .contains("no fighter of ours contests")),
        "{:?}",
        p.faults
    );
}

/// SUPERIORITY GOES TO THE MAIN EFFORT FIRST: two attacked regions under the hold share; the
/// free fighters fill the main effort's region before the other.
#[test]
fn superiority_goes_to_the_main_effort_first() {
    let geo = line_geo(&[(66, 0.0, 9), (101, 100.0, 1), (201, 150.0, 2)]);
    let axis = vec![
        AxisRegion {
            region: 1,
            target: 101,
            contact: 3,
            fight: 30,
            our_pct: Some(20.0),
            power: Some((20.0, 80.0)),
            ..Default::default()
        },
        AxisRegion {
            region: 2,
            target: 201,
            contact: 1,
            fight: 10,
            our_pct: Some(40.0),
            power: Some((40.0, 60.0)),
            main: true,
            ..Default::default()
        },
    ];
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: Some(1.0),
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &[],
        hold_share: 0.6,
        bound: &BTreeMap::new(),
    };
    let p = plan_wings(&s, &[fighter("JG 1", 100, None)], &[]);
    let m: Vec<&Want> = p.wants.iter().filter(|w| w.tool == MISSION).collect();
    assert_eq!(m.len(), 1, "{:?}", p.wants);
    assert_eq!(
        m[0].region,
        Some(2),
        "the main effort before the more lost region: {:?}",
        p.wants
    );
}

/// NO BACK AND FORTH BETWEEN TWO ROWS: a live 1940 war swapped two fighter wings between the
/// rows over regions 38 and 39 every half game day. A wing flying a row stays with it; a wing on
/// its way to a row (transferring, bound by the last order) counts for it, so no other row's wing
/// is taken.
#[test]
fn a_wing_stays_with_the_row_it_flies_and_one_on_its_way_counts() {
    let row = |id: &str, region: i64, base: i64| PlanRow {
        id: id.into(),
        mission: "air_superiority",
        region,
        base_state: Some(base),
        airframe: None,
        planes: 100,
        near: None,
    };
    let rows = vec![row("east", 39, 763), row("west", 38, 66)];
    let axis = vec![
        AxisRegion {
            region: 38,
            target: 98,
            contact: 2,
            fight: 0,
            our_pct: Some(70.0),
            power: Some((7.0, 3.0)),
            ..Default::default()
        },
        AxisRegion {
            region: 39,
            target: 99,
            contact: 2,
            fight: 0,
            our_pct: Some(90.0),
            power: Some((9.0, 1.0)),
            ..Default::default()
        },
    ];
    let geo = BTreeMap::new();
    let (pending, refused, base_refused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    // JG 134 flies the west row's region; JG 1 is on its way to the east row's base
    let mut moving = fighter("JG 1", 100, None);
    moving.transferring = true;
    let flying = fighter("JG 134", 100, Some(38));
    let bound: BTreeMap<String, String> = [("JG 1".to_string(), "east".to_string())].into();
    let s = Situation {
        phase: Phase::War,
        axis: &axis,
        geo: &geo,
        km_per_unit: None,
        pending: &pending,
        refused: &refused,
        base_refused: &base_refused,
        fuel_ok: true,
        rows: &rows,
        hold_share: 0.6,
        bound: &bound,
    };
    let p = plan_wings(&s, &[moving.clone(), flying.clone()], &[]);
    assert!(
        !p.wants
            .iter()
            .any(|w| w.wings.contains(&"JG 134".to_string())),
        "{:?}",
        p.wants
    );
    assert!(
        p.bound
            .contains(&("JG 134".to_string(), "west".to_string())),
        "{:?}",
        p.bound
    );
    // without the binding the east row (first in the plan) would take the west row's wing
    let s2 = Situation {
        bound: &BTreeMap::new(),
        ..s
    };
    let p = plan_wings(&s2, &[moving, flying], &[]);
    assert!(
        !p.wants
            .iter()
            .any(|w| w.wings.contains(&"JG 134".to_string())),
        "a wing flying a row stays with it: {:?}",
        p.wants
    );
}
