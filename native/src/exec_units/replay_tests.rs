//! Replays from recorded runs.
//! - A recorded 1936 Germany run: the Poland declaration of 1940.06.19 went out
//!   with no own division on the border with France, Poland's guarantor; France then held the
//!   border with 19 divisions against 0. The fixture is that run's own state at 1940.06.15.09
//!   (four days before) and 1940.06.22.03 (three days after), trimmed (fixtures/
//!   declaration_1940.json). The coverage the declaration rule reads must say "not held".
//! - native/tests/replay/1940.08.02.05: recorded hoi4_armies / hoi4_wars / hoi4_battles /
//!   hoi4_province_graph bodies: the whole hour runs from real bodies.

use serde_json::{json, Value};
use std::collections::BTreeSet;

use super::alloc::{allocate, AllocParams};
use super::core_draft::Picture;
use super::front::{Coverage, FrontModel, FrontParams, Relation};
use super::lane::UnitsLane;
use super::odds::GroundRules;
use super::world::{TemplateBook, World};

fn moment(name: &str) -> Picture {
    let f: Value = serde_json::from_str(include_str!("fixtures/declaration_1940.json")).unwrap();
    let m = &f["moments"][name];
    Picture::from_bodies(
        1,
        &[
            ("clock", json!({"player": m["player"]})),
            ("armies", m["armies"].clone()),
            ("wars", m["wars"].clone()),
        ],
        &[("hoi4_supply", json!({}), m["supply"].clone())],
    )
}

fn front(p: &Picture) -> (World, FrontModel) {
    let w = World::from_picture(p, &TemplateBook::default(), &json!({}));
    let m = FrontModel::build(
        &w,
        &TemplateBook::default(),
        &FrontParams::default(),
        &GroundRules::vanilla(),
    );
    (w, m)
}

#[test]
fn the_poland_declaration_finds_the_french_border_empty() {
    let (w, m) = front(&moment("1940.06.15.09"));
    assert_eq!(w.player.as_deref(), Some("GER"));
    assert!(w.divs.len() > 150);
    // the target and its guarantors (the declaration rule names them)
    let tags = ["POL", "FRA", "ENG"];
    let fra = m.coverage(&["FRA"]);
    assert!(
        !fra.is_empty(),
        "the French border is a segment before any war"
    );
    assert!(fra.iter().all(|r| r.1 == Coverage::Empty), "{fra:?}");
    assert_ne!(m.border_coverage(&tags), Coverage::Held);
    assert!(m.missing(&tags) > 0);
    // the Polish border itself was manned
    assert!(m.coverage(&["POL"]).iter().any(|r| r.2 > 0));
}

#[test]
fn after_the_declaration_the_allocation_sends_force_west() {
    let p = moment("1940.06.22.03");
    let (w, m) = front(&p);
    let fra: Vec<_> = m.segments.iter().filter(|s| s.tag == "FRA").collect();
    assert!(fra.iter().all(|s| s.relation == Relation::War));
    assert!(fra.iter().all(|s| s.coverage == Coverage::Empty));
    let a = allocate(
        &w,
        &m,
        &FrontParams::default(),
        &GroundRules::vanilla(),
        &AllocParams::default(),
        &Default::default(),
        None,
        1,
    );
    for s in &fra {
        // an attacked stretch is held by its attackers (its holders join the attack quota)
        let q = a.quota[&s.key];
        assert!(
            q.0 + q.1 >= s.need.min(1),
            "{} gets holders or attackers: {q:?}",
            s.key
        );
    }
    // the hour as the lane runs it: the French segments are manned or the reason is named
    let mut lane = UnitsLane::default();
    let r = lane.decide(&p, &json!({}), &[]);
    eprintln!("[replay declaration 1940.06.22.03] {}", r.json);
    assert!(r.json["segments"].as_u64().unwrap() >= fra.len() as u64);
}

fn recorded(dir: &str) -> Option<Picture> {
    let path = format!(
        "{}/tests/replay/{dir}/bodies.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(path).ok()?;
    let mut sections: Vec<(&'static str, Value)> = Vec::new();
    let mut extra: Vec<(&str, Value, Value)> = Vec::new();
    for line in text.lines() {
        let r: Value = serde_json::from_str(line).ok()?;
        let body = r["body"].clone();
        match (r["tool"].as_str()?, r["args"].clone()) {
            ("hoi4_armies", a) if a == json!({}) => sections.push(("armies", body)),
            ("hoi4_wars", a) if a == json!({}) => sections.push(("wars", body)),
            ("hoi4_battles", _) => sections.push(("battles", body)),
            ("hoi4_overview", _) => sections.push(("clock", body)),
            ("hoi4_province_graph", a) => extra.push(("hoi4_province_graph", a, body)),
            _ => {}
        }
    }
    Some(Picture::from_bodies(2, &sections, &extra))
}

#[test]
fn a_recorded_war_hour_runs_from_real_bodies() {
    let Some(p) = recorded("1940.08.02.05") else {
        eprintln!("replay folder absent: skipped");
        return;
    };
    let (w, m) = front(&p);
    assert!(w.armies.len() > 5, "{}", w.summary());
    assert!(!w.enemies.is_empty());
    assert!(!m.segments.is_empty(), "{}", w.summary());
    assert!(!w.battles.is_empty());
    let mut lane = UnitsLane::default();
    let r = lane.decide(&p, &json!({}), &[]);
    eprintln!("[replay 1940.08.02.05] {}", r.json);
    assert!(r.json["skipped"].is_null());
}

fn poland_war(hour: i64) -> Picture {
    let f: Value = serde_json::from_str(include_str!("fixtures/poland_war_1939.json")).unwrap();
    Picture::from_bodies(
        hour,
        &[
            ("clock", json!({"player": f["player"]})),
            ("armies", f["armies"].clone()),
            ("wars", f["wars"].clone()),
            ("divisions", f["divisions"].clone()),
        ],
        &[],
    )
}

/// The live 1939 Poland bed: 14 days at war and no attack order. The lane, given the war hour
/// as the game read it (six armies on the Polish border, the war with Poland in the wars read),
/// must name an operation against Poland at once and send the orders that fight it.
#[test]
fn a_war_that_exists_is_fought_from_the_first_hour() {
    let mut lane = UnitsLane::default();
    let mut tools: std::collections::BTreeMap<String, usize> = Default::default();
    for h in 0..48 {
        let r = lane.decide(&poland_war(60_791_157 + h), &json!({}), &[]);
        if h == 0 || h == 47 {
            eprintln!(
                "[replay poland war +{h}] ops {} control {} orders {}",
                r.json["ops"], r.json["control"], r.json["orders"]
            );
            for rec in &r.records {
                eprintln!(
                    "  record {}",
                    rec.to_string().chars().take(300).collect::<String>()
                );
            }
        }
        for o in &r.orders {
            *tools.entry(o.tool.clone()).or_default() += 1;
        }
    }
    eprintln!("[replay poland war] tools {tools:?}");
    let ops = lane
        .mem
        .ops
        .iter()
        .filter(|o| o.enemies.iter().any(|e| e == "POL"))
        .count();
    assert!(ops > 0, "an operation against Poland");
    let attack = [
        "hoi4_army_front",
        "hoi4_army_plan",
        "hoi4_army_offensive",
        "hoi4_army_move",
    ];
    assert!(
        attack.iter().any(|t| tools.contains_key(*t)),
        "an order that fights the war: {tools:?}"
    );
}

fn poland_lines(hour: i64) -> Picture {
    let f: Value = serde_json::from_str(include_str!("fixtures/poland_lines_1939.json")).unwrap();
    Picture::from_bodies(
        hour,
        &[
            ("clock", json!({"player": f["player"]})),
            ("armies", f["armies"].clone()),
            ("wars", f["wars"].clone()),
            ("divisions", f["divisions"].clone()),
        ],
        &[],
    )
}

/// The second live Poland bed (28.8 days at war, no state taken): every offensive line went to
/// one province of state 72, per army; Army 21 held a one-province front and Army 19 two fronts,
/// both with no offensive. From its last reads, by the simple plan: the army group on the border
/// gets ONE offensive at a single objective (no per-army lines, no `states` form for a group);
/// no line order outranks an execute.
#[test]
fn the_war_goes_by_one_group_offensive_not_per_army_lines() {
    let mut lane = UnitsLane::default();
    let mut sent: Vec<(String, Value)> = Vec::new();
    let mut group_front: Option<(String, Value)> = None;
    for h in 0..20 {
        let mut p = poland_lines(60_791_800 + h);
        // the group front the lane drew stands in the next read
        if let Some((g, front)) = &group_front {
            let mut a = p.body("armies").cloned().unwrap();
            for x in a["army_groups"].as_array_mut().unwrap() {
                if x["army_group"] == g.as_str() {
                    x["plan"] = json!([front]);
                }
            }
            p = Picture::from_bodies(
                60_791_800 + h,
                &[
                    ("clock", json!({"player": "GER"})),
                    ("armies", a),
                    ("wars", p.body("wars").cloned().unwrap()),
                    ("divisions", p.body("divisions").cloned().unwrap()),
                ],
                &[],
            );
        }
        let r = lane.decide(&p, &json!({}), &[]);
        for o in &r.orders {
            if o.tool == "hoi4_army_front"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("Army Group"))
            {
                group_front = Some((
                    o.args["army"].as_str().unwrap().to_string(),
                    json!({"id": 9, "kind": "front", "line": {"states": o.args["own_states"]}, "offensives": []}),
                ));
            }
            sent.push((o.tool.clone(), o.args.clone()));
            if o.tool.starts_with("hoi4_army_front") || o.tool == "hoi4_army_offensive" {
                assert!(o.value < 4.0, "a line never outranks the execute");
            }
        }
    }
    let offs: Vec<&Value> = sent
        .iter()
        .filter(|s| s.0 == "hoi4_army_offensive")
        .map(|s| &s.1)
        .collect();
    eprintln!("[replay poland lines] offensives {offs:?}");
    assert!(!offs.is_empty(), "an offensive");
    assert!(
        offs.iter().all(|a| a["army"]
            .as_str()
            .is_some_and(|n| n.starts_with("Army Group"))),
        "only the group draws: {offs:?}"
    );
    assert!(
        offs.iter().all(|a| a.get("states").is_none()),
        "a single objective for a group: {offs:?}"
    );
}

/// A war on a fake that hands over states when the odds say so, from the Poland war bed's last
/// reads (plans cleared): an executing army's offensive objective falls two game days after the
/// line was drawn; the army moves into it; the states behind it (a small invented interior with
/// Warsaw at 30 victory points) come into view; Poland capitulates when Warsaw falls. Every army
/// with a piece of the border keeps a front, an offensive and the next objective drawn in the
/// hour its last one fell; no line order goes out twice with the same arguments.
#[test]
fn a_campaign_of_objectives_in_sequence_runs_to_capitulation() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/poland_lines_1939.json")).unwrap();
    let mut armies = f["armies"].clone();
    for a in armies["armies"].as_array_mut().unwrap() {
        a["plan"] = json!([]);
        a["plan_executing"] = json!(false);
    }
    let mut wars = f["wars"].clone();
    // the interior behind the first row: state -> (the states behind it); victory points
    let behind: BTreeMap<u32, Vec<u32>> = [
        (98, vec![10]),
        (87, vec![10, 11]),
        (97, vec![12]),
        (762, vec![11]),
        (72, vec![11]),
        (86, vec![87]),
        (12, vec![10]),
        (11, vec![10]),
    ]
    .into_iter()
    .collect();
    let vp: BTreeMap<u32, f64> = [(10, 30.0), (11, 5.0), (12, 3.0), (86, 2.0), (85, 1.0)]
        .into_iter()
        .collect();
    let mut taken: BTreeSet<u32> = BTreeSet::new();
    let mut drawn_at: BTreeMap<String, (u32, i64)> = BTreeMap::new();
    let mut lane = UnitsLane::default();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut repeats: Vec<String> = Vec::new();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut next_drawn_same_hour = 0;
    let mut fell = 0;
    let mut objectives: Vec<(String, u32)> = Vec::new();
    let t0 = 60_791_800i64;
    let mut end = None;
    let mut idle_after_fall: Vec<String> = Vec::new();
    for h in 0..(60 * 24) {
        let hour = t0 + h;
        // hand over the states whose time has come
        let mut fell_now: Vec<String> = Vec::new();
        for (army, (st, at)) in drawn_at.clone() {
            // an army, or an army group (its armies executing)
            let executing = armies["armies"].as_array().unwrap().iter().any(|a| {
                (a["army"] == army.as_str() || a["army_group"] == army.as_str())
                    && a["plan_executing"] == true
            });
            if executing && hour - at >= 48 && !taken.contains(&st) {
                taken.insert(st);
                fell += 1;
                fell_now.push(army.clone());
                // the army advances into it
                for d in f["divisions"]["divisions"].as_array().unwrap() {
                    let _ = d;
                }
                // the army (a group's first army) advances into it
                let lead = armies["armies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["army"] == army.as_str() || a["army_group"] == army.as_str())
                    .and_then(|a| a["army"].as_str().map(str::to_string))
                    .unwrap_or_default();
                for a in armies["armies"].as_array_mut().unwrap() {
                    if a["army"] == lead.as_str() {
                        let n = a["division_count"].clone();
                        a["states"] = json!({st.to_string(): n});
                    }
                }
                // the enemy's states behind it come into view; the taken one is ours
                let rows = wars["enemy_held_adjacent_states"].as_array_mut().unwrap();
                rows.retain(|r| r["state_id"] != st);
                for b in behind.get(&st).into_iter().flatten() {
                    if taken.contains(b) {
                        continue;
                    }
                    if let Some(r) = rows.iter_mut().find(|r| r["state_id"] == *b) {
                        r["adjacent_own_states"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(st));
                    } else {
                        rows.push(json!({"state_id": b, "owner": "POL", "controller": "POL", "name": format!("s{b}"),
                            "victory_points": vp.get(b).copied().unwrap_or(1.0), "adjacent_own_states": [st]}));
                    }
                }
                for bd in wars["borders"].as_array_mut().unwrap() {
                    if bd["neighbour_tag"] == "POL" {
                        bd["own_border_states"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(st));
                        bd["neighbour_states"]
                            .as_array_mut()
                            .unwrap()
                            .retain(|x| x != st);
                        for b in behind.get(&st).into_iter().flatten() {
                            if !taken.contains(b)
                                && !bd["neighbour_states"]
                                    .as_array()
                                    .unwrap()
                                    .contains(&json!(b))
                            {
                                bd["neighbour_states"]
                                    .as_array_mut()
                                    .unwrap()
                                    .push(json!(b));
                            }
                        }
                    }
                }
                drawn_at.remove(&army);
                if st == 10 {
                    end = Some(h);
                }
            }
        }
        if end.is_some() {
            break;
        }
        // divisions rows from each army's states
        let mut rows = Vec::new();
        for a in armies["armies"].as_array().unwrap() {
            let st: u64 = a["states"]
                .as_object()
                .and_then(|m| m.keys().next())
                .and_then(|k| k.parse().ok())
                .unwrap_or(0);
            for d in a["divisions"].as_array().into_iter().flatten() {
                rows.push(json!({"id": d, "army": a["army"], "state": st, "strength": 1.0, "organisation_ratio": 1.0, "supply_percent": 100.0}));
            }
        }
        for s in &taken {
            let _ = s;
        }
        let pic = Picture::from_bodies(
            hour,
            &[
                ("clock", json!({"player": "GER"})),
                ("armies", armies.clone()),
                ("wars", wars.clone()),
                ("divisions", json!({"divisions": rows})),
            ],
            &[],
        );
        let r = lane.decide(&pic, &json!({}), &outcomes);
        outcomes.clear();
        for o in &r.orders {
            outcomes.push(Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            });
            let army = o.args["army"].as_str().unwrap_or("").to_string();
            if matches!(
                o.tool.as_str(),
                "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
            ) {
                // an execute is the same call for each new plan: its signature names the plan
                // (a group's execute names its plan: a new arrow under it is executed once)
                let plan_of = armies["armies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["army"] == army.as_str())
                    .map(|a| a["plan"].to_string())
                    .unwrap_or_default()
                    + &armies["army_groups"]
                        .as_array()
                        .and_then(|g| g.iter().find(|x| x["army_group"] == army.as_str()))
                        .map(|g| g["plan"].to_string())
                        .unwrap_or_default();
                let sig = if o.tool == "hoi4_army_plan" {
                    format!("{} {} {plan_of}", o.tool, o.args)
                } else {
                    format!("{} {}", o.tool, o.args)
                };
                if !seen.insert(sig.clone()) {
                    repeats.push(format!("h{h} {sig}"));
                }
            }
            // an army group's lines go into the group's plan; its execute runs every army of it
            if let Some(gi) = armies["army_groups"]
                .as_array()
                .and_then(|g| g.iter().position(|x| x["army_group"] == army.as_str()))
            {
                match o.tool.as_str() {
                    "hoi4_army_front" => {
                        armies["army_groups"][gi]["plan"] = json!([{"id": h * 10 + 1, "kind": "front", "line": {"states": o.args["own_states"]}, "offensives": []}])
                    }
                    "hoi4_army_offensive" => {
                        let st = o.args["state_id"].as_u64().unwrap() as u32;
                        if fell_now.contains(&army) {
                            next_drawn_same_hour += 1;
                        }
                        objectives.push((army.clone(), st));
                        drawn_at.insert(army.clone(), (st, hour));
                        // the game gives an arrow on a manned front the front's divisions
                        let held: u64 = armies["armies"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|a| a["army_group"] == army.as_str())
                            .map(|a| a["divisions"].as_array().map_or(0, |d| d.len() as u64))
                            .sum();
                        if let Some(front) = armies["army_groups"][gi]["plan"]
                            .as_array_mut()
                            .and_then(|p| p.first_mut())
                        {
                            front["offensives"] = json!([{"id": h * 10 + 2, "kind": "offensive", "divisions": held, "target": {"states": [st]}}]);
                        }
                    }
                    // the game removes the one arrow named; the group's front stands and keeps executing
                    "hoi4_army_plan" if o.args.get("delete_order").is_some() => {
                        let id = o.args["delete_order"].clone();
                        for f in armies["army_groups"][gi]["plan"]
                            .as_array_mut()
                            .into_iter()
                            .flatten()
                        {
                            if let Some(offs) = f["offensives"].as_array_mut() {
                                offs.retain(|x| x["id"] != id);
                            }
                        }
                    }
                    "hoi4_army_plan" => {
                        for a in armies["armies"]
                            .as_array_mut()
                            .unwrap()
                            .iter_mut()
                            .filter(|a| a["army_group"] == army.as_str())
                        {
                            a["plan_executing"] = o.args["execute"].clone();
                        }
                        // the group's root fronts execute (as the game reads them), and their
                        // arrows (the execute restarts the card for an unexecuted arrow)
                        for f in armies["army_groups"][gi]["plan"]
                            .as_array_mut()
                            .into_iter()
                            .flatten()
                        {
                            f["executing"] = o.args["execute"].clone();
                            for a in f["offensives"].as_array_mut().into_iter().flatten() {
                                a["executing"] = o.args["execute"].clone();
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let Some(a) = armies["armies"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|a| a["army"] == army.as_str())
            else {
                continue;
            };
            match o.tool.as_str() {
                "hoi4_army_front" => {
                    a["plan"] = json!([{"id": h * 10 + 1, "kind": "front", "executing": false, "line": {"states": o.args["own_states"]}, "offensives": []}]);
                    a["plan_executing"] = json!(false);
                }
                "hoi4_army_offensive" => {
                    let st = o.args["state_id"].as_u64().unwrap() as u32;
                    if fell_now.contains(&army) {
                        next_drawn_same_hour += 1;
                    }
                    objectives.push((army.clone(), st));
                    drawn_at.insert(army.clone(), (st, hour));
                    if let Some(front) = a["plan"].as_array_mut().and_then(|p| p.first_mut()) {
                        front["offensives"] =
                            json!([{"id": h * 10 + 2, "target": {"states": [st]}}]);
                    }
                    a["plan_executing"] = json!(false);
                }
                // the game removes the one order named (an arrow leaves its front standing)
                "hoi4_army_plan" if o.args.get("delete_order").is_some() => {
                    let id = o.args["delete_order"].clone();
                    let mut arrow = false;
                    for f in a["plan"].as_array_mut().into_iter().flatten() {
                        if let Some(offs) = f["offensives"].as_array_mut() {
                            let n = offs.len();
                            offs.retain(|x| x["id"] != id);
                            arrow |= offs.len() != n;
                        }
                    }
                    if !arrow {
                        a["plan"] = json!([]);
                    }
                }
                "hoi4_army_plan" if o.args["execute"] == true => a["plan_executing"] = json!(true),
                _ => {}
            }
        }
        for army in &fell_now {
            if !r
                .orders
                .iter()
                .any(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == army.as_str())
            {
                idle_after_fall.push(format!("h{h} {army}"));
            }
        }
    }
    eprintln!("[campaign] fell {fell}, end {end:?}, next drawn the same hour {next_drawn_same_hour}, objectives {objectives:?}");
    eprintln!("[campaign] repeats {repeats:?}; idle after a fall {idle_after_fall:?}");
    assert!(end.is_some(), "Poland capitulates (Warsaw falls)");
    assert!(repeats.is_empty(), "no line order twice: {repeats:?}");
    assert!(
        idle_after_fall.is_empty(),
        "the next objective in the hour the last fell: {idle_after_fall:?}"
    );
    // one objective at a time for every group on the border (the same sequence for each), at the
    // objective that ends the war, the next as each falls
    assert_eq!(
        objectives.last().map(|o| o.1),
        Some(10),
        "the last objective is Warsaw: {objectives:?}"
    );
    let mut seq: std::collections::BTreeMap<&String, Vec<u32>> = std::collections::BTreeMap::new();
    for (g, st) in &objectives {
        seq.entry(g).or_default().push(*st);
    }
    let first = seq.values().next().cloned().unwrap_or_default();
    assert!(
        seq.values().all(|v| *v == first),
        "every group draws the same objectives in the same order: {objectives:?}"
    );
}

/// A live 1939 Poland war bed went backwards: Poland ended holding Ermland-Masuren (5, walked into
/// empty) and Koenigsberg (763); Army 11 drew its offensive into our own state 5; Army 19 (19
/// divisions) had no front; the border toward France had no army. From its last reads: every
/// hostile border state (Poland's and France's) is in exactly one army's share (the draw asserts
/// it) and none is uncovered; no offensive aims at a state we control; once the group's front is
/// sent no army of the group gets an order of its own (the occupied states are the group's).
#[test]
fn the_border_is_held_whole_and_the_group_owns_its_armies() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/poland_backwards_1939.json")).unwrap();
    let pic = |hour: i64| {
        Picture::from_bodies(
            hour,
            &[
                ("clock", json!({"player": f["player"]})),
                ("armies", f["armies"].clone()),
                ("wars", f["wars"].clone()),
                ("divisions", f["divisions"].clone()),
            ],
            &[],
        )
    };
    let mut lane = UnitsLane::default();
    let mut sent: Vec<(String, Value)> = Vec::new();
    let mut faults: Vec<Value> = Vec::new();
    for h in 0..6 {
        let r = lane.decide(&pic(60_791_300 + h), &json!({}), &[]);
        for x in r.records.iter().filter(|x| {
            x["kind"] == "fault"
                || x["kind"] == "battle_line"
                || x["kind"] == "command_structure"
                || x["kind"] == "shares"
        }) {
            eprintln!("[replay backwards] {x}");
            if x["kind"] == "fault" {
                faults.push(x.clone());
            }
        }
        sent.extend(r.orders.iter().map(|o| (o.tool.clone(), o.args.clone())));
    }
    assert!(
        !faults
            .iter()
            .any(|x| x["fault"] == "hostile_border_uncovered"),
        "{faults:?}"
    );
    let offs: Vec<&Value> = sent
        .iter()
        .filter(|s| s.0 == "hoi4_army_offensive")
        .map(|s| &s.1)
        .collect();
    let own_controlled = [63u64, 66, 67, 68, 74, 188, 42, 978];
    for o in &offs {
        assert!(
            !own_controlled.contains(&o["state_id"].as_u64().unwrap()),
            "never into a state we control: {o}"
        );
    }
    // the army holding the piece next to the occupied states (188) attacks a retake: drawn now,
    // or already standing (Army 11's live line into 5)
    let holder_live = f["armies"]["armies"].as_array().unwrap().iter().any(|a| {
        a["army"] == "Army 11"
            && a["plan"].as_array().unwrap().iter().any(|p| {
                p["offensives"]
                    .as_array()
                    .is_some_and(|o| o.iter().any(|c| c["target"]["states"] == json!([5])))
            })
    });
    // every army of this read is in the one group, whose front the lane sends in the first hour:
    // from then no army of it gets an order of its own (the retake and the French border are the
    // group's to answer); nothing is refused at the emit, so no rule proposed one
    let _ = holder_live;
    let grouped: BTreeSet<&str> = f["armies"]["armies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["army_group"].is_string())
        .filter_map(|a| a["army"].as_str())
        .collect();
    assert!(
        !sent.iter().any(|s| s.0.starts_with("hoi4_army_")
            && s.1["army"].as_str().is_some_and(|a| grouped.contains(a))),
        "{sent:?}"
    );
    assert!(
        !faults
            .iter()
            .any(|x| x["fault"] == "blocked_beside_group_plan"),
        "{faults:?}"
    );
    for s in sent
        .iter()
        .filter(|s| s.0 == "hoi4_army_merge" || s.0 == "hoi4_army_detach")
    {
        eprintln!("[replay backwards] structure {} {}", s.0, s.1);
    }
}

/// THE SIMPLE WAR PLAN on the 30 days of a live declaration bed (game 1.20.2.0), from the
/// game's own answers of each day (hoi4_armies, hoi4_wars, hoi4_states POL; fixture
/// war_30_days_1939.json). That bed took no Polish province in 30 days: per-army lines, three
/// offensives, no plan executing after the sixteenth day. Here the lane's group orders are laid
/// onto each day's real read (the group's front and offensive in its plan, its armies executing
/// once the execute went), and each new day the game's own reading of the armies decides
/// whether the execution lapsed (any group army the real read shows not executing). Asserted for
/// every war day: the operation's group has its front, its offensive at the single objective
/// (a state of victory points by points per cost), and executes; a lapse is re-executed within the day; no offensive aims
/// at a country we are not at war with; no division leaves the group for an army outside it.
#[test]
fn the_war_is_fought_by_one_group_front_and_offensive_executed_every_day() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/war_30_days_1939.json")).unwrap();
    let days = f["days"].as_array().unwrap();
    let t0 = 60_791_112i64;
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    // the overlay: our group orders as the game would hold them
    let mut group_plan: BTreeMap<String, Value> = BTreeMap::new();
    let mut executing: BTreeMap<String, bool> = BTreeMap::new();
    let mut lapses = 0;
    let mut reexecuted_within_day = 0;
    let mut failures: Vec<String> = Vec::new();
    let mut objective: Option<u64> = None;
    let mut group_name: Option<String> = None;
    let mut moved: BTreeMap<String, String> = BTreeMap::new();
    // the operation against the target ended (an attack that starts on its odds in the war's
    // first hours reaches its own give-up clock inside the recorded 30 days, whose reads never
    // show a gain): the group's daily execution is this test's subject only while it runs
    let mut operation_over = false;
    for (d, day) in days.iter().enumerate().skip(1) {
        if operation_over {
            break;
        }
        let mut lapsed_at: BTreeMap<String, i64> = BTreeMap::new();
        for h in 0..24 {
            let hour = t0 + (d as i64 - 1) * 24 + h;
            let mut armies = day["armies"].clone();
            // the game applies the groups our structure orders made (the recorded groups mix the
            // western cover with the attackers)
            split_into(&mut armies, &moved);
            // a new day: the game's own read decides whether the group's execution lapsed
            if h == 0 {
                for (g, on) in executing.iter_mut() {
                    let real_off = armies["armies"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a["army_group"] == g.as_str() && a["plan_executing"] != true);
                    if *on && real_off {
                        *on = false;
                        lapses += 1;
                        lapsed_at.insert(g.clone(), hour);
                    }
                }
            }
            for g in armies["army_groups"].as_array_mut().unwrap() {
                let name = g["army_group"].as_str().unwrap().to_string();
                if let Some(p) = group_plan.get(&name) {
                    // the root executes as the group does (the game reads it on the root)
                    let mut p = p.clone();
                    p["executing"] = json!(executing.get(&name).copied().unwrap_or(false));
                    g["plan"] = json!([p]);
                }
            }
            for a in armies["armies"].as_array_mut().unwrap() {
                let g = a["army_group"].as_str().unwrap_or("").to_string();
                if group_plan.contains_key(&g) {
                    a["plan_executing"] = json!(executing.get(&g).copied().unwrap_or(false));
                }
            }
            let mut rows = Vec::new();
            for a in armies["armies"].as_array().unwrap() {
                let mut ids = a["divisions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter();
                for (st, n) in a["states"].as_object().into_iter().flatten() {
                    for _ in 0..n.as_u64().unwrap_or(0) {
                        if let Some(id) = ids.next() {
                            rows.push(json!({"id": id, "army": a["army"], "state": st.parse::<u64>().unwrap_or(0), "strength": 1.0,
                                "organisation_ratio": 1.0, "supply_percent": 100.0}));
                        }
                    }
                }
            }
            let pic = Picture::from_bodies(
                hour,
                &[
                    ("clock", json!({"player": "GER"})),
                    ("armies", armies.clone()),
                    ("wars", day["wars"].clone()),
                    ("divisions", json!({"divisions": rows})),
                ],
                &[(
                    "hoi4_states",
                    json!({"query": "POL"}),
                    day["states"].clone(),
                )],
            );
            let r = lane.decide(&pic, &json!({}), &outcomes);
            for x in r.records.iter().filter(|x| {
                x["kind"] == "operation_phase"
                    || x["kind"] == "operation"
                    || x["kind"] == "operation_end"
            }) {
                eprintln!(
                    "[war 30 days] day {d} h{h} {}",
                    x.to_string().chars().take(260).collect::<String>()
                );
            }
            operation_over |= r.records.iter().any(|x| {
                x["kind"] == "operation_phase"
                    && x["chosen"] == "Done"
                    && x["operation"].as_str().is_some_and(|o| o.ends_with(":POL"))
            });
            outcomes.clear();
            let enemies: Vec<String> = day["wars"]["wars"]["enemies"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|e| e.as_str().map(str::to_string))
                .collect();
            for o in &r.orders {
                outcomes.push(Outcome {
                    id: o.id.clone(),
                    result: OutcomeResult::Applied,
                });
                let who = o.args["army"].as_str().unwrap_or("").to_string();
                let is_group = armies["army_groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|g| g["army_group"] == who.as_str());
                match o.tool.as_str() {
                    "hoi4_army_group_create" => {
                        let n = armies["army_groups"].as_array().unwrap().len() + 1;
                        let name = o.args["group"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("Army Group {n}"));
                        for a in o.args["armies"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|a| a.as_str())
                        {
                            moved.insert(a.to_string(), name.clone());
                        }
                    }
                    "hoi4_army_front" if is_group => {
                        group_name.get_or_insert(who.clone());
                        group_plan.insert(who.clone(), json!({"id": hour * 10 + 1, "kind": "front", "line": {"states": o.args["own_states"]}, "offensives": []}));
                    }
                    "hoi4_army_offensive" => {
                        let st = o.args["state_id"].as_u64().unwrap();
                        let owner = day["states"]["states"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|s| s["state_id"] == st)
                            .and_then(|s| s["owner"].as_str());
                        if let Some(t) = owner {
                            if !enemies.iter().any(|e| e == t) {
                                failures
                                    .push(format!("day {d} h{h}: an offensive at {t}, not at war"));
                            }
                        }
                        if is_group {
                            // the Polish war's objective; a later war's group offensive (the next operation) is its own
                            if owner == Some("POL") {
                                objective = Some(st);
                            }
                            if let Some(p) = group_plan.get_mut(&who) {
                                p["offensives"] = json!([{"id": hour * 10 + 2, "kind": "offensive", "target": {"states": [st]}}]);
                            }
                        }
                    }
                    "hoi4_army_plan" if is_group && o.args["execute"] == true => {
                        executing.insert(who.clone(), true);
                        if let Some(at) = lapsed_at.remove(&who) {
                            if hour - at < 24 {
                                reexecuted_within_day += 1;
                            }
                        }
                    }
                    "hoi4_army_plan" if is_group && o.args["execute"] == false => {
                        failures.push(format!("day {d} h{h}: the group stood down"))
                    }
                    "hoi4_army_merge" | "hoi4_army_detach" => {
                        let from = o.args["source"]
                            .as_str()
                            .or(o.args["army"].as_str())
                            .unwrap_or("");
                        let into = o.args["target"]
                            .as_str()
                            .or(o.args["into"].as_str())
                            .unwrap_or("");
                        let grp = |n: &str| {
                            armies["armies"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .find(|a| a["army"] == n)
                                .and_then(|a| a["army_group"].as_str().map(str::to_string))
                        };
                        if group_name.is_some()
                            && grp(from) == group_name
                            && grp(into) != group_name
                        {
                            failures.push(format!(
                                "day {d} h{h}: {from} -> {into} leaves the operation's group ({})",
                                o.cause
                            ));
                        }
                    }
                    _ => {}
                }
            }
            // from the first war day's end, every hour: front, offensive at the objective, executing
            if d >= 2 || h == 23 {
                let Some(g) = group_name.clone() else {
                    failures.push(format!("day {d} h{h}: no group front"));
                    continue;
                };
                match group_plan.get(&g) {
                    None => failures.push(format!("day {d} h{h}: {g} has no front")),
                    Some(p) if p["offensives"].as_array().is_none_or(|o| o.is_empty()) => {
                        failures.push(format!("day {d} h{h}: {g} has no offensive"))
                    }
                    Some(_) => {}
                }
                if !lapsed_at.contains_key(&g) && !executing.get(&g).copied().unwrap_or(false) {
                    failures.push(format!("day {d} h{h}: {g} not executing"));
                }
            }
        }
        if !lapsed_at.is_empty() {
            failures.push(format!("day {d}: a lapse not re-executed within the day"));
        }
    }
    eprintln!("[war 30 days] group {group_name:?} objective {objective:?} lapses {lapses} re-executed within the day {reexecuted_within_day}");
    eprintln!(
        "[war 30 days] failures {}: {:?}",
        failures.len(),
        failures.iter().take(20).collect::<Vec<_>>()
    );
    // the group's objective: a state of the target with victory points to take, chosen by points
    // per hop of cost from the group's border (not the capital by its points alone)
    let vp = |st: u64| {
        days[1]["states"]["states"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["state_id"] == st && s["owner"] == "POL")
            .map(|s| s["victory_points"].as_f64().unwrap_or(0.0))
            .sum::<f64>()
    };
    assert!(
        objective.is_some_and(|o| vp(o) > 0.0),
        "the group's objective is a state of victory points: {objective:?}"
    );
    assert!(lapses > 0, "the real reads show lapses to answer");
    assert_eq!(
        reexecuted_within_day, lapses,
        "every lapse re-executed within the day"
    );
    assert!(failures.is_empty(), "{failures:?}");
}

/// The 30-war-day bed's 1,182 "no enemy state touches the army's piece" rows each came in the
/// hour an axis was declared stalled on its only touching state, the stall clock running from the
/// offensive's send although it never executed. Per-army lines (no group plan): an offensive sent
/// long ago that does not execute is a fault to re-execute, never a stall; an army whose only
/// objective is stalled falls back to the war's objective and never stands.
#[test]
fn a_stall_needs_an_executing_plan_and_never_leaves_an_army_without_an_objective() {
    use super::control::{Ledger, Sent, SentState};
    use super::ops::{Axis, Operation};
    let p = poland_lines(60_791_800);
    let (w, m) = front(&p);
    let army = w
        .armies
        .iter()
        .find(|a| {
            !a.divs.is_empty()
                && a.orders.iter().any(|o| {
                    o.kind == "offensive" || o.children.iter().any(|c| c.kind == "offensive")
                })
        })
        .map(|a| a.name.clone());
    let Some(army) = army else { return };
    let a = &w.armies[w.army_index[&army]];
    let obj = a
        .orders
        .iter()
        .flat_map(|o| std::iter::once(o).chain(o.children.iter()))
        .find(|o| o.kind == "offensive")
        .and_then(|o| o.states.first().copied())
        .unwrap();
    let op = Operation::new(
        "op",
        vec!["POL".into()],
        vec![Axis {
            group: None,
            armies: vec![army.clone()],
            from_states: vec![],
            objectives: vec![],
        }],
        0,
    );
    let mut ledger = Ledger::default();
    ledger.sent.insert(
        format!("army:{army}|offensive"),
        Sent {
            hour: 60_791_800 - 30 * 24,
            cause: format!("op:offensive:{obj}"),
            state: SentState::Applied,
            order_id: "x".into(),
        },
    );
    let (_, recs) = super::lines::draw(
        std::slice::from_ref(&op),
        &w,
        &m,
        &mut ledger,
        60_791_800,
        super::lines::DrawArmies {
            reshaped: &BTreeSet::new(),
            mobile: &BTreeSet::new(),
            parts: &std::collections::BTreeMap::new(),
        },
        &[],
    );
    if !a.executing {
        assert!(
            !recs.iter().any(|r| r["kind"] == "axis_stalled"),
            "not executing: no stall: {recs:?}"
        );
        assert!(
            recs.iter().any(|r| r["fault"] == "offensive_not_executing"),
            "a fault to re-execute"
        );
    }
    assert!(
        !recs.iter().any(|r| r["fault"] == "front_without_offensive"),
        "never left without an objective: {recs:?}"
    );
    assert!(
        recs.iter()
            .filter(|r| r["kind"] == "fault")
            .all(|r| r["fault"].is_string() && r["code"].is_string() && r["reason"].is_string()),
        "{recs:?}"
    );
}

/// NO ARROW WITHOUT DIVISIONS BEHIND IT (a live war: an army was sent three offensives, all
/// answered applied, while its front read 0 divisions and 0 on the line, its one division moved
/// off to recover). On the recorded Polish lines, an army whose front reads carrying no division
/// gets no offensive and no execute: with its divisions on their way elsewhere it waits (a row
/// says so); with them idle out of battle, its front is drawn again so they take it.
#[test]
fn an_army_whose_front_carries_no_division_gets_no_offensive() {
    use super::control::Ledger;
    use super::ops::{Axis, Operation};
    let p = poland_lines(60_791_800);
    let (mut w, m) = front(&p);
    let army = w
        .armies
        .iter()
        .find(|a| !a.divs.is_empty() && a.orders.iter().any(|o| o.kind == "front"))
        .map(|a| a.name.clone());
    let Some(army) = army else {
        panic!("the recorded lines hold an army with a front")
    };
    let ai = w.army_index[&army];
    for o in w.armies[ai].orders.iter_mut() {
        o.divisions = 0;
        o.division_ids.clear();
        o.on_line = if o.kind == "front" {
            Some(0)
        } else {
            o.on_line
        };
        o.children.clear();
    }
    w.armies[ai].executing = false;
    let divs = w.armies[ai].divs.clone();
    for &d in &divs {
        w.divs[d].heading = Some(1);
        w.divs[d].in_combat = false;
    }
    let op = Operation::new(
        "op",
        vec!["POL".into()],
        vec![Axis {
            group: None,
            armies: vec![army.clone()],
            from_states: vec![],
            objectives: vec![],
        }],
        0,
    );
    let draw = |w: &World| {
        let mut ledger = Ledger::default();
        super::lines::draw(
            std::slice::from_ref(&op),
            w,
            &m,
            &mut ledger,
            60_791_800,
            super::lines::DrawArmies {
                reshaped: &BTreeSet::new(),
                mobile: &BTreeSet::new(),
                parts: &std::collections::BTreeMap::new(),
            },
            &[],
        )
    };
    let mine = |orders: &[super::core_draft::Order], tool: &str| {
        orders
            .iter()
            .filter(|o| o.tool == tool && o.args["army"] == json!(army))
            .count()
    };
    let (orders, recs) = draw(&w);
    let row = recs
        .iter()
        .find(|r| r["kind"] == "offensive_withheld" && r["army"] == json!(army))
        .unwrap_or_else(|| panic!("a withheld row: {recs:?}"));
    assert_eq!(row["chosen"], json!("wait"));
    assert_eq!(row["members"], json!(divs.len()));
    assert_eq!(
        mine(&orders, "hoi4_army_offensive")
            + mine(&orders, "hoi4_army_plan")
            + mine(&orders, "hoi4_army_front"),
        0,
        "{orders:?}"
    );
    // its divisions idle out of battle: the front is drawn again, still no arrow
    for &d in &divs {
        w.divs[d].heading = None;
        w.divs[d].plan_order = None;
    }
    let (orders, recs) = draw(&w);
    assert!(recs
        .iter()
        .any(|r| r["kind"] == "offensive_withheld" && r["chosen"] == json!("front_again")));
    assert_eq!(mine(&orders, "hoi4_army_front"), 1, "{orders:?}");
    assert_eq!(mine(&orders, "hoi4_army_offensive"), 0);
}

/// How the game answered the group forms in a live bed.
#[derive(Clone, Copy, PartialEq)]
enum GroupAnswers {
    /// the 30-day bed: group front Verified; the group offensive Posted then NotApplied
    /// (action_not_applied) every time; the read shows no offensive
    OffensiveNotApplied,
    /// the short war bed: the group offensive Verified (attached by its read-back) while the
    /// group's read lists no offensive (`offensives: null`); an execute of the group sets the
    /// root front's executing flag, the armies' own flags stay false
    OffensiveAttachedUnread,
    /// as `OffensiveAttachedUnread`, a group army (Army 1) already on a per-army front of its own
    /// on the group's border (the short war bed's second group had four)
    AttachedWithPerArmyFront,
    /// the group offensive refused group_front_divided (the parent front divided into parts,
    /// none the group's: nothing posted)
    OffensiveFrontDivided,
    /// as `OffensiveAttachedUnread`, the root front read at 0 divisions from hour 6
    RootEmptied,
    /// the group offensive refused input_busy every time (a lock: never reached the game)
    OffensiveInputBusy,
}

/// Runs the lane over the first war days of the 30-day bed with the game's real answers to the
/// group forms; per-army forms apply as they did live (offensives by command 44-109 ms, execute
/// Verified). Returns (orders by hour, records, the group, the objective, the overlay's final
/// army plans and executing flags, the group root's executing flag).
#[allow(clippy::type_complexity)]
fn run_group_answers(
    mode: GroupAnswers,
    hours: i64,
) -> (
    Vec<(i64, String, Value)>,
    Vec<Value>,
    Option<String>,
    Option<u64>,
    std::collections::BTreeMap<String, Value>,
    std::collections::BTreeMap<String, bool>,
    bool,
) {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/war_30_days_1939.json")).unwrap();
    let days = f["days"].as_array().unwrap();
    let t0 = 60_791_112i64;
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    // each group's root front as the game holds it (executing), and the first group drawn
    let mut root: BTreeMap<String, bool> = BTreeMap::new();
    let mut first: Option<String> = None;
    let mut army_plan: BTreeMap<String, Value> = BTreeMap::new();
    if mode == GroupAnswers::AttachedWithPerArmyFront {
        army_plan.insert(
            "Army 1".into(),
            json!([{"id": 7, "kind": "front", "line": {"states": [5]}, "offensives": []}]),
        );
    }
    let mut army_exec: BTreeMap<String, bool> = BTreeMap::new();
    let mut moved: BTreeMap<String, String> = BTreeMap::new();
    let mut sent = Vec::new();
    let mut recs = Vec::new();
    let mut objective = None;
    for k in 0..hours {
        let day = &days[1 + (k / 24) as usize];
        let hour = t0 + k;
        let mut armies = day["armies"].clone();
        // the game applies the groups our structure orders made (a recorded group mixing the
        // western cover with the attackers is split as the game would show it)
        split_into(&mut armies, &moved);
        for g in armies["army_groups"].as_array_mut().unwrap() {
            let name = g["army_group"].as_str().unwrap_or("").to_string();
            if let Some(ex) = root.get(&name) {
                {
                    let divs = if mode == GroupAnswers::RootEmptied && k >= 6 {
                        0
                    } else {
                        26
                    };
                    g["plan"] = json!([{"id": 1, "kind": "front", "executing": ex, "divisions": divs, "line": {"states": []}, "offensives": null}]);
                }
            }
        }
        for a in armies["armies"].as_array_mut().unwrap() {
            let n = a["army"].as_str().unwrap_or("").to_string();
            a["plan"] = army_plan.get(&n).cloned().unwrap_or(json!([]));
            a["plan_executing"] = json!(army_exec.get(&n).copied().unwrap_or(false));
        }
        let mut rows = Vec::new();
        for a in armies["armies"].as_array().unwrap() {
            let mut ids = a["divisions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter();
            for (st, n) in a["states"].as_object().into_iter().flatten() {
                for _ in 0..n.as_u64().unwrap_or(0) {
                    if let Some(id) = ids.next() {
                        rows.push(json!({"id": id, "army": a["army"], "state": st.parse::<u64>().unwrap_or(0), "strength": 1.0,
                            "organisation_ratio": 1.0, "supply_percent": 100.0}));
                    }
                }
            }
        }
        let pic = Picture::from_bodies(
            hour,
            &[
                ("clock", json!({"player": "GER"})),
                ("armies", armies.clone()),
                ("wars", day["wars"].clone()),
                ("divisions", json!({"divisions": rows})),
            ],
            &[(
                "hoi4_states",
                json!({"query": "POL"}),
                day["states"].clone(),
            )],
        );
        let r = lane.decide(&pic, &json!({}), &outcomes);
        outcomes.clear();
        recs.extend(r.records.iter().cloned().map(|mut x| {
            x["at"] = json!(k);
            x
        }));
        for o in &r.orders {
            let who = o.args["army"].as_str().unwrap_or("").to_string();
            let is_group = armies["army_groups"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["army_group"] == who.as_str());
            sent.push((k, o.tool.clone(), o.args.clone()));
            let result = match o.tool.as_str() {
                "hoi4_army_group_create" => {
                    let n = armies["army_groups"].as_array().unwrap().len() + 1;
                    let name = o.args["group"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("Army Group {n}"));
                    for a in o.args["armies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a.as_str())
                    {
                        moved.insert(a.to_string(), name.clone());
                    }
                    OutcomeResult::Applied
                }
                "hoi4_army_front" if is_group => {
                    root.insert(who.clone(), false);
                    first.get_or_insert(who.clone());
                    OutcomeResult::Applied
                }
                "hoi4_army_offensive" if is_group => {
                    objective = o.args["state_id"].as_u64();
                    match mode {
                        GroupAnswers::OffensiveNotApplied => {
                            OutcomeResult::Refused("action_not_applied".into())
                        }
                        GroupAnswers::OffensiveFrontDivided => {
                            OutcomeResult::Refused("group_front_divided".into())
                        }
                        GroupAnswers::OffensiveInputBusy => {
                            OutcomeResult::Refused("input_busy".into())
                        }
                        GroupAnswers::OffensiveAttachedUnread
                        | GroupAnswers::AttachedWithPerArmyFront
                        | GroupAnswers::RootEmptied => OutcomeResult::Applied,
                    }
                }
                "hoi4_army_plan" if is_group && o.args["execute"] == true => {
                    if let Some(ex) = root.get_mut(&who) {
                        *ex = true;
                    }
                    OutcomeResult::Applied
                }
                "hoi4_army_front" => {
                    army_plan.insert(who.clone(), json!([{"id": 100, "kind": "front", "line": {"states": o.args["own_states"]}, "offensives": []}]));
                    OutcomeResult::Applied
                }
                "hoi4_army_offensive" => {
                    let st = o.args["state_id"].clone();
                    if let Some(p) = army_plan.get_mut(&who) {
                        p[0]["offensives"] =
                            json!([{"id": 101, "kind": "offensive", "target": {"states": [st]}}]);
                    }
                    OutcomeResult::Applied
                }
                "hoi4_army_plan" if o.args.get("delete_order").is_some() => {
                    army_plan.remove(&who);
                    OutcomeResult::Applied
                }
                "hoi4_army_plan" if o.args["execute"] == true => {
                    army_exec.insert(who.clone(), true);
                    OutcomeResult::Applied
                }
                _ => OutcomeResult::Applied,
            };
            outcomes.push(Outcome {
                id: o.id.clone(),
                result,
            });
        }
    }
    // every group drawn executes its root
    let ex = !root.is_empty() && root.values().all(|v| *v);
    (sent, recs, first, objective, army_plan, army_exec, ex)
}

/// The armies read as the game shows it once our group creates and joins applied: each moved army
/// names its new group, and a group not in the read is listed with the limit of the first one.
fn split_into(armies: &mut Value, moved: &std::collections::BTreeMap<String, String>) {
    for a in armies["armies"].as_array_mut().unwrap() {
        if let Some(g) = a["army"].as_str().and_then(|n| moved.get(n)) {
            a["army_group"] = json!(g);
        }
    }
    let groups = armies["army_groups"].as_array_mut().unwrap();
    let limit = groups.first().map_or(json!(5), |g| g["army_limit"].clone());
    for g in moved.values().collect::<std::collections::BTreeSet<_>>() {
        if !groups.iter().any(|x| x["army_group"] == g.as_str()) {
            groups.push(json!({"army_group": g, "army_limit": limit, "plan": []}));
        }
    }
}

/// THE 30-DAY BED'S ANSWERS: the group offensive NotApplied and no offensive in the read. The
/// form is replaced within the day: one offensive per army of the group at the same single
/// objective (an army without its own front first draws one), and each army executes once its
/// offensive reads back; the fault row names the failed form.
#[test]
#[ignore = "the per-army form beside a standing group plan is removed (ruling: no army of a group gets its own front or offensive); kept to rebuild as the no-group case"]
fn a_group_offensive_the_game_does_not_apply_is_replaced_by_per_army_offensives_within_the_day() {
    let (sent, recs, group, objective, plans, exec, _) =
        run_group_answers(GroupAnswers::OffensiveNotApplied, 48);
    let group = group.expect("a group front");
    let obj = objective.expect("a group offensive was tried");
    let first = sent
        .iter()
        .find(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] == group.as_str())
        .unwrap()
        .0;
    let tries = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] == group.as_str())
        .count();
    assert!(tries <= 2, "the failed form is not repeated: {tries} tries");
    let rep = recs
        .iter()
        .find(|r| r["fault"] == "order_form_replaced" && r["form_failed"] == "group offensive")
        .expect("the fault names the failed form");
    assert!(rep["at"].as_i64().unwrap() - first < 24, "{rep}");
    let per: Vec<&(i64, String, Value)> = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] != group.as_str())
        .collect();
    assert!(
        !per.is_empty()
            && per
                .iter()
                .all(|(k, _, a)| a["state_id"] == obj && k - first < 24),
        "{per:?}"
    );
    // every army that got its offensive executes after its read-back
    for (_, _, a) in &per {
        let n = a["army"].as_str().unwrap();
        assert!(
            plans[n][0]["offensives"]
                .as_array()
                .is_some_and(|o| !o.is_empty()),
            "{n}"
        );
        assert_eq!(
            exec.get(n),
            Some(&true),
            "{n} executes after its offensive reads back"
        );
        let off_at = sent
            .iter()
            .find(|(_, t, x)| t == "hoi4_army_offensive" && x["army"] == n)
            .unwrap()
            .0;
        let ex_at = sent
            .iter()
            .find(|(_, t, x)| t == "hoi4_army_plan" && x["army"] == n && x["execute"] == true)
            .unwrap()
            .0;
        assert!(
            ex_at > off_at && ex_at - off_at <= 2,
            "{n}: offensive {off_at}, execute {ex_at}"
        );
    }
    eprintln!(
        "[ladder] group offensive tries {tries}, per-army offensives {}, objective {obj}",
        per.len()
    );
}

/// THE SHORT WAR BED'S ANSWERS: the group offensive Verified (attached by its read-back) while
/// the group's read lists no offensive. It is never re-sent (live: inproc_channel), the group
/// execute goes at once and is judged by the root front's executing flag; no per-army form.
#[test]
fn an_attached_group_offensive_is_not_resent_and_the_group_executes_by_its_root_front() {
    let (sent, recs, group, _, _, exec, root_exec) =
        run_group_answers(GroupAnswers::OffensiveAttachedUnread, 48);
    let group = group.expect("a group front");
    let offs: Vec<i64> = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] == group.as_str())
        .map(|x| x.0)
        .collect();
    // (the read never shows it on the roots: once more for the roots the read shows bare, then
    // never again; those roots go down the ladder only on that second answer)
    assert!(
        (1..=2).contains(&offs.len()),
        "sent once, once more at most: {offs:?}"
    );
    let ex = sent
        .iter()
        .find(|(_, t, a)| {
            t == "hoi4_army_plan" && a["army"] == group.as_str() && a["execute"] == true
        })
        .expect("a group execute");
    assert!(
        ex.0 - offs[0] <= 1,
        "the group execute follows the offensive's read-back: {} vs {}",
        ex.0,
        offs[0]
    );
    assert!(root_exec, "the group root executes");
    let _ = exec;
    assert!(
        !recs.iter().any(|r| r["reason"]
            .as_str()
            .is_some_and(|x| x.contains("group execute is replaced"))),
        "no per-army execute while the group form works"
    );
    // one form per army: a group army's own front on the group's border is removed once, and stays removed
    let dels = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_plan" && a.get("delete_order").is_some())
        .count();
    let delete_armies: std::collections::BTreeSet<&str> = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_plan" && a.get("delete_order").is_some())
        .filter_map(|(_, _, a)| a["army"].as_str())
        .collect();
    assert_eq!(dels, delete_armies.len(), "each removed once");
    // after the removal no group army's own front reaches into the group front's states
    let gfront: BTreeSet<u64> = sent
        .iter()
        .find(|(_, t, a)| t == "hoi4_army_front" && a["army"] == group.as_str())
        .map(|(_, _, a)| {
            a["own_states"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x.as_u64())
                .collect()
        })
        .unwrap();
    let last_front: std::collections::BTreeMap<&str, (i64, &Value)> = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_front" && a["army"] != group.as_str())
        .map(|(k, _, a)| (a["army"].as_str().unwrap(), (*k, a)))
        .collect();
    for (army, (k, a)) in &last_front {
        if delete_armies.contains(army) {
            let st: BTreeSet<u64> = a["own_states"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x.as_u64())
                .collect();
            assert!(*k > 0 && st.is_disjoint(&gfront), "{army}'s hold after the removal covers only the other border: {st:?} vs {gfront:?}");
        }
    }
    eprintln!("[one form] removed {delete_armies:?}; holds after {last_front:?}");
    assert!(
        !recs.iter().any(|r| r["fault"] == "group_not_executing"),
        "no lapse"
    );
}

/// DAILY ROWS COUNT GAME DAYS, NOT HOUR MULTIPLES: reads that skip hours (every five here, so
/// no read falls a whole number of days after the fault began) still give the at-war
/// structure_not_formed row once per whole game day without a group, and the shares row once per
/// game day read.
#[test]
fn daily_rows_count_game_days_on_reads_that_skip_hours() {
    let f: Value = serde_json::from_str(include_str!("fixtures/decl_group_1939.json")).unwrap();
    let t0 = 60_791_152i64;
    let mut lane = UnitsLane::default();
    let (mut not_formed, mut shares, mut days) = (Vec::new(), 0, BTreeSet::new());
    for k in 0..15 {
        let hour = t0 + 5 * k;
        let pic = read_picture(
            hour,
            &f["war"]["armies"],
            &f["war"]["wars"],
            Some(&f["states"]),
        );
        let r = lane.decide(&pic, &json!({}), &[]);
        days.insert(hour.div_euclid(24));
        not_formed.extend(
            r.records
                .iter()
                .filter(|x| x["fault"] == "structure_not_formed")
                .map(|x| x["hour"].as_i64().unwrap() - x["since"].as_i64().unwrap()),
        );
        shares += r.records.iter().filter(|x| x["kind"] == "shares").count();
    }
    eprintln!("[daily rows] structure_not_formed after {not_formed:?} hours; shares rows {shares} over {} days", days.len());
    assert_eq!(
        not_formed,
        vec![25, 50],
        "one row for each whole game day without a group"
    );
    assert_eq!(shares, days.len(), "one shares row a game day read");
}

/// THE STRUCTURE FAULT HAS A RESPONDER: once `structure_not_formed` stands the plan's rebuild
/// days, the structure's sent orders are forgotten (a `structure_rebuilt` row) and the structure
/// is proposed again from the current fronts; without the key the default is two days.
#[test]
fn structure_not_formed_is_answered_by_a_rebuild() {
    let f: Value = serde_json::from_str(include_str!("fixtures/decl_group_1939.json")).unwrap();
    let t0 = 60_791_152i64;
    for (plan, first_day) in [
        (json!({"units": {"structure_rebuild_days": 1}}), 1i64),
        (json!({}), 2),
    ] {
        let mut lane = UnitsLane::default();
        let mut rebuilt: Vec<i64> = Vec::new();
        let mut structure_after = 0;
        for k in 0..15 {
            let hour = t0 + 5 * k;
            let pic = read_picture(
                hour,
                &f["war"]["armies"],
                &f["war"]["wars"],
                Some(&f["states"]),
            );
            let r = lane.decide(&pic, &plan, &[]);
            for x in r
                .records
                .iter()
                .filter(|x| x["kind"] == "structure_rebuilt")
            {
                rebuilt.push(x["days"].as_i64().unwrap());
                let forgotten = x["forgotten"].as_array().unwrap();
                assert!(
                    forgotten.iter().all(|k| !lane
                        .mem
                        .ledger
                        .sent
                        .contains_key(k.as_str().unwrap())
                        || lane.mem.ledger.sent[k.as_str().unwrap()].hour == hour),
                    "a forgotten structure order is gone or sent again this hour: {x}"
                );
            }
            if !rebuilt.is_empty() {
                structure_after += r
                    .orders
                    .iter()
                    .filter(|o| {
                        matches!(
                            o.tool.as_str(),
                            "hoi4_army_group_create" | "hoi4_army_merge" | "hoi4_army_detach"
                        )
                    })
                    .count();
            }
        }
        eprintln!("[structure rebuild] plan {plan}: rebuilt at days {rebuilt:?}; structure orders after {structure_after}");
        assert_eq!(
            rebuilt.first().copied(),
            Some(first_day),
            "the first rebuild comes at the rebuild days"
        );
        assert!(
            structure_after > 0,
            "the structure is proposed again after the rebuild"
        );
    }
}

/// A GROUP ARMY ON ITS OWN FRONT GETS NO ORDER OF ITS OWN while the group's plan stands (a live
/// bed: per-army orders beside the group emptied its roots): no delete, front, offensive or
/// execute names it; the group's own orders carry the war.
#[test]
fn a_group_army_on_its_own_front_gets_no_order_of_its_own() {
    let (sent, _, group, _, _, _, root_exec) =
        run_group_answers(GroupAnswers::AttachedWithPerArmyFront, 48);
    assert!(group.is_some());
    // (the recorded group mixes the western cover with the attackers: the attackers leave it
    // together, Army 1 with them, and their new group draws the front on Army 1's border state)
    assert!(
        sent.iter().any(|(_, t, a)| t == "hoi4_army_front"
            && a["army"]
                .as_str()
                .is_some_and(|g| g.starts_with("Army Group"))
            && a["own_states"]
                .as_array()
                .is_some_and(|v| v.contains(&json!(5)))),
        "Army 1's group draws its front"
    );
    let own: Vec<&(i64, String, Value)> = sent
        .iter()
        .filter(|(_, t, a)| t.starts_with("hoi4_army_") && a["army"] == "Army 1")
        .collect();
    assert!(own.is_empty(), "{own:?}");
    assert!(root_exec);
}

/// The group offensive refused group_front_divided (nothing posted: the parent front is divided
/// into parts, none the group's): not tried again; per-army offensives at the objective follow
/// in the next hour.
#[test]
#[ignore = "the per-army form beside a standing group plan is removed (ruling: no army of a group gets its own front or offensive); kept to rebuild as the no-group case"]
fn a_divided_group_front_sends_the_offensive_down_the_ladder_at_once() {
    let (sent, recs, group, objective, _, _, _) =
        run_group_answers(GroupAnswers::OffensiveFrontDivided, 24);
    let group = group.unwrap();
    let tries: Vec<i64> = sent
        .iter()
        .filter(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] == group.as_str())
        .map(|x| x.0)
        .collect();
    assert_eq!(tries.len(), 1, "{tries:?}");
    let rep = recs
        .iter()
        .find(|r| r["fault"] == "order_form_replaced" && r["code"] == "group_front_divided")
        .expect("the replacement names the code");
    assert!(rep["at"].as_i64().unwrap() - tries[0] <= 1, "{rep}");
    assert!(sent.iter().any(|(k, t, a)| t == "hoi4_army_offensive"
        && a["army"] != group.as_str()
        && a["state_id"].as_u64() == objective
        && *k > tries[0]));
}

/// THE ROOT KEEPS ITS DIVISIONS: a group root front read at 0 divisions is a fault row in that
/// same hour (naming our orders on the group's armies since the last read); a root that keeps
/// its divisions gives none.
#[test]
fn a_group_root_front_at_zero_divisions_is_a_fault_in_the_same_hour() {
    let (_, recs, _, _, _, _, _) = run_group_answers(GroupAnswers::RootEmptied, 12);
    let f = recs
        .iter()
        .find(|r| r["fault"] == "group_root_emptied")
        .expect("a fault row");
    assert_eq!(f["at"], json!(6), "{f}");
    assert_eq!(f["was"], json!(26));
    assert!(f["orders"].is_array());
    let (_, recs, _, _, _, _, _) = run_group_answers(GroupAnswers::OffensiveAttachedUnread, 24);
    assert!(!recs
        .iter()
        .any(|r| r["fault"] == "group_root_emptied" || r["fault"] == "group_root_shrank"));
}

/// Command structure is decided only from a read that shows the last structure orders settled
/// (live beds: 12 and 14 merges refused army_unknown, 4 over_cap, decided on a read from before
/// the previous merges took effect): a merge applied while the read still lists its source with
/// divisions holds every structure order, with a record saying which.
#[test]
fn structure_waits_for_the_read_to_show_the_last_merge() {
    let hour = 60_791_157;
    let pic = poland_war(hour);
    let src = pic.body("armies").unwrap()["armies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["divisions"].as_array().is_some_and(|d| !d.is_empty()))
        .unwrap()["army"]
        .as_str()
        .unwrap()
        .to_string();
    let mut lane = UnitsLane::default();
    lane.mem.ledger.sent.insert(
        format!("army:{src}|merge|Army 99"),
        crate::exec_units::control::Sent {
            hour: hour - 2,
            cause: "c".into(),
            state: crate::exec_units::control::SentState::Applied,
            order_id: "u:x".into(),
        },
    );
    let r = lane.decide(&pic, &json!({}), &[]);
    assert!(
        r.records.iter().any(|x| x["kind"] == "command_structure"
            && x["chosen"] == "wait"
            && x["reason"].as_str().is_some_and(|s| s.contains(&src))),
        "a wait record"
    );
    let st: Vec<(&str, &str)> = r
        .orders
        .iter()
        .filter(|o| {
            o.tool == "hoi4_army_merge"
                || o.tool == "hoi4_army_detach"
                || o.tool == "hoi4_army_group_create"
        })
        .map(|o| (o.tool.as_str(), o.cause.as_str()))
        .collect();
    assert!(st.is_empty(), "{st:?}");
}

/// AT WAR WITH TWO ENEMIES, ONE OPERATION (live beds: the Polish group drew offensives at
/// Alsace-Lorraine, state 28, under a computed operation against France started an hour after
/// Poland's): over 30 days of the bed's reads (at war with France and Poland from the first
/// day) no operation is started against France, and every offensive aims at a Polish state; the
/// French border is held.
#[test]
fn at_war_with_two_enemies_one_operation_never_attacks_the_other_in_30_days() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_30_days_1939.json")).unwrap();
    let polish: BTreeSet<u64> = f["days"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["states"]["states"].as_array().unwrap().iter())
        .filter(|s| s["owner"] == "POL" || s["controller"] == "POL")
        .filter_map(|s| s["state_id"].as_u64())
        .collect();
    assert!(
        f["days"][1]["wars"]["wars"]["enemies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "FRA"),
        "at war with France"
    );
    let (sent, recs, _, _, _, _, _) =
        run_group_answers(GroupAnswers::OffensiveAttachedUnread, 30 * 24);
    let started: Vec<&Value> = recs
        .iter()
        .filter(|r| r["kind"] == "operation" && r["chosen"] == "start")
        .collect();
    assert!(
        started.iter().all(|r| r["operation"] != "computed:FRA"),
        "{started:?}"
    );
    let wrong: Vec<&(i64, String, Value)> = sent
        .iter()
        .filter(|(_, t, a)| {
            t == "hoi4_army_offensive"
                && !a["state_id"].as_u64().is_some_and(|s| polish.contains(&s))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "an offensive at a state of an enemy no operation targets: {wrong:?}"
    );
    assert!(
        sent.iter().any(|(_, t, _)| t == "hoi4_army_offensive"),
        "Poland is attacked"
    );
}

/// Only the game's answer counts against a form: an offensive refused input_busy (a lock, never
/// the game) goes again in its own form and never moves the ladder (a live bed left the group
/// form on input_busy and the core's own unchanged_cause).
#[test]
fn a_refusal_that_never_reached_the_game_does_not_move_the_ladder() {
    let (sent, recs, group, _, _, _, _) = run_group_answers(GroupAnswers::OffensiveInputBusy, 24);
    let group = group.unwrap();
    assert!(
        !recs.iter().any(|r| r["fault"] == "order_form_replaced"),
        "no replacement"
    );
    assert!(
        sent.iter()
            .filter(|(_, t, a)| t == "hoi4_army_offensive" && a["army"] == group.as_str())
            .count()
            >= 2,
        "the group form goes again"
    );
    // (no per-army form: every offensive names a group)
    assert!(!sent.iter().any(|(_, t, a)| t == "hoi4_army_offensive"
        && !a["army"]
            .as_str()
            .is_some_and(|n| n.starts_with("Army Group"))));
}

/// A probe or bed read as a picture: the armies and wars as the game answered, division rows
/// placed by each army's states.
fn read_picture(hour: i64, armies: &Value, wars: &Value, states: Option<&Value>) -> Picture {
    read_picture_supplied(hour, armies, wars, states, 1.0)
}

fn read_picture_supplied(
    hour: i64,
    armies: &Value,
    wars: &Value,
    states: Option<&Value>,
    supply: f64,
) -> Picture {
    let mut rows = Vec::new();
    for a in armies["armies"].as_array().into_iter().flatten() {
        let mut ids = a["divisions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter();
        for (st, n) in a["states"].as_object().into_iter().flatten() {
            for _ in 0..n.as_u64().unwrap_or(0) {
                if let Some(id) = ids.next() {
                    rows.push(json!({"id": id, "army": a["army"], "state": st.parse::<u64>().unwrap_or(0), "strength": 1.0,
                        "organisation_ratio": 1.0, "supply_percent": supply * 100.0, "supply_ratio": supply}));
                }
            }
        }
    }
    // divisions outside every army, by the state they stand in (the read's unassigned_by_state)
    for u in armies["unassigned_by_state"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for id in u["division_ids"].as_array().into_iter().flatten() {
            rows.push(json!({"id": id, "army": null, "state": u["state_id"], "strength": 1.0,
                "organisation_ratio": 1.0, "supply_percent": supply * 100.0, "supply_ratio": supply}));
        }
    }
    let extra: Vec<(&str, Value, Value)> = states
        .map(|s| vec![("hoi4_states", json!({"query": "POL"}), s.clone())])
        .unwrap_or_default();
    Picture::from_bodies(
        hour,
        &[
            ("clock", json!({"player": "GER"})),
            ("armies", armies.clone()),
            ("wars", wars.clone()),
            ("divisions", json!({"divisions": rows})),
        ],
        &extra,
    )
}

/// THE ATTACK ON THE PROBES' REAL READS (three live beds, 7 armies of one group on the Polish
/// border, tools only). A: the group form verified, four root fronts executing with 3, 30, 13 and
/// 2 divisions, the only offensive on the root of 13; 2 of 151 provinces in 11 days. B: every
/// army executing an offensive at the capital: 0 taken. C: each at an adjacent state: 3 taken.
/// The lane on A's first read draws an offensive for every root front with divisions and none,
/// and none for the root that has one; the daily read names the share of divisions on an
/// offensive (13 of 48 in A, all in B and C) and the pace against the deadline, short in all three.
#[test]
#[ignore = "the per-army form beside a standing group plan is removed (ruling: no army of a group gets its own front or offensive); kept to rebuild as the no-group case"]
fn every_root_front_gets_an_offensive_and_the_daily_read_tells_the_attack() {
    use super::control::Ledger;
    use super::lines::{attack_read, simple_war, GroupPlan};
    let f: Value = serde_json::from_str(include_str!("fixtures/probe3_poland_1939.json")).unwrap();
    let t0 = 60_791_000i64;
    for k in ["A", "B", "C"] {
        let days = f["probes"][k]["days"].as_array().unwrap();
        let mut ledger = Ledger::default();
        let mut rows: Vec<Value> = Vec::new();
        for (n, day) in days.iter().enumerate() {
            let hour = t0 + n as i64 * 259;
            let pic = read_picture(hour, &day["armies"], &day["wars"], None);
            let (w, m) = front(&pic);
            let g = w
                .groups
                .iter()
                .find(|g| g.name == "Army Group 1")
                .expect("the probe's group");
            let border: BTreeSet<u32> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && s.tag == "POL")
                .map(|s| s.own_state)
                .collect();
            let p = GroupPlan {
                op: "op_pol".into(),
                group: g.name.clone(),
                enemies: vec!["POL".into()],
                ahead: false,
                covers: Vec::new(),
                execute_ahead: None,
                armies: g.armies.iter().cloned().collect(),
                border,
                objective: Some(10),
                deadline: Some(t0 + 35 * 24),
            };
            let armies: Vec<&super::world::Army> = p
                .armies
                .iter()
                .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
                .collect();
            if k == "A" && n == 0 {
                // the group's offensive answers first (one call; the bridge answers per root);
                // a root still bare after two answers goes down the ladder
                let mut group_sends = 0;
                let mut orders = Vec::new();
                for h in 0..96 {
                    let (o, recs) = simple_war(
                        &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                        &w,
                        &mut ledger,
                        hour + h,
                    );
                    rows.extend(recs.iter().cloned());
                    group_sends += o
                        .iter()
                        .filter(|x| {
                            x.tool == "hoi4_army_offensive" && x.args["army"] == "Army Group 1"
                        })
                        .count();
                    for s in ledger.sent.values_mut() {
                        s.state = super::control::SentState::Applied;
                    }
                    if o.iter()
                        .any(|x| x.cause.contains(":root_off:") || x.cause.contains(":root_front:"))
                    {
                        orders = o;
                        break;
                    }
                }
                assert!(
                    (1..=2).contains(&group_sends),
                    "the group offensive goes first, at most once again: {group_sends}"
                );
                {
                    let root = |o: &&super::core_draft::Order| {
                        o.cause.contains(":root_off:") || o.cause.contains(":root_front:")
                    };
                    for o in orders.iter().filter(root) {
                        eprintln!("[probe A] {} {} ({})", o.tool, o.args, o.cause);
                    }
                    let on = |n: &str| {
                        orders.iter().filter(root).any(|o| {
                            o.cause.ends_with(&format!(":{n}"))
                                || o.cause.contains(&format!(":{n}:"))
                        })
                    };
                    assert!(
                        on("2"),
                        "the armies on the root of 30 divisions take their own attack"
                    );
                    assert!(!on("3"), "the root that carries the offensive gets nothing");
                    assert!(
                        orders
                            .iter()
                            .filter(root)
                            .all(|o| o.args["army"] != "Army Group 1"),
                        "per army, never the group again"
                    );
                }
            } else if k == "A" {
                let (_, recs) = simple_war(
                    &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                    &w,
                    &mut ledger,
                    hour + 96,
                );
                rows.extend(recs.iter().cloned());
            } else {
                attack_read(&p, &w, &mut ledger, hour, &[], &armies, true, &mut rows);
            }
        }
        let read = rows
            .iter()
            .find(|r| r["kind"] == "attack_read")
            .unwrap_or_else(|| panic!("{k}: no attack read in {rows:?}"));
        eprintln!("[probe {k}] {read}");
        let share = read["share_on_offensive"].as_f64().unwrap();
        if k == "A" {
            assert!((share - 13.0 / 48.0).abs() < 0.01, "{read}");
        } else {
            assert_eq!(share, 1.0, "{read}");
        }
        assert!(
            read["battles_attacking"].is_null(),
            "the probes read no battles: unread, not zero"
        );
        assert!(
            rows.iter().any(|r| r["fault"] == "pace_short"),
            "{k}: the pace is short of the deadline"
        );
    }
}

/// THE GROUP FORMS AND EVERY LINE AIMS AT THE WAR'S END, on a live declaration bed's own reads
/// (30 war days, no army group ever formed: two group creations with no objects shared one key
/// of the core, the first named an army merged in the same pass and every later one was held
/// "pending"; nine per-army lines at border states, none toward Warsaw: the states read gives
/// victory points as rows, read as 0). The peace read's structure pass names a group's armies as
/// the order's objects and never an army merged in the same pass; at war with no group the lane
/// says so within a game day; Warsaw's points are read, the per-army offensives aim by value per
/// row of cost (some at a state of victory points), and a state the game refuses is in no later line.
#[test]
fn the_group_forms_and_every_offensive_aims_at_the_capital_on_the_bed_reads() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    let f: Value = serde_json::from_str(include_str!("fixtures/decl_group_1939.json")).unwrap();
    let t0 = 60_791_052i64;
    // peace: the structure pass
    let mut lane = UnitsLane::default();
    let pic = read_picture(
        t0,
        &f["peace"]["armies"],
        &f["peace"]["wars"],
        Some(&f["states"]),
    );
    let r = lane.decide(&pic, &json!({}), &[]);
    let merged: BTreeSet<String> = r
        .orders
        .iter()
        .filter(|o| o.tool == "hoi4_army_merge" || o.tool == "hoi4_army_detach")
        .flat_map(|o| {
            ["source", "target", "army", "into"].map(|k| o.args[k].as_str().map(str::to_string))
        })
        .flatten()
        .collect();
    let groups: Vec<&super::core_draft::Order> = r
        .orders
        .iter()
        .filter(|o| o.tool == "hoi4_army_group_create")
        .collect();
    eprintln!(
        "[decl peace] merges {merged:?} groups {:?}",
        groups
            .iter()
            .map(|o| o.args.to_string())
            .collect::<Vec<_>>()
    );
    for o in &groups {
        let armies: Vec<&str> = o.args["armies"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            armies.iter().all(|a| !merged.contains(*a)),
            "a group names an army reshaped in the same pass: {}",
            o.args
        );
        let c = super::core_lane::order(o);
        for a in &armies {
            assert!(
                c.objects.contains(&format!("army:{a}")),
                "the core order names its armies: {:?}",
                c.objects
            );
        }
    }
    // war: 48 hours on the first war read, our orders answered; each army's first offensive
    // refused by the game
    let pic = read_picture(
        t0 + 100,
        &f["war"]["armies"],
        &f["war"]["wars"],
        Some(&f["states"]),
    );
    let (w, _) = front(&pic);
    assert_eq!(
        w.states.get(&10).map(|s| s.vp),
        Some(26.0),
        "Warsaw's victory points are read"
    );
    let centre = |s: u64| {
        f["states"]["states"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["state_id"] == s)
            .map(|x| (x["x"].as_f64().unwrap(), x["z"].as_f64().unwrap()))
    };
    let warsaw = centre(10).unwrap();
    let dist = |s: u64| centre(s).map_or(f64::MAX, |(x, z)| (x - warsaw.0).hypot(z - warsaw.1));
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut refused: std::collections::BTreeMap<String, u64> = Default::default();
    let mut offensives = 0;
    let mut objs: Vec<u64> = Vec::new();
    let mut not_formed = false;
    let mut group_at: Option<i64> = None;
    for h in 0..48 {
        let pic = read_picture(
            t0 + 100 + h,
            &f["war"]["armies"],
            &f["war"]["wars"],
            Some(&f["states"]),
        );
        let r = lane.decide(&pic, &json!({}), &outcomes);
        outcomes.clear();
        not_formed |= r
            .records
            .iter()
            .any(|x| x["fault"] == "structure_not_formed");
        for x in r
            .records
            .iter()
            .filter(|x| x["kind"] == "command_structure" && h < 3)
        {
            eprintln!(
                "[decl war h{h}] structure {}",
                x.to_string().chars().take(240).collect::<String>()
            );
        }
        for o in r
            .orders
            .iter()
            .filter(|o| o.tool == "hoi4_army_group_create")
        {
            eprintln!("[decl war h{h}] group {}", o.args);
            let c = super::core_lane::order(o);
            assert!(o.args["armies"]
                .as_array()
                .unwrap()
                .iter()
                .all(|a| c.objects.contains(&format!("army:{}", a.as_str().unwrap()))));
            group_at.get_or_insert(h);
        }
        for o in &r.orders {
            let mut result = OutcomeResult::Applied;
            if o.tool == "hoi4_army_offensive" {
                let army = o.args["army"].as_str().unwrap().to_string();
                let obj = o.args["state_id"].as_u64().unwrap();
                let line: Vec<u64> = o.args["states"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_u64).collect())
                    .unwrap_or_else(|| vec![obj]);
                eprintln!("[decl war h{h}] {army} -> {obj} line {line:?}");
                offensives += 1;
                objs.push(obj);
                if let Some(x) = refused.get(&army) {
                    assert!(
                        !line.contains(x),
                        "{army}: the refused state {x} is in a later line {line:?}"
                    );
                } else {
                    refused.insert(army, obj);
                    result = OutcomeResult::Refused("action_not_applied".into());
                }
            }
            outcomes.push(Outcome {
                id: o.id.clone(),
                result,
            });
        }
    }
    assert!(offensives > 0, "offensives were drawn");
    // the lines aim at the war's end: some objective is a state of victory points (the bed: none
    // was, the points read as 0), each by value per row of cost (the capital's pull in the value)
    let _ = dist;
    assert!(
        objs.iter()
            .any(|o| w.states.get(&(*o as u32)).is_some_and(|s| s.vp > 0.0)),
        "an objective of victory points: {objs:?}"
    );
    assert!(
        group_at.is_some_and(|h| h < 24),
        "the group is created within the first war day: {group_at:?}"
    );
    assert!(
        not_formed,
        "at war a day with no group is a fault row naming what the structure waits for"
    );
}

/// THE OPERATION GETS WHAT ITS OBJECTIVE NEEDS, on the declaration bed's first war read (122
/// divisions; 48 Polish next to the Polish border, 27 French next to the French one; France at
/// war and never attacking). The live bed's allocation rows show a hold shortfall of 337
/// divisions and no attack at all: the enemy reader's expectation on the hostile borders made
/// every hold need exceed the army. Here the reader expects four times the French divisions
/// seen; with the operation against Poland the French border keeps a screen judged on what is
/// seen there (on our forts and rivers; France has not attacked), the rest goes to Poland, the
/// row states the ratio it attacks with (1.69 to 1 on this read, with every other border's screen
/// served first; 2.33 when the operation's holds came first; the bed's 1.1) and what
/// each other border keeps and why. (On this read the plain allocation already gives Poland
/// 112: the bed's 53 on the border is the gap between the allocation and where the divisions
/// stood, which the next bed's ratio rows measure.)
#[test]
fn the_operation_takes_what_the_screens_leave_on_the_bed_read() {
    let f: Value = serde_json::from_str(include_str!("fixtures/decl_group_1939.json")).unwrap();
    let plain = read_picture(
        60_791_152,
        &f["war"]["armies"],
        &f["war"]["wars"],
        Some(&f["states"]),
    );
    let (w0, m0) = front(&plain);
    let segs: Vec<Value> = m0.segments.iter().filter(|s| s.tag == "FRA")
        .map(|s| json!({"key": format!("{}:FRA", s.own_state), "expected": s.enemy.unwrap_or(0.0) * 4.0, "worst": s.enemy.unwrap_or(0.0) * 4.0, "horizon_h": 24}))
        .collect();
    drop(w0);
    let mut pic = plain.clone();
    pic.extra.insert(
        "enemy_estimate {}".into(),
        std::sync::Arc::new(json!({"segments": segs})),
    );
    let (w, m) = front(&pic);
    let on = |a: &super::alloc::Allocation, tag: &str| -> usize {
        m.segments
            .iter()
            .filter(|s| s.tag == tag)
            .map(|s| a.quota.get(&s.key).map_or(0, |q| q.0 + q.1))
            .sum()
    };
    let seen = |tag: &str| -> f64 {
        m.segments
            .iter()
            .filter(|s| s.tag == tag)
            .map(|s| s.enemy_seen.unwrap_or(0.0))
            .sum()
    };
    let base = allocate(
        &w,
        &m,
        &FrontParams::default(),
        &GroundRules::vanilla(),
        &AllocParams::default(),
        &Default::default(),
        None,
        1,
    );
    let ap = AllocParams {
        focus: ["POL".to_string()].into_iter().collect(),
        ..Default::default()
    };
    let op = allocate(
        &w,
        &m,
        &FrontParams::default(),
        &GroundRules::vanilla(),
        &ap,
        &Default::default(),
        None,
        1,
    );
    eprintln!("[allocation] divisions {} | no operation: POL {} vs {:.0} seen, FRA {} vs {:.0} seen (shortfall {}) | operation POL: POL {} (ratio {:?}), FRA {}",
        w.divs.len(), on(&base, "POL"), seen("POL"), on(&base, "FRA"), seen("FRA"), base.hold_shortfall, on(&op, "POL"), op.attack_ratio, on(&op, "FRA"));
    for s in &op.screens {
        eprintln!("  screen {s}");
    }
    // the operation takes every division the screens leave (no reserve is kept back), and no
    // screen toward a neighbour with divisions there stands empty: the other borders are served
    // first, so the operation may take less than the plain spread (an operation never uncovers
    // another border)
    let kept: usize = op
        .screens
        .iter()
        .map(|s| s["keeps"].as_u64().unwrap() as usize)
        .sum();
    assert_eq!(
        on(&op, "POL") + kept,
        w.divs.len(),
        "the operation takes what the screens leave"
    );
    for sc in &op.screens {
        assert!(
            sc["enemy_seen"].as_f64().unwrap_or(0.0) <= 0.0 || sc["keeps"].as_u64().unwrap() >= 1,
            "a screen toward divisions stands empty: {sc}"
        );
    }
    for sc in op.screens.iter().filter(|s| s["tag"] == "FRA") {
        assert!(
            sc["keeps"].as_u64().unwrap() <= sc["full_need"].as_u64().unwrap(),
            "a screen keeps no more than the full hold: {sc}"
        );
        assert!(
            sc["enemy_seen"].as_f64().unwrap() < sc["enemy_expected"].as_f64().unwrap(),
            "judged on what is seen: {sc}"
        );
    }
    let r = op.attack_ratio.expect("the ratio it attacks with");
    assert!(r > 53.0 / 48.0, "{r} against the bed's 1.1");
    assert!(op
        .screens
        .iter()
        .any(|s| s["tag"] == "FRA" && s["why"].as_str().unwrap().contains("screen")));
}

/// THE STRUCTURE IS BUILT ONCE AND THEN STANDS, on a live declaration bed's own armies reads
/// (no army group ever formed: the group held "to the next pass" 94 times because some army was
/// reshaped in every pass; 173 detaches in 83 game days, one army filled from another and back
/// at a share the whole army could not give every army at once). Each read stands for a game
/// day of the lane's hours, our orders answered. The group goes within the first two war days
/// (the divisions on another border's side leave their army first); from the fourth day on the
/// structure sends no merge or detach on a read that is only its own answer (the allocation's
/// transfers are counted apart: the recorded reads never show them applied).
#[test]
fn the_group_forms_first_and_the_structure_stands_on_the_bed_reads() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    let f: Value = serde_json::from_str(include_str!("fixtures/structure_bed_1939.json")).unwrap();
    let reads = f["armies"].as_array().unwrap();
    let t0 = 60_791_052i64;
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut group_at: Option<i64> = None;
    let mut reshaping_by_day: Vec<usize> = Vec::new();
    let mut transfers = 0;
    for (d, read) in reads.iter().enumerate().skip(1) {
        let mut n = 0;
        for h in 0..24 {
            let hour = t0 + (d as i64 - 1) * 24 + h;
            let pic = read_picture(hour, read, &f["wars"], Some(&f["states"]));
            let r = lane.decide(&pic, &json!({}), &outcomes);
            outcomes.clear();
            for o in &r.orders {
                match o.tool.as_str() {
                    "hoi4_army_group_create" => {
                        group_at.get_or_insert((d as i64 - 1) * 24 + h);
                    }
                    // (a transfer the allocation gives a screen or a segment is the allocation's;
                    // the bed's recorded reads never show it applied, so it goes again daily)
                    "hoi4_army_detach" if o.cause.starts_with("allocated_to:") => transfers += 1,
                    "hoi4_army_merge" | "hoi4_army_detach" => n += 1,
                    _ => {}
                }
                outcomes.push(Outcome {
                    id: o.id.clone(),
                    result: OutcomeResult::Applied,
                });
            }
        }
        reshaping_by_day.push(n);
    }
    eprintln!("[structure] group at war hour {group_at:?}; merges and detaches by day {reshaping_by_day:?}; allocation transfers {transfers}");
    // (one pass after the first: the divisions standing on another border's side leave their
    // army before the group is formed of the armies on the operation's side)
    assert!(
        group_at.is_some_and(|h| h < 48),
        "the group goes within the first two war days: {group_at:?}"
    );
    // (from the fourth day: the first pass detaches the divisions on another border's side, the
    // group and its last joins follow a pass later)
    assert!(
        reshaping_by_day.iter().skip(3).all(|n| *n == 0),
        "the structure stands: {reshaping_by_day:?}"
    );
}

/// An army that executes stays executing until its offensive is done or replaced: a live bed's
/// six armies executed in mid-September, were stopped for supply at 0.16 and stood a month at
/// the same supply (930 rows "executed again" while nothing was sent). On that bed's reads at
/// that supply the stop goes at most once per army, and after a game day standing the attack
/// goes on.
#[test]
fn an_army_stopped_for_supply_resumes_when_standing_does_not_refill() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    let f: Value = serde_json::from_str(include_str!("fixtures/supply_stand_1939.json")).unwrap();
    let reads = f["armies"].as_array().unwrap();
    let t0 = 60_791_052i64;
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let (mut stops, mut last): (
        std::collections::BTreeMap<String, usize>,
        std::collections::BTreeMap<String, (i64, bool)>,
    ) = Default::default();
    let mut futile = 0;
    for (d, read) in reads.iter().enumerate() {
        for h in 0..24 {
            let hour = t0 + d as i64 * 24 + h;
            let pic = read_picture_supplied(hour, read, &f["wars"], Some(&f["states"]), 0.16);
            let r = lane.decide(&pic, &json!({}), &outcomes);
            outcomes.clear();
            futile += r
                .records
                .iter()
                .filter(|x| x["kind"] == "supply_stop_futile")
                .count();
            for o in &r.orders {
                if o.tool == "hoi4_army_plan" {
                    let a = o.args["army"].as_str().unwrap_or("").to_string();
                    let go = o.args["execute"].as_bool().unwrap_or(true);
                    if !go {
                        *stops.entry(a.clone()).or_default() += 1;
                    }
                    last.insert(a, (hour - t0, go));
                }
                outcomes.push(Outcome {
                    id: o.id.clone(),
                    result: OutcomeResult::Applied,
                });
            }
        }
    }
    eprintln!("[supply stand] stops per army {stops:?}; last plan order per army {last:?}; {futile} futile-stop rows");
    assert!(
        stops.values().all(|n| *n <= 1),
        "a stop for supply at most once per army: {stops:?}"
    );
    assert!(
        stops.keys().all(|a| last.get(a).is_some_and(|(_, go)| *go)),
        "every army stopped goes on: {last:?}"
    );
}

/// WHILE A GROUP'S PLAN STANDS NO ARMY OF THE GROUP GETS ITS OWN FRONT OR OFFENSIVE, on a live
/// bed's read (two groups formed in peace, each with its offensive at the capital attached; the
/// lane then drew six group armies their own fronts and executes, the roots carrying the
/// offensives fell from 46 to 22 divisions and not one battle was attacked in 32 war days). Over
/// three game days of answered hours on that read: no army front and no per-army execute for an
/// army of a group, unless the group holds covers and the army is one of its attacking armies
/// (owner, 16 Dec "Army-level attacks"); then no cover gets an attack order, the group no
/// offensive or execute, and no army orders from two rules in a pass.
#[test]
fn on_the_bed_read_only_a_split_groups_attacking_armies_get_their_own_attack_orders() {
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    let f: Value = serde_json::from_str(include_str!("fixtures/groups_stand_1939.json")).unwrap();
    let read = &f["armies"][0];
    let grouped: BTreeSet<String> = read["armies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["army_group"].is_string())
        .filter_map(|a| a["army"].as_str().map(String::from))
        .collect();
    assert!(!grouped.is_empty());
    let t0 = 60_791_052i64;
    let mut lane = UnitsLane::default();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut bad: Vec<(i64, String, Value)> = Vec::new();
    let (mut records, mut all): (Vec<Value>, HourRows) = (Vec::new(), Vec::new());
    for h in 0..72 {
        let pic = read_picture(t0 + h, read, &f["wars"], Some(&f["states"]));
        let r = lane.decide(&pic, &json!({}), &outcomes);
        outcomes.clear();
        records.extend(r.records.iter().cloned());
        for o in &r.orders {
            let a = o.args["army"].as_str().unwrap_or("");
            let own = o.tool == "hoi4_army_front"
                || o.tool == "hoi4_army_offensive"
                || (o.tool == "hoi4_army_plan" && o.args.get("execute").is_some());
            if own && grouped.contains(a) && !lane.mem.split_attackers.contains(a) {
                bad.push((h, o.tool.clone(), o.args.clone()));
            }
            all.push((h, o.tool.clone(), o.args.clone(), o.cause.clone()));
            outcomes.push(Outcome {
                id: o.id.clone(),
                result: OutcomeResult::Applied,
            });
        }
    }
    let split = split_violations(
        &records,
        all.iter()
            .map(|(h, t, a, c)| (*h, t.as_str(), a, c.as_str())),
    );
    eprintln!("[groups stand] {} group armies; orders of their own outside a split: {bad:?}; split violations {split:?}", grouped.len());
    assert!(bad.is_empty(), "{bad:?}");
    assert!(split.is_empty(), "{split:?}");
}

/// The attack read counts the battles the group attacks in as the probes read them (hoi4_battles
/// `summary.attacking`): the engaged divisions' ids in the battles read are the armies read's
/// own (a live bed's rows showed 0 battles attacked in every row; that bed's group armies were
/// pulled off their roots, which is what the count said). On a probe's day mid-attack (7 battles
/// attacked by the summary) the daily row counts the same battles.
#[test]
fn the_attack_read_counts_the_battles_the_probe_reads() {
    use super::control::Ledger;
    use super::lines::{attack_read, GroupPlan};
    let f: Value = serde_json::from_str(include_str!("fixtures/probe5_battles_1939.json")).unwrap();
    let t0 = 60_791_400i64;
    let mut ledger = Ledger::default();
    let mut rows = Vec::new();
    for h in 0..25 {
        let pic = Picture::from_bodies(
            t0 + h,
            &[
                ("clock", json!({"player": "GER"})),
                ("armies", f["armies"].clone()),
                ("wars", f["wars"].clone()),
                ("battles", f["battles"].clone()),
            ],
            &[],
        );
        let (w, _m) = front(&pic);
        let g = w.groups.first().expect("the probe's group");
        let p = GroupPlan {
            op: "op_pol".into(),
            group: g.name.clone(),
            enemies: vec!["POL".into()],
            ahead: false,
            covers: Vec::new(),
            execute_ahead: None,
            armies: g.armies.iter().cloned().collect(),
            border: BTreeSet::new(),
            objective: Some(10),
            deadline: Some(t0 + 35 * 24),
        };
        let armies: Vec<&super::world::Army> = p
            .armies
            .iter()
            .filter_map(|a| w.army_index.get(a).map(|i| &w.armies[*i]))
            .collect();
        attack_read(&p, &w, &mut ledger, t0 + h, &[], &armies, true, &mut rows);
    }
    let read = rows
        .iter()
        .find(|r| r["kind"] == "attack_read")
        .expect("a daily row");
    eprintln!("[attack read] {read}");
    let summary = f["battles"]["summary"]["attacking"].as_u64().unwrap();
    assert_eq!(read["battles_attacking"].as_u64(), Some(summary), "{read}");
    assert_eq!(read["hours_with_an_attack"].as_u64(), Some(25), "{read}");
}

/// Rows with their hour, as the war-bed runs collect them.
type HourRows = Vec<(i64, String, Value, String)>;
/// (blocked, passed, sent, records) of one war-bed run.
type WarBedRun = (
    Vec<Value>,
    HourRows,
    Vec<(i64, super::core_draft::Order)>,
    Vec<Value>,
);

/// One bed of `war_beds_1939.json` run hour by hour through the lane over every armies read in
/// order (each read stands until the next one's hour), the lane's orders answered applied.
/// Returns (orders refused at the emit, orders that passed naming an army of a group whose plan
/// stood, every order with its hour, every record).
fn run_war_bed(bed: &Value) -> WarBedRun {
    let g = run_war_bed_gated(bed, &mut |_, _| None);
    assert!(
        g.gate
            .iter()
            .all(|(_, _, why)| !why.starts_with("unchanged_cause: refused input_busy")),
        "{:?}",
        g.gate
    );
    (g.blocked, g.passed, g.sent, g.records)
}

/// ARMY-LEVEL ATTACKS (each attacking army its own front and arrow, the group
/// front holds): what a run's orders break of it, read against the lane's `group_split` rows in
/// force at each order's hour. (1) no cover army gets an offensive or execute; (2) no group
/// offensive or execute goes while the group holds covers; (3) one execution path per formation:
/// in one pass an army (a division, for orders naming divisions) gets each kind of order from one
/// rule only, and an attacking army is never
/// ordered beside its group's offensive or execute.
fn split_violations<'a>(
    records: &[Value],
    orders: impl IntoIterator<Item = (i64, &'a str, &'a Value, &'a str)>,
) -> Vec<String> {
    let mut splits: Vec<(i64, &Value)> = records
        .iter()
        .filter(|r| r["kind"] == "group_split")
        .filter_map(|r| Some((r["hour"].as_i64()?, &r["plans"])))
        .collect();
    splits.sort_by_key(|x| x.0);
    let names = |v: &Value| -> BTreeSet<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    let mut bad = Vec::new();
    let mut per_pass: std::collections::BTreeMap<(i64, String, String), BTreeSet<String>> =
        Default::default();
    let mut group_attack: BTreeSet<(i64, String)> = BTreeSet::new();
    let mut army_attack: Vec<(i64, String)> = Vec::new();
    for (h, tool, args, cause) in orders {
        let Some(a) = args["army"].as_str() else {
            continue;
        };
        let attack = tool == "hoi4_army_offensive"
            || (tool == "hoi4_army_plan" && args.get("execute").is_some());
        let kind = if tool == "hoi4_army_plan" {
            if args.get("execute").is_some() {
                "execute"
            } else {
                "plan"
            }
        } else {
            tool
        };
        // (a rule's cause up to its objective or day: the same rule re-sent is one source)
        let rule: String = cause.split(':').take(2).collect::<Vec<_>>().join(":");
        // (a move names its divisions: one source per division; the army's own orders per army)
        let divs: Vec<String> = args["divisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d.as_str().map(String::from))
            .collect();
        if divs.is_empty() {
            per_pass
                .entry((h, a.to_string(), kind.to_string()))
                .or_default()
                .insert(rule);
        } else {
            for d in divs {
                per_pass
                    .entry((h, format!("{a}/{d}"), kind.to_string()))
                    .or_default()
                    .insert(rule.clone());
            }
        }
        let Some((_, plans)) = splits.iter().rev().find(|(t, _)| *t <= h) else {
            continue;
        };
        for p in plans.as_array().into_iter().flatten() {
            let (g, covers, attackers) = (
                p["group"].as_str().unwrap_or(""),
                names(&p["covers"]),
                names(&p["attackers"]),
            );
            if covers.is_empty() {
                continue;
            }
            if attack && covers.contains(a) {
                bad.push(format!("(1) cover {a} got {kind} at {h} ({cause})"));
            }
            if attack && a == g {
                bad.push(format!(
                    "(2) group {g} got {kind} at {h} while it holds covers {covers:?}"
                ));
                group_attack.insert((h, g.to_string()));
            }
            if matches!(kind, "hoi4_army_front" | "hoi4_army_offensive" | "execute")
                && attackers.contains(a)
            {
                army_attack.push((h, g.to_string()));
            }
        }
    }
    for ((h, a, kind), rules) in &per_pass {
        if rules.len() > 1 {
            bad.push(format!(
                "(3) {a} got {kind} from {} rules at {h}: {rules:?}",
                rules.len()
            ));
        }
    }
    for (h, g) in army_attack {
        if group_attack.contains(&(h, g.clone())) {
            bad.push(format!(
                "(3) an attacking army of {g} ordered beside the group's offensive at {h}"
            ));
        }
    }
    bad
}

/// What a bed's replay through the lane's exit AND the core's order gate gives.
struct GatedRun {
    /// refused at the lane's exit (the emit guard)
    blocked: Vec<Value>,
    /// passed the exit naming an army of a group whose plan stood
    passed: HourRows,
    /// every order that passed the core's gate, with its hour (sent to the game)
    sent: Vec<(i64, super::core_draft::Order)>,
    records: Vec<Value>,
    /// refused by the core's gate: (hour, tool, the rule's why)
    gate: Vec<(i64, String, String)>,
    /// the lane's coverage writes for the declaration rule (hour, key, value)
    coverage: Vec<(i64, String, Value)>,
}

/// The lane's own extra reads of this hour answered from the bed, as the loop answers them live:
/// the bed's states read for a query of its owner, the own states (the bed's, else none) for the
/// owned-only query; any other read stays unanswered.
fn answer_asked(lane: &UnitsLane, pic: &mut Picture, bed: &Value) {
    let owner = bed["states"]["states"]
        .as_array()
        .and_then(|s| s.first())
        .and_then(|s| s["owner"].as_str())
        .unwrap_or("")
        .to_string();
    for (tool, args) in lane.extra_reads(pic) {
        if tool != "hoi4_states" {
            continue;
        }
        let body = if args["owned_only"].as_bool() == Some(true) {
            bed.get("own_states")
                .cloned()
                .unwrap_or_else(|| json!({"states": []}))
        } else if args["query"].as_str() == Some(owner.as_str()) {
            bed["states"].clone()
        } else {
            continue;
        };
        pic.extra.insert(
            super::core_draft::extra_key(&tool, &args),
            std::sync::Arc::new(body),
        );
    }
}

/// One bed run hour by hour through the lane over every armies read in order (each read stands
/// until the next one's hour), every order through the core's own gate (its same-cause and
/// undo rules on the core's ledger, as the hosted core runs them), answered by `answer` (a
/// refusal code, as the game or the route gave it; None = applied). Gate refusals go back to the
/// lane as the core sends them (the rule's name).
fn run_war_bed_gated(
    bed: &Value,
    answer: &mut dyn FnMut(i64, &super::core_draft::Order) -> Option<String>,
) -> GatedRun {
    use crate::exec_core::Result_;
    use crate::exec_units::core_draft::{Outcome, OutcomeResult};
    let reads = bed["reads"].as_array().unwrap();
    let plan = &bed["plan"];
    let mut lane = UnitsLane::default();
    let mut core = crate::exec_rules::Ledger::default();
    let rules: Vec<Box<dyn crate::exec_rules::Rule>> = vec![
        Box::new(crate::exec_rules::UnchangedCause),
        Box::new(crate::exec_rules::UndoPair),
    ];
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut run = GatedRun {
        blocked: Vec::new(),
        passed: Vec::new(),
        sent: Vec::new(),
        records: Vec::new(),
        gate: Vec::new(),
        coverage: Vec::new(),
    };
    for (i, read) in reads.iter().enumerate() {
        let from = read["hour"].as_i64().unwrap();
        let to = reads
            .get(i + 1)
            .and_then(|r| r["hour"].as_i64())
            .unwrap_or(from + 24)
            .max(from + 1);
        let wars = &bed["wars"][read["wars"].as_u64().unwrap() as usize];
        for hour in from..to {
            // a bed whose reads answer only what the lane asks (reads_on_ask): the target's
            // states read is in the picture only in an hour the lane asks for it, as live
            let on_ask = bed["reads_on_ask"].as_bool().unwrap_or(false);
            let mut pic = read_picture(
                hour,
                &read["armies"],
                wars,
                if on_ask { None } else { Some(&bed["states"]) },
            );
            if on_ask {
                answer_asked(&lane, &mut pic, bed);
            }
            // a bed may carry the province graph and the own states read (the land links of our
            // territory): given as the reads of the bed's first hour
            if i == 0 && hour == from {
                if let Some(g) = bed.get("graph") {
                    pic.extra.insert(
                        super::core_draft::extra_key("hoi4_province_graph", &json!({"states": []})),
                        std::sync::Arc::new(g.clone()),
                    );
                }
                if let Some(o) = bed.get("own_states") {
                    pic.extra.insert(
                        super::core_draft::extra_key(
                            "hoi4_states",
                            &json!({"query": "GER", "owned_only": true}),
                        ),
                        std::sync::Arc::new(o.clone()),
                    );
                }
            }
            let r = lane.decide(&pic, plan, &outcomes);
            outcomes.clear();
            run.coverage.extend(
                r.writes
                    .iter()
                    .filter(|(k, _)| k.starts_with("units:coverage:"))
                    .map(|(k, v)| (hour, k.clone(), v.clone())),
            );
            run.blocked.extend(
                r.records
                    .iter()
                    .filter(|x| x["fault"] == "blocked_beside_group_plan")
                    .cloned(),
            );
            // the exit's own facts: the divisions an operation or the defence claims pass it
            let mut facts = lane.group_facts(&pic);
            facts.pocket_claimed = lane.mem.pocket_claimed.clone();
            let cpic = crate::exec_core::Picture {
                hour,
                ..Default::default()
            };
            for o in &r.orders {
                if let Some((army, _)) = super::emit_guard::blocked(&o.tool, &o.args, &facts) {
                    run.passed
                        .push((hour, o.tool.clone(), o.args.clone(), army));
                }
                let c = super::core_lane::order(o);
                let (_, refused) =
                    crate::exec_rules::check_all(vec![c.clone()], &cpic, &core, &rules);
                if let Some((_, why)) = refused.first() {
                    let name = why
                        .split_once(": ")
                        .map_or(why.as_str(), |x| x.0)
                        .to_string();
                    run.gate.push((hour, o.tool.clone(), why.clone()));
                    outcomes.push(Outcome {
                        id: o.id.clone(),
                        result: OutcomeResult::Refused(name),
                    });
                    continue;
                }
                run.sent.push((hour, o.clone()));
                // (the core's own drop of an order decided too long before its post is its
                // Diverged answer, as live)
                let res = match answer(hour, o) {
                    Some(code) if code.starts_with("stale_at_post") => Result_::Diverged(code),
                    Some(code) => Result_::Refused(code),
                    None => Result_::Applied,
                };
                core.record(
                    &c,
                    &crate::exec_core::Outcome {
                        id: o.id.clone(),
                        lane: c.lane,
                        tool: o.tool.clone(),
                        hour,
                        result: res.clone(),
                    },
                );
                outcomes.push(Outcome {
                    id: o.id.clone(),
                    result: match res {
                        Result_::Refused(code) => OutcomeResult::Refused(code),
                        Result_::Diverged(code) => OutcomeResult::Diverged(code),
                        _ => OutcomeResult::Applied,
                    },
                });
            }
            run.records.extend(r.records);
        }
    }
    run
}

/// AN ORDER THAT NEVER REACHED THE GAME GOES AGAIN, THROUGH EVERY LAYER: both recorded war beds'
/// full read sequences through the lane and the core's gate, with each group's first front
/// answered input_busy (a live bed: the core's same-cause rule then held it for four months and
/// the war was never declared): the same front passes the gate and is sent again within the next
/// game hours; the gate never refuses an order for a cause whose only answer was a busy route;
/// and every refusal from before the send (the route's, an open event's) is the same.
#[test]
fn a_front_refused_by_a_busy_route_goes_again_through_the_core_s_gate_and_attacks_stay_army_level()
{
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for code in ["input_busy", "events_open", "ui_blocked", "journal_busy"] {
        assert!(crate::exec_rules::never_reached_game(code), "{code}");
    }
    assert!(!crate::exec_rules::never_reached_game("action_not_applied"));
    for (i, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let mut busy: Vec<(i64, String)> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let run = run_war_bed_gated(bed, &mut |h, o| {
            if o.tool == "hoi4_army_front"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("Army Group"))
                && seen.insert(o.args["army"].as_str().unwrap().to_string())
            {
                busy.push((h, o.args["army"].as_str().unwrap().to_string()));
                return Some("input_busy".into());
            }
            None
        });
        assert!(!busy.is_empty(), "bed {i}: a group front was sent");
        for (h, g) in &busy {
            let again = run
                .sent
                .iter()
                .find(|(t, o)| t > h && o.tool == "hoi4_army_front" && o.args["army"] == g.as_str())
                .map(|(t, _)| *t);
            eprintln!("[busy bed {i}] {g} refused input_busy at {h}, sent again at {again:?}");
            assert!(
                again.is_some_and(|t| t - h <= 2),
                "bed {i}: {g} front sent again within two hours: {again:?}"
            );
        }
        assert!(
            run.gate
                .iter()
                .all(|(_, _, why)| !why.contains("input_busy")),
            "{:?}",
            run.gate
        );
        assert!(
            run.blocked.is_empty() && run.passed.is_empty(),
            "{:?} {:?}",
            run.blocked,
            run.passed
        );
        let split = split_violations(
            &run.records,
            run.sent
                .iter()
                .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
        );
        assert!(split.is_empty(), "bed {i}: {split:?}");
    }
}

/// NO RULE OF THE LANE MOVES OR RE-PLANS AN ARMY OF A GROUP WHOSE PLAN STANDS, over two live
/// beds' full sequence of armies reads (one build, 30 war days each: 0 provinces; after the
/// group offensive attached, the first bed's lane sent 43 orders to armies of a group and 37
/// merges and detaches, and the group's roots fell from 48 divisions to 0). The guard at the
/// lane's one exit refuses any such order; here no rule proposes one (nothing refused) and none
/// passes. (An earlier replay of the same rule passed on one armies read over three game days:
/// the orders that undid the group came from rules that only fire as reads change, transfers
/// and reshaping between armies of the group, and holds for armies the read showed in a group
/// with no front yet.)
#[test]
fn no_army_of_a_planned_group_is_moved_by_two_rules_and_attacks_stay_army_level_over_two_beds_of_reads(
) {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (n, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let (blocked, passed, all, records) = run_war_bed(bed);
        // (each bed's one root faces the enemy: no rear row)
        assert!(
            records.iter().all(|r| r["kind"] != "rear_root"),
            "bed {n}: a root facing the enemy read as rear"
        );
        let mut by_rule: std::collections::BTreeMap<String, usize> = Default::default();
        for b in &blocked {
            let rule = b["rule"]
                .as_str()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_ascii_digit())
                .take(60)
                .collect::<String>();
            *by_rule
                .entry(format!(
                    "{} {rule}",
                    b["order"]["tool"].as_str().unwrap_or("")
                ))
                .or_default() += 1;
        }
        eprintln!("[war bed {n}] {} orders; refused at the emit {} by rule {by_rule:?}; passed beside a group plan {}", all.len(), blocked.len(), passed.len());
        assert!(passed.is_empty(), "bed {n}: {passed:?}");
        assert!(
            blocked.is_empty(),
            "bed {n}: rules still propose orders the guard refuses: {by_rule:?}"
        );
        let split = split_violations(
            &records,
            all.iter()
                .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
        );
        assert!(split.is_empty(), "bed {n}: {split:?}");
    }
}

/// THE WAR THE PLAN DECLARES IS THE OPERATION, on the same two beds (both started with a
/// computed operation against the western joiner, border gain 0.70, and the declared enemy's
/// only 13.6 game days later, while it took our border states). From the first read at war with
/// the declared enemy: the first operation started is against it, and within the first war day
/// a group's front faces it and a group offensive aims into it; no group offensive aims at any
/// other enemy while it runs (an aborted war is not restarted on an unchanged cause: the next
/// war may follow it).
#[test]
fn the_declared_enemy_is_the_first_operation_on_two_beds_of_reads() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (n, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let declared = super::ops::declared_enemies(&bed["plan"]);
        let first = declared.first().cloned().expect("the plan declares a war");
        let at_war = bed["reads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["enemies"]
                    .as_array()
                    .is_some_and(|e| {
                        e.iter().any(|x| {
                            x.as_str() == Some(first.as_str())
                                || x["tag"].as_str() == Some(first.as_str())
                        })
                    })
            })
            .and_then(|r| r["hour"].as_i64())
            .expect("the bed is at war with the declared enemy");
        let (_, _, all, records) = run_war_bed(bed);
        let started: Vec<&Value> = records
            .iter()
            .filter(|r| r["kind"] == "operation" && r["chosen"] == "start")
            .collect();
        eprintln!("[decl bed {n}] declared {declared:?}, at war from hour {at_war}; operations started {:?}",
            started.iter().map(|r| (r["hour"].as_i64(), r["operation"].as_str().map(str::to_string), r["reason"].as_str().map(|s| s.chars().take(90).collect::<String>()))).collect::<Vec<_>>());
        assert!(
            started
                .first()
                .is_some_and(|r| r["operation"].as_str().is_some_and(|o| o.ends_with(&first))),
            "bed {n}: the first operation is the declared war"
        );
        let groups: BTreeSet<String> = bed["reads"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| {
                r["armies"]["army_groups"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .filter_map(|g| g["army_group"].as_str().map(String::from))
            .collect();
        let group_order = |tool: &str| {
            all.iter()
                .find(|(_, o)| {
                    o.tool == tool
                        && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
                        && o.cause.contains(&first)
                })
                .map(|(h, o)| (*h, o.args.clone()))
        };
        // (a recorded group holding another border's cover is never given the group front: when
        // its split does not show in the reads, its attacking armies front and attack on their own
        // under the same operation)
        let held = |tool: &str| {
            all.iter()
                .find(|(_, o)| {
                    o.tool == tool && o.cause.contains(&first) && o.cause.contains(":held_group_")
                })
                .map(|(h, o)| (*h, o.args.clone()))
        };
        // (the hold's own orders go once the split has not shown within its settle: a game day)
        let settle = 24;
        let in_time = |x: &Option<(i64, Value)>, h_held: &Option<(i64, Value)>| {
            x.as_ref().is_some_and(|(h, _)| *h < at_war + 24)
                || h_held
                    .as_ref()
                    .is_some_and(|(h, _)| *h < at_war + 24 + settle)
        };
        let (front, held_front) = (group_order("hoi4_army_front"), held("hoi4_army_front"));
        let (off, held_off) = (
            group_order("hoi4_army_offensive"),
            held("hoi4_army_offensive"),
        );
        eprintln!("[decl bed {n}] group front {front:?}; group offensive {off:?}; held {held_front:?} {held_off:?}");
        assert!(
            front
                .as_ref()
                .is_none_or(|(_, a)| a["against"].to_string().contains(&first))
                && held_front
                    .as_ref()
                    .is_none_or(|(_, a)| a["against"].to_string().contains(&first))
        );
        // (a held army's offensive goes only from a front of its own standing on that border)
        assert!(
            in_time(&front, &held_front) || in_time(&None, &held_off),
            "bed {n}: group front at {first} in the first war day"
        );
        assert!(
            in_time(&off, &held_off),
            "bed {n}: group offensive in the first war day"
        );
        // (while the declared war's operation runs: once it ended, the next war is ranked on its own)
        let ended = records
            .iter()
            .filter(|r| {
                r["kind"] == "operation_phase"
                    && r["chosen"] == "Done"
                    && r["operation"].as_str().is_some_and(|o| o.ends_with(&first))
            })
            .filter_map(|r| r["hour"].as_i64())
            .min()
            .unwrap_or(i64::MAX);
        let other: Vec<&(i64, super::core_draft::Order)> = all
            .iter()
            .filter(|(h, o)| {
                *h < ended
                    && o.tool == "hoi4_army_offensive"
                    && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
                    && !o.cause.contains(&first)
            })
            .collect();
        assert!(
            other.is_empty(),
            "bed {n}: a group offensive at another enemy: {:?}",
            other.iter().map(|(h, o)| (h, &o.cause)).collect::<Vec<_>>()
        );
    }
}

/// WHEN THE GROUP'S OFFENSIVES END AND THE WAR IS NOT WON, ONE WHOLE-GROUP OFFENSIVE GOES AT THE
/// NEXT OBJECTIVE, on a live probe's reads (three plain orders, one group of 122 divisions: both
/// offensives at the capital ended on day 34 with the war not won, the roots executing with
/// none, and nothing replaced them for eleven days: 0 attacks, 46 of 151 provinces at day 45).
/// The hour after the read shows no offensive: one group offensive (no root argument) at the
/// enemy state with the most victory points still to take; not repeated within the settle.
#[test]
fn an_ended_offensive_is_followed_by_one_group_offensive_at_the_next_objective() {
    use super::control::{AttackDay, Ledger, Sent, SentState};
    use super::lines::{simple_war, war_objective, GroupPlan};
    let f: Value =
        serde_json::from_str(include_str!("fixtures/offensive_ended_1939.json")).unwrap();
    let before = &f["reads"][0];
    let after = &f["reads"][1];
    let t1 = after["hour"].as_i64().unwrap();
    let g = after["armies"]["army_groups"][0]["army_group"]
        .as_str()
        .unwrap()
        .to_string();
    let mut ledger = Ledger::default();
    // the group's front and offensive at the capital went weeks before; the attack ran since
    for (k, cause) in [
        ("front", "op_pol:group_front"),
        ("offensive", "op_pol:offensive:10"),
    ] {
        ledger.sent.insert(
            format!("group:{g}|{k}"),
            Sent {
                hour: t1 - 34 * 24,
                cause: cause.into(),
                state: SentState::Applied,
                order_id: format!("x{k}"),
            },
        );
    }
    ledger.attack_day.insert(
        g.clone(),
        AttackDay {
            start: t1 - 12,
            ..Default::default()
        },
    );
    let mut sends: Vec<(i64, Value, String)> = Vec::new();
    let mut picked = None;
    let mut faults_not_attached = 0;
    for (read, hours) in [(before, 1i64), (after, 30)] {
        for h in 0..hours {
            let hour = if std::ptr::eq(read, before) {
                t1 - 1
            } else {
                t1 + h
            };
            let pic = read_picture(hour, &read["armies"], &read["wars"], Some(&f["states"]));
            let (w, m) = front(&pic);
            let grp = w.groups.iter().find(|x| x.name == g).unwrap();
            let border: BTreeSet<u32> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && s.tag == "POL")
                .map(|s| s.own_state)
                .collect();
            let obj = war_objective(&w, &m, &["POL".to_string()]);
            picked.get_or_insert(obj);
            let p = GroupPlan {
                op: "op_pol".into(),
                group: g.clone(),
                enemies: vec!["POL".into()],
                ahead: false,
                covers: Vec::new(),
                execute_ahead: None,
                armies: grp.armies.iter().cloned().collect(),
                border,
                objective: obj,
                deadline: Some(t1 + 10 * 24),
            };
            let (orders, recs) = simple_war(
                &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                &w,
                &mut ledger,
                hour,
            );
            faults_not_attached += recs
                .iter()
                .filter(|r| r["fault"] == "group_offensive_not_attached")
                .count();
            for o in orders.iter().filter(|o| o.tool == "hoi4_army_offensive") {
                sends.push((hour - t1, o.args.clone(), o.cause.clone()));
            }
            for s in ledger.sent.values_mut() {
                s.state = SentState::Applied;
            }
        }
    }
    // the states read's order of victory points still to take
    let mut left: Vec<(f64, u64)> = f["states"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["owner"] == "POL")
        .map(|s| {
            (
                s["victory_points"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v["controller"] != "GER")
                    .filter_map(|v| v["victory_points"].as_f64())
                    .sum::<f64>(),
                s["state_id"].as_u64().unwrap(),
            )
        })
        .collect();
    left.sort_by(|a, b| b.0.total_cmp(&a.0));
    eprintln!(
        "[ended] objective {picked:?}; by points still to take {:?}; offensives sent {sends:?}",
        &left[..3]
    );
    assert!(
        sends.iter().all(|s| s.0 >= 0),
        "nothing while the offensive still stands"
    );
    // one call; the read here never changes, so after a game day the call goes again with a fault
    // row (once a day at most)
    assert_eq!(
        sends.iter().filter(|s| s.0 < 24).count(),
        1,
        "one call: {sends:?}"
    );
    assert!(sends.len() <= 2, "{sends:?}");
    assert!(
        faults_not_attached > 0,
        "a fault row when the read does not show it after a day"
    );
    assert!(sends[0].0 <= 1, "within the hour the read shows it ended");
    assert!(
        sends[0].1.get("root").is_none() && sends[0].1["army"] == g.as_str(),
        "the whole group"
    );
    // the capital's points still to take (provinces 3544 and 402) lie on the group's own line on
    // this read (the bridge: the game draws no offensive to a province on the line): the line
    // sent lies beyond it: behind it, or the next state by points
    let line: BTreeSet<u64> = after["armies"]["army_groups"][0]["plan"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| o["line"]["ids"].as_array().cloned().unwrap_or_default())
        .filter_map(|x| x.as_u64())
        .collect();
    let cap = left[0].1;
    let cap_left: Vec<u64> = f["states"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["state_id"] == json!(cap))
        .flat_map(|s| s["victory_points"].as_array().cloned().unwrap_or_default())
        .filter(|v| v["controller"] != "GER")
        .filter_map(|v| v["province"].as_u64())
        .collect();
    assert!(
        !cap_left.is_empty() && cap_left.iter().all(|p| line.contains(p)),
        "the read: the capital's provinces are on our line {cap_left:?}"
    );
    let sent_states: Vec<u64> = sends[0].1["states"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|x| x.as_u64())
        .collect();
    assert_ne!(
        sends[0].1["state_id"].as_u64(),
        Some(cap),
        "never the state whose remaining provinces are on our line"
    );
    assert!(
        !sent_states.contains(&cap),
        "the line lies beyond the capital: {sent_states:?}"
    );
    eprintln!("[ended] sent {} ({})", sends[0].1, sends[0].2);
}

/// THE DECLARED WAR IS PREPARED AHEAD OF ITS DATE by the planning figure (PLANNING_MAX over
/// PLANNING_GAIN: 15 game days), on both live beds' reads: the beds' first read is 14 days
/// before the war with the dated declaration already due, and the war's first read found no
/// group fronted (the group front went in the war's first hour; a border state fell before the
/// divisions marching from the west reached it). Here: the operation on the declared enemy
/// starts in peace, its group forms in peace, and with the group in the read (the war's first
/// armies read under the peace read of the wars) the group front at the enemy and the offensive
/// go before the war, and the execute follows the offensive before the war (the plan's date is past:
/// the declaration waits for it).
#[test]
fn the_declared_war_is_prepared_ahead_of_its_date_on_two_beds_of_reads() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (n, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let plan = &bed["plan"];
        let first = super::ops::declared_enemies(plan).first().cloned().unwrap();
        let reads = bed["reads"].as_array().unwrap();
        let at_war = |r: &Value| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["enemies"]
                .as_array()
                .is_some_and(|e| {
                    e.iter().any(|x| {
                        x.as_str() == Some(first.as_str())
                            || x["tag"].as_str() == Some(first.as_str())
                    })
                })
        };
        let war_read = reads.iter().find(|r| at_war(r)).unwrap();
        let war_hour = war_read["hour"].as_i64().unwrap();
        // (1) the reads as they were: the operation and the group's forming in peace
        let (_, _, all, records) = run_war_bed(bed);
        let start = records
            .iter()
            .find(|r| r["kind"] == "operation" && r["chosen"] == "start")
            .unwrap();
        let formed = all
            .iter()
            .find(|(_, o)| o.tool == "hoi4_army_group_create")
            .map(|(h, _)| *h);
        eprintln!("[ahead bed {n}] war from {war_hour}; operation start {} {}; group formed at {formed:?}", start["hour"], start["reason"]);
        assert!(
            start["hour"].as_i64().unwrap() < war_hour
                && start["operation"].as_str().unwrap().ends_with(&first),
            "bed {n}: the operation starts in peace"
        );
        assert!(
            formed.is_some_and(|h| h < war_hour),
            "bed {n}: the group forms in peace"
        );
        assert!(
            all.iter().all(|(h, o)| *h >= war_hour
                || !(o.tool == "hoi4_army_plan" && o.args["execute"] == json!(true))),
            "bed {n}: nothing executes in peace"
        );
        // (2) the group in the read, the wars still at peace: front and offensive, no execute;
        // then the war's own read: the execute
        let peace_wars = &bed["wars"][reads[0]["wars"].as_u64().unwrap() as usize];
        let war_wars = &bed["wars"][war_read["wars"].as_u64().unwrap() as usize];
        let mut lane = UnitsLane::default();
        let mut sent: Vec<(i64, super::core_draft::Order)> = Vec::new();
        let mut outcomes: Vec<super::core_draft::Outcome> = Vec::new();
        let mut armies = war_read["armies"].clone();
        // (the read before any plan of ours: the groups as formed, no group plan yet)
        for g in armies["army_groups"].as_array_mut().unwrap() {
            g["plan"] = json!([]);
        }
        for a in armies["armies"].as_array_mut().unwrap() {
            a["plan"] = json!([]);
            a["plan_executing"] = json!(false);
        }
        let t0 = war_hour - 3 * 24;
        for (hour, wars) in (t0..war_hour)
            .map(|h| (h, peace_wars))
            .chain((war_hour..war_hour + 6).map(|h| (h, war_wars)))
        {
            let pic = read_picture(hour, &armies, wars, Some(&bed["states"]));
            let r = lane.decide(&pic, plan, &outcomes);
            outcomes.clear();
            for o in &r.orders {
                outcomes.push(super::core_draft::Outcome {
                    id: o.id.clone(),
                    result: super::core_draft::OutcomeResult::Applied,
                });
                sent.push((hour, o.clone()));
            }
        }
        let groups: BTreeSet<String> = armies["army_groups"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g["army_group"].as_str().map(String::from))
            .collect();
        let by = |tool: &str, f: &dyn Fn(&Value) -> bool| {
            sent.iter()
                .find(|(_, o)| {
                    o.tool == tool
                        && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
                        && f(&o.args)
                })
                .map(|(h, o)| (*h, o.args.clone()))
        };
        // (a group holding another border's cover: its attacking armies instead, by the hold's orders)
        let held = |tool: &str| {
            sent.iter()
                .find(|(_, o)| o.tool == tool && o.cause.contains(":held_group_"))
                .map(|(h, o)| (*h, o.args.clone()))
        };
        let fr = by("hoi4_army_front", &|a| {
            a["against"].to_string().contains(&first)
        })
        .or_else(|| {
            held("hoi4_army_front").filter(|(_, a)| a["against"].to_string().contains(&first))
        });
        let off = by("hoi4_army_offensive", &|_| true).or_else(|| held("hoi4_army_offensive"));
        let ex = by("hoi4_army_plan", &|a| a["execute"] == json!(true))
            .or_else(|| held("hoi4_army_plan"));
        eprintln!("[ahead bed {n}] front {fr:?}; offensive {off:?}; execute {ex:?}");
        assert!(
            fr.is_some_and(|(h, _)| h < war_hour),
            "bed {n}: the group front before the war"
        );
        assert!(
            off.as_ref().is_some_and(|(h, _)| *h < war_hour),
            "bed {n}: the group offensive before the war"
        );
        // the plan's date is past at these hours: the prepared plan executes as soon as its
        // offensive stands, before the war (the declaration waits for it), never before the date
        // less an execute's read-back
        let date = plan["diplomacy"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["action"] == "declare" && r["target"] == first.as_str())
            .and_then(|r| crate::plan_predicate::date_hour(r["expect"].as_str()?))
            .unwrap();
        assert!(ex.as_ref().is_some_and(|(h, _)| *h < war_hour && *h >= date - super::lines::EXECUTE_SETTLE && off.as_ref().is_some_and(|(o, _)| o <= h)),
            "bed {n}: the execute before the war, from the date less its read-back, after the offensive: {ex:?}");
    }
}

/// THE DECLARATION'S COVER REPORT, on both war beds' war armies read under the peace wars (the
/// operation prepared ahead, our orders answered): the target's border reports missing 0 and
/// "prepared" once the prepared operation's groups stand fronted with their offensive, before the
/// war (a live bed declared four days late on the target's count); every other border reports
/// its divisions on the way ("en_route") and its missing net of them.
#[test]
fn the_cover_report_counts_the_prepared_target_and_the_divisions_on_the_way() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (n, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let plan = &bed["plan"];
        let first = super::ops::declared_enemies(plan).first().cloned().unwrap();
        let reads = bed["reads"].as_array().unwrap();
        let at_war = |r: &Value| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["enemies"]
                .as_array()
                .is_some_and(|e| {
                    e.iter().any(|x| {
                        x.as_str() == Some(first.as_str())
                            || x["tag"].as_str() == Some(first.as_str())
                    })
                })
        };
        let war_read = reads.iter().find(|r| at_war(r)).unwrap();
        let war_hour = war_read["hour"].as_i64().unwrap();
        let peace_wars = &bed["wars"][reads[0]["wars"].as_u64().unwrap() as usize];
        let mut armies = war_read["armies"].clone();
        for g in armies["army_groups"].as_array_mut().unwrap() {
            g["plan"] = json!([]);
        }
        for a in armies["armies"].as_array_mut().unwrap() {
            a["plan"] = json!([]);
            a["plan_executing"] = json!(false);
        }
        let mut lane = UnitsLane::default();
        let mut outcomes: Vec<super::core_draft::Outcome> = Vec::new();
        let mut prepared_at: Option<i64> = None;
        let mut short_before = 0;
        let mut screens: Vec<Value> = Vec::new();
        for hour in war_hour - 3 * 24..war_hour {
            let pic = read_picture(hour, &armies, peace_wars, Some(&bed["states"]));
            let r = lane.decide(&pic, plan, &outcomes);
            outcomes = r
                .orders
                .iter()
                .map(|o| super::core_draft::Outcome {
                    id: o.id.clone(),
                    result: super::core_draft::OutcomeResult::Applied,
                })
                .collect();
            for (k, v) in &r.writes {
                if k == &format!("units:coverage:{first}") {
                    // (prepared is its own field: missing still counts the standing short of the war need)
                    if v["prepared"] == true {
                        prepared_at.get_or_insert(hour);
                    } else if prepared_at.is_none() {
                        short_before = short_before.max(v["missing"].as_u64().unwrap());
                    }
                } else if k.starts_with("units:coverage:") {
                    // every other border: missing net of the divisions on the way, never below 0
                    let need: u64 = v["segments"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| {
                            s[3].as_u64()
                                .unwrap()
                                .saturating_sub(s[2].as_u64().unwrap())
                        })
                        .sum();
                    assert!(
                        v["en_route"].is_u64() && v["missing"].as_u64().unwrap() <= need,
                        "{k}: {v}"
                    );
                    if v["en_route"].as_u64().unwrap() > 0 {
                        screens.push(json!({"tag": k, "missing": v["missing"], "en_route": v["en_route"], "short_standing": need}));
                    }
                }
            }
        }
        eprintln!("[cover bed {n}] war {war_hour}; {first} prepared at {prepared_at:?} (short {short_before} before); screens with divisions on the way {}",
            screens.iter().take(3).map(|v| v.to_string()).collect::<Vec<_>>().join(" "));
        assert!(
            prepared_at.is_some_and(|h| h < war_hour),
            "bed {n}: the target reads prepared before the war"
        );
    }
}

/// A REAR ROOT TAKES NO OFFENSIVE, NO FAULT AND HOLDS NOTHING UP, on a live probe's read (four
/// roots of one group executing; roots of 6 and 5 divisions bare, the two large ones carrying the
/// group's offensive). As read, every root's line touches the enemy: no rear row, and the small
/// bare root answered twice is held with a row and counted in the attack share. With that root's
/// line moved to an interior state (none on the border, none an enemy touches): one rear row
/// naming it, no root_held for it, and the attack share counts only the roots that face the enemy.
#[test]
fn a_rear_root_is_exempt_from_the_group_attack_on_a_recorded_read() {
    use super::control::{AttackDay, Ledger, Sent, SentState};
    use super::lines::{simple_war, war_objective, GroupPlan};
    let f: Value =
        serde_json::from_str(include_str!("fixtures/offensive_ended_1939.json")).unwrap();
    let read = &f["reads"][0];
    let t0 = read["hour"].as_i64().unwrap();
    let g = read["armies"]["army_groups"][0]["army_group"]
        .as_str()
        .unwrap()
        .to_string();
    let small = read["armies"]["army_groups"][0]["plan"][3]["id"]
        .as_i64()
        .unwrap();
    let run = |armies: &Value| -> Vec<Value> {
        let mut ledger = Ledger::default();
        for (k, cause) in [
            ("front", "op_pol:group_front"),
            ("offensive", "op_pol:offensive:10"),
        ] {
            ledger.sent.insert(
                format!("group:{g}|{k}"),
                Sent {
                    hour: t0 - 3 * 24,
                    cause: cause.into(),
                    state: SentState::Applied,
                    order_id: format!("x{k}"),
                },
            );
        }
        ledger
            .root_answers
            .insert(format!("{g}|{small}"), (2, t0 - 3 * 24));
        ledger.attack_day.insert(
            g.clone(),
            AttackDay {
                start: t0 - 1,
                ..Default::default()
            },
        );
        let mut rows = Vec::new();
        for h in 0..30 {
            let pic = read_picture(t0 + h, armies, &read["wars"], Some(&f["states"]));
            let (w, m) = front(&pic);
            let grp = w.groups.iter().find(|x| x.name == g).unwrap();
            let border: BTreeSet<u32> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && s.tag == "POL")
                .map(|s| s.own_state)
                .collect();
            let p = GroupPlan {
                op: "op_pol".into(),
                group: g.clone(),
                enemies: vec!["POL".into()],
                ahead: false,
                covers: Vec::new(),
                execute_ahead: None,
                armies: grp.armies.iter().cloned().collect(),
                border,
                objective: war_objective(&w, &m, &["POL".to_string()]),
                deadline: Some(t0 + 10 * 24),
            };
            rows.extend(
                simple_war(
                    &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                    &w,
                    &mut ledger,
                    t0 + h,
                )
                .1,
            );
        }
        rows
    };
    let total: u64 = read["armies"]["army_groups"][0]["plan"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["divisions"].as_u64())
        .sum();
    let as_read = run(&read["armies"]);
    assert!(
        as_read.iter().all(|r| r["kind"] != "rear_root"),
        "every recorded root faces the enemy"
    );
    assert!(
        as_read
            .iter()
            .any(|r| r["kind"] == "root_held" && r["root"] == small),
        "as read, the bare root is held"
    );
    let share = |rows: &[Value]| {
        rows.iter()
            .find(|r| r["kind"] == "attack_read")
            .map(|r| r["divisions"].as_u64().unwrap())
            .unwrap()
    };
    assert_eq!(share(&as_read), total);
    let mut moved = read["armies"].clone();
    let root = &mut moved["army_groups"][0]["plan"][3];
    let small_divs = root["divisions"].as_u64().unwrap();
    root["line"]["states"] = json!([64]);
    let rear = run(&moved);
    let rows: Vec<&Value> = rear.iter().filter(|r| r["kind"] == "rear_root").collect();
    eprintln!("[rear] {rows:?}");
    assert_eq!(rows.len(), 1, "one row for the rear root");
    assert_eq!(rows[0]["root"], small);
    assert!(
        rear.iter()
            .all(|r| !(r["kind"] == "root_held" && r["root"] == small)),
        "no root_held for a rear root"
    );
    assert!(
        rear.iter()
            .all(|r| r["fault"].is_null() || !r.to_string().contains(&format!("\"root\":{small}"))),
        "no fault names it"
    );
    assert_eq!(
        share(&rear),
        total - small_divs,
        "the attack share counts only roots facing the enemy"
    );
}

/// THE PLANNING FIGURE COMES FROM THE GAME'S DEFINES (a mod changes them): the cap and the daily
/// gain as the defines read answers them, the vanilla values only where it answers null or not at
/// all, a row saying which; the lead to a dated declaration is the cap over the gain plus the
/// read march time of the divisions not yet on that border. On both war beds' reads: asked in the
/// first hour, once; a read of a larger cap starts the prepared operation earlier by that much.
#[test]
fn the_planning_lead_is_read_from_the_defines_and_adds_the_march() {
    use super::ops::{planning_figure, planning_lead};
    let plan = json!({});
    let read = planning_figure(Some(
        &json!({"values": {"PLANNING_MAX": 0.5, "PLANNING_GAIN": null}, "file": {"PLANNING_MAX": "zz_mod.lua", "PLANNING_GAIN": null}, "content": "/game"}),
    ));
    assert_eq!((read.max, read.gain, read.read), (0.5, 0.02, true));
    assert_eq!(read.used["PLANNING_MAX"]["used"], "read");
    assert_eq!(
        read.used["PLANNING_MAX"]["source"],
        json!({"file": "zz_mod.lua", "folder": "/game"})
    );
    assert_eq!(read.used["PLANNING_GAIN"]["used"], "vanilla");
    let nested = planning_figure(Some(
        &json!({"PLANNING_MAX": {"value": 0.3, "source": "a.lua"}, "PLANNING_GAIN": {"value": 0.05, "source": "b.lua"}}),
    ));
    assert_eq!((nested.max, nested.gain), (0.3, 0.05));
    let none = planning_figure(None);
    assert!(!none.read && none.used["PLANNING_GAIN"]["used"] == "vanilla");
    assert_eq!(planning_lead(&plan, &none, 0).0, 15 * 24);
    assert_eq!(planning_lead(&plan, &read, 0).0, 25 * 24);
    assert_eq!(planning_lead(&plan, &nested, 0).0, 6 * 24);
    let (lead, why) = planning_lead(&plan, &none, 40);
    assert_eq!(lead, 15 * 24 + 40);
    assert!(why.contains("marching"), "{why}");
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (n, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let reads = bed["reads"].as_array().unwrap();
        let r0 = &reads[0];
        let h0 = r0["hour"].as_i64().unwrap();
        let wars = &bed["wars"][r0["wars"].as_u64().unwrap() as usize];
        let mut lane = UnitsLane::default();
        let pic = read_picture(h0, &r0["armies"], wars, Some(&bed["states"]));
        let asks = |lane: &UnitsLane, pic: &Picture| {
            lane.extra_reads(pic)
                .iter()
                .filter(|(t, _)| t == "hoi4_defines")
                .count()
        };
        assert_eq!(asks(&lane, &pic), 1, "bed {n}: asked in the first hour");
        let r = lane.decide(&pic, &bed["plan"], &[]);
        let row = r
            .records
            .iter()
            .find(|x| x["kind"] == "planning_figure")
            .expect("a row");
        assert_eq!(row["defines"]["PLANNING_MAX"]["used"], "vanilla", "{row}");
        let pic1 = read_picture(h0 + 1, &r0["armies"], wars, Some(&bed["states"]));
        assert_eq!(
            asks(&lane, &pic1),
            0,
            "bed {n}: not again within the game day"
        );
        // the read answers in the next hour: a row, and never asked again
        let mut pic2 = read_picture(h0 + 24, &r0["armies"], wars, Some(&bed["states"]));
        assert_eq!(asks(&lane, &pic2), 1);
        pic2.extra.insert(super::core_draft::extra_key("hoi4_defines", &json!({"names": super::ops::PLANNING_DEFINES})), std::sync::Arc::new(json!({"values": {"PLANNING_MAX": 0.3, "PLANNING_GAIN": 0.02}, "file": {"PLANNING_MAX": "00_defines.lua", "PLANNING_GAIN": "00_defines.lua"}, "content": "/game"})));
        let r = lane.decide(&pic2, &bed["plan"], &[]);
        let row = r
            .records
            .iter()
            .find(|x| x["kind"] == "planning_figure")
            .expect("a row for the read");
        assert_eq!(row["defines"]["PLANNING_GAIN"]["used"], "read", "{row}");
        let g = r
            .records
            .iter()
            .find(|x| x["kind"] == "ground_rules")
            .expect("a ground rules row for the read");
        assert_eq!(g["source"], "defines", "{g}");
        assert_eq!(
            asks(
                &lane,
                &read_picture(h0 + 72, &r0["armies"], wars, Some(&bed["states"]))
            ),
            0,
            "bed {n}: once a run"
        );
        // the march to the declared enemy's border on the first read
        let first = super::ops::declared_enemies(&bed["plan"])
            .first()
            .cloned()
            .unwrap();
        let (w, m) = front(&pic);
        let (march, farthest) = super::ops::march_to_border(&w, &m, &first);
        eprintln!("[defines bed {n}] missing on the {first} border {}, march {march} h, farthest {farthest:?}", m.missing(&[first.as_str()]));
    }
}

/// A war bed of recorded reads with a synthetic province graph (one province a state; our states
/// linked in one star, the two border states of the exclave linked only to each other, the
/// exclave's first state coastal) and the own states read.
fn stretch_bed(bed: &Value) -> Value {
    let mut bed = bed.clone();
    let exclave: BTreeSet<u64> = [5, 763].into();
    let mut own: BTreeSet<u64> = BTreeSet::new();
    for r in bed["reads"].as_array().unwrap() {
        for a in r["armies"]["armies"].as_array().unwrap() {
            own.extend(
                a["states"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .filter_map(|k| k.parse::<u64>().ok()),
            );
        }
    }
    for w in bed["wars"].as_array().unwrap() {
        for b in w["borders"].as_array().unwrap() {
            own.extend(
                b["own_border_states"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_u64),
            );
        }
    }
    let main: Vec<u64> = own
        .iter()
        .copied()
        .filter(|s| !exclave.contains(s))
        .collect();
    let mut provinces = Vec::new();
    // (a star around one border state of ours: a chain through a state another holds would break)
    let hub = 63u64;
    for s in &main {
        let n: Vec<u64> = if *s == hub {
            main.iter()
                .filter(|t| **t != hub)
                .map(|t| t * 10 + 1)
                .collect()
        } else {
            vec![hub * 10 + 1]
        };
        provinces.push(json!({"province": s * 10 + 1, "state_id": s, "neighbours": n}));
    }
    provinces.push(json!({"province": 51, "state_id": 5, "neighbours": [7631], "coastal": true}));
    provinces.push(json!({"province": 7631, "state_id": 763, "neighbours": [51]}));
    bed["graph"] = json!({"provinces": provinces});
    bed["own_states"] = json!({"states": own.iter().map(|s| json!({"state_id": s, "controller": "GER", "owner": "GER"})).collect::<Vec<_>>()});
    bed
}

/// A STRETCH OF THE BORDER WITH NO LAND LINK TO THE REST IS HELD APART, on a war bed's full read
/// sequence with a synthetic province graph: one row names the stretch split off and its holding
/// army (the army standing there, outside any group); its need is what the enemy next to it can
/// attack with (the odds against the enemy read across: 10 against about 8 divisions, not the
/// old frontage floor's 32; since unread contacts share an enemy state's frontage the floor fell
/// below that need, so the row's frontage_need, the larger of the two, now equals it: the need is
/// judged against the enemy, never above twice it), so the 11 standing there take at most a small top-up; that army takes its own
/// front over the whole stretch and is never grouped; the group's front leaves the stretch out;
/// a holder changes only when the read no longer shows it; the guard replay stays at 0 refused
/// and 0 passed. Without the graph nothing is split.
#[test]
fn a_disconnected_stretch_is_held_apart_by_one_army_and_attacks_stay_army_level_on_a_bed_of_reads()
{
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    let bed = stretch_bed(&f["beds"][0]);
    let exclave: BTreeSet<u64> = [5, 763].into();
    let (blocked, passed, all, records) = run_war_bed(&bed);
    let rows: Vec<&Value> = records
        .iter()
        .filter(|r| r["kind"] == "stretch_split")
        .collect();
    eprintln!(
        "[stretch] {:?}",
        rows.iter()
            .map(|r| (
                r["hour"].clone(),
                r["army"].clone(),
                r["need"].clone(),
                r["frontage_need"].clone(),
                r["enemy_divisions"].clone()
            ))
            .collect::<Vec<_>>()
    );
    assert!(!rows.is_empty(), "a row names the stretch");
    assert_eq!(rows[0]["states"], json!([5, 763]));
    let need = rows[0]["need"].as_u64().unwrap();
    let enemy = rows[0]["enemy_divisions"].as_f64().unwrap();
    assert!(
        enemy > 0.0
            && need > 0
            && (need as f64) < 2.0 * enemy
            && need <= rows[0]["frontage_need"].as_u64().unwrap(),
        "the need follows the enemy, not the length: {}",
        rows[0]
    );
    let holder = rows[0]["army"]
        .as_str()
        .expect("an army holds it")
        .to_string();
    // a holder changes only when the read no longer shows it with divisions
    let reads = bed["reads"].as_array().unwrap();
    for pair in rows.windows(2) {
        if pair[1]["army"] != pair[0]["army"] {
            let h = pair[1]["hour"].as_i64().unwrap();
            let read = reads
                .iter()
                .rev()
                .find(|r| r["hour"].as_i64().unwrap() <= h)
                .unwrap();
            let shown = read["armies"]["armies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| {
                    a["army"] == pair[0]["army"] && a["division_count"].as_u64().unwrap_or(0) > 0
                });
            assert!(!shown, "the holder is kept while it stands: {pair:?}");
        }
    }
    let war_hour = reads[1]["hour"].as_i64().unwrap();
    let sized: Vec<&Value> = records
        .iter()
        .filter(|r| r["kind"] == "stretch_sized")
        .collect();
    // the holder is topped up by exactly what its war need asks over what stands there (with the
    // fitted odds the 11 standing there need one more against the enemy across), never more
    let s0 = sized[0];
    let topped = s0["taken"].as_u64().unwrap();
    assert!(
        s0["hour"].as_i64().unwrap() < war_hour && s0["short"] == 0,
        "{s0}"
    );
    assert!(topped <= 2, "a top-up, not a new army: {s0}");
    // every division moved into the holder before the war is a top-up a sizing row asked for (a
    // replay's reads never show the move, so the same order is re-sent: divisions are counted once)
    let asked: u64 = sized
        .iter()
        .filter(|r| r["hour"].as_i64().unwrap() < war_hour && r["army"] == holder.as_str())
        .map(|r| r["taken"].as_u64().unwrap_or(0))
        .sum();
    let into: BTreeSet<String> = all
        .iter()
        .filter(|(h, o)| {
            *h < war_hour && o.tool == "hoi4_army_detach" && o.args["into"] == holder.as_str()
        })
        .flat_map(|(_, o)| o.args["divisions"].as_array().cloned().unwrap_or_default())
        .filter_map(|d| d.as_str().map(String::from))
        .collect();
    assert!(
        into.len() as u64 <= asked,
        "nothing moved into the holder beyond its top-ups: {into:?} > {asked}"
    );
    assert!(
        blocked.is_empty() && passed.is_empty(),
        "{blocked:?} {passed:?}"
    );
    let split = split_violations(
        &records,
        all.iter()
            .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
    );
    assert!(split.is_empty(), "{split:?}");
    assert!(
        all.iter().any(|(_, o)| o.tool == "hoi4_army_front"
            && o.args["army"] == holder.as_str()
            && o.args["own_states"] == json!([5, 763])),
        "its own front over the whole stretch"
    );
    assert!(
        all.iter().all(|(_, o)| o.tool != "hoi4_army_group_create"
            || !o.args["armies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a == holder.as_str())),
        "never grouped"
    );
    let groups: BTreeSet<String> = reads
        .iter()
        .flat_map(|r| {
            r["armies"]["army_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|g| g["army_group"].as_str().map(String::from))
        .collect();
    let group_fronts: Vec<&Value> = all
        .iter()
        .filter(|(_, o)| {
            o.tool == "hoi4_army_front"
                && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
        })
        .map(|(_, o)| &o.args)
        .collect();
    assert!(!group_fronts.is_empty());
    let at: Vec<(i64, &Value)> = all
        .iter()
        .filter(|(_, o)| {
            o.tool == "hoi4_army_front"
                && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
        })
        .map(|(h, o)| (*h, &o.args))
        .collect();
    assert!(
        group_fronts.iter().all(|a| a["own_states"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| !exclave.contains(&s.as_u64().unwrap()))),
        "{at:?} {:?}",
        records
            .iter()
            .filter(|r| r["kind"] == "stretch_sized" || r["kind"] == "group_front_held")
            .map(|r| (
                r["hour"].clone(),
                r["kind"].clone(),
                r["army"].clone(),
                r["covers"].clone()
            ))
            .collect::<Vec<_>>()
    );
    // without the graph: nothing split
    let (_, _, _, plain) = run_war_bed(&f["beds"][0]);
    assert!(plain.iter().all(|r| r["kind"] != "stretch_split"));
}

/// THE HOLDER IS SIZED IN THE LEAD, AND A TRANSFER SEEN DONE IS NEVER SENT AGAIN: the same bed with
/// the exclave's army holding 3 of its divisions (the other 8 in the largest army elsewhere): its
/// need is met in the first lead hour from armies outside any group, each donor keeping one; a
/// read two days later showing those divisions in the holder sends nothing more. With its
/// general's limit at 4 it is short: the row names the shortage and its front still covers every
/// state of the stretch; a front standing over part of the stretch is drawn again over all of it.
#[test]
fn a_stretch_holder_is_sized_in_the_lead_never_sent_a_transfer_twice_and_attacks_stay_army_level() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    let mut bed = stretch_bed(&f["beds"][0]);
    let moved: Vec<Value> = (3..11).map(|i| json!(format!("d{i}"))).collect();
    {
        let armies = bed["reads"][0]["armies"]["armies"].as_array_mut().unwrap();
        for a in armies.iter_mut() {
            if a["army"] == "Army 1" {
                a["divisions"] = json!(["d0", "d1", "d2"]);
                a["division_count"] = json!(3);
                a["states"] = json!({"5": 3});
            }
            if a["army"] == "Army 11" {
                let n = a["division_count"].as_u64().unwrap() + 8;
                a["divisions"]
                    .as_array_mut()
                    .unwrap()
                    .extend(moved.iter().cloned());
                a["division_count"] = json!(n);
                let st = a["states"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .next()
                    .unwrap()
                    .clone();
                a["states"][&st] = json!(a["states"][&st].as_u64().unwrap() + 8);
            }
        }
    }
    let lead0 = bed["reads"][0]["hour"].as_i64().unwrap();
    let war_hour = bed["reads"][1]["hour"].as_i64().unwrap();
    let (blocked, passed, all, records) = run_war_bed(&bed);
    assert!(
        blocked.is_empty() && passed.is_empty(),
        "{blocked:?} {passed:?}"
    );
    let split = split_violations(
        &records,
        all.iter()
            .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
    );
    assert!(split.is_empty(), "{split:?}");
    let sized: Vec<&Value> = records
        .iter()
        .filter(|r| r["kind"] == "stretch_sized")
        .collect();
    eprintln!("[sized] {}", sized[0]);
    let need = records
        .iter()
        .find(|r| r["kind"] == "stretch_split")
        .unwrap()["need"]
        .as_u64()
        .unwrap();
    assert_eq!(sized[0]["hour"].as_i64().unwrap(), lead0);
    assert_eq!(sized[0]["taken"].as_u64().unwrap(), need - 3);
    assert_eq!(sized[0]["short"], 0);
    let into: Vec<&super::core_draft::Order> = all
        .iter()
        .filter(|(h, o)| {
            *h < war_hour && o.tool == "hoi4_army_detach" && o.args["into"] == "Army 1"
        })
        .map(|(_, o)| o)
        .collect();
    let sent: BTreeSet<String> = into
        .iter()
        .flat_map(|o| {
            o.args["divisions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d.as_str().unwrap().to_string())
        })
        .collect();
    assert_eq!(sent.len() as u64, need - 3);
    let read0 = bed["reads"][0]["armies"]["armies"].as_array().unwrap();
    for o in &into {
        let from = read0.iter().find(|a| a["army"] == o.args["army"]).unwrap();
        assert!(
            from["army_group"].is_null(),
            "only from armies outside any group"
        );
        assert!(
            o.args["divisions"].as_array().unwrap().len()
                < from["division_count"].as_u64().unwrap() as usize,
            "a donor stays an army"
        );
    }
    // the read two days on shows them in the holder: nothing is sent again
    let mut seen = bed.clone();
    let mut read = seen["reads"][0].clone();
    read["hour"] = json!(lead0 + 48);
    for a in read["armies"]["armies"].as_array_mut().unwrap() {
        let mine: Vec<Value> = a["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| !sent.contains(d.as_str().unwrap()))
            .cloned()
            .collect();
        if a["army"] == "Army 1" {
            let mut all_d = mine.clone();
            all_d.extend(sent.iter().map(|d| json!(d)));
            a["division_count"] = json!(all_d.len());
            a["states"] = json!({"5": all_d.len()});
            a["divisions"] = json!(all_d);
        } else if mine.len() != a["divisions"].as_array().unwrap().len() {
            let gone = a["divisions"].as_array().unwrap().len() - mine.len();
            let st = a["states"]
                .as_object()
                .unwrap()
                .iter()
                .max_by_key(|(_, v)| v.as_u64().unwrap())
                .unwrap()
                .0
                .clone();
            a["states"][&st] = json!(a["states"][&st].as_u64().unwrap() - gone as u64);
            a["division_count"] = json!(mine.len());
            a["divisions"] = json!(mine);
        }
    }
    seen["reads"].as_array_mut().unwrap().insert(1, read);
    let (_, _, all2, _) = run_war_bed(&seen);
    let later: Vec<&(i64, super::core_draft::Order)> = all2
        .iter()
        .filter(|(h, o)| {
            *h >= lead0 + 48
                && *h < war_hour
                && o.tool == "hoi4_army_detach"
                && o.args["into"] == "Army 1"
        })
        .collect();
    assert!(
        later.is_empty(),
        "a transfer seen done is never sent again: {later:?}"
    );
    // short: a general's limit of 4
    let mut short = bed.clone();
    for a in short["reads"][0]["armies"]["armies"]
        .as_array_mut()
        .unwrap()
    {
        if a["army"] == "Army 1" {
            a["division_limit"] = json!(4);
        }
    }
    let (_, _, all3, rec3) = run_war_bed(&short);
    let s3 = rec3.iter().find(|r| r["kind"] == "stretch_sized").unwrap();
    eprintln!("[short] {s3}");
    assert_eq!(s3["short"].as_u64().unwrap(), need - 4);
    assert_eq!(
        s3["front_states"],
        json!([5, 763]),
        "short, the front still covers every state of the stretch"
    );
    assert_eq!(s3["left"], json!([]), "no state is left unlined");
    assert!(all3.iter().any(|(_, o)| o.tool == "hoi4_army_front"
        && o.args["army"] == "Army 1"
        && o.args["own_states"] == json!([5, 763])));
    // a live bed: the holder stood on a one-province front over one state of the stretch for 20
    // days; a front over part of the stretch is drawn again over all of it
    let mut part = bed.clone();
    for r in part["reads"].as_array_mut().unwrap() {
        for a in r["armies"]["armies"].as_array_mut().unwrap() {
            if a["army"] == "Army 1" {
                a["plan"] =
                    json!([{"id": 3, "kind": "front", "line": {"states": [763], "ids": [3384]}}]);
            }
        }
    }
    let (_, _, all4, _) = run_war_bed(&part);
    let fronts: Vec<&Value> = all4
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_front" && o.args["army"] == "Army 1")
        .map(|(_, o)| &o.args["own_states"])
        .collect();
    assert!(
        !fronts.is_empty() && fronts.iter().all(|s| **s == json!([5, 763])),
        "the partial front is redrawn over the whole stretch: {fronts:?}"
    );
}

/// THE ATTRIBUTION ROWS AND THE DIAGNOSTIC PLAIN WAR PATH, on both recorded war beds' full read
/// sequences: in the full lane (the default) a row a game day at war counts the orders each rule
/// sent, the group's war path apart from the rest; with `units.diagnostic_group_only` the only
/// unit orders after the war's first hour are the group's (its front, offensive and execute, the
/// next objective) and the stretch holder's, and every other rule's orders are counted in
/// silenced rows (printed: the rules and how often each wanted to act). The guard replay stays at
/// 0 refused, 0 passed both ways; a group holding covers attacks by its attacking armies only
/// (owner, 16 Dec "Army-level attacks"), checked by `split_violations`.
#[test]
fn every_rule_acting_at_war_is_counted_and_the_diagnostic_sends_only_the_formations_attack_path() {
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (i, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let war_hour = bed["reads"][1]["hour"].as_i64().unwrap();
        let (blocked, passed, all, records) = run_war_bed(bed);
        assert!(
            blocked.is_empty() && passed.is_empty(),
            "{blocked:?} {passed:?}"
        );
        let split = split_violations(
            &records,
            all.iter()
                .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
        );
        assert!(split.is_empty(), "{split:?}");
        let rows: Vec<&Value> = records
            .iter()
            .filter(|r| r["kind"] == "orders_by_rule")
            .collect();
        assert!(!rows.is_empty(), "a row a game day at war");
        let mut by: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for r in &rows {
            for x in r["rules"].as_array().unwrap() {
                let e = by
                    .entry(x["rule"].as_str().unwrap().to_string())
                    .or_default();
                e.0 += x["orders"].as_u64().unwrap();
                e.1 += x["war_path"].as_u64().unwrap();
            }
        }
        let at_war: usize = all.iter().filter(|(h, _)| *h >= war_hour).count();
        assert_eq!(
            by.values().map(|v| v.0).sum::<u64>() as usize,
            at_war
                - all
                    .iter()
                    .filter(|(h, _)| *h >= war_hour
                        && rows
                            .last()
                            .is_some_and(|r| *h > r["hour"].as_i64().unwrap()))
                    .count(),
            "the rows count every order at war (a row counts its own hour's orders)"
        );
        eprintln!("[attribution bed {i}] full lane, orders at war by rule (all, war path): {by:?}");
        // the diagnostic
        let mut plain = bed.clone();
        plain["plan"]["units"]["diagnostic_group_only"] = json!(true);
        let (blocked, passed, all, records) = run_war_bed(&plain);
        assert!(
            blocked.is_empty() && passed.is_empty(),
            "{blocked:?} {passed:?}"
        );
        let split = split_violations(
            &records,
            all.iter()
                .map(|(h, o)| (*h, o.tool.as_str(), &o.args, o.cause.as_str())),
        );
        assert!(split.is_empty(), "{split:?}");
        let after: Vec<&super::core_draft::Order> = all
            .iter()
            .filter(|(h, _)| *h > war_hour)
            .map(|(_, o)| o)
            .collect();
        let kinds: BTreeSet<String> = after.iter().map(|o| super::lane::rule_of(o)).collect();
        eprintln!(
            "[plain bed {i}] orders after the war's first hour: {} of kinds {kinds:?}",
            after.len()
        );
        assert!(
            after.iter().all(|o| [
                "hoi4_army_front",
                "hoi4_army_offensive",
                "hoi4_army_plan",
                "hoi4_army_group_create"
            ]
            .contains(&o.tool.as_str())),
            "{kinds:?}"
        );
        let mut silenced: BTreeMap<String, u64> = BTreeMap::new();
        for r in records.iter().filter(|r| r["kind"] == "silenced") {
            let e = silenced
                .entry(r["rule"].as_str().unwrap().to_string())
                .or_default();
            *e = (*e).max(r["wanted"].as_u64().unwrap());
        }
        eprintln!("[plain bed {i}] silenced rules (orders each wanted): {silenced:?}");
    }
}

/// ONE STRUCTURE ORDER SET A PASS AND DAILY STOP ROWS, on both recorded war beds' full read
/// sequences through the core's gate: no two structure orders of one hour name the same army
/// (a live bed created two groups from overlapping armies in one hour), and an operation's stop of
/// an army is one row a game day per cause (a live bed wrote 7,020, one every picture).
#[test]
fn one_structure_set_an_hour_and_one_stop_row_a_day_on_two_beds() {
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for bed in f["beds"].as_array().unwrap() {
        let run = run_war_bed_gated(bed, &mut |_, _| None);
        let mut by_hour: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for (h, o) in &run.sent {
            let armies: Vec<String> = match o.tool.as_str() {
                "hoi4_army_merge" => vec![
                    o.args["source"].as_str().unwrap().into(),
                    o.args["target"].as_str().unwrap().into(),
                ],
                "hoi4_army_group_create" => o.args["armies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|a| a.as_str().map(String::from))
                    .chain(o.args["group"].as_str().map(String::from))
                    .collect(),
                "hoi4_army_detach"
                    if o.cause.contains("stretch")
                        || !o.args["into"].is_null() && o.objects.is_empty() =>
                {
                    vec![
                        o.args["army"].as_str().unwrap().into(),
                        o.args["into"].as_str().unwrap().into(),
                    ]
                }
                _ => continue,
            };
            let seen = by_hour.entry(*h).or_default();
            assert!(
                armies.iter().all(|a| !seen.contains(a)),
                "hour {h}: {armies:?} after {seen:?}"
            );
            seen.extend(armies);
        }
        let mut stops: BTreeMap<(String, String, i64), u32> = BTreeMap::new();
        for r in run.records.iter().filter(|r| r["kind"] == "operation_stop") {
            *stops
                .entry((
                    r["army"].to_string(),
                    r["reason"].to_string(),
                    r["hour"].as_i64().unwrap().div_euclid(24),
                ))
                .or_default() += 1;
        }
        assert!(stops.values().all(|n| *n == 1), "{stops:?}");
    }
}

/// AN ORDER WHOSE ANSWER WAS LOST IS NEVER RE-SENT BLIND: the classification splits a refusal from
/// before the send (never reached: re-sent the next hour) from an answer that leaves it unknown
/// whether the order went (a timeout, no receipt: the order may stand in the game). On both
/// recorded war beds, each group's first front answered no_receipt (applied in the game, its
/// receipt lost) is not sent again within a game day; it goes again only when a read after that
/// day lacks the front, never while the read shows it.
#[test]
fn a_front_whose_receipt_was_lost_is_judged_by_the_read_not_re_sent_blind() {
    use crate::exec_rules::{never_reached_game, unknown_if_reached};
    for c in [
        "input_busy",
        "events_open",
        "ui_blocked",
        "journal_busy",
        "never_ran:inproc_route_unavailable",
    ] {
        assert!(never_reached_game(c) && !unknown_if_reached(c), "{c}");
    }
    for c in [
        "timeout",
        "transport_timeout",
        "wall_timeout",
        "no_receipt",
        "input_readback_failed",
        "never_ran",
        "never_ran:run_call_ended",
    ] {
        assert!(unknown_if_reached(c) && !never_reached_game(c), "{c}");
    }
    assert!(!never_reached_game("action_not_applied") && !unknown_if_reached("action_not_applied"));
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (i, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let mut lost: Vec<(i64, String)> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let run = run_war_bed_gated(bed, &mut |h, o| {
            if o.tool == "hoi4_army_front"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("Army Group"))
                && seen.insert(o.args["army"].as_str().unwrap().to_string())
            {
                lost.push((h, o.args["army"].as_str().unwrap().to_string()));
                return Some("no_receipt".into());
            }
            None
        });
        assert!(!lost.is_empty());
        let reads = bed["reads"].as_array().unwrap();
        for (h, g) in &lost {
            let again = run
                .sent
                .iter()
                .find(|(t, o)| t > h && o.tool == "hoi4_army_front" && o.args["army"] == g.as_str())
                .map(|(t, _)| *t);
            eprintln!("[lost bed {i}] {g} receipt lost at {h}, sent again at {again:?}");
            if let Some(t) = again {
                assert!(t - h >= 24, "bed {i}: re-sent blind after {} h", t - h);
                // the read at that hour lacks the group's front
                let read = reads
                    .iter()
                    .rev()
                    .find(|r| r["hour"].as_i64().unwrap() <= t)
                    .unwrap();
                let shows = read["armies"]["army_groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|x| {
                        x["army_group"] == g.as_str()
                            && x["plan"].as_array().is_some_and(|p| {
                                p.iter()
                                    .any(|o| o["kind"] == "front" || o["type"] == "front")
                            })
                    });
                assert!(!shows, "bed {i}: re-sent while the read shows the front");
            }
        }
        assert!(
            run.gate
                .iter()
                .all(|(_, _, why)| !why.contains("no_receipt")),
            "{:?}",
            run.gate
        );
    }
}

/// THE TARGET OF AN OPERATION PREPARED IN PEACE IS READ: on a bed of a war prepared ahead and
/// never begun (its reads answer only what the lane asks), the lane asked the states read only for
/// enemies already at war, so the prepared group had no objective, never got its offensive and
/// the fault group_without_objective was written every hour. Over the bed through the core's gate:
/// the target's states are asked before any war, no group_without_objective row is written, and an
/// offensive goes to an army group of ours (prepared before the declaration).
#[test]
fn the_target_of_an_operation_prepared_in_peace_is_read() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/prepared_war_armed_neighbours.json")).unwrap();
    let bed = &f["beds"][0];
    assert_eq!(bed["reads_on_ask"].as_bool(), Some(true));
    assert!(
        bed["wars"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["wars"]["enemies"].as_array().is_none_or(|e| e.is_empty())),
        "the bed is at peace"
    );
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let faults = run
        .records
        .iter()
        .filter(|r| r["fault"] == "group_without_objective")
        .count();
    assert_eq!(faults, 0, "group_without_objective rows: {faults}");
    let groups: BTreeSet<String> = bed["reads"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| {
            r["armies"]["armies"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|a| a["army_group"].as_str().map(str::to_string))
        .chain(
            run.sent
                .iter()
                .filter(|(_, o)| o.tool == "hoi4_army_group_create")
                .filter_map(|(_, o)| o.args["name"].as_str().map(str::to_string)),
        )
        .collect();
    let offensive = run.sent.iter().find(|(_, o)| {
        o.tool == "hoi4_army_offensive"
            && o.args["army"].as_str().is_some_and(|a| groups.contains(a))
    });
    assert!(
        offensive.is_some(),
        "no offensive to a group of {groups:?}; offensives {:?}",
        run.sent
            .iter()
            .filter(|(_, o)| o.tool == "hoi4_army_offensive")
            .map(|(_, o)| o.args.to_string())
            .take(5)
            .collect::<Vec<_>>()
    );
}

/// Each division's state in an armies read (as `read_picture` places them) and its army.
fn division_places(armies: &Value) -> std::collections::BTreeMap<String, (u64, String)> {
    let mut out = std::collections::BTreeMap::new();
    for a in armies["armies"].as_array().into_iter().flatten() {
        let mut ids = a["divisions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter();
        for (st, n) in a["states"].as_object().into_iter().flatten() {
            for _ in 0..n.as_u64().unwrap_or(0) {
                if let Some(id) = ids.next().and_then(|x| x.as_str().map(str::to_string)) {
                    out.insert(
                        id,
                        (
                            st.parse::<u64>().unwrap_or(0),
                            a["army"].as_str().unwrap_or("").to_string(),
                        ),
                    );
                }
            }
        }
    }
    out
}

/// AN OPERATION NEVER UNCOVERS ANOTHER BORDER, on a bed's first 40 game days (a war
/// prepared ahead and never begun): the lane made one army per state, then filled the armies of
/// the target's border from the west and grouped armies of both borders; the group front marched
/// an army of 24 (23 on the western border) to the target and a border state toward an armed
/// neighbour stood empty for the whole bed. Over the full read sequence through the core's gate:
/// (a) no read's orders move every division out of a state on the border of a neighbour with
/// divisions across that is not the target (the cover); (b) no group is created of armies whose
/// divisions stand on the target's border and armies whose divisions cover another; (c) an army
/// whose border divisions mostly cover another border is never one of the operation's armies;
/// (d) before a group's front is sent, every cover division in an army of that group (as read)
/// was detached out of it.
#[test]
fn an_operation_never_uncovers_another_border() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/prepared_war_armed_neighbours.json")).unwrap();
    let bed = &f["beds"][0];
    let target = super::ops::declared_enemies(&bed["plan"])
        .first()
        .cloned()
        .unwrap();
    let reads = bed["reads"].as_array().unwrap();
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let at = |h: i64| {
        reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= h)
            .unwrap()
    };
    // the read's sides: own states on the target's border; own states covering another armed
    // neighbour (and not on the target's border)
    let sides = |r: &Value| -> (BTreeSet<u64>, BTreeSet<u64>) {
        let wars = &bed["wars"][r["wars"].as_u64().unwrap() as usize];
        let (mut att, mut cov) = (BTreeSet::new(), BTreeSet::new());
        for b in wars["borders"].as_array().into_iter().flatten() {
            let own = b["own_border_states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64);
            if b["neighbour_tag"] == target.as_str() {
                att.extend(own);
            } else if b["neighbour_divisions_in_border_states"]
                .as_f64()
                .unwrap_or(0.0)
                > 0.0
            {
                cov.extend(own);
            }
        }
        let cov = cov.difference(&att).copied().collect();
        (att, cov)
    };
    let majority = |r: &Value, army: &str| -> &'static str {
        let (att, cov) = sides(r);
        let places = division_places(&r["armies"]);
        let a = places
            .values()
            .filter(|(s, x)| x == army && att.contains(s))
            .count();
        let c = places
            .values()
            .filter(|(s, x)| x == army && cov.contains(s))
            .count();
        if a == 0 && c == 0 {
            "interior"
        } else if a > c {
            "attack"
        } else {
            "cover"
        }
    };
    // (a) per read: divisions moved out of each cover state into armies of the attack
    // (an order sent again while the read still shows it not applied, as the bed's read stands
    // a game day, is counted once)
    let mut moved: std::collections::BTreeMap<(i64, u64), usize> = Default::default();
    let mut seen: BTreeSet<(i64, String)> = BTreeSet::new();
    for (h, o) in &run.sent {
        let r = at(*h);
        if !seen.insert((
            r["hour"].as_i64().unwrap(),
            format!("{} {}", o.tool, o.args),
        )) {
            continue;
        }
        let (_, cov) = sides(r);
        let places = division_places(&r["armies"]);
        let into = o.args["into"]
            .as_str()
            .or(o.args["target"].as_str())
            .unwrap_or("");
        if into.is_empty() || majority(r, into) != "attack" {
            continue;
        }
        let ids: Vec<String> = match o.tool.as_str() {
            "hoi4_army_detach" => o.args["divisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect(),
            "hoi4_army_merge" => places
                .iter()
                .filter(|(_, (_, a))| o.args["source"] == a.as_str())
                .map(|(d, _)| d.clone())
                .collect(),
            _ => continue,
        };
        for d in ids {
            if let Some((s, _)) = places.get(&d).filter(|(s, _)| cov.contains(s)) {
                *moved.entry((r["hour"].as_i64().unwrap(), *s)).or_default() += 1;
            }
        }
    }
    for ((rh, s), n) in &moved {
        let r = at(*rh);
        let there = division_places(&r["armies"])
            .values()
            .filter(|(x, _)| x == s)
            .count();
        eprintln!("[cover] read {rh}: {n} of {there} moved out of cover state {s} to the attack");
        assert!(
            *n < there,
            "read {rh}: every division of cover state {s} moved to the attack"
        );
    }
    // (b) groups of one side
    for (h, o) in run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_group_create")
    {
        let r = at(*h);
        let kinds: BTreeSet<&str> = o.args["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str())
            .map(|a| majority(r, a))
            .collect();
        assert!(
            !(kinds.contains("attack") && kinds.contains("cover")),
            "hour {h}: a group of both sides {}",
            o.args
        );
    }
    // (c) the operation's armies
    for rec in run.records.iter().filter(|x| x["kind"] == "operation") {
        let r = at(rec["hour"].as_i64().unwrap());
        for a in rec["value"]["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str())
        {
            assert_ne!(
                majority(r, a),
                "cover",
                "{a} covers another border and was taken into {}",
                rec["operation"]
            );
        }
    }
    // (d) cover detached before the group's front
    let mut fronts = 0;
    for (h, o) in run.sent.iter().filter(|(_, o)| {
        o.tool == "hoi4_army_front"
            && o.args["army"]
                .as_str()
                .is_some_and(|a| a.starts_with("Army Group"))
    }) {
        fronts += 1;
        let r = at(*h);
        let (_, cov) = sides(r);
        let places = division_places(&r["armies"]);
        let members: Vec<&str> = r["armies"]["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["army_group"] == o.args["army"])
            .filter_map(|a| a["army"].as_str())
            .collect();
        for m in members {
            let cover: BTreeSet<&String> = places
                .iter()
                .filter(|(_, (s, a))| a == m && cov.contains(s))
                .map(|(d, _)| d)
                .collect();
            let out: BTreeSet<String> = run
                .sent
                .iter()
                .filter(|(t, x)| {
                    t <= h
                        && x.tool == "hoi4_army_detach"
                        && x.args["army"] == m
                        && x.args["into"].is_null()
                })
                .flat_map(|(_, x)| x.args["divisions"].as_array().cloned().unwrap_or_default())
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect();
            let left: Vec<&&String> = cover.iter().filter(|d| !out.contains(d.as_str())).collect();
            assert!(
                left.is_empty(),
                "hour {h}: {} front sent with {} cover divisions of {m} still in it",
                o.args["army"],
                left.len()
            );
        }
    }
    eprintln!("[cover] group fronts {fronts}; orders {}", run.sent.len());
}

/// ONE GROUP, NEVER TWO CREATES FOR THE SAME ARMIES: on the bed of a war prepared ahead (its
/// reads answer only what the lane asks; a create the lane sends is never shown by the bed's
/// recorded reads), a group create sent and not yet visible in the read is pending: no create
/// naming one of its armies goes in the game day after it (115 creates in 40 game days, two every
/// hour, when the ledger forgot each group row the next hour as naming an unknown army "A+B").
#[test]
fn a_group_create_not_yet_seen_is_pending_never_sent_again() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/prepared_war_armed_neighbours.json")).unwrap();
    let bed = &f["beds"][0];
    let t0 = bed["reads"][0]["hour"].as_i64().unwrap();
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let creates: Vec<(i64, BTreeSet<String>, Value)> = run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_group_create" && o.args["group"].is_null())
        .map(|(h, o)| {
            (
                h - t0,
                o.args["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str().map(str::to_string))
                    .collect(),
                o.args.clone(),
            )
        })
        .collect();
    eprintln!(
        "[groups] {} creates at hours {:?}",
        creates.len(),
        creates.iter().map(|c| c.0).take(20).collect::<Vec<_>>()
    );
    for (i, (h, a, args)) in creates.iter().enumerate() {
        for (h2, b, args2) in &creates[..i] {
            // (a create the read still does not show a game day later is judged not applied and
            // decided again: the bed's recorded reads never show ours)
            assert!(a.is_disjoint(b) || h - h2 >= 24, "hour {h}: create {args} names an army of the create at hour {h2}, still pending: {args2}");
        }
    }
    assert!(
        !creates.is_empty(),
        "the prepared operation's group is created"
    );
}

/// EVERY GROUP ON THE ENEMY'S BORDER EXECUTES ITS OFFENSIVE: a declared war's first 12 game days
/// (three army groups stood on the one enemy's border; the plan went to one group at a time and
/// the group left behind kept a front and an offensive of 25 divisions that never executed):
/// every group the read shows at war with an offensive on a root front that does not execute is
/// sent its group execute within a settle of that read; the group fronts the lane draws together
/// adjoin (no own state on two groups' fronts drawn in one pass).
#[test]
fn every_group_on_the_enemy_s_border_executes_its_offensive() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_three_groups_one_enemy.json")).unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let reads = bed["reads"].as_array().unwrap();
    let mut idle: Vec<(i64, String, i64)> = Vec::new();
    let mut first_war: Option<i64> = None;
    for r in reads {
        let h = r["hour"].as_i64().unwrap();
        let wars = &bed["wars"][r["wars"].as_u64().unwrap() as usize];
        if wars["wars"]["at_war"].as_bool() != Some(true) {
            continue;
        }
        first_war.get_or_insert(h);
        for g in r["armies"]["army_groups"].as_array().unwrap() {
            let name = g["army_group"].as_str().unwrap().to_string();
            let roots: Vec<&Value> = g["plan"]
                .as_array()
                .map(|p| p.iter().filter(|o| o["kind"] == "front").collect())
                .unwrap_or_default();
            let off_idle = roots.iter().any(|o| {
                o["offensives"].as_array().is_some_and(|x| !x.is_empty()) && o["executing"] != true
            });
            if !off_idle {
                continue;
            }
            let ex = run
                .sent
                .iter()
                .find(|(t, o)| {
                    *t >= h
                        && o.tool == "hoi4_army_plan"
                        && o.args["army"] == name.as_str()
                        && o.args["execute"] == true
                })
                .map(|(t, _)| *t);
            let wait = ex.map_or(i64::MAX, |t| t - h);
            idle.push((h, name, wait));
        }
    }
    eprintln!("first war read {first_war:?}; groups with an idle offensive and the hours to their execute: {idle:?}");
    assert!(
        !idle.is_empty(),
        "the bed shows a group whose offensive does not execute"
    );
    for (h, g, wait) in &idle {
        // (an execute its operation holds: the operation waits in Prepare with the border's odds
        // under its attack line, one execute_held row a game day; the plan executes once it clears)
        let held = run.records.iter().any(|r| {
            r["kind"] == "execute_held"
                && r["group"] == g.as_str()
                && r["hour"]
                    .as_i64()
                    .is_some_and(|x| x >= h - 24 && x <= h.saturating_add(*wait))
        });
        assert!(*wait <= super::lines::EXECUTE_SETTLE || held, "{g} read at hour {h} with an offensive that does not execute: its execute came {wait} hours later");
    }
    // the group fronts drawn in one pass adjoin: no own state on two of them
    let fronts: Vec<(i64, String, BTreeSet<u64>)> = run
        .sent
        .iter()
        .filter(|(_, o)| {
            o.tool == "hoi4_army_front"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("Army Group"))
        })
        .map(|(h, o)| {
            (
                *h,
                o.args["army"].as_str().unwrap().to_string(),
                o.args["own_states"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|s| s.as_u64())
                    .collect(),
            )
        })
        .collect();
    eprintln!("group fronts: {fronts:?}");
    for (i, (h, g, s)) in fronts.iter().enumerate() {
        for (h2, g2, s2) in &fronts[i + 1..] {
            assert!(
                g == g2 || h != h2 || s.is_disjoint(s2),
                "{g} and {g2} at hour {h} draw fronts over the same own states: {s:?} / {s2:?}"
            );
        }
    }
}

/// A STALLED ATTACK IS RE-PLANNED: a war's first 60 game days (the group's one offensive aimed
/// at a far state of the target; its front line hardly moved and three of five roots held no
/// offensive): a stalled day (executing, the pace short of the deadline, the line unmoved) is
/// answered within a game day by a new group offensive, first the nearest line (one facing state:
/// a group's offensive takes one objective), and the stalled offensive is removed only after the new one is applied; the next
/// re-plan is judged on a day after the last one was complete.
/// The ids of the group arrows a bed's reads show holding divisions.
fn reads_manned_arrows(bed: &Value) -> BTreeSet<i64> {
    bed["reads"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| {
            r["armies"]["army_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .flat_map(|g| g["plan"].as_array().cloned().unwrap_or_default())
        .flat_map(|o| o["offensives"].as_array().cloned().unwrap_or_default())
        .filter(|a| a["divisions"].as_u64().unwrap_or(0) > 0)
        .filter_map(|a| a["id"].as_i64())
        .collect()
}

#[test]
fn a_stalled_attack_is_re_planned_by_a_broad_line_then_the_next_objective() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_stalled_far_objective.json")).unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let stalls: Vec<(i64, String)> = run
        .records
        .iter()
        .filter(|r| r["fault"] == "attack_stalled")
        .map(|r| {
            (
                r["hour"].as_i64().unwrap(),
                r["group"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    let offs: Vec<(i64, Value)> = run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_offensive")
        .map(|(h, o)| (*h, o.args.clone()))
        .collect();
    let dels: Vec<(i64, Value)> = run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_plan" && o.args.get("delete_order").is_some())
        .map(|(h, o)| (*h, o.args.clone()))
        .collect();
    let done: Vec<i64> = run
        .records
        .iter()
        .filter(|r| r["kind"] == "replan_done")
        .filter_map(|r| r["hour"].as_i64())
        .collect();
    eprintln!("stalls {stalls:?}");
    eprintln!(
        "offensives {:?}",
        offs.iter()
            .map(|(h, a)| format!("{h} {a}"))
            .collect::<Vec<_>>()
    );
    eprintln!("removals {dels:?}; re-plans complete {done:?}");
    assert!(!stalls.is_empty(), "the bed's attack stalls");
    let (h0, g) = &stalls[0];
    // A RE-PLAN MUST BE WORTH ITS PLANNING LOSS (campaign game 5 on head 34585681): a stall whose
    // new arrow would not clear the attack line with its planning gone, or whose cause is not the
    // arrow, keeps the arrow with a replan_declined row; nothing is drawn for it
    let declined: Vec<&Value> = run
        .records
        .iter()
        .filter(|r| r["kind"] == "replan_declined" && r["group"] == g.as_str())
        .collect();
    eprintln!(
        "declined {:?}",
        declined
            .iter()
            .map(|r| (
                r["hour"].clone(),
                r["cause"].clone(),
                r["odds_now"].clone(),
                r["odds_redrawn"].clone(),
                r["supply"].clone()
            ))
            .collect::<Vec<_>>()
    );
    if let Some(d) = declined
        .iter()
        .find(|r| r["hour"].as_i64().is_some_and(|h| h >= *h0 && h - h0 < 24))
    {
        assert!(
            [
                "front_short",
                "supply",
                "planning_loss",
                "unread_after_unmanned",
                "force_first"
            ]
            .contains(&d["cause"].as_str().unwrap_or("")),
            "{d}"
        );
        let dh = d["hour"].as_i64().unwrap();
        assert!(
            !offs
                .iter()
                .any(|(h, a)| *h == dh && a["army"] == g.as_str()),
            "no new arrow in the hour a re-plan is declined"
        );
        assert!(
            run.records
                .iter()
                .filter(|r| r["kind"] == "replan_done")
                .count()
                <= declined.len(),
            "re-plans stay under the declined stalls"
        );
        return;
    }
    let first = offs
        .iter()
        .find(|(h, a)| h >= h0 && a["army"] == g.as_str())
        .expect("a re-planned offensive");
    assert!(
        first.0 - h0 < 24,
        "the re-plan goes within a game day: stall {h0}, offensive {}",
        first.0
    );
    // a group's offensive carries ONE objective (five live wars: the broad line's states list was
    // refused army_group_not_army and every later copy refused by the unchanged cause)
    assert!(
        first.1.get("states").is_none() && first.1["state_id"].is_u64(),
        "the first re-plan is one objective: {}",
        first.1
    );
    for (h, a) in offs.iter().filter(|(_, a)| {
        a["army"]
            .as_str()
            .is_some_and(|x| x.starts_with("Army Group"))
    }) {
        assert!(
            a.get("states").is_none(),
            "a group offensive with a states list at {h}: {a}"
        );
    }
    // A MANNED STALLED ARROW GOES ONLY AHEAD OF ITS SUCCESSOR, in the same pass (campaign game 6:
    // 6 of 6 successors drawn beside the manned stalled arrow came back empty; a live Poland bed
    // before that: removed with no successor, the group stood without an attacking arrow): every
    // removal of a manned arrow is followed in its hour by the group's new offensive
    let manned: BTreeSet<i64> = reads_manned_arrows(bed);
    for (i, (h, o)) in run.sent.iter().enumerate() {
        if o.tool == "hoi4_army_plan"
            && o.args["delete_order"]
                .as_i64()
                .is_some_and(|id| manned.contains(&id))
        {
            assert!(
                run.sent[i..].iter().any(|(h2, o2)| h2 == h
                    && o2.tool == "hoi4_army_offensive"
                    && o2.args["army"] == o.args["army"]),
                "a manned arrow was removed at {h} with no successor drawn after it: {dels:?}"
            );
        }
    }
    assert!(
        run.records
            .iter()
            .any(|r| r["kind"] == "replan_done" && r["hour"].as_i64().is_some_and(|h| h > first.0)),
        "the re-plan ends"
    );
    // a stall after a complete re-plan is judged on a later day, never in the same one
    for (h, _) in stalls.iter().skip(1) {
        let last = done.iter().filter(|d| **d < *h).max().copied();
        assert!(
            last.is_some_and(|d| h - d >= 24),
            "stall at {h} judged a game day after the last re-plan ({last:?})"
        );
    }
    // a second stall, if the bed shows one, goes to the next objective (a state, not the stalled one)
    if stalls.len() >= 2 {
        let h1 = stalls[1].0;
        let second = offs
            .iter()
            .find(|(h, a)| *h >= h1 && a["army"] == g.as_str())
            .expect("the second re-plan");
        let stalled_obj = offs.first().and_then(|(_, a)| a["state_id"].as_u64());
        assert_ne!(
            second.1["state_id"].as_u64(),
            stalled_obj,
            "the next objective: {}",
            second.1
        );
    }
}

/// A GROUP NEVER CARRIES ANOTHER BORDER'S COVER INTO THE ATTACK: a declared war from 18 game days
/// before it to 16 days into it (a group formed before the operation existed held the cover of
/// another hostile border beside two attacking armies; by the group's majority it got no plan for
/// ten war days, then its group front on the target's border took the cover with it): the mixed
/// group is split by whole armies in peace, and no group front goes to a group the read shows
/// holding an army whose divisions stand mostly on another hostile border.
#[test]
fn a_group_holding_another_border_s_cover_is_split_and_never_given_the_group_front() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_group_holding_another_border_s_cover.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let reads = bed["reads"].as_array().unwrap();
    let at = |h: i64| {
        reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= h)
            .unwrap()
    };
    let world_at = |h: i64| {
        let r = at(h);
        let p = read_picture(
            h,
            &r["armies"],
            &bed["wars"][r["wars"].as_u64().unwrap() as usize],
            Some(&bed["states"]),
        );
        front(&p)
    };
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let count = |tool: &str, peace: bool| {
        run.sent
            .iter()
            .filter(|(h, o)| o.tool == tool && (*h < war) == peace)
            .count()
    };
    eprintln!(
        "peace: creates {} merges {} detaches {} groups {}; war: merges {} detaches {} groups {}",
        count("hoi4_army_create", true),
        count("hoi4_army_merge", true),
        count("hoi4_army_detach", true),
        count("hoi4_army_group_create", true),
        count("hoi4_army_merge", false),
        count("hoi4_army_detach", false),
        count("hoi4_army_group_create", false)
    );
    // the split: a group order in peace naming armies of a group the read shows mixed
    let mut split = None;
    for (h, o) in run
        .sent
        .iter()
        .filter(|(h, o)| *h < war && o.tool == "hoi4_army_group_create")
    {
        let (w, m) = world_at(*h);
        let sides = super::alloc::state_sides(&m, &BTreeSet::from(["POL".to_string()]));
        let mixed = super::alloc::mixed_groups(&w, &sides);
        let named: Vec<&str> = o.args["armies"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a.as_str())
            .collect();
        if named.iter().any(|a| {
            w.army_index
                .get(*a)
                .and_then(|i| w.armies[*i].group.as_ref())
                .is_some_and(|g| mixed.contains(g))
        }) {
            split = Some((*h, o.args.clone()));
            break;
        }
    }
    eprintln!("war read {war}; split {split:?}");
    assert!(split.is_some(), "the mixed group is split in peace");
    // no group front on a group holding a cover
    for (h, o) in run.sent.iter().filter(|(_, o)| {
        o.tool == "hoi4_army_front"
            && o.args["army"]
                .as_str()
                .is_some_and(|a| a.starts_with("Army Group"))
    }) {
        let (w, m) = world_at(*h);
        let targets: BTreeSet<String> = match &o.args["against"] {
            Value::String(s) => BTreeSet::from([s.clone()]),
            v => v
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
        };
        let sides = super::alloc::state_sides(&m, &targets);
        let g = o.args["army"].as_str().unwrap();
        let covers: Vec<&str> = w
            .armies
            .iter()
            .filter(|a| {
                a.group.as_deref() == Some(g)
                    && !a.divs.is_empty()
                    && super::alloc::army_side(&w, a, &sides) == super::alloc::Side::Screen
            })
            .map(|a| a.name.as_str())
            .collect();
        assert!(
            covers.is_empty(),
            "hour {h}: group front on {g} while {covers:?} cover another border"
        );
    }
}

/// READY AT THE DECLARATION HOUR: the recorded war bed of a dated declaration (its war read first
/// 5 days after the plan's date; the lane's first execute came half a day into the war, none of
/// the group's divisions executing at the declaration): the operation prepared ahead executes
/// before the war, on its date less the hours an execute takes to read back (or once the planning
/// stands at its cap), and the declaration rule reads the target prepared only once that execute
/// is applied, so the declaration follows the execute and the divisions move in its hour.
#[test]
fn the_prepared_operation_executes_before_the_declaration_and_the_declaration_waits_for_it() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_group_holding_another_border_s_cover.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let reads = bed["reads"].as_array().unwrap();
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let date =
        crate::plan_predicate::date_hour(bed["plan"]["diplomacy"][0]["expect"].as_str().unwrap())
            .unwrap();
    let ex: Vec<(i64, &super::core_draft::Order)> = run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_plan" && o.args["execute"] == true)
        .map(|(h, o)| (*h, o))
        .collect();
    let first = ex
        .first()
        .map(|(h, o)| (*h, o.args.clone(), o.cause.clone()));
    let prepared = run
        .coverage
        .iter()
        .find(|(_, k, v)| k == "units:coverage:POL" && v["prepared"] == true)
        .map(|(h, _, v)| (*h, v.clone()));
    let rows: Vec<&Value> = run
        .records
        .iter()
        .filter(|r| r["kind"] == "execute_ahead")
        .collect();
    eprintln!(
        "date {date} war read {war}; first execute {first:?}; prepared {:?}; execute_ahead rows {}",
        prepared.as_ref().map(|p| p.0),
        rows.len()
    );
    if let Some(r) = rows.first() {
        eprintln!("row {r}");
    }
    let (h, _, cause) = first.expect("an execute is sent");
    assert!(
        h < war,
        "the first execute at {h}, before the war read at {war}"
    );
    assert!(cause.contains("execute_ahead"), "{cause}");
    assert!(
        h >= date - super::lines::EXECUTE_SETTLE,
        "not before the date less the settle: {h} vs {date}"
    );
    let (ph, _) = prepared.expect("the target reads prepared");
    assert!(ph >= h, "prepared at {ph} only after the execute at {h}");
    // before the execute, the operation's target is never reported held
    let early: Vec<(i64, &Value)> = run
        .coverage
        .iter()
        .filter(|(t, k, v)| *t < h && k == "units:coverage:POL" && v.get("groups").is_some())
        .map(|(t, _, v)| (*t, v))
        .collect();
    assert!(!early.is_empty());
    assert!(
        early
            .iter()
            .all(|(_, v)| v["missing"].as_i64().unwrap_or(0) > 0),
        "{:?}",
        early.iter().find(|(_, v)| v["missing"] == 0)
    );
}

/// EVERY ARMY ON THE ATTACKING SIDE ATTACKS: the recorded war bed of a dated declaration, whose
/// live run kept a 20-division army on the target's border outside every group plan holding its
/// share with fronts for the whole war (a third of the force executing from the sixth war day):
/// at war, each army in no group plan and in no group with a front whose divisions stand mostly
/// on the target's border gets an offensive toward the war's objective and executes it within
/// the war's first day; no such army is given a bare hold front; a cover of another border is
/// never one of them.
#[test]
fn an_army_on_the_attacking_side_outside_every_group_plan_attacks_and_executes() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_group_holding_another_border_s_cover.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let reads = bed["reads"].as_array().unwrap();
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let r = reads
        .iter()
        .find(|r| r["hour"].as_i64() == Some(war))
        .unwrap();
    let p = read_picture(
        war,
        &r["armies"],
        &bed["wars"][r["wars"].as_u64().unwrap() as usize],
        Some(&bed["states"]),
    );
    let (w, m) = front(&p);
    let sides = super::alloc::state_sides(&m, &BTreeSet::from(["POL".to_string()]));
    let grouped_front = |a: &super::world::Army| {
        a.group.as_ref().is_some_and(|g| {
            w.groups
                .iter()
                .any(|x| &x.name == g && x.orders.iter().any(|o| o.kind == "front"))
        })
    };
    let outside: Vec<&super::world::Army> = w
        .armies
        .iter()
        .filter(|a| {
            !a.divs.is_empty()
                && a.group.is_none()
                && !grouped_front(a)
                && super::alloc::army_side(&w, a, &sides) == super::alloc::Side::Attack
        })
        .collect();
    let names: Vec<&str> = outside.iter().map(|a| a.name.as_str()).collect();
    eprintln!("war read {war}; ungrouped attacking armies {names:?}");
    assert!(
        !names.is_empty(),
        "the bed holds an ungrouped army on the attacking side at war"
    );
    for a in &outside {
        let off = run
            .sent
            .iter()
            .find(|(h, o)| {
                *h >= war && o.tool == "hoi4_army_offensive" && o.args["army"] == a.name.as_str()
            })
            .map(|(h, o)| (*h, o.args.clone()));
        let ex = run
            .sent
            .iter()
            .find(|(h, o)| {
                *h >= war
                    && o.tool == "hoi4_army_plan"
                    && o.args["army"] == a.name.as_str()
                    && o.args["execute"] == true
            })
            .map(|(h, _)| *h);
        let hold = run.records.iter().find(|x| {
            x["hold"] == true
                && x["args"]["army"] == a.name.as_str()
                && x["hour"].as_i64().is_some_and(|h| h >= war)
        });
        eprintln!(
            "  {}: {} divisions, offensive {off:?}, execute {ex:?}",
            a.name,
            a.divs.len()
        );
        assert!(hold.is_none(), "{} given a hold front: {:?}", a.name, hold);
        let (oh, args) = off.unwrap_or_else(|| panic!("{} gets an offensive", a.name));
        assert!(
            oh - war < DAY_H,
            "{}: offensive within the war's first day ({oh})",
            a.name
        );
        assert!(
            !w.is_own(args["state_id"].as_u64().unwrap() as u32),
            "the offensive aims at enemy land: {args}"
        );
        assert!(
            ex.is_some_and(|h| h >= oh && h - war < DAY_H),
            "{}: executes after its offensive in the first day: {ex:?}",
            a.name
        );
    }
    // a cover of another border is never made an attacker
    for (h, o) in run
        .sent
        .iter()
        .filter(|(h, o)| *h >= war && o.cause.ends_with(":attacker_execute"))
    {
        let r = reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= *h)
            .unwrap();
        let p = read_picture(
            *h,
            &r["armies"],
            &bed["wars"][r["wars"].as_u64().unwrap() as usize],
            Some(&bed["states"]),
        );
        let (w, m) = front(&p);
        let sides = super::alloc::state_sides(&m, &BTreeSet::from(["POL".to_string()]));
        let a = &w.armies[w.army_index[o.args["army"].as_str().unwrap()]];
        assert_eq!(
            super::alloc::army_side(&w, a, &sides),
            super::alloc::Side::Attack,
            "hour {h}: {}",
            a.name
        );
    }
}
const DAY_H: i64 = 24;

/// STRUCTURE IS FROZEN ONCE THE WAR RUNS: the recorded war bed of a dated declaration (live: 21
/// detaches, merges and group joins in the war's first two weeks, none in the winning runs):
/// every structure order sent at war that moves divisions of an army on a plan carries a row
/// whose gain (divisions brought to a border at war short of its need) exceeds what it resets
/// (planning against the cap, plus the divisions taken out of an executing attack); the others
/// are held with a row naming the comparison.
#[test]
fn at_war_a_structure_order_goes_only_when_it_gains_more_than_it_resets() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_group_holding_another_border_s_cover.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let reads = bed["reads"].as_array().unwrap();
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let structure = |t: &str| {
        t == "hoi4_army_merge" || t == "hoi4_army_detach" || t == "hoi4_army_group_create"
    };
    let at_war: Vec<&(i64, super::core_draft::Order)> = run
        .sent
        .iter()
        .filter(|(h, o)| *h >= war && *h < war + 14 * 24 && structure(&o.tool))
        .collect();
    let held: Vec<&Value> = run
        .records
        .iter()
        .filter(|r| r["kind"] == "structure_at_war" && r["chosen"] == "hold")
        .collect();
    let sent_rows: Vec<&Value> = run
        .records
        .iter()
        .filter(|r| r["kind"] == "structure_at_war" && r["chosen"] == "send")
        .collect();
    eprintln!(
        "war {war}: structure orders sent in war days 0-14: {}; rows held {} sent {}",
        at_war.len(),
        held.len(),
        sent_rows.len()
    );
    for r in held.iter().take(5) {
        eprintln!("  held {r}");
    }
    for (h, o) in &at_war {
        eprintln!("  sent {h} {} {} {}", o.tool, o.args, o.cause);
    }
    assert!(
        !held.is_empty(),
        "the bed's war reshaping is held by the comparison"
    );
    for r in &sent_rows {
        // (a gain of "the group plan": the order forms the operation's group, worth any reset)
        assert!(
            r["gains"]
                .as_f64()
                .is_none_or(|g| g > r["resets"].as_f64().unwrap()),
            "{r}"
        );
    }
    // no structure order at war moves divisions of an army on a plan without its row
    for (h, o) in &at_war {
        let r = reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= *h)
            .unwrap();
        let p = read_picture(
            *h,
            &r["armies"],
            &bed["wars"][r["wars"].as_u64().unwrap() as usize],
            Some(&bed["states"]),
        );
        let (w, _) = front(&p);
        let names: Vec<String> = ["army", "source"]
            .iter()
            .filter_map(|k| o.args[*k].as_str().map(String::from))
            .chain(
                o.args["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str().map(String::from)),
            )
            .collect();
        for n in names {
            let Some(a) = w.army_index.get(&n).map(|i| &w.armies[*i]) else {
                continue;
            };
            let planned = a.executing
                || a.orders.iter().any(|x| x.kind == "front")
                || a.group.as_ref().is_some_and(|g| {
                    w.groups
                        .iter()
                        .any(|x| &x.name == g && x.orders.iter().any(|y| y.kind == "front"))
                });
            if planned {
                assert!(
                    sent_rows.iter().any(|r| r["army"]
                        .as_str()
                        .is_some_and(|x| x.split('+').any(|y| y == n))
                        && r["hour"].as_i64().is_some_and(|t| t / 24 == *h / 24)),
                    "hour {h}: {} {} moves {n} on a plan with no row that weighs it",
                    o.tool,
                    o.args
                );
            }
        }
    }
}

/// A STRUCTURE ORDER LOST BEFORE THE WAR IS DECIDED AGAIN FROM THE READ: the recorded bed of a
/// dated declaration whose live run lost its unit orders before the war (the group create answered
/// not applied in the first hour; every unit order decided from the second game day to the tenth
/// dropped stale before its post; the group was never ordered again in the 18 game days to the
/// war, which was fought with per-army hold fronts, no group front and no offensive): with the
/// same answers, the lane orders the group again within a game day of each loss, never depends
/// on an order arriving in its first hour, and by the war read the group front and its offensive
/// have been ordered.
#[test]
fn a_structure_order_lost_before_the_war_is_decided_again_from_the_read() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_structure_orders_lost_before_the_war.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let reads = bed["reads"].as_array().unwrap();
    let t0 = reads[0]["hour"].as_i64().unwrap();
    // the live answers: the first group create not applied, then 10 game days of stale drops
    let lost_until = t0 + 10 * 24;
    let mut first = true;
    let run = run_war_bed_gated(bed, &mut |h, o| {
        if o.tool == "hoi4_army_group_create" && first {
            first = false;
            return Some("action_not_applied".into());
        }
        (h < lost_until && o.tool.starts_with("hoi4_army"))
            .then(|| format!("stale_at_post:{h}:{}", h + 12))
    });
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let groups: Vec<i64> = run
        .sent
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_group_create")
        .map(|(h, _)| *h)
        .collect();
    let group_front = run
        .sent
        .iter()
        .find(|(_, o)| {
            o.tool == "hoi4_army_front"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("Army Group"))
        })
        .map(|(h, _)| *h);
    let group_off = run
        .sent
        .iter()
        .find(|(_, o)| {
            o.tool == "hoi4_army_offensive"
                && o.args["army"]
                    .as_str()
                    .is_some_and(|a| a.starts_with("Army Group"))
        })
        .map(|(h, _)| *h);
    eprintln!("[lost] t0 {t0} lost until {lost_until} war {war}; group orders at {:?}; group front {group_front:?} offensive {group_off:?}; again rows {}",
        groups.iter().map(|h| h - t0).collect::<Vec<_>>(), run.records.iter().filter(|r| r["kind"] == "structure_again").count());
    // never a game day and more without a group order while the losses last and until one applies
    let mut last = t0;
    for h in groups.iter().filter(|h| **h <= lost_until + 24) {
        // (a game day for the refusal, the structure step once a game day)
        assert!(
            h - last <= 2 * 24,
            "no group order between hour {} and {}",
            last - t0,
            h - t0
        );
        last = *h;
    }
    assert!(
        groups.iter().any(|h| *h >= lost_until),
        "the group is ordered again once orders arrive: {groups:?}"
    );
    let gf = group_front.expect("a group front before the war");
    assert!(
        gf < war,
        "the group front at {gf} before the war read at {war}"
    );
    let go = group_off.expect("a group offensive before the war");
    assert!(
        go < war,
        "the group offensive at {go} before the war read at {war}"
    );
}

/// A GROUP'S ATTACKING ROOT IS NEVER REDRAWN: the recorded war bed
/// whose group root executed its offensive with 31 divisions from the declaring hour; on the second
/// war day, its first front's answer judged unseen, a new group front drew two roots of 16
/// divisions that stood with no offensive and no execute for the rest of the war (the share of
/// divisions on executing offensives fell from 0.91 to 0.59). With every group front answered
/// posted and not seen, as live: no group front goes at war to a group whose read shows a root
/// executing or carrying an offensive.
#[test]
fn a_group_s_attacking_root_is_never_redrawn() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_group_root_redrawn_at_war.json")).unwrap();
    let bed = &f["beds"][0];
    let run = run_war_bed_gated(bed, &mut |_, o| {
        (o.tool == "hoi4_army_front"
            && o.args["army"]
                .as_str()
                .is_some_and(|a| a.starts_with("Army Group")))
        .then(|| "posted_not_seen".to_string())
    });
    let reads = bed["reads"].as_array().unwrap();
    let read_at = |h: i64| {
        reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= h)
            .unwrap()
    };
    let war = reads
        .iter()
        .find(|r| {
            bed["wars"][r["wars"].as_u64().unwrap() as usize]["wars"]["at_war"].as_bool()
                == Some(true)
        })
        .map(|r| r["hour"].as_i64().unwrap())
        .unwrap();
    let picture = |h: i64| {
        let r = read_at(h);
        read_picture(
            h,
            &r["armies"],
            &bed["wars"][r["wars"].as_u64().unwrap() as usize],
            Some(&bed["states"]),
        )
    };
    let mut redrawn = Vec::new();
    for (h, o) in run
        .sent
        .iter()
        .filter(|(h, o)| *h >= war && o.tool == "hoi4_army_front")
    {
        let Some(g) = o.args["army"]
            .as_str()
            .filter(|a| a.starts_with("Army Group"))
        else {
            continue;
        };
        let (w, _) = front(&picture(*h));
        let attacking = w
            .groups
            .iter()
            .filter(|x| x.name == g)
            .flat_map(|x| x.orders.iter())
            .any(|o| {
                o.kind == "front"
                    && o.divisions > 0
                    && (o.executing || o.children.iter().any(|c| c.kind == "offensive"))
            });
        if attacking {
            redrawn.push((*h, g.to_string()));
        }
    }
    let fronts = run
        .sent
        .iter()
        .filter(|(h, o)| *h >= war && o.tool == "hoi4_army_front")
        .count();
    eprintln!("[roots] war {war}; fronts at war {fronts}; group fronts over an attacking root {redrawn:?}");
    assert!(
        redrawn.is_empty(),
        "a group front over an attacking root: {redrawn:?}"
    );
}

/// Only the game's answer holds an order for an unchanged cause: a core drop (stale before its
/// post, superseded, not delivered) takes the row off with a row of its own, up to the day's
/// bound; the game's not-applied and a busy route keep their own rules.
#[test]
fn only_the_game_s_answer_holds_an_order_for_its_cause() {
    use super::control::{Ledger, Sent, SentState, RETRIES_A_DAY};
    use super::core_draft::{Outcome, OutcomeResult};
    let mut l = Ledger::default();
    let put = |l: &mut Ledger, k: &str, id: &str| {
        l.sent.insert(
            k.into(),
            Sent {
                hour: 100,
                cause: "c".into(),
                state: SentState::Pending,
                order_id: id.into(),
            },
        );
    };
    put(&mut l, "army:A|group", "1");
    put(&mut l, "army:B|group", "2");
    put(&mut l, "army:C|group", "3");
    l.absorb(&[
        Outcome {
            id: "1".into(),
            result: OutcomeResult::Diverged("stale_at_post:90:100".into()),
        },
        Outcome {
            id: "2".into(),
            result: OutcomeResult::Refused("action_not_applied".into()),
        },
        Outcome {
            id: "3".into(),
            result: OutcomeResult::Diverged("superseded".into()),
        },
    ]);
    assert!(
        l.may_send("army:A|group", "c", 101, 7 * 24),
        "a stale drop goes again"
    );
    assert!(
        l.may_send("army:C|group", "c", 101, 7 * 24),
        "a superseded order goes again"
    );
    assert!(
        !l.may_send("army:B|group", "c", 101, 7 * 24),
        "the game's not-applied holds its cause"
    );
    assert_eq!(l.retry_rows.len(), 2);
    // the bound: past RETRIES_A_DAY drops in one game day the order stands refused for a day
    for i in 0..=RETRIES_A_DAY {
        put(&mut l, "army:D|group", &format!("d{i}"));
        l.absorb(&[Outcome {
            id: format!("d{i}"),
            result: OutcomeResult::Diverged("superseded".into()),
        }]);
    }
    assert!(!l.may_send("army:D|group", "c", 101, 7 * 24));
    assert!(l.may_send("army:D|group", "c", 124, 7 * 24));
}

/// A STRETCH'S HOLDER ATTACKS WHEN ITS ODDS SAY SO, on the reads of a live war bed (Germany
/// against Poland, 1.20.3): East Prussia (5, 763) has no land link to the main border and is held
/// by Army 21 (24 divisions); live, the holder took a front and nothing else for eight war days
/// (its need was judged 92 against 81 enemy divisions "next to it", two segments each counting
/// the enemy's whole reserve). On the reads: its attack odds clear the plan's confidence, a row
/// says so, and from the war's first read the divisions above the part's hold need are detached
/// to the part's own attacking army (the holder keeps the need and never attacks with it); never
/// before the war.
#[test]
fn a_stretch_holder_attacks_from_the_war_s_first_read_when_its_odds_clear_the_confidence() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_stretch_holder_idle.json")).unwrap();
    let bed = stretch_bed(&f["beds"][0]);
    let war_hour = bed["reads"][1]["hour"].as_i64().unwrap();
    let (blocked, _passed, all, records) = run_war_bed(&bed);
    assert!(blocked.is_empty(), "{blocked:?}");
    let split = records
        .iter()
        .find(|r| r["kind"] == "stretch_split")
        .unwrap();
    assert_eq!(split["army"], "Army 21");
    assert!(
        split["need"].as_u64().unwrap() <= 24,
        "the need is held by the holder: {split}"
    );
    let rows: Vec<&Value> = records
        .iter()
        .filter(|r| r["kind"] == "stretch_attack")
        .collect();
    assert!(
        rows.iter().all(|r| r["hour"].as_i64().unwrap() >= war_hour),
        "no attack row before the war"
    );
    assert_eq!(
        rows.first().map(|r| r["chosen"].clone()),
        Some(json!("attack")),
        "{rows:?}"
    );
    // A PART CUT OFF FROM THE REST IS A SECOND AXIS: the holder keeps the hold need and never
    // attacks with it; from the war's first read the divisions above the need are detached from
    // it to the part's attacking army (a new one: none stands there yet)
    let parts: Vec<&Value> = records
        .iter()
        .filter(|r| r["kind"] == "part_attack")
        .collect();
    eprintln!("[part] {parts:?}");
    let p0 = parts.first().expect("a part row");
    assert!(
        p0["hour"].as_i64().unwrap() >= war_hour && p0["hour"].as_i64().unwrap() < war_hour + 24,
        "{p0}"
    );
    assert_eq!(p0["chosen"], "attack", "{p0}");
    let (n, hold, went) = (
        p0["holder_divisions"].as_u64().unwrap(),
        p0["hold_need"].as_u64().unwrap(),
        p0["detach"].as_u64().unwrap(),
    );
    assert!(
        hold > 0 && went > 0 && n - went >= hold,
        "the hold stays at its need: {p0}"
    );
    let det = all
        .iter()
        .find(|(_, o)| {
            o.tool == "hoi4_army_detach"
                && o.args["army"] == "Army 21"
                && o.cause.contains(":part_attack:")
        })
        .expect("the surplus detach");
    assert_eq!(
        det.1.args["divisions"].as_array().unwrap().len() as u64,
        went
    );
    assert!(
        det.1.args.get("into").is_none(),
        "no attacking army stood there: the detach forms one"
    );
    assert!(
        !all.iter()
            .any(|(_, o)| o.tool == "hoi4_army_offensive" && o.args["army"] == "Army 21"),
        "the holder never attacks with the hold"
    );
}

/// The war bed with the part's attacking army standing: the last `k` divisions of the holder
/// Army 21 (all on state 5) are Army 99's in every read, with the holder's front as read.
fn with_part_attacker(bed: &Value, k: usize) -> Value {
    let mut bed = bed.clone();
    for r in bed["reads"].as_array_mut().unwrap() {
        let armies = r["armies"]["armies"].as_array_mut().unwrap();
        let Some(i) = armies.iter().position(|a| a["army"] == "Army 21") else {
            continue;
        };
        let mut a = armies[i].clone();
        let ids = a["divisions"].as_array().cloned().unwrap();
        let cut = ids.len() - k;
        a["divisions"] = json!(ids[..cut].to_vec());
        a["division_count"] = json!(cut);
        let on5 = a["states"]["5"].as_u64().unwrap();
        a["states"]["5"] = json!(on5 - k as u64);
        let mut b = armies[i].clone();
        b["army"] = json!("Army 99");
        b["divisions"] = json!(ids[cut..].to_vec());
        b["division_count"] = json!(k);
        b["states"] = json!({"5": k});
        // (its front as read: the holder's, open loop shows no order's effect)
        armies[i] = a;
        armies.push(b);
    }
    bed
}

/// EACH GROUP GOES FOR ITS OWN OBJECTIVE, by victory points per expected cost (five live wars:
/// every group's offensive went for the capital's state, and the other states of victory points
/// stood untaken at the end): on the war's first reads (three groups on the target's border), the
/// groups' first offensives go to different states, each one objective with no states list, and a
/// group's objective is kept while the enemy holds it (never a second offensive for a new choice).
#[test]
fn each_group_goes_for_its_own_objective_by_points_per_cost() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_stretch_holder_idle.json")).unwrap();
    let bed = stretch_bed(&f["beds"][0]);
    let groups: BTreeSet<String> = bed["reads"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| {
            r["armies"]["army_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|g| g["army_group"].as_str().map(String::from))
        .collect();
    let (blocked, _passed, all, records) = run_war_bed(&bed);
    assert!(blocked.is_empty(), "{blocked:?}");
    // a group whose standing arrow stalls is answered with force (its divisions off the offensive
    // go onto it) and sends no new offensive: it attacks with the arrow it has
    let held: BTreeSet<String> = records
        .iter()
        .filter(|r| r["kind"] == "stall_force" && r["arrow"].is_i64())
        .filter_map(|r| r["group"].as_str().map(String::from))
        .collect();
    let offs: Vec<(i64, String, Value)> = all
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_offensive")
        .filter(|(_, o)| o.args["army"].as_str().is_some_and(|a| groups.contains(a)))
        .map(|(h, o)| {
            (
                *h,
                o.args["army"].as_str().unwrap().to_string(),
                o.args.clone(),
            )
        })
        .collect();
    eprintln!(
        "[own objective] {:?}",
        offs.iter()
            .map(|(h, g, a)| format!("{h} {g} {a}"))
            .collect::<Vec<_>>()
    );
    let mut first: std::collections::BTreeMap<String, u64> = Default::default();
    for (_, g, a) in &offs {
        assert!(a.get("states").is_none(), "one objective: {a}");
        first
            .entry(g.clone())
            .or_insert(a["state_id"].as_u64().unwrap());
    }
    assert!(
        first.len() + held.iter().filter(|g| !first.contains_key(*g)).count() >= 2,
        "two groups attack: {first:?}, with a standing arrow held by force {held:?}"
    );
    let distinct: BTreeSet<u64> = first.values().copied().collect();
    assert_eq!(
        distinct.len(),
        first.len(),
        "each group its own objective: {first:?}"
    );
}

/// AN OFFENSIVE THE READ NEVER SHOWS IS DRAWN AGAIN AT THE NEXT OBJECTIVE (a live bed: the stretch
/// holder's offensive answered Diverged, was held as standing, and the army executed a bare front
/// for twenty days): on the war's reads, which never show the holder's offensive, a game day after
/// it was answered applied a fault row names it and the holder's next offensive goes to another
/// state.
#[test]
fn an_offensive_the_read_never_shows_is_drawn_again_at_the_next_objective() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_stretch_holder_idle.json")).unwrap();
    // (the part's attacking army draws the offensive: the holder keeps the hold)
    let bed = with_part_attacker(&stretch_bed(&f["beds"][0]), 8);
    let (_blocked, _passed, all, records) = run_war_bed(&bed);
    let offs: Vec<(i64, u64)> = all
        .iter()
        .filter(|(_, o)| o.tool == "hoi4_army_offensive" && o.args["army"] == "Army 99")
        .map(|(h, o)| (*h, o.args["state_id"].as_u64().unwrap()))
        .collect();
    let faults: Vec<&Value> = records
        .iter()
        .filter(|r| r["fault"] == "offensive_not_drawn" && r["army"] == "Army 99")
        .collect();
    eprintln!("[not drawn] offensives {offs:?}; faults {}", faults.len());
    assert!(
        !faults.is_empty(),
        "a fault row once the read lacks the offensive a day after"
    );
    let f0 = faults[0]["hour"].as_i64().unwrap();
    assert!(
        f0 - offs[0].0 >= 24,
        "never before a game day: sent {}, fault {f0}",
        offs[0].0
    );
    let next = offs
        .iter()
        .find(|(h, _)| *h >= f0)
        .expect("the next offensive");
    assert_ne!(
        next.1, offs[0].1,
        "the next objective, not the one never drawn"
    );
}

/// War day 1 of a live Poland bed (head 9e4b0326): the group's prewar arrow 7 at Warsaw (state 10)
/// executes with 44 divisions. It is the group's live offensive, with the states read and without
/// it (the hour's picture may lack it); neither the next-objective path nor a stall re-plan
/// removes it before a successor stands in the read (there the arrow was removed in the war's
/// first hour and every re-plan removed the next one: 6 provinces taken against 25).
#[test]
fn a_manned_arrow_into_the_enemy_is_never_removed_before_its_successor_stands() {
    use super::control::{AttackDay, Ledger, Replan, Sent, SentState};
    use super::lines::{group_offensive, simple_war, war_objective, GroupPlan};
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_day1_manned_arrow_1939.json")).unwrap();
    let read = &f["reads"][0];
    let t1 = read["hour"].as_i64().unwrap();
    let g = "Army Group 2".to_string();
    let deletes_of_7 = |orders: &[super::core_draft::Order]| {
        orders
            .iter()
            .filter(|o| o.args["delete_order"].as_i64() == Some(7))
            .count()
    };
    for states in [Some(&f["states"]), None] {
        let plan_of = |armies: &Value, hour: i64| {
            let pic = read_picture(hour, armies, &read["wars"], states);
            let (w, m) = front(&pic);
            let grp = w
                .groups
                .iter()
                .find(|x| x.name == g)
                .expect("the group")
                .clone();
            let border: BTreeSet<u32> = m
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War && s.tag == "POL")
                .map(|s| s.own_state)
                .collect();
            let obj = war_objective(&w, &m, &["POL".to_string()]);
            let p = GroupPlan {
                op: "op_pol".into(),
                group: g.clone(),
                enemies: vec!["POL".into()],
                ahead: false,
                covers: Vec::new(),
                execute_ahead: None,
                armies: grp.armies.iter().cloned().collect(),
                border,
                objective: obj,
                deadline: Some(t1 + 30 * 24),
            };
            (w, p)
        };
        let (w, p) = plan_of(&read["armies"], t1);
        assert_eq!(
            group_offensive(&w, &p),
            Some(vec![10]),
            "the executing 44-division arrow is the group's live offensive (states read: {})",
            states.is_some()
        );
        // the next-objective path: the group's attack day runs, its prewar offensive went weeks ago
        let mut ledger = Ledger::default();
        for (k, cause) in [
            ("front", "op_pol:group_front"),
            ("offensive", "op_pol:offensive:10"),
        ] {
            ledger.sent.insert(
                format!("group:{g}|{k}"),
                Sent {
                    hour: t1 - 12 * 24,
                    cause: cause.into(),
                    state: SentState::Applied,
                    order_id: format!("x{k}"),
                },
            );
        }
        ledger.attack_day.insert(
            g.clone(),
            AttackDay {
                start: t1 - 1,
                ..Default::default()
            },
        );
        for h in 0..6 {
            let (orders, _) = simple_war(
                &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                &w,
                &mut ledger,
                t1 + h,
            );
            assert_eq!(
                deletes_of_7(&orders),
                0,
                "hour {h}: the manned arrow into the enemy was removed"
            );
            assert!(
                !orders.iter().any(|o| o.tool == "hoi4_army_offensive"),
                "hour {h}: a new arrow while the live one executes"
            );
            for s in ledger.sent.values_mut() {
                s.state = SentState::Applied;
            }
        }
        // a stall re-plan of the arrow: the stalled arrow stays until its successor stands in the
        // read (the audited Poland bed: removed ahead of it, the group stood 4 game days without an
        // executing arrow); this read never shows the successor, so the stalled arrow stays
        ledger.replan.insert(
            g.clone(),
            Replan {
                hour: t1 + 6,
                n: 1,
                stalled: vec![7],
                stalled_states: [10].into_iter().collect(),
            },
        );
        let mut drawn = false;
        let mut gone = 0;
        let mut seen = Vec::new();
        for h in 6..12 {
            let (orders, recs) = simple_war(
                &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                &w,
                &mut ledger,
                t1 + h,
            );
            seen.extend(
                recs.iter()
                    .map(|r| format!("{h} {} {} {}", r["kind"], r["fault"], r["reason"])),
            );
            seen.extend(
                orders
                    .iter()
                    .map(|o| format!("{h} order {} {} {}", o.tool, o.args, o.cause)),
            );
            let off = orders.iter().position(|o| {
                o.tool == "hoi4_army_offensive" && o.cause.starts_with("op_pol:replan1:")
            });
            drawn |= off.is_some();
            if orders
                .iter()
                .any(|o| o.args["delete_order"].as_i64() == Some(7))
            {
                gone += 1;
            }
            for s in ledger.sent.values_mut() {
                s.state = SentState::Applied;
            }
        }
        assert!(drawn, "the re-plan draws its arrow: {seen:#?}");
        assert_eq!(
            gone, 0,
            "the stalled arrow stays while its successor is not read: {seen:#?}"
        );
    }
}

/// The hour of the war-day-1 Poland read.
fn manned_arrow_t1() -> i64 {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_day1_manned_arrow_1939.json")).unwrap();
    f["reads"][0]["hour"].as_i64().unwrap()
}

/// The war-day-1 Poland read with the group's plan: front 4 holds the arrows `arrows` (id,
/// divisions, target state) in place of the fixture's arrow 7.
fn manned_arrow_read(arrows: &[(i64, u32, u32)], hour: i64) -> (World, super::lines::GroupPlan) {
    use super::lines::{war_objective, GroupPlan};
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_day1_manned_arrow_1939.json")).unwrap();
    let read = &f["reads"][0];
    let t1 = read["hour"].as_i64().unwrap();
    let g = "Army Group 2".to_string();
    let mut armies = read["armies"].clone();
    for gr in armies["army_groups"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|x| x["army_group"] == g.as_str())
    {
        for fr in gr["plan"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|x| x["id"] == 4)
        {
            fr["offensives"] = Value::Array(
                arrows
                    .iter()
                    .map(|(id, d, s)| {
                        json!({"id": id, "divisions": d, "executing": *d > 0,
                "target": {"states": [s], "provinces": 1}})
                    })
                    .collect(),
            );
        }
    }
    let pic = read_picture(hour, &armies, &read["wars"], Some(&f["states"]));
    let (w, m) = front(&pic);
    let grp = w
        .groups
        .iter()
        .find(|x| x.name == g)
        .expect("the group")
        .clone();
    let border: BTreeSet<u32> = m
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War && s.tag == "POL")
        .map(|s| s.own_state)
        .collect();
    let obj = war_objective(&w, &m, &["POL".to_string()]);
    let p = GroupPlan {
        op: "op_pol".into(),
        group: g,
        enemies: vec!["POL".into()],
        ahead: false,
        covers: Vec::new(),
        execute_ahead: None,
        armies: grp.armies.iter().cloned().collect(),
        border,
        objective: obj,
        deadline: Some(t1 + 30 * 24),
    };
    (w, p)
}

/// A RE-PLANNED ARROW THE GAME MAKES EMPTY IS THE SUCCESSOR (a live campaign, head 18b95510: 629
/// group arrows answered Diverged, each the game's new arrow with no division beside the stalled
/// one holding the front's 62; the answer was taken as a refusal, the empty successor cleared and
/// a new one drawn every few hours for 230 days, the stalled arrow never went). Here the drawing
/// is answered as there (judged diverged) and the read shows it empty: the stalled arrow goes, no
/// second arrow is drawn, and the re-plan ends once the successor holds the divisions.
#[test]
fn a_re_planned_arrow_the_game_makes_empty_replaces_the_stalled_one() {
    use super::control::{Ledger, Replan, Sent, SentState, JUDGED};
    use super::lines::simple_war;
    let t1 = manned_arrow_t1();
    let g = "Army Group 2".to_string();
    let (w, p) = manned_arrow_read(&[(7, 44, 10)], t1);
    let mut ledger = Ledger::default();
    for (k, cause) in [
        ("front", "op_pol:group_front"),
        ("offensive", "op_pol:offensive:10"),
    ] {
        ledger.sent.insert(
            format!("group:{g}|{k}"),
            Sent {
                hour: t1 - 12 * 24,
                cause: cause.into(),
                state: SentState::Applied,
                order_id: format!("x{k}"),
            },
        );
    }
    ledger.replan.insert(
        g.clone(),
        Replan {
            hour: t1,
            n: 1,
            stalled: vec![7],
            stalled_states: [10].into_iter().collect(),
        },
    );
    let offs = |o: &[super::core_draft::Order]| {
        o.iter().filter(|o| o.tool == "hoi4_army_offensive").count()
    };
    let dels = |o: &[super::core_draft::Order], id: i64| {
        o.iter()
            .filter(|o| o.args["delete_order"].as_i64() == Some(id))
            .count()
    };
    let (orders, _) = simple_war(
        &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
        &w,
        &mut ledger,
        t1 + 1,
    );
    assert_eq!(offs(&orders), 1, "the re-plan draws its arrow");
    // the stalled arrow stays until its successor stands in the read (removed ahead of it, the
    // audited Poland bed's group stood 4 game days without an executing arrow)
    assert_eq!(
        dels(&orders, 7),
        0,
        "the stalled arrow is not removed before its successor is read: {orders:?}"
    );
    // the game made it without divisions: Diverged, judged on a newer picture
    for s in ledger
        .sent
        .values_mut()
        .filter(|s| s.state == SentState::Pending)
    {
        s.state = SentState::Refused(JUDGED.into());
    }
    let (w2, p2) = manned_arrow_read(&[(7, 44, 10), (99, 0, 72)], t1 + 4);
    let mut drawn = 0;
    let mut gone = 0;
    for h in 4..12 {
        let (orders, _) = simple_war(
            &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p2)),
            &w2,
            &mut ledger,
            t1 + h,
        );
        drawn += offs(&orders);
        gone += dels(&orders, 7);
        assert_eq!(
            dels(&orders, 99),
            0,
            "hour {h}: the empty successor was cleared"
        );
        for s in ledger
            .sent
            .values_mut()
            .filter(|s| s.state == SentState::Pending)
        {
            s.state = SentState::Applied;
        }
    }
    assert_eq!(drawn, 0, "no second arrow while the successor stands");
    assert_eq!(
        gone, 1,
        "the stalled arrow goes once, when its successor stands in the read"
    );
    assert!(
        ledger.replan.contains_key(&g),
        "the re-plan waits for the hand-over"
    );
    // the game hands the successor the divisions
    let (w3, p3) = manned_arrow_read(&[(99, 44, 72)], t1 + 14);
    let (orders, recs) = simple_war(
        &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p3)),
        &w3,
        &mut ledger,
        t1 + 14,
    );
    assert_eq!(offs(&orders), 0);
    assert!(
        recs.iter()
            .any(|r| r["kind"] == "replan_done" && r["successor_manned"] == json!(true)),
        "the re-plan ends with the successor manned"
    );
    assert!(!ledger.replan.contains_key(&g));
}

/// A RE-PLAN NEVER LEAVES THE GROUP WITHOUT A MANNED OFFENSIVE (campaign game 4 on head
/// f15fbe2c: the manned arrow 45 (56 divisions) went for its successor 48, which still read 0 a
/// game day later; the re-plan ended successor_manned false and the group stood with no manned
/// offensive for its last three days). As there: the successor 99 stays empty after the stalled
/// arrow 7 went, and the front's drawing stop was already held: the re-plan's end draws the
/// group's offensive again as a first drawing, the empty successor removed in the same pass.
#[test]
fn a_re_plan_whose_successor_stays_empty_draws_the_groups_offensive_again() {
    use super::control::{Ledger, Replan, Sent, SentState};
    use super::lines::simple_war;
    let t1 = manned_arrow_t1();
    let g = "Army Group 2".to_string();
    let mut ledger = Ledger::default();
    ledger.sent.insert(
        format!("group:{g}|front"),
        Sent {
            hour: t1 - 12 * 24,
            cause: "op_pol:group_front".into(),
            state: SentState::Applied,
            order_id: "xf".into(),
        },
    );
    // the re-planned arrow was answered and the stalled arrow's removal taken a day and more ago
    ledger.sent.insert(
        format!("group:{g}|offensive"),
        Sent {
            hour: t1 - 30,
            cause: "op_pol:replan4:line".into(),
            state: SentState::Applied,
            order_id: "xo".into(),
        },
    );
    ledger.sent.insert(
        format!("group:{g}|delete:7"),
        Sent {
            hour: t1 - 26,
            cause: "op_pol:replan4:remove:7".into(),
            state: SentState::Applied,
            order_id: "xd".into(),
        },
    );
    ledger.replan.insert(
        g.clone(),
        Replan {
            hour: t1 - 30,
            n: 4,
            stalled: vec![7],
            stalled_states: [10].into_iter().collect(),
        },
    );
    // the front's drawing stop already held (earlier drawings came back empty)
    let (w, p) = manned_arrow_read(&[(99, 0, 72)], t1);
    // the read once the empty successor is removed: no arrow of the group
    let (w_clear, _) = manned_arrow_read(&[], t1);
    ledger.arrow_held.insert(g.clone(), 1);
    let mut recovered = false;
    let mut drawn = Vec::new();
    let mut removed_99 = false;
    for h in 0..8 {
        let read = if removed_99 { &w_clear } else { &w };
        let (orders, recs) = simple_war(
            &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
            read,
            &mut ledger,
            t1 + h,
        );
        recovered |= recs.iter().any(|r| r["kind"] == "group_offensive_recovery");
        if recs.iter().any(|r| r["kind"] == "replan_done") {
            assert!(recs
                .iter()
                .any(|r| r["kind"] == "replan_done" && r["successor_manned"] == json!(false)));
        }
        removed_99 |= orders
            .iter()
            .any(|o| o.args["delete_order"].as_i64() == Some(99));
        drawn.extend(
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == g.as_str())
                .map(|o| o.cause.clone()),
        );
        for s in ledger
            .sent
            .values_mut()
            .filter(|s| s.state == SentState::Pending)
        {
            s.state = SentState::Applied;
        }
        if !drawn.is_empty() {
            break;
        }
    }
    assert!(
        recovered,
        "the re-plan's end with an empty successor is a recovery row"
    );
    assert!(
        removed_99,
        "the empty successor is removed ahead of the drawing"
    );
    assert_eq!(
        drawn.len(),
        1,
        "the group's offensive is drawn again: {drawn:?}"
    );
    assert!(
        !drawn[0].contains(":redraw") && !drawn[0].contains(":replan"),
        "a first drawing: {drawn:?}"
    );
}

/// THE DRAWING STOP HOLDS ACROSS RE-PLANS (the same campaign: Army Group 1 sent 496 arrows
/// against France under re-plans 1..21; the stalled arrow's divisions counted as "the last drawing
/// took" and restarted the count each time). The game makes no successor at all: after a drawing
/// and its redraw, one fault row, and no further arrow from that front for any re-plan.
#[test]
fn the_arrow_stop_holds_across_re_plans_while_the_stalled_arrow_holds_the_front() {
    use super::control::{Ledger, Replan, Sent, SentState, JUDGED};
    use super::lines::simple_war;
    let t1 = manned_arrow_t1();
    let g = "Army Group 2".to_string();
    let (w, p) = manned_arrow_read(&[(7, 44, 10)], t1);
    let mut ledger = Ledger::default();
    for (k, cause) in [
        ("front", "op_pol:group_front"),
        ("offensive", "op_pol:offensive:10"),
    ] {
        ledger.sent.insert(
            format!("group:{g}|{k}"),
            Sent {
                hour: t1 - 12 * 24,
                cause: cause.into(),
                state: SentState::Applied,
                order_id: format!("x{k}"),
            },
        );
    }
    let mut drawn = Vec::new();
    let mut faults = 0;
    for n in 1..=8u32 {
        let start = t1 + i64::from(n) * 48;
        ledger.replan.insert(
            g.clone(),
            Replan {
                hour: start,
                n,
                stalled: vec![7],
                stalled_states: [10].into_iter().collect(),
            },
        );
        for h in 0..30 {
            if !ledger.replan.contains_key(&g) {
                break;
            }
            let (orders, recs) = simple_war(
                &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
                &w,
                &mut ledger,
                start + h,
            );
            faults += recs
                .iter()
                .filter(|r| r["fault"] == "offensive_no_divisions")
                .count();
            drawn.extend(
                orders
                    .iter()
                    .filter(|o| o.tool == "hoi4_army_offensive")
                    .map(|o| o.cause.clone()),
            );
            let del = orders
                .iter()
                .position(|o| o.args["delete_order"].as_i64() == Some(7));
            let off = orders.iter().position(|o| o.tool == "hoi4_army_offensive");
            assert!(
                del.is_none_or(|d| off.is_some_and(|f| d < f)),
                "the stalled manned arrow went with no successor drawn after it"
            );
            for s in ledger
                .sent
                .values_mut()
                .filter(|s| s.state == SentState::Pending)
            {
                s.state = SentState::Refused(JUDGED.into());
            }
        }
        ledger.replan.remove(&g);
    }
    assert!(
        drawn.len() <= 2,
        "arrows drawn from one unchanged front: {drawn:?}"
    );
    // the stalled arrow holds the front's divisions the whole time: the front is not without an
    // arrow, so the drawings end without the front's hold
    assert_eq!(
        faults, 0,
        "no front hold while an arrow holds the divisions"
    );
    assert!(!ledger.arrow_held.contains_key(&g));
}

/// A COVER IS NEVER HANDED A BORDER AT WAR (live war beds: on the first war day the nearest-army
/// pick and the relief gave a Polish border state to the army covering France, which stood on no
/// border at war; its front hold drew it there and the French cover fell from 11 divisions to 4).
/// Every read at war of a bed with a group holding the western cover: an army whose side is the
/// screen holds in its share only the border states it stands in.
#[test]
fn a_cover_army_takes_no_border_state_at_war_it_does_not_stand_in() {
    let f: Value = serde_json::from_str(include_str!(
        "fixtures/war_group_holding_another_border_s_cover.json"
    ))
    .unwrap();
    let bed = &f["beds"][0];
    let mut checked = 0;
    let mut covers = 0;
    for r in bed["reads"].as_array().unwrap() {
        let wars = &bed["wars"][r["wars"].as_u64().unwrap() as usize];
        if wars["wars"]["at_war"].as_bool() != Some(true) {
            continue;
        }
        let h = r["hour"].as_i64().unwrap();
        let p = read_picture(h, &r["armies"], wars, Some(&bed["states"]));
        let (w, m) = front(&p);
        let at_war: BTreeSet<String> = m
            .segments
            .iter()
            .filter(|g| g.relation == Relation::War)
            .map(|g| g.tag.clone())
            .collect();
        let sides = super::alloc::army_sides(&w, &super::alloc::state_sides(&m, &at_war));
        let (share, _) = super::lines::border_shares(&w, &m, &BTreeSet::new());
        for a in w
            .armies
            .iter()
            .filter(|a| sides.get(&a.name) == Some(&super::alloc::Side::Screen))
        {
            covers += 1;
            let given: Vec<u32> = share
                .get(&a.name)
                .into_iter()
                .flatten()
                .copied()
                .filter(|s| a.states.get(s).copied().unwrap_or(0) == 0)
                .collect();
            assert!(given.is_empty(), "hour {h}: the cover {} handed border states at war it does not stand in: {given:?}", a.name);
        }
        checked += 1;
    }
    eprintln!("reads at war {checked}, cover armies judged {covers}");
    assert!(
        checked > 0 && covers > 0,
        "the bed holds reads at war with a cover army"
    );
}

/// THE FRONT DRAWS AGAIN ONCE THE ARROW HOLDING ITS DIVISIONS GOES (a live Poland bed: Army Group
/// 1's re-plan drawings came back empty beside its arrow holding 15 divisions; the front's hold
/// was set then, and when that arrow ended the group stood nine days without one while the line
/// did not move). As there: the stalled arrow 7 holds the front, the re-plan's drawing and redraw
/// come back empty, then arrow 7 ends: the group's offensive is drawn within a game day.
#[test]
fn a_front_whose_manned_arrow_ends_after_empty_re_plan_drawings_draws_again() {
    use super::control::{Ledger, Replan, Sent, SentState, JUDGED};
    const SETTLE: i64 = DAY_H;
    use super::lines::simple_war;
    let t1 = manned_arrow_t1();
    let g = "Army Group 2".to_string();
    let (w, p) = manned_arrow_read(&[(7, 44, 10)], t1);
    let (w_gone, _) = manned_arrow_read(&[], t1);
    let mut ledger = Ledger::default();
    for (k, cause) in [
        ("front", "op_pol:group_front"),
        ("offensive", "op_pol:offensive:10"),
    ] {
        ledger.sent.insert(
            format!("group:{g}|{k}"),
            Sent {
                hour: t1 - 12 * 24,
                cause: cause.into(),
                state: SentState::Applied,
                order_id: format!("x{k}"),
            },
        );
    }
    let mut drawn = Vec::new();
    let start = t1 + 48;
    ledger.replan.insert(
        g.clone(),
        Replan {
            hour: start,
            n: 1,
            stalled: vec![7],
            stalled_states: [10].into_iter().collect(),
        },
    );
    let mut h = 0;
    while ledger.replan.contains_key(&g) && h < 60 {
        let (orders, _) = simple_war(
            &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
            &w,
            &mut ledger,
            start + h,
        );
        drawn.extend(
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_offensive")
                .map(|o| o.cause.clone()),
        );
        for s in ledger
            .sent
            .values_mut()
            .filter(|s| s.state == SentState::Pending)
        {
            s.state = SentState::Refused(JUDGED.into());
        }
        h += 1;
    }
    assert_eq!(
        drawn.len(),
        2,
        "the re-plan's drawing and its redraw: {drawn:?}"
    );
    assert!(
        !ledger.replan.contains_key(&g),
        "the re-plan ends beside the manned arrow"
    );
    assert!(
        !ledger.arrow_held.contains_key(&g),
        "no front hold while arrow 7 holds the divisions"
    );
    // arrow 7 ends: the front has no arrow
    let later = start + h + 3 * SETTLE;
    let mut redrawn = Vec::new();
    for k in 0..SETTLE {
        let (orders, _) = simple_war(
            &crate::exec_units::lines::GroupPlans::of(std::slice::from_ref(&p)),
            &w_gone,
            &mut ledger,
            later + k,
        );
        redrawn.extend(
            orders
                .iter()
                .filter(|o| o.tool == "hoi4_army_offensive")
                .map(|o| o.cause.clone()),
        );
        if !redrawn.is_empty() {
            break;
        }
    }
    assert_eq!(
        redrawn.len(),
        1,
        "the group's offensive is drawn again once the manned arrow is gone"
    );
}

/// THE COVER IS NEVER IN THE ATTACK'S ARMY: the trial war bed whose French border emptied before the
/// Polish declaration (its first six game days of reads: two armies of 14, the rest unassigned by
/// state). Live, the first layout joined French-border states into the army on the Polish border and
/// the first group took both armies; by the declaration the group front had taken the French cover.
/// From the same reads: no division of a French-border state joins an army standing on the Polish
/// border (or the other way), and no group created holds an army of each side.
#[test]
fn the_first_layout_and_group_keep_the_cover_apart_from_the_attack() {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/war_cover_by_side_1939.json")).unwrap();
    let bed = &f["beds"][0];
    let reads = bed["reads"].as_array().unwrap();
    let run = run_war_bed_gated(bed, &mut |_, _| None);
    let read_at = |h: i64| {
        reads
            .iter()
            .rev()
            .find(|r| r["hour"].as_i64().unwrap() <= h)
            .unwrap()
    };
    // a state's border tags (POL, FRA) and an army's side by the majority of its divisions' states
    let side_of = |h: i64| {
        let r = read_at(h);
        let pic = read_picture(
            h,
            &r["armies"],
            &bed["wars"][r["wars"].as_u64().unwrap() as usize],
            Some(&bed["states"]),
        );
        let (w, m) = front(&pic);
        let state = |s: u32| -> Option<&'static str> {
            let tags: BTreeSet<&str> = m
                .segments
                .iter()
                .filter(|x| x.own_state == s)
                .map(|x| x.tag.as_str())
                .collect();
            if tags.contains("POL") {
                Some("POL")
            } else if tags.contains("FRA") {
                Some("FRA")
            } else {
                None
            }
        };
        let armies: std::collections::BTreeMap<String, Option<&'static str>> = w
            .armies
            .iter()
            .map(|a| {
                let (mut p, mut fr) = (0, 0);
                for &d in &a.divs {
                    match w.divs[d].state.and_then(state) {
                        Some("POL") => p += 1,
                        Some(_) => fr += 1,
                        None => {}
                    }
                }
                (
                    a.name.clone(),
                    if p == 0 && fr == 0 {
                        None
                    } else if p > fr {
                        Some("POL")
                    } else {
                        Some("FRA")
                    },
                )
            })
            .collect();
        let states: std::collections::BTreeMap<u32, Option<&'static str>> = m
            .segments
            .iter()
            .map(|x| (x.own_state, state(x.own_state)))
            .collect();
        (armies, states)
    };
    let t0 = reads[0]["hour"].as_i64().unwrap();
    // the orders decided on the first two reads, before the read shows anything the lane ordered
    let first = reads
        .get(2)
        .map_or(t0 + 48, |r| r["hour"].as_i64().unwrap());
    let mut joins = 0;
    let mut mixed = Vec::new();
    for (h, o) in run.sent.iter().filter(|(h, _)| *h < first) {
        let (armies, states) = side_of(*h);
        match o.tool.as_str() {
            "hoi4_army_assign" => {
                let (Some(army), Some(s)) = (o.args["army"].as_str(), o.args["state_id"].as_u64())
                else {
                    continue;
                };
                joins += 1;
                let (Some(Some(a)), Some(Some(st))) = (armies.get(army), states.get(&(s as u32)))
                else {
                    continue;
                };
                if a != st {
                    mixed.push(format!(
                        "hour +{}: state {s} ({st}) joins {army} ({a})",
                        h - t0
                    ));
                }
            }
            "hoi4_army_group_create" => {
                let sides: BTreeSet<&str> = o.args["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| armies.get(a.as_str()?).copied().flatten())
                    .collect();
                if sides.len() > 1 {
                    mixed.push(format!(
                        "hour +{}: a group of {} holds both sides",
                        h - t0,
                        o.args["armies"]
                    ));
                }
            }
            _ => {}
        }
    }
    eprintln!("[cover] t0 {t0}; joins {joins}; mixed {mixed:?}");
    assert!(
        mixed.is_empty(),
        "the cover mixed with the attack: {mixed:?}"
    );
}

/// The stretch bed with the exclave's divisions where the recorded war beds had them at the first
/// split (59 beds; 1939.08.15-17): `grouped` false: in no army (the read's unassigned rows: 11 on
/// state 5, 2 on 763); true: in armies of a group (the 11 on state 5, the 2 on 763). Later reads show the
/// divisions in "Army 23" (state 5) and "Army 24" (state 763), outside any group, as the game
/// answers the holder's formation; a read a game day after the first shows that answer.
fn exclave_layout(bed: &Value, grouped: bool) -> Value {
    let mut bed = stretch_bed(bed);
    let reads = bed["reads"].as_array_mut().unwrap();
    let mut formed = reads[0].clone();
    formed["hour"] = json!(reads[0]["hour"].as_i64().unwrap() + 24);
    reads.insert(1, formed);
    for (i, r) in reads.iter_mut().enumerate() {
        let armies = r["armies"]["armies"].as_array_mut().unwrap();
        if i == 0 && !grouped {
            let ids = |n: &str| {
                armies
                    .iter()
                    .find(|a| a["army"] == n)
                    .map(|a| a["divisions"].clone())
                    .unwrap()
            };
            let loose = json!([{"state_id": 5, "division_ids": ids("Army 1")}, {"state_id": 763, "division_ids": ids("Army 21")}]);
            armies.retain(|a| a["army"] != "Army 1" && a["army"] != "Army 21");
            r["armies"]["unassigned_by_state"] = loose;
            continue;
        }
        for a in armies.iter_mut() {
            if i == 0 {
                if a["army"] == "Army 1" || a["army"] == "Army 11" || a["army"] == "Army 21" {
                    a["army_group"] = json!("Army Group 1");
                }
            } else if a["army"] == "Army 1" {
                a["army"] = json!("Army 23");
            } else if a["army"] == "Army 21" {
                a["army"] = json!("Army 24");
            }
        }
    }
    bed
}

/// EVERY STRETCH HAS A HOLDER FROM THE FIRST READ ON (the recorded beds 253fe3db-1827, -1912 and
/// -1923: at the first split the exclave's divisions stood in no army or in a group's army, the
/// split named no holder, nothing was sized; a holder came at hour 107 or 184 of the lead, or
/// never, and the runs with fewer than four divisions there at the war hour lost 5 to 23
/// provinces): on the first read of the lead the holder is formed of the divisions standing
/// there (an army created where they stand in no army; a detach of a group army's divisions
/// there), the hour's fault row names that it is being formed; the read that shows the army
/// formed makes it the holder (kept), sized and fronted over the whole stretch before the war,
/// never grouped; its divisions are not taken for another task.
#[test]
fn a_stretch_gets_its_holder_at_the_first_split_wherever_its_divisions_stand() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for grouped in [false, true] {
        let bed = exclave_layout(&f["beds"][0], grouped);
        let lead0 = bed["reads"][0]["hour"].as_i64().unwrap();
        let war_hour = bed["reads"][2]["hour"].as_i64().unwrap();
        let (_, _, all, records) = run_war_bed(&bed);
        let first = records
            .iter()
            .find(|r| r["kind"] == "stretch_split")
            .expect("split");
        eprintln!(
            "[cover grouped={grouped}] lead0 {lead0} rows {:?}",
            records
                .iter()
                .filter(|r| r["hour"].as_i64() == Some(lead0)
                    && (r["kind"].as_str().is_some_and(|k| k.starts_with("stretch")
                        || k.starts_with("operation")
                        || k == "fault")))
                .map(|r| r.to_string().chars().take(300).collect::<String>())
                .collect::<Vec<_>>()
        );
        assert_eq!(first["hour"].as_i64(), Some(lead0), "{first}");
        let forming: Vec<&Value> = records
            .iter()
            .filter(|r| r["kind"] == "stretch_holder_forming")
            .collect();
        let fault = records
            .iter()
            .find(|r| r["fault"] == "stretch_without_holder")
            .expect("a fault names the missing holder");
        assert_eq!(fault["hour"].as_i64(), Some(lead0));
        assert!(
            fault["missing"].as_str().unwrap().contains("being formed"),
            "{fault}"
        );
        let sent0: Vec<&super::core_draft::Order> = all
            .iter()
            .filter(|(h, o)| {
                *h == lead0
                    && (o.tool == "hoi4_army_create"
                        || (o.tool == "hoi4_army_detach" && o.args["into"].is_null()))
            })
            .map(|(_, o)| o)
            .collect();
        eprintln!(
            "[cover grouped={grouped}] forming {:?} sent {:?}",
            forming
                .iter()
                .map(|r| (r["hour"].clone(), r["tool"].clone(), r["divisions"].clone()))
                .collect::<Vec<_>>(),
            sent0.iter().map(|o| (&o.tool, &o.args)).collect::<Vec<_>>()
        );
        if grouped {
            assert!(
                sent0.iter().any(|o| o.tool == "hoi4_army_detach"
                    && o.args["army"] == "Army 1"
                    && o.args["divisions"].as_array().unwrap().len() == 10),
                "the group army's divisions there detached, the donor keeps one"
            );
        } else {
            let states: BTreeSet<u64> = sent0
                .iter()
                .filter(|o| o.tool == "hoi4_army_create")
                .filter_map(|o| o.args["state_id"].as_u64())
                .collect();
            assert_eq!(
                states,
                [5, 763].into(),
                "an army created where the divisions of no army stand"
            );
        }
        // the read a game day later shows the army formed: it holds, kept, sized and fronted before the war
        let held = records
            .iter()
            .find(|r| r["kind"] == "stretch_split" && r["army"] == "Army 23")
            .expect("the formed army holds");
        assert_eq!(held["hour"].as_i64(), Some(lead0 + 24), "{held}");
        let sized = records
            .iter()
            .find(|r| r["kind"] == "stretch_sized" && r["army"] == "Army 23")
            .expect("sized");
        eprintln!(
            "[cover grouped={grouped}] holder {} at {} sized {sized}",
            held["army"], held["hour"]
        );
        assert!(sized["hour"].as_i64().unwrap() < war_hour);
        assert!(
            sized["arrives_hour"].as_i64().is_none_or(|a| a <= war_hour),
            "{sized}"
        );
        assert!(all.iter().any(|(h, o)| *h < war_hour
            && o.tool == "hoi4_army_front"
            && o.args["army"] == "Army 23"
            && o.args["own_states"] == json!([5, 763])));
        assert!(
            all.iter().all(|(_, o)| o.tool != "hoi4_army_group_create"
                || !o.args["armies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a == "Army 23")),
            "never grouped"
        );
        // nothing moves the holder's divisions away for another task (the fixture's division ids
        // repeat across armies: the move names its army)
        let moved_out = all
            .iter()
            .filter(|(_, o)| o.tool == "hoi4_army_move" && o.args["army"] == "Army 23");
        let moved_out: Vec<(i64, &str, &Value)> = moved_out
            .map(|(h, o)| (*h, o.cause.as_str(), &o.args))
            .collect();
        assert!(moved_out.is_empty(), "{moved_out:?}");
    }
}

/// THE BORDER MARCH AND THE STRETCH'S HOLDER NEVER CLAIM THE SAME DIVISIONS, AND NOTHING MARCHES
/// INTO A CUT-OFF STRETCH ACROSS LAND IT CANNOT CROSS: on the stretch bed (holder standing there)
/// and on the recorded first-split layouts (holder formed), whatever the operation's border
/// march sends, no move order names a province of the stretch for an army that does not stand
/// there before the war (at war a lost state of it is the defence's to retake across the front),
/// and no division of the holder is moved by another task.
#[test]
fn the_border_march_never_sends_an_army_into_a_cut_off_stretch_nor_takes_its_holder() {
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    let exclave: BTreeSet<u64> = [5, 763].into();
    for (name, bed) in [
        ("bed", stretch_bed(&f["beds"][0])),
        ("loose", exclave_layout(&f["beds"][0], false)),
        ("grouped", exclave_layout(&f["beds"][0], true)),
    ] {
        // (before the war: at war a lost state of it is the defence's to retake, at war across the front)
        let war_hour = bed["reads"][if name == "bed" { 1 } else { 2 }]["hour"]
            .as_i64()
            .unwrap();
        let (_, _, all, records) = run_war_bed(&bed);
        let marches = records
            .iter()
            .filter(|r| r["kind"] == "operation_march" && r["chosen"] == "march")
            .count();
        let holders: BTreeSet<String> = records
            .iter()
            .filter(|r| r["kind"] == "stretch_split")
            .filter_map(|r| r["army"].as_str().map(String::from))
            .collect();
        let into: Vec<(i64, &str, &Value)> = all
            .iter()
            .filter(|(h, o)| {
                *h < war_hour
                    && o.tool == "hoi4_army_move"
                    && o.args["state_id"]
                        .as_u64()
                        .is_some_and(|s| exclave.contains(&s))
            })
            .filter(|(_, o)| !holders.contains(o.args["army"].as_str().unwrap_or("")))
            .map(|(h, o)| (*h, o.cause.as_str(), &o.args))
            .collect();
        let holder_moved: Vec<(i64, &Value)> = all
            .iter()
            .filter(|(_, o)| {
                o.tool == "hoi4_army_move"
                    && holders.contains(o.args["army"].as_str().unwrap_or(""))
            })
            .map(|(h, o)| (*h, &o.args))
            .collect();
        eprintln!(
            "[march {name}] marches {marches} holders {holders:?} into {} holder moved {}",
            into.len(),
            holder_moved.len()
        );
        assert!(into.is_empty(), "{name}: {into:?}");
        assert!(holder_moved.is_empty(), "{name}: {holder_moved:?}");
    }
}

/// THE WAR'S DECISIONS ON BOTH RECORDED WAR BEDS, REPLAYED (explain; the shares the hold-share
/// audit counted): per bed, every decision row that chose between holding and attacking (the
/// allocation's shape per enemy at war, a stretch holder's attack, an army's execute check),
/// the hold share and the reason of each hold kind that remains, and the cut-off border's need
/// against what stands and what reaches it. Asserts only that the war was decided at all.
#[test]
fn explain_the_war_beds_hold_share_and_border_needs() {
    use std::collections::BTreeMap;
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    for (i, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
        let (_, _, _, records) = run_war_bed(bed);
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        let mut why: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        for r in &records {
            let kind = r["kind"].as_str().unwrap_or("");
            let choice = match kind {
                "operation_shape" if !r["wait"].is_null() => r["shape"].as_str().map(|s| {
                    if s == "hold" {
                        "hold"
                    } else if s == "prepare" {
                        "prepare"
                    } else {
                        "attack"
                    }
                }),
                "stretch_attack" | "army_execute_check" => r["chosen"].as_str(),
                _ => None,
            };
            let Some(c) = choice else { continue };
            *by.entry(format!("{kind}:{c}")).or_default() += 1;
            *by.entry(format!(
                "all:{}",
                if c == "hold" || c == "stop" {
                    "hold"
                } else {
                    "go"
                }
            ))
            .or_default() += 1;
            if c == "hold" || c == "stop" {
                let w = r["wait"]["why"]
                    .as_str()
                    .or(r["reason"].as_str())
                    .or(r["why"].as_str())
                    .unwrap_or("")
                    .chars()
                    .take(90)
                    .collect::<String>();
                *why.entry(kind.to_string())
                    .or_default()
                    .entry(w)
                    .or_default() += 1;
            }
        }
        let holds = by.get("all:hold").copied().unwrap_or(0);
        let total = holds + by.get("all:go").copied().unwrap_or(0);
        eprintln!(
            "[holdshare] bed {i}: {holds} of {total} war decisions hold ({:.0} %) {by:?}",
            100.0 * holds as f64 / total.max(1) as f64
        );
        for (k, m) in &why {
            for (w, n) in m {
                eprintln!("[holdwhy] bed {i} {k} x{n}: {w}");
            }
        }
        let cuts: Vec<&Value> = records
            .iter()
            .filter(|r| r["kind"] == "cut_off_border")
            .collect();
        let span = |k: &str| {
            (
                cuts.iter().filter_map(|r| r[k].as_u64()).min(),
                cuts.iter().filter_map(|r| r[k].as_u64()).max(),
            )
        };
        eprintln!(
            "[cutoff] bed {i}: {} rows, need {:?} reach {:?} kept {:?} stretches {:?}",
            cuts.len(),
            span("need"),
            span("reach"),
            span("kept"),
            cuts.iter()
                .filter_map(|r| r["stretch"].as_str())
                .collect::<BTreeSet<_>>()
        );
        assert!(total > 0, "bed {i}: no war decision replayed");
    }
}

/// THE RECORDED POLISH WAR OF THE FIRST MOBILE-ARMY GAME (three recorded hours, 1939.10.11): the
/// lane had massed the fast divisions in Army 3 of Army Group 1, the group covering France, and
/// that army never got a front or an arrow of its own. Replayed on these hours, the mobile army
/// is an army of the operation attacking Poland, never one of the French cover, and any fast
/// division the cover gives comes into that army.
#[test]
fn the_recorded_polish_war_masses_its_fast_divisions_in_the_attacking_operation_not_the_french_cover(
) {
    let path = format!(
        "{}/src/exec_units/fixtures/war_mobile_army_in_a_cover_1939.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let hours = super::recorder::hours(&std::fs::read_to_string(path).unwrap());
    assert!(!hours.is_empty());
    let (_, rp) = super::replay::run_hours("polish war, mobile army in a cover", &hours);
    let rows: Vec<&Value> = rp
        .records
        .iter()
        .filter(|r| r["kind"] == "mobile_army")
        .collect();
    for r in &rows {
        eprintln!("[mobile] {}", r);
    }
    let detaches: Vec<&super::replay::Sent> = rp
        .sent
        .iter()
        .filter(|x| x.tool == "hoi4_army_detach")
        .collect();
    for x in &detaches {
        eprintln!("[detach] {} {}", x.hour, x.args);
    }
    let chosen: Vec<&Value> = rows
        .iter()
        .filter(|r| !r["chosen"].is_null())
        .copied()
        .collect();
    assert!(
        !chosen.is_empty(),
        "a mobile army is chosen on the recorded hours: {rows:?}"
    );
    for r in &chosen {
        assert_ne!(
            r["group"],
            json!("Army Group 1"),
            "never in the group covering France: {r}"
        );
        assert_eq!(r["operation"], json!("computed:POL"), "{r}");
        let cover_ok = r["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["group"] != json!("Army Group 1"));
        assert!(cover_ok, "no army of the French cover is a candidate: {r}");
    }
    assert!(
        detaches.iter().all(|x| x.args["into"] != json!("Army 3")),
        "no division is gathered into the cover's army"
    );
}
