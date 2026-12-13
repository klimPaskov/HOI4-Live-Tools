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
    assert!(filled >= 15, "the remnant gets weight: {filled}");
}
