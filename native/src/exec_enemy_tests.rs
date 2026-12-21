//! Tests of the enemy reader: synthetic pictures for every piece, a recorded campaign's replay (a trimmed fixture
//! here; the whole run with `--ignored` and HOI4_ENEMY_REPLAY_DIR), and the cost at 300 and 1,200 divisions.
//! Test data uses made-up tags (AAA = the player); the replay fixture's names are data, not code.

use super::intent::{IntentKind, JoinAnswer};
use super::learn::{events, Calib, Event, Learner, ScriptPriors, Store};
use super::watch;
use super::*;
use crate::exec_core::{Assumption, Section};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

const ME: &str = "AAA";

fn picture(hour: Hour, sections: Vec<(&str, Value)>, extras: Vec<(&str, Value)>) -> Picture {
    let mut p = Picture {
        hour,
        ..Default::default()
    };
    for (k, v) in sections {
        p.sections.insert(
            k.to_string(),
            Section {
                counter: 1,
                body: Arc::new(v),
                hour,
                error: None,
            },
        );
        p.changed.insert(k.to_string());
    }
    for (k, v) in extras {
        p.extra.insert(extra_key(k, &json!({})), Arc::new(v));
    }
    p
}

/// A front: own state `own` (with `own_divs`) touching enemy state `theirs` held by `tag` with `seen` divisions.
struct Front {
    own: u32,
    own_divs: f64,
    theirs: u32,
    tag: &'static str,
    seen: f64,
}

fn wars(enemies: &[&str], fronts: &[Front], extra_borders: Vec<Value>) -> Value {
    let held: Vec<Value> = fronts
        .iter()
        .map(|f| json!({"state_id": f.theirs, "controller": f.tag, "owner": f.tag, "adjacent_own_states": [f.own],
                        "enemy_divisions": f.seen}))
        .collect();
    let threatened: Vec<Value> = fronts
        .iter()
        .map(|f| json!({"state_id": f.own, "owner": ME, "adjacent_hostile_states": [f.theirs], "hostile_tags": [f.tag],
                        "own_divisions": f.own_divs, "enemy_divisions": 0}))
        .collect();
    let mut borders: Vec<Value> = fronts
        .iter()
        .map(|f| json!({"neighbour_tag": f.tag, "hostile": true, "own_border_states": [f.own], "neighbour_states": [f.theirs],
                        "own_divisions_in_border_states": f.own_divs, "neighbour_divisions_in_border_states": f.seen,
                        "hostile_divisions_in_border_states": f.seen}))
        .collect();
    borders.extend(extra_borders);
    json!({"player": ME, "wars": {"enemies": enemies, "capitulated": []},
           "hostile_tags": enemies.iter().map(|t| json!({"tag": t})).collect::<Vec<_>>(),
           "borders": borders, "enemy_held_adjacent_states": held, "threatened_own_states": threatened,
           "occupied_own_states": []})
}

fn armies(own: &[(u32, f64)]) -> Value {
    let m: serde_json::Map<String, Value> =
        own.iter().map(|(s, n)| (s.to_string(), json!(n))).collect();
    json!({"armies": [{"army": "x", "states": m}]})
}

fn reader() -> EnemyReader {
    EnemyReader::new(Params::default(), Learner::default())
}

fn front_pic(hour: Hour, own_divs: f64, seen: f64) -> Picture {
    picture(
        hour,
        vec![
            ("clock", json!({"player": ME})),
            (
                "wars",
                wars(
                    &["BBB"],
                    &[Front {
                        own: 1,
                        own_divs,
                        theirs: 101,
                        tag: "BBB",
                        seen,
                    }],
                    vec![],
                ),
            ),
            ("armies", armies(&[(1, own_divs)])),
            ("battles", json!({"list": []})),
        ],
        vec![],
    )
}

// ---------------------------------------------------------------- 1. force

#[test]
fn force_counts_what_is_seen_and_the_band_holds_it() {
    let mut r = reader();
    let est = r.hour(&front_pic(1000, 3.0, 8.0));
    let f = est.forces.iter().find(|f| f.tag == "BBB").unwrap();
    assert_eq!(f.seen, 8.0);
    assert!(f.total.lo >= 8.0 && f.total.mean >= f.total.lo && f.total.hi >= f.total.mean);
    // no ledger: the unseen is the stated share of what is seen
    assert!((f.unseen.mean - 8.0 * Params::default().unseen_share).abs() < 1e-9);
    let s = est.segments.iter().find(|s| s.key == "1:BBB").unwrap();
    assert_eq!(s.seen, 8.0);
    assert_eq!(s.own, 3.0);
    assert!(s.band.lo <= s.band.mean && s.band.mean <= s.band.hi);
    assert!(
        est.unread.contains_key("intel_ledger"),
        "a missing ledger is named, never silent"
    );
}

#[test]
fn the_ledger_sets_the_total_with_a_band_that_narrows_with_intel() {
    let ledger = |intel: f64| json!({"countries": [{"tag": "BBB", "divisions": 100, "intel": {"army": intel}}]});
    let mut lo_intel = reader();
    let mut pic = front_pic(1000, 3.0, 8.0);
    pic.extra.insert(
        extra_key("hoi4_intel_ledger", &json!({})),
        Arc::new(ledger(0.2)),
    );
    let a = lo_intel
        .hour(&pic)
        .forces
        .iter()
        .find(|f| f.tag == "BBB")
        .unwrap()
        .clone();
    let mut hi_intel = reader();
    pic.extra.insert(
        extra_key("hoi4_intel_ledger", &json!({})),
        Arc::new(ledger(0.9)),
    );
    let b = hi_intel
        .hour(&pic)
        .forces
        .iter()
        .find(|f| f.tag == "BBB")
        .unwrap()
        .clone();
    assert_eq!(a.total.mean, 100.0);
    assert!((a.total.hi - a.total.lo) > (b.total.hi - b.total.lo));
    assert!(
        (a.unseen.mean - 92.0).abs() < 1e-9,
        "unseen = ledger - seen"
    );
    assert_eq!(a.ledger_total, Some(100.0));
}

#[test]
fn a_sighting_is_remembered_and_fades_and_an_empty_read_wipes_it() {
    let p = Params::default();
    let mut r = reader();
    // hour 0: 10 seen in 102 (a state behind the front, read once)
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 1,
            own_divs: 2.0,
            theirs: 101,
            tag: "BBB",
            seen: 1.0,
        }],
        vec![],
    );
    w["enemy_divisions_by_province"] = json!({"102": {"5": 10}});
    w["enemy_held_adjacent_states"].as_array_mut().unwrap().push(json!({"state_id": 102, "controller": "BBB", "adjacent_own_states": [1], "enemy_divisions": 10}));
    r.hour(&picture(
        0,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![],
    ));
    // hour 120: 102 still touches us but its count is unread (null)
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 1,
            own_divs: 2.0,
            theirs: 101,
            tag: "BBB",
            seen: 1.0,
        }],
        vec![],
    );
    w["enemy_held_adjacent_states"].as_array_mut().unwrap().push(json!({"state_id": 102, "controller": "BBB", "adjacent_own_states": [1], "enemy_divisions": null}));
    let est = r.hour(&picture(
        p.memory_half_life_h as Hour,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![],
    ));
    let s = est.segments.iter().find(|s| s.key == "1:BBB").unwrap();
    assert!(
        (s.remembered - 5.0).abs() < 0.01,
        "half after one half-life: {}",
        s.remembered
    );
    assert_eq!(s.age_h, Some(0), "101 is seen now");
    // read empty: the sighting is wiped
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 1,
            own_divs: 2.0,
            theirs: 101,
            tag: "BBB",
            seen: 1.0,
        }],
        vec![],
    );
    w["enemy_held_adjacent_states"].as_array_mut().unwrap().push(json!({"state_id": 102, "controller": "BBB", "adjacent_own_states": [1], "enemy_divisions": 0}));
    let est = r.hour(&picture(
        130,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![],
    ));
    let s = est.segments.iter().find(|s| s.key == "1:BBB").unwrap();
    assert_eq!(s.remembered, 0.0);
}

#[test]
fn a_probability_steers_the_shortfall_only_once_its_calibration_ranks_outcomes() {
    let mut store = Store::default();
    let mut c = Calib::default();
    for i in 0..200 {
        let p = (i % 10) as f64 / 10.0 + 0.05;
        c.add(p, (i * 7919 % 100) as f64 / 100.0 < p);
    }
    c.fit();
    assert!(c.platt.unwrap().0 >= learn::MIN_INFORMATIVE_SLOPE);
    store.calibration.insert("attack".into(), c);
    let mut r = EnemyReader::new(
        Params::default(),
        Learner::new(store, ScriptPriors::default()),
    );
    let est = r.hour(&front_pic(0, 0.0, 15.0));
    let t = est.threats.iter().find(|t| t.key == "1:BBB").unwrap();
    assert!(t.p_trusted && t.p_attack >= 0.5);
    assert!(
        (t.shortfall - t.worst).abs() < 1e-9,
        "trusted and likely: the shortfall is against the worst case"
    );
}

// ---------------------------------------------------------------- 2. intents

#[test]
fn massing_opposite_an_empty_state_is_an_attack_before_it_happens() {
    let mut r = reader();
    let quiet = r.hour(&front_pic(0, 4.0, 3.0));
    let pq = quiet.intent("attack:BBB:1:BBB").map(|i| i.p).unwrap_or(0.0);
    for h in [24, 48] {
        r.hour(&front_pic(h, 4.0, 3.0 + h as f64 / 6.0));
    }
    let massed = r.hour(&front_pic(72, 0.0, 15.0));
    let i = massed.intent("attack:BBB:1:BBB").expect("an attack intent");
    assert!(pq < 0.3, "quiet front: {pq}");
    assert!(i.p >= 0.8, "15 seen, none of ours: {}", i.p);
    assert_eq!(i.horizon_h, 72);
    assert!(i
        .evidence
        .iter()
        .any(|e| e.fact == "own_empty_enemy_across"));
    assert!(i
        .evidence
        .iter()
        .any(|e| e.fact == "seen_growth_72h" && e.value > 0.0));
    assert_eq!(i.since, Some(72));
    let t = massed.threats.iter().find(|t| t.key == "1:BBB").unwrap();
    assert!(t.worst >= t.expected && t.expected >= 15.0);
    assert!(
        !t.p_trusted,
        "no stored calibration: the probability steers nothing"
    );
    assert!(
        (t.shortfall - t.expected).abs() < 1e-9,
        "untrusted: the shortfall is against the expected force"
    );
    // the estimate as the unit allocator reads it
    let mut pic = front_pic(72, 0.0, 15.0);
    attach(&mut pic, &massed);
    let e = pic.extra(EXTRA_TOOL, &json!({})).unwrap();
    let row = e["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["state_id"] == 101)
        .unwrap();
    assert!(row["expected_divisions"].as_f64().unwrap() >= 15.0);
}

#[test]
fn an_enemy_army_in_a_neutral_is_an_offensive_through_it() {
    let neutral = json!({"neighbour_tag": "CCC", "hostile": false, "own_border_states": [2], "neighbour_states": [201],
                         "own_divisions_in_border_states": 0, "neighbour_divisions_in_border_states": 2,
                         "hostile_divisions_in_border_states": 6});
    let pic = picture(
        24,
        vec![
            ("clock", json!({"player": ME})),
            (
                "wars",
                wars(
                    &["BBB"],
                    &[Front {
                        own: 1,
                        own_divs: 5.0,
                        theirs: 101,
                        tag: "BBB",
                        seen: 4.0,
                    }],
                    vec![neutral],
                ),
            ),
        ],
        vec![(
            "hoi4_public_relations",
            json!({"relations": [{"kind": "guarantee", "from": "BBB", "to": "CCC"}]}),
        )],
    );
    let est = reader().hour(&pic);
    let i = est
        .intents
        .iter()
        .find(|i| i.kind == IntentKind::ThroughNeutral)
        .expect("through-neutral intent");
    assert_eq!(i.target, "country:CCC");
    assert_eq!(i.actor, "BBB");
    assert!(i.p >= 0.5, "{}", i.p);
    let t = est
        .threats
        .iter()
        .find(|t| t.key == "2:CCC")
        .expect("a threat on the neutral's segment");
    assert!(t.expected >= 6.0 && t.shortfall > 0.0);
}

fn coast_pic(hour: Hour, own_coast: f64, transports: f64) -> Picture {
    picture(
        hour,
        vec![
            ("clock", json!({"player": ME})),
            (
                "wars",
                wars(
                    &["BBB"],
                    &[Front {
                        own: 1,
                        own_divs: 5.0,
                        theirs: 101,
                        tag: "BBB",
                        seen: 4.0,
                    }],
                    vec![],
                ),
            ),
            ("armies", armies(&[(1, 5.0), (3, own_coast)])),
            (
                "fleets",
                json!({"sea_regions": [{"region_id": 7, "name": "s7", "enemy_side_dominance": 300.0, "own_side_dominance": 50.0, "contested_by_enemy": true}]}),
            ),
        ],
        vec![
            (
                "hoi4_coasts",
                json!({"states": [{"state_id": 3, "sea_regions": [7], "port": true, "victory_points": 10}]}),
            ),
            (
                "hoi4_enemy_fleets",
                json!({"fleets": [{"tag": "BBB", "sea_region": 7, "ships": 12, "transports": transports}]}),
            ),
        ],
    )
}

#[test]
fn transports_off_an_empty_port_are_a_landing_and_a_garrison_cools_it() {
    let est = reader().hour(&coast_pic(24, 0.0, 20.0));
    let i = est
        .intents
        .iter()
        .find(|i| i.kind == IntentKind::NavalInvasion)
        .expect("landing intent");
    assert_eq!(i.target, "coast:3");
    assert!(i.p >= 0.5, "{}", i.p);
    let c = est.coasts.iter().find(|c| c.key == "coast:3").unwrap();
    assert!(c.shortfall > 0.0);
    let held = reader().hour(&coast_pic(24, 3.0, 0.0));
    let j = held
        .intents
        .iter()
        .find(|i| i.kind == IntentKind::NavalInvasion)
        .map(|i| i.p)
        .unwrap_or(0.0);
    assert!(j < i.p);
    // without the coast read: nothing invented, the gap named
    let mut pic = coast_pic(24, 0.0, 20.0);
    pic.extra.remove(&extra_key("hoi4_coasts", &json!({})));
    let est = reader().hour(&pic);
    assert!(est
        .intents
        .iter()
        .all(|i| i.kind != IntentKind::NavalInvasion));
    assert!(est.unread.contains_key("coasts"));
}

#[test]
fn a_declaration_brings_the_guarantors_the_faction_and_the_scripted_protectors() {
    let mut scripts = ScriptPriors::default();
    scripts.add_text("X_protect = { allowed = { original_tag = FFF } enable = { always = yes } ai_strategy = { type = protect id = \"EEE\" value = 200 } }");
    let l = Learner::new(Store::default(), scripts);
    let pic = picture(
        24,
        vec![
            ("clock", json!({"player": ME})),
            ("wars", wars(&[], &[], vec![])),
        ],
        vec![(
            "hoi4_public_relations",
            json!({"relations": [
            {"kind": "guarantee", "from": "DDD", "to": "EEE"},
            {"kind": "faction:F1", "from": "EEE"}, {"kind": "faction:F1", "from": "GGG"}]}),
        )],
    );
    let r = EnemyReader::new(Params::default(), l);
    let JoinAnswer { joiners, unread } = r.joins_if_declared(&pic, "EEE");
    let p = |t: &str| {
        joiners
            .iter()
            .find(|j| j.tag == t)
            .map(|j| j.p)
            .unwrap_or(0.0)
    };
    assert!(p("DDD") >= 0.9);
    assert!(p("GGG") >= 0.9);
    assert!(p("FFF") > 0.5 && p("FFF") <= 0.6);
    assert!(unread.is_empty());
    // blind: the answer says so
    let blind = picture(
        24,
        vec![
            ("clock", json!({"player": ME})),
            ("wars", wars(&[], &[], vec![])),
        ],
        vec![],
    );
    assert!(!r.joins_if_declared(&blind, "EEE").unread.is_empty());
}

#[test]
fn a_faction_member_of_an_enemy_is_expected_to_join() {
    let pic = picture(
        24,
        vec![
            ("clock", json!({"player": ME})),
            (
                "wars",
                wars(
                    &["BBB"],
                    &[Front {
                        own: 1,
                        own_divs: 5.0,
                        theirs: 101,
                        tag: "BBB",
                        seen: 4.0,
                    }],
                    vec![],
                ),
            ),
        ],
        vec![(
            "hoi4_public_relations",
            json!({"relations": [{"kind": "faction:F1", "from": "BBB"}, {"kind": "faction:F1", "from": "HHH"}]}),
        )],
    );
    let est = reader().hour(&pic);
    let j = est.intent("join:HHH:country:HHH").expect("join intent");
    assert!(j.p >= 0.5, "{}", j.p);
}

#[test]
fn a_hostile_script_and_high_tension_make_a_declaration_likely() {
    let mut scripts = ScriptPriors::default();
    scripts.add_text("X = { allowed = { original_tag = FFF } ai_strategy = { type = declare_war id = AAA value = 200 } ai_strategy = { type = antagonize id = AAA value = 100 } }");
    let pic = |wt: f64| {
        picture(
            24,
            vec![
                ("clock", json!({"player": ME})),
                ("wars", wars(&[], &[], vec![])),
                ("diplomacy", json!({"world_tension": {"value": wt}})),
            ],
            vec![],
        )
    };
    let mut r = EnemyReader::new(
        Params::default(),
        Learner::new(Store::default(), scripts.clone()),
    );
    let hi = r
        .hour(&pic(0.9))
        .intent("declare:FFF:country:FFF")
        .map(|i| i.p)
        .unwrap();
    let mut r = EnemyReader::new(Params::default(), Learner::new(Store::default(), scripts));
    let lo = r
        .hour(&pic(0.1))
        .intent("declare:FFF:country:FFF")
        .map(|i| i.p)
        .unwrap_or(0.0);
    assert!(hi > lo);
    assert!(hi >= 0.15, "{hi}");
}

#[test]
fn surrender_progress_and_its_rate_give_a_capitulation_eta() {
    let w = |s: f64| {
        let mut w = wars(
            &["BBB"],
            &[Front {
                own: 1,
                own_divs: 5.0,
                theirs: 101,
                tag: "BBB",
                seen: 4.0,
            }],
            vec![],
        );
        w["per_enemy"] = json!({"BBB": {"surrender_progress": s, "surrender_limit": 1.0}});
        w
    };
    let mut r = reader();
    r.hour(&picture(
        0,
        vec![("clock", json!({"player": ME})), ("wars", w(0.50))],
        vec![],
    ));
    // 0.1 a week: 0.4 left = 28 days, inside the 30-day horizon
    let est = r.hour(&picture(
        24 * 7,
        vec![("clock", json!({"player": ME})), ("wars", w(0.60))],
        vec![],
    ));
    let i = est
        .intent("capitulation:BBB:country:BBB")
        .expect("capitulation intent");
    assert!(i.p > 0.5 && i.p < 0.8, "{}", i.p);
    let eta = i.evidence.iter().find(|e| e.fact == "eta_h").unwrap().value;
    assert!((eta - 24.0 * 28.0).abs() < 1.0, "{eta}");
}

#[test]
fn a_front_that_thins_while_we_win_reads_as_a_collapse() {
    let mut r = reader();
    let battle = |win: bool| {
        json!({"list": [{"our_side": "attacker", "state": 101, "winning": if win {"attacker"} else {"defender"},
        "attacker": {"tags": [ME], "engaged": 3}, "defender": {"tags": ["BBB"], "engaged": 2, "org_engaged_mean": 6.0}}]})
    };
    for (h, seen) in [(0, 20.0), (48, 15.0), (96, 10.0), (144, 6.0)] {
        r.hour(&picture(
            h,
            vec![
                ("clock", json!({"player": ME})),
                (
                    "wars",
                    wars(
                        &["BBB"],
                        &[Front {
                            own: 1,
                            own_divs: 20.0,
                            theirs: 101,
                            tag: "BBB",
                            seen,
                        }],
                        vec![],
                    ),
                ),
                ("battles", battle(true)),
            ],
            vec![],
        ));
    }
    let est = r.last.clone().unwrap();
    let mut r2 = reader();
    for h in [0, 48, 96, 144] {
        r2.hour(&picture(
            h,
            vec![
                ("clock", json!({"player": ME})),
                (
                    "wars",
                    wars(
                        &["BBB"],
                        &[Front {
                            own: 1,
                            own_divs: 20.0,
                            theirs: 101,
                            tag: "BBB",
                            seen: 20.0,
                        }],
                        vec![],
                    ),
                ),
                ("battles", battle(false)),
            ],
            vec![],
        ));
    }
    let steady = r2.last.clone().unwrap();
    let p = |e: &Estimate| {
        e.intent("collapse:BBB:country:BBB")
            .map(|i| i.p)
            .unwrap_or(0.0)
    };
    assert!(p(&est) > 0.5, "{}", p(&est));
    assert!(p(&steady) < p(&est));
}

#[test]
fn a_worn_salient_in_enemy_land_draws_a_counter_attack() {
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 5,
            own_divs: 2.0,
            theirs: 101,
            tag: "BBB",
            seen: 8.0,
        }],
        vec![],
    );
    w["threatened_own_states"][0]["owner"] = json!("BBB"); // our advance: a state of theirs we hold
    let pic = picture(
        24,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![(
            "own_divisions_by_state",
            json!({"5": {"divisions": 2, "org": 0.4}}),
        )],
    );
    let est = reader().hour(&pic);
    let i = est
        .intent("counter_attack:BBB:advance:5")
        .expect("counter-attack intent");
    assert!(i.p > 0.7, "{}", i.p);
}

// ---------------------------------------------------------------- 3. opportunity

#[test]
fn a_thin_enemy_with_its_force_elsewhere_is_an_opportunity() {
    let pic = picture(
        24,
        vec![
            ("clock", json!({"player": ME})),
            (
                "wars",
                wars(
                    &["BBB"],
                    &[
                        Front {
                            own: 1,
                            own_divs: 10.0,
                            theirs: 101,
                            tag: "BBB",
                            seen: 1.0,
                        },
                        Front {
                            own: 2,
                            own_divs: 10.0,
                            theirs: 102,
                            tag: "BBB",
                            seen: 20.0,
                        },
                    ],
                    vec![],
                ),
            ),
            ("armies", armies(&[(1, 10.0), (2, 10.0)])),
        ],
        vec![],
    );
    let est = reader().hour(&pic);
    let a = est.opportunities.iter().find(|o| o.key == "1:BBB").unwrap();
    let b = est.opportunities.iter().find(|o| o.key == "2:BBB").unwrap();
    assert!(
        a.score > b.score && a.score > 0.5,
        "{} vs {}",
        a.score,
        b.score
    );
    assert!(a.reserves_elsewhere > 0.9);
}

// ---------------------------------------------------------------- 4. assumptions

#[test]
fn assumptions_break_with_their_evidence() {
    let mut r = reader();
    let est = r.hour(&front_pic(0, 0.0, 15.0));
    let a = |id: &str, pred: &str| Assumption {
        id: id.into(),
        owner: "op1".into(),
        predicate: pred.into(),
    };
    let list = vec![
        a("f", "enemy_force_at_most:BBB:1:BBB:5"),
        a("f2", "enemy_force_at_most:*:1:50"),
        a("t", "enemy_total_at_most:BBB:10"),
        a("s", "enemy_stays_out:BBB"),
        a("n", "enemy_not_attacking:1:BBB"),
        a("x", "state_fully_controlled:1"), // not ours: the core's
    ];
    let v = View::from_picture(&front_pic(0, 0.0, 15.0));
    let broken = watch::check(&list, &est, Some(&v));
    let ids: Vec<&str> = broken.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, vec!["f", "t", "s", "n"]);
    assert_eq!(broken[0].certainty, "certain");
    assert!(!broken[0].evidence.is_empty());
    assert_eq!(broken[2].certainty, "certain");
    assert_eq!(
        watch::parse("enemy_no_landing:*"),
        Some(watch::Pred::NoLanding { state: None })
    );
}

// ---------------------------------------------------------------- 5. learning

#[test]
fn events_tell_a_land_attack_from_a_landing() {
    let v0 = View::from_picture(&front_pic(0, 2.0, 5.0));
    let mut o0 = observe(&v0);
    o0.own_states.insert(3); // a coastal state with no land contact
                             // hour 1: state 1 and state 3 held by the enemy
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 1,
            own_divs: 0.0,
            theirs: 101,
            tag: "BBB",
            seen: 5.0,
        }],
        vec![],
    );
    w["occupied_own_states"] = json!([{"state_id": 1, "controller": "BBB", "enemy_divisions": 5}, {"state_id": 3, "controller": "BBB", "enemy_divisions": 2}]);
    let v1 = View::from_picture(&picture(
        1,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![],
    ));
    let o1 = observe(&v1);
    let ev = events(Some(&o0), &o1, &v1);
    assert!(ev.contains(&Event::StateLost {
        state: 1,
        to: "BBB".into(),
        by_land: true,
        was_empty: false
    }));
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::StateLost {
            state: 3,
            by_land: false,
            ..
        }
    )));
}

#[test]
fn predictions_resolve_and_the_calibration_fits() {
    let mut c = Calib::default();
    // truth: the event happens with p^2 when we say p (an over-confident reader)
    let mut x: u64 = 7;
    for i in 0..600 {
        let p = (i % 10) as f64 / 10.0 + 0.05;
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u = (x >> 33) as f64 / (1u64 << 31) as f64;
        c.add(p, u < p * p);
    }
    c.fit();
    let (a, b) = c.platt.unwrap();
    let cal = |p: f64| intent::sigmoid(a * intent::logit(p) + b);
    assert!(
        cal(0.5) < 0.4,
        "the over-confident 0.5 is pulled down: {}",
        cal(0.5)
    );
    assert!(c.brier().unwrap() > 0.0);
    assert_eq!(c.reliability().len(), 10);

    // a reader's attack prediction resolves as a hit when the state falls
    let mut r = reader();
    r.hour(&front_pic(0, 0.0, 10.0));
    assert!(r.learn.pending.iter().any(|p| p.kind == IntentKind::Attack));
    let mut w = wars(
        &["BBB"],
        &[Front {
            own: 1,
            own_divs: 0.0,
            theirs: 101,
            tag: "BBB",
            seen: 10.0,
        }],
        vec![],
    );
    w["occupied_own_states"] = json!([{"state_id": 1, "controller": "BBB", "enemy_divisions": 10}]);
    r.hour(&picture(
        30,
        vec![("clock", json!({"player": ME})), ("wars", w)],
        vec![],
    ));
    let log = r.learn.drain_log();
    assert!(
        log.iter()
            .any(|x| x["kind"] == "attack" && x["outcome"] == true),
        "{log:?}"
    );
    let t = r.learn.tendency("BBB").unwrap();
    assert_eq!(t.attacks.n, 1);
    assert_eq!(t.attacks.into_empty, 1);
}

#[test]
fn the_store_round_trips_and_merges_runs() {
    let dir = std::env::temp_dir().join(format!("exec_enemy_store_{}", std::process::id()));
    let path = learn::store_path(&dir, &learn::ruleset_of(&[]));
    assert!(path.ends_with("opponents/vanilla.json"));
    let mut l = Learner::default();
    l.run.entry("BBB".into()).or_default().attacks.n = 2;
    l.run.get_mut("BBB").unwrap().max_seen = 40.0;
    l.end_run(5);
    l.store.save(&path).unwrap();
    let back = Store::load(&path);
    assert_eq!(back, l.store);
    let mut l2 = Learner::new(back, ScriptPriors::default());
    l2.run.entry("BBB".into()).or_default().attacks.n = 3;
    l2.end_run(9);
    assert_eq!(l2.store.opponents["BBB"].attacks.n, 5);
    assert_eq!(l2.store.runs, 2);
    // a learned size becomes the next run's prior when the ledger is unread
    assert_eq!(l2.total_prior("BBB"), Some(40.0));
    assert!(
        learn::ruleset_of(&["m2".into(), "m1".into()])
            == learn::ruleset_of(&["m1".into(), "m2".into()])
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn script_priors_read_rules_tags_and_conditions() {
    let mut s = ScriptPriors::default();
    s.add_text(
        "A = { allowed = { OR = { original_tag = PPP original_tag = QQQ } } enable = { has_war_with = RRR } \
           ai_strategy = { type = invade id = \"RRR\" value = 100 } ai_strategy = { type = role_ratio id = armor value = 5 } }\n\
         B = { enable = { always = yes } ai_strategy = { type = conquer id = SSS value = 40 } }",
    );
    assert_eq!(
        s.toward("PPP", &["invade"], "RRR"),
        50.0,
        "conditional counts half"
    );
    assert_eq!(s.toward("QQQ", &["invade"], "RRR"), 50.0);
    assert_eq!(
        s.toward("ZZZ", &["conquer"], "SSS"),
        40.0,
        "no allowed = every country"
    );
    assert!(s.by_tag["PPP"].iter().all(|r| r.kind != "role_ratio"));
}

#[test]
fn the_install_scripts_parse_when_present() {
    let home = std::env::var("HOME").unwrap_or_default();
    let root = std::path::PathBuf::from(home)
        .join("Library/Application Support/Steam/steamapps/common/Hearts of Iron IV");
    if !root.join("common/ai_strategy").exists() {
        return; // no install on this machine (CI)
    }
    let s = ScriptPriors::from_roots(&[root.as_path()]);
    assert!(s.files > 10);
    assert!(s.by_tag.len() > 10);
    assert!(s.digest.is_some());
}

// ---------------------------------------------------------------- recorded campaign replay (fixture)

fn fixture_pictures(fx: &Value) -> Vec<Picture> {
    fx["pictures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let h = r["hour"].as_i64().unwrap();
            let s = &r["sections"];
            let mut secs = vec![
                ("wars", s["wars"].clone()),
                ("battles", s["battles"].clone()),
            ];
            secs.push(("clock", json!({"player": s["wars"]["player"]})));
            for k in ["fleets", "diplomacy", "war_stats"] {
                if !s[k].is_null() {
                    secs.push((k, s[k].clone()));
                }
            }
            let mut extras = vec![(
                "own_divisions_by_state",
                r["extra"]["own_divisions_by_state"].clone(),
            )];
            if let Some(a) = r["extra"].get("hoi4_air_regions {}") {
                extras.push(("hoi4_air_regions", a.clone()));
            }
            picture(h, secs, extras)
        })
        .collect()
}

/// Score: for every own state the enemy took, was a threat on it at p >= 0.5 before it fell, and how early.
/// Baseline: today's reaction (after the loss: lead 0) and the "seen now outnumbers" rule without history.
pub(super) fn replay_score(pics: &[Picture], evs: &[Value]) -> Value {
    replay_with(reader(), pics, evs).0
}

fn replay_with(mut r: EnemyReader, pics: &[Picture], evs: &[Value]) -> (Value, EnemyReader) {
    let mut first_warn: BTreeMap<StateId, Hour> = BTreeMap::new();
    let mut first_naive: BTreeMap<StateId, Hour> = BTreeMap::new();
    let mut warned_hours: BTreeMap<StateId, Vec<(Hour, f64)>> = BTreeMap::new();
    let mut max_us = 0u64;
    let mut sum_us = 0u64;
    let mut alarms = 0usize;
    for pic in pics {
        let est = r.hour(pic);
        sum_us += est.micros["total"];
        max_us = max_us.max(est.micros["total"]);
        for t in &est.threats {
            if t.p_attack >= 0.5 {
                first_warn.entry(t.own_state).or_insert(pic.hour);
                alarms += 1;
            }
            warned_hours
                .entry(t.own_state)
                .or_default()
                .push((pic.hour, t.p_attack));
        }
        for s in &est.segments {
            if s.relation_war && s.seen > s.own {
                first_naive.entry(s.own_state).or_insert(pic.hour);
            }
        }
    }
    let mut rows = Vec::new();
    let (mut warned, mut naive, mut leads) = (0, 0, Vec::new());
    let mut losses = 0;
    for e in evs.iter().filter(|e| e["kind"] == "own_state_lost") {
        let s = e["detail"]["state_id"].as_u64().unwrap() as StateId;
        let h = e["hour"].as_i64().unwrap_or(0);
        if h < pics.first().map(|p| p.hour).unwrap_or(0)
            || h > pics.last().map(|p| p.hour).unwrap_or(0)
        {
            continue;
        }
        losses += 1;
        // the newest warning streak before the loss
        let before: Vec<&(Hour, f64)> = warned_hours
            .get(&s)
            .map(|v| v.iter().filter(|x| x.0 <= h).collect())
            .unwrap_or_default();
        let mut start = None;
        for (hh, p) in before.iter().rev() {
            if *p >= 0.5 {
                start = Some(*hh);
            } else {
                break;
            }
        }
        let n_ok = first_naive.get(&s).is_some_and(|x| *x <= h);
        if let Some(st) = start {
            warned += 1;
            leads.push(h - st);
        }
        if n_ok {
            naive += 1;
        }
        rows.push(
            json!({"state": s, "lost_hour": h, "warned_from": start, "lead_h": start.map(|x| h - x),
                         "naive_seen_gt_own": n_ok}),
        );
    }
    leads.sort();
    let med = leads.get(leads.len() / 2).copied();
    let cal = r.learn.calibration_json();
    (
        json!({"pictures": pics.len(), "losses": losses, "warned_before_loss": warned, "naive_rule_before_loss": naive,
           "median_lead_h": med, "alarm_rows": alarms, "losses_detail": rows, "calibration": cal,
           "us_mean": sum_us / pics.len().max(1) as u64, "us_max": max_us}),
        r,
    )
}

#[test]
fn replay_west_the_empty_border_is_flagged_before_the_states_fall() {
    let fx: Value =
        serde_json::from_str(include_str!("testdata/exec_enemy_replay_west.json")).unwrap();
    let pics = fixture_pictures(&fx);
    let score = replay_score(&pics, fx["events"].as_array().unwrap());
    eprintln!("west replay: {}", serde_json::to_string(&score).unwrap());
    let losses = score["losses"].as_u64().unwrap();
    let warned = score["warned_before_loss"].as_u64().unwrap();
    assert!(losses >= 5);
    // the bar: most states that fell were flagged before they fell, a day or more ahead
    assert!(warned * 3 >= losses * 2, "{warned} of {losses}");
    assert!(score["median_lead_h"].as_i64().unwrap_or(0) >= 24);
}

#[test]
#[ignore]
fn full_replay_score() {
    let dir = std::env::var("HOI4_ENEMY_REPLAY_DIR").expect("HOI4_ENEMY_REPLAY_DIR");
    let dir = std::path::PathBuf::from(dir);
    let text = std::fs::read_to_string(dir.join("pictures.jsonl")).unwrap();
    let rows: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let pics = fixture_pictures(&json!({"pictures": rows}));
    let evs: Vec<Value> = std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let score = replay_score(&pics, &evs);
    std::fs::write(
        dir.join("score.json"),
        serde_json::to_vec_pretty(&score).unwrap(),
    )
    .unwrap();
    // learning, out of sample: fit the calibration on the first half of the run, score the second half
    // with a fresh reader that carries only the stored knowledge (as the next run would)
    let mid = pics.len() / 2;
    let (_, mut first) = replay_with(reader(), &pics[..mid], &evs);
    first.learn.end_run(pics[mid].hour);
    let store = first.learn.store.clone();
    let (raw, _) = replay_with(reader(), &pics[mid..], &evs);
    let (cal, _) = replay_with(
        EnemyReader::new(
            Params::default(),
            Learner::new(store, ScriptPriors::default()),
        ),
        &pics[mid..],
        &evs,
    );
    // the calibration table bins p_raw; the Brier of the calibrated p is computed from the resolved log
    let brier = |v: &Value| v["calibration"]["attack"]["brier"].as_f64();
    let holdout = json!({"fit_on_pictures": mid, "second_half": {"warned_raw": raw["warned_before_loss"], "warned_calibrated": cal["warned_before_loss"],
        "losses": raw["losses"], "alarm_rows_raw": raw["alarm_rows"], "alarm_rows_calibrated": cal["alarm_rows"],
        "median_lead_h_raw": raw["median_lead_h"], "median_lead_h_calibrated": cal["median_lead_h"],
        "attack_brier_p_raw": brier(&raw)}, "platt_attack": first.learn.store.calibration.get("attack").and_then(|c| c.platt),
        "tendencies": first.learn.store.opponents.iter().filter(|(_, t)| t.attacks.n > 0).map(|(k, t)| json!({"tag": k,
            "attacks": t.attacks.n, "mean_ratio": t.attacks.ratio_sum / t.attacks.n as f64, "into_empty": t.attacks.into_empty,
            "landings": t.landings.n, "max_seen": t.max_seen})).collect::<Vec<_>>()});
    std::fs::write(
        dir.join("holdout.json"),
        serde_json::to_vec_pretty(&holdout).unwrap(),
    )
    .unwrap();
    eprintln!("{}", serde_json::to_string(&json!({"losses": score["losses"], "warned": score["warned_before_loss"],
        "naive": score["naive_rule_before_loss"], "median_lead_h": score["median_lead_h"], "us_mean": score["us_mean"]})).unwrap());
}

// ---------------------------------------------------------------- cost

fn synthetic(divs: usize, seed: u64) -> Picture {
    // own divisions over divs/10 front states; twice as many enemy divisions seen across
    let fronts = (divs / 10).max(1);
    let mut held = Vec::new();
    let mut threatened = Vec::new();
    let mut own = Vec::new();
    let mut by_prov = serde_json::Map::new();
    let mut battles = Vec::new();
    for i in 0..fronts {
        let o = 1 + i as u32;
        let t = 10_000 + i as u32;
        let tag = format!("E{:02}", i % 4);
        let seen = ((i as u64 * 7 + seed) % 30) as f64;
        held.push(json!({"state_id": t, "controller": tag, "owner": tag, "adjacent_own_states": [o, o + 1], "enemy_divisions": seen}));
        threatened.push(json!({"state_id": o, "owner": ME, "adjacent_hostile_states": [t], "hostile_tags": [tag], "own_divisions": 10, "enemy_divisions": 0}));
        own.push((o, 10.0));
        by_prov.insert(t.to_string(), json!({"1": seen}));
        if i % 5 == 0 {
            battles.push(json!({"our_side": "defender", "state": o, "winning": "defender",
                "attacker": {"tags": [tag], "engaged": 2, "org_engaged_mean": 30.0}, "defender": {"tags": [ME], "engaged": 2}}));
        }
    }
    let enemies: Vec<String> = (0..4).map(|i| format!("E{i:02}")).collect();
    let mut w = json!({"player": ME, "wars": {"enemies": enemies, "capitulated": []},
        "hostile_tags": enemies.iter().map(|t| json!({"tag": t})).collect::<Vec<_>>(), "borders": [],
        "enemy_held_adjacent_states": held, "threatened_own_states": threatened, "occupied_own_states": []});
    w["enemy_divisions_by_province"] = Value::Object(by_prov);
    picture(
        seed as Hour,
        vec![
            ("clock", json!({"player": ME})),
            ("wars", w),
            ("armies", armies(&own)),
            ("battles", json!({"list": battles})),
        ],
        vec![],
    )
}

fn bench(divs: usize) -> (u64, u64) {
    let mut r = reader();
    let mut hourly = Vec::new();
    let mut daily = Vec::new();
    for h in 0..72u64 {
        let pic = synthetic(divs, h);
        let t = crate::phase::thread_cpu_us();
        let est = r.hour(&pic);
        let us = crate::phase::thread_cpu_us().saturating_sub(t);
        if h % 24 == 0 {
            daily.push(us);
        } else {
            hourly.push(us);
        }
        assert!(!est.segments.is_empty());
    }
    hourly.sort();
    daily.sort();
    (hourly[hourly.len() / 2], daily[daily.len() / 2])
}

#[test]
fn bench_hour_and_day_at_300_and_1200_divisions() {
    let (h300, d300) = bench(300);
    let (h1200, d1200) = bench(1200);
    eprintln!("enemy reader us (median): 300 div hourly {h300} daily {d300}; 1200 div hourly {h1200} daily {d1200}");
    // a game hour at speed 5 is tens of milliseconds; the reader must stay a small share of it even in a
    // debug build
    assert!(h1200 < 50_000 && d1200 < 100_000, "{h1200} {d1200}");
}
