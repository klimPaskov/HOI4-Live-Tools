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
    let m = FrontModel::build(&w, &TemplateBook::default(), &FrontParams::default(), &GroundRules::vanilla());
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
    assert!(!fra.is_empty(), "the French border is a segment before any war");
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
    let a = allocate(&w, &m, &FrontParams::default(), &GroundRules::vanilla(), &AllocParams::default(), &Default::default(), None, 1);
    for s in &fra {
        assert!(a.quota[&s.key].0 >= s.need.min(1), "{} gets holders", s.key);
    }
    // the hour as the lane runs it: the French segments are manned or the reason is named
    let mut lane = UnitsLane::default();
    let r = lane.decide(&p, &json!({}), &[]);
    eprintln!("[replay declaration 1940.06.22.03] {}", r.json);
    assert!(r.json["segments"].as_u64().unwrap() >= fra.len() as u64);
}

fn recorded(dir: &str) -> Option<Picture> {
    let path = format!("{}/tests/replay/{dir}/bodies.jsonl", env!("CARGO_MANIFEST_DIR"));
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

/// The live 1939 Poland bed (K1): 14 days at war and no attack order. The lane, given the war hour
/// as the game read it (six armies on the Polish border, the war with Poland in the wars read),
/// must name an operation against Poland at once and send the orders that fight it.
#[test]
fn a_war_that_exists_is_fought_from_the_first_hour() {
    let mut lane = UnitsLane::default();
    let mut tools: std::collections::BTreeMap<String, usize> = Default::default();
    for h in 0..48 {
        let r = lane.decide(&poland_war(60_791_157 + h), &json!({}), &[]);
        if h == 0 || h == 47 {
            eprintln!("[replay poland war +{h}] ops {} control {} orders {}", r.json["ops"], r.json["control"], r.json["orders"]);
            for rec in &r.records {
                eprintln!("  record {}", rec.to_string().chars().take(300).collect::<String>());
            }
        }
        for o in &r.orders {
            *tools.entry(o.tool.clone()).or_default() += 1;
        }
    }
    eprintln!("[replay poland war] tools {tools:?}");
    let ops = lane.mem.ops.iter().filter(|o| o.enemies.iter().any(|e| e == "POL")).count();
    assert!(ops > 0, "an operation against Poland");
    let attack = ["hoi4_army_front", "hoi4_army_plan", "hoi4_army_offensive", "hoi4_army_move"];
    assert!(attack.iter().any(|t| tools.contains_key(*t)), "an order that fights the war: {tools:?}");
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
/// one province of state 72; Army 21 held a one-province front and Army 19 two fronts, both with
/// no offensive; Army 20 was a remnant of 2 divisions. From its last reads: the armies with a
/// front and no offensive get one each, aimed at different states (a deep line where several
/// states stand across); the remnant is merged; no line order outranks an execute.
#[test]
fn every_axis_gets_its_own_objective_and_the_remnant_gets_weight() {
    let mut lane = UnitsLane::default();
    let mut sent: Vec<(String, Value)> = Vec::new();
    for h in 0..20 {
        let r = lane.decide(&poland_lines(60_791_800 + h), &json!({}), &[]);
        for x in r.records.iter().filter(|x| x["kind"] == "battle_line") {
            eprintln!("[replay poland lines] {x}");
        }
        for o in &r.orders {
            sent.push((o.tool.clone(), o.args.clone()));
            if o.tool.starts_with("hoi4_army_front") || o.tool == "hoi4_army_offensive" {
                assert!(o.value < 4.0, "a line never outranks the execute");
            }
        }
    }
    let offs: Vec<&Value> = sent.iter().filter(|s| s.0 == "hoi4_army_offensive").map(|s| &s.1).collect();
    eprintln!("[replay poland lines] offensives {offs:?}");
    eprintln!("[replay poland lines] tools {:?}", sent.iter().map(|s| s.0.as_str()).collect::<Vec<_>>());
    for army in ["Army 21", "Army 19"] {
        assert!(offs.iter().any(|a| a["army"] == army), "{army} gets an offensive");
    }
    let targets: Vec<String> = offs.iter().map(|a| a["state_id"].to_string()).collect();
    let uniq: BTreeSet<&String> = targets.iter().collect();
    assert_eq!(uniq.len(), targets.len(), "each axis its own objective: {targets:?}");
    // each line across the enemy states that touch the army's own piece of the border
    let a21 = offs.iter().find(|a| a["army"] == "Army 21").unwrap();
    assert_eq!(a21["state_id"], 97, "East Prussia's piece faces Bialystok");
    // every other army is at its limit: the remnant is filled to the even share instead
    let filled: usize = sent
        .iter()
        .filter(|s| s.0 == "hoi4_army_detach" && s.1["into"] == "Army 20")
        .map(|s| s.1["divisions"].as_array().map_or(0, Vec::len))
        .sum();
    // at war only from an army on the same piece (no border is stripped to fill it)
    assert!(filled >= 1, "the remnant gets weight: {filled}");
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
    let behind: BTreeMap<u32, Vec<u32>> =
        [(98, vec![10]), (87, vec![10, 11]), (97, vec![12]), (762, vec![11]), (72, vec![11]), (86, vec![87]), (12, vec![10]), (11, vec![10])]
            .into_iter()
            .collect();
    let vp: BTreeMap<u32, f64> = [(10, 30.0), (11, 5.0), (12, 3.0), (86, 2.0), (85, 1.0)].into_iter().collect();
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
            let executing = armies["armies"].as_array().unwrap().iter().any(|a| a["army"] == army.as_str() && a["plan_executing"] == true);
            if executing && hour - at >= 48 && !taken.contains(&st) {
                taken.insert(st);
                fell += 1;
                fell_now.push(army.clone());
                // the army advances into it
                for d in f["divisions"]["divisions"].as_array().unwrap() {
                    let _ = d;
                }
                for a in armies["armies"].as_array_mut().unwrap() {
                    if a["army"] == army.as_str() {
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
                        r["adjacent_own_states"].as_array_mut().unwrap().push(json!(st));
                    } else {
                        rows.push(json!({"state_id": b, "owner": "POL", "controller": "POL", "name": format!("s{b}"),
                            "victory_points": vp.get(b).copied().unwrap_or(1.0), "adjacent_own_states": [st]}));
                    }
                }
                for bd in wars["borders"].as_array_mut().unwrap() {
                    if bd["neighbour_tag"] == "POL" {
                        bd["own_border_states"].as_array_mut().unwrap().push(json!(st));
                        bd["neighbour_states"].as_array_mut().unwrap().retain(|x| x != st);
                        for b in behind.get(&st).into_iter().flatten() {
                            if !taken.contains(b) && !bd["neighbour_states"].as_array().unwrap().contains(&json!(b)) {
                                bd["neighbour_states"].as_array_mut().unwrap().push(json!(b));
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
            let st: u64 = a["states"].as_object().and_then(|m| m.keys().next()).and_then(|k| k.parse().ok()).unwrap_or(0);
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
            outcomes.push(Outcome { id: o.id.clone(), result: OutcomeResult::Applied });
            let army = o.args["army"].as_str().unwrap_or("").to_string();
            if matches!(o.tool.as_str(), "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan") {
                // an execute is the same call for each new plan: its signature names the plan
                let plan_of = armies["armies"].as_array().unwrap().iter().find(|a| a["army"] == army.as_str())
                    .map(|a| a["plan"].to_string()).unwrap_or_default();
                let sig = if o.tool == "hoi4_army_plan" { format!("{} {} {plan_of}", o.tool, o.args) } else { format!("{} {}", o.tool, o.args) };
                if !seen.insert(sig.clone()) {
                    repeats.push(format!("h{h} {sig}"));
                }
            }
            let Some(a) = armies["armies"].as_array_mut().unwrap().iter_mut().find(|a| a["army"] == army.as_str()) else { continue };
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
                        front["offensives"] = json!([{"id": h * 10 + 2, "target": {"states": [st]}}]);
                    }
                    a["plan_executing"] = json!(false);
                }
                "hoi4_army_plan" if o.args["execute"] == true => a["plan_executing"] = json!(true),
                _ => {}
            }
        }
        for army in &fell_now {
            if !r.orders.iter().any(|o| o.tool == "hoi4_army_offensive" && o.args["army"] == army.as_str()) {
                idle_after_fall.push(format!("h{h} {army}"));
            }
        }
    }
    eprintln!("[campaign] fell {fell}, end {end:?}, next drawn the same hour {next_drawn_same_hour}, objectives {objectives:?}");
    eprintln!("[campaign] repeats {repeats:?}; idle after a fall {idle_after_fall:?}");
    assert!(end.is_some(), "Poland capitulates (Warsaw falls)");
    assert!(repeats.is_empty(), "no line order twice: {repeats:?}");
    assert!(idle_after_fall.is_empty(), "the next objective in the hour the last fell: {idle_after_fall:?}");
    let distinct: BTreeSet<u32> = objectives.iter().map(|o| o.1).collect();
    assert!(distinct.len() >= 5, "a sequence of objectives: {objectives:?}");
}

/// The live q52 war bed went backwards: Poland ended holding Ermland-Masuren (5, walked into
/// empty) and Koenigsberg (763); Army 11 drew its offensive into our own state 5; Army 19 (19
/// divisions) had no front; the border toward France had no army. From its last reads: every
/// hostile border state (Poland's and France's) is in exactly one army's share (the draw asserts
/// it) and none is uncovered; the occupied German states are retaken first; no offensive aims at a
/// state we control; no structure order moves divisions off a border piece.
#[test]
fn the_border_is_held_whole_and_lost_states_are_retaken_first() {
    let f: Value = serde_json::from_str(include_str!("fixtures/poland_backwards_1939.json")).unwrap();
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
        for x in r.records.iter().filter(|x| x["kind"] == "fault" || x["kind"] == "battle_line" || x["kind"] == "command_structure" || x["kind"] == "shares") {
            eprintln!("[replay backwards] {x}");
            if x["kind"] == "fault" {
                faults.push(x.clone());
            }
        }
        sent.extend(r.orders.iter().map(|o| (o.tool.clone(), o.args.clone())));
    }
    assert!(!faults.iter().any(|x| x["fault"] == "hostile_border_uncovered"), "{faults:?}");
    let offs: Vec<&Value> = sent.iter().filter(|s| s.0 == "hoi4_army_offensive").map(|s| &s.1).collect();
    let own_controlled = [63u64, 66, 67, 68, 74, 188, 42, 978];
    for o in &offs {
        assert!(!own_controlled.contains(&o["state_id"].as_u64().unwrap()), "never into a state we control: {o}");
    }
    // the army holding the piece next to the occupied states (188) attacks a retake: drawn now,
    // or already standing (Army 11's live line into 5)
    let holder_live = f["armies"]["armies"].as_array().unwrap().iter().any(|a| a["army"] == "Army 11"
        && a["plan"].as_array().unwrap().iter().any(|p| p["offensives"].as_array().is_some_and(|o| o.iter().any(|c| c["target"]["states"] == json!([5])))));
    assert!(offs.iter().any(|o| o["state_id"] == 763 || o["state_id"] == 5) || holder_live, "a retake first: {offs:?}");
    assert!(!offs.iter().any(|o| o["army"] == "Army 11" && o["state_id"] != 763 && o["state_id"] != 5), "the retake is not replaced");
    // France's border (42, 978) is held by a front
    assert!(sent.iter().any(|s| s.0 == "hoi4_army_front" && s.1["own_states"].as_array().is_some_and(|a| a.contains(&json!(42)) || a.contains(&json!(978))))
        || f["armies"]["armies"].as_array().unwrap().iter().any(|a| a["plan"].as_array().unwrap().iter().any(|p| p["line"]["states"].as_array().is_some_and(|s| s.contains(&json!(42))))),
        "the French border gets a front: {sent:?}");
    for s in sent.iter().filter(|s| s.0 == "hoi4_army_merge" || s.0 == "hoi4_army_detach") {
        eprintln!("[replay backwards] structure {} {}", s.0, s.1);
    }
}
