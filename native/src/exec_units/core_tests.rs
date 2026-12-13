//! The unit lane through the executor core (exec_loop::Core) against a fake game server: the
//! snapshot answers from a queue, the extra reads from a map, `hoi4_orders` applies everything.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::core_lane::UnitsCoreLane;
use super::synth;
use crate::error::{Error, Result};
use crate::exec_loop::Core;
use crate::plan_run::{GameHour, Tools};

struct Game {
    hour: RefCell<(GameHour, Value)>,
    replies: RefCell<BTreeMap<String, Value>>,
    calls: RefCell<Vec<(String, Value)>>,
}

impl Tools for Game {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls.borrow_mut().push((name.into(), args.clone()));
        if name == "hoi4_snapshot" {
            let (h, secs) = self.hour.borrow().clone();
            let mut sections = json!({});
            for (k, v) in secs.as_object().unwrap() {
                sections[k] = json!({"counter": h, "changed": true, "body": v});
            }
            return Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": sections}));
        }
        if name == "hoi4_orders" {
            let results: Vec<Value> = args["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| json!({"id": o["id"], "tool": o["tool"], "result": "applied"}))
                .collect();
            return Ok(json!({"posted": results.len(), "results": results}));
        }
        self.replies.borrow().get(name).cloned().ok_or_else(|| Error::new("unknown_tool", name))
    }
}

impl Game {
    fn new(hour: GameHour, sections: Value, replies: Vec<(&str, Value)>) -> Game {
        Game {
            hour: RefCell::new((hour, sections)),
            replies: RefCell::new(replies.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
            calls: RefCell::new(Vec::new()),
        }
    }
    fn batches(&self) -> Vec<Value> {
        self.calls.borrow().iter().filter(|(n, _)| n == "hoi4_orders").map(|(_, a)| a.clone()).collect()
    }
}

fn fixture(name: &str) -> (Value, Value) {
    let f: Value = serde_json::from_str(include_str!("fixtures/declaration_1940.json")).unwrap();
    let m = f["moments"][name].clone();
    let sections = json!({"clock": {"player": m["player"], "speed": 5, "paused": false},
        "armies": m["armies"], "wars": m["wars"]});
    (sections, m["supply"].clone())
}

/// A recorded 1936 Germany run at 1940.06.15.09: four days before the Poland declaration, the French border (Poland's
/// guarantor) empty. The refused declaration wrote intent:guard:FRA. Through the core: the units
/// lane owns the guard (the core's stop-gap sends nothing), publishes the French border as not
/// held (the declaration rule's input: units:coverage:FRA, mirrored to units:missing:FRA), and
/// sends divisions to it in the same hour. Once divisions stand there the border reads held.
#[test]
fn poland_hour_the_western_border_is_covered_before_the_declaration_is_allowed() {
    let (sections, supply) = fixture("1940.06.15.09");
    // the province graph the game answers (here only the French border: own states 42 and 978,
    // French state 28; two provinces each, the contact pairs adjacent)
    let graph = json!({"provinces": [
        {"province": 4201, "state_id": 42, "terrain": "plains", "neighbours": [4202, 2801]},
        {"province": 4202, "state_id": 42, "terrain": "forest", "neighbours": [4201, 9781, 2802]},
        {"province": 9781, "state_id": 978, "terrain": "hills", "neighbours": [4202, 9782, 2802]},
        {"province": 9782, "state_id": 978, "terrain": "plains", "neighbours": [9781]},
        {"province": 2801, "state_id": 28, "terrain": "plains", "neighbours": [4201, 2802]},
        {"province": 2802, "state_id": 28, "terrain": "forest", "neighbours": [4202, 9781, 2801]}]});
    let game = Game::new(1_000, sections.clone(), vec![("hoi4_supply", supply.clone()), ("hoi4_province_graph", graph)]);
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    core.mem.insert("intent:guard:FRA".into(), json!(990));
    let rep = core.hour(&game, &json!({}), "L").unwrap().expect("a new hour");
    assert!(rep.lanes_run.contains(&"units"));
    let fra = core.mem.get("units:coverage:FRA").cloned().expect("coverage published");
    assert!(fra["missing"].as_i64().unwrap() > 0, "{fra}");
    assert_eq!(fra["held"], false);
    // the core's stop-gap stood down: no core guard order
    let batches = game.batches();
    assert_eq!(batches.len(), 1, "one batch in the hour");
    let orders = batches[0]["orders"].as_array().unwrap().clone();
    assert!(orders.iter().all(|o| !o["id"].as_str().unwrap_or("").starts_with("guard:")));
    // divisions go west: some order of the hour names a French border state
    let west: Vec<&Value> = orders
        .iter()
        .filter(|o| o["tool"] == "hoi4_army_move" && [4201, 4202, 9781, 9782].contains(&o["args"]["province_id"].as_i64().unwrap_or(0)))
        .collect();
    assert!(!west.is_empty(), "{orders:?}");

    // the divisions arrived: enough of them stand in the French border states
    let sections2 = sections.clone();
    let mut supply2 = supply.clone();
    let need: i64 = fra["segments"].as_array().unwrap().iter().map(|s| s[3].as_i64().unwrap()).max().unwrap_or(1);
    let rows = supply2["divisions"].as_array_mut().unwrap();
    for (i, r) in rows.iter_mut().enumerate() {
        if (i as i64) < 2 * need + 2 {
            let s = if i % 2 == 0 { 42 } else { 978 };
            r["state_id"] = json!(s);
        }
    }
    *game.hour.borrow_mut() = (1_001, sections2);
    game.replies.borrow_mut().insert("hoi4_supply".into(), supply2);
    core.hour(&game, &json!({}), "L").unwrap().expect("the next hour");
    let fra2 = core.mem.get("units:coverage:FRA").cloned().unwrap();
    assert_eq!(fra2["missing"], 0, "{fra2}");
    assert_eq!(fra2["held"], true);
}

/// One hour of a 300-division war through the core: one batch, nothing repeated the next hour.
#[test]
fn an_hour_with_300_divisions_goes_out_as_one_batch() {
    let pic = synth::line_picture(25, 300, 3.0);
    let body = |n: &str| pic.body(n).cloned().unwrap_or(Value::Null);
    let mut sections = json!({});
    for (k, _) in pic.sections.iter() {
        sections[k] = body(k);
    }
    sections["clock"] = json!({"player": synth::PLAYER, "speed": 5, "paused": false});
    let supply = pic.extra_of("hoi4_supply").next().cloned().unwrap();
    let graph = pic.extra_of("hoi4_province_graph").next().cloned().unwrap();
    let game = Game::new(2_000, sections.clone(), vec![("hoi4_supply", supply), ("hoi4_province_graph", graph)]);
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let t = std::time::Instant::now();
    let rep = core.hour(&game, &json!({}), "L").unwrap().expect("a new hour");
    let ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!("[units-core] 300 divisions: {} orders in {} batch(es), {ms:.1} ms (debug build), deferred {}, refused {}",
        rep.sent, game.batches().len(), rep.deferred, rep.refused);
    assert!(rep.sent > 0);
    assert_eq!(game.batches().len(), 1);
    // the next hour, the same picture: the lane repeats nothing
    *game.hour.borrow_mut() = (2_001, sections);
    let rep2 = core.hour(&game, &json!({}), "L").unwrap().expect("the next hour");
    let first: Vec<Value> = game.batches()[0]["orders"].as_array().unwrap().iter().map(|o| json!([o["tool"], o["args"]])).collect();
    if let Some(b) = game.batches().get(1) {
        for o in b["orders"].as_array().unwrap() {
            assert!(!first.contains(&json!([o["tool"], o["args"]])), "repeated {o}");
        }
    }
    let _ = rep2;
}

/// The first hour on a start the lane has never seen (the game's own start, or a clean start with
/// a situation built by console): no memory, no layout from a plan, the order of battle as the
/// game made it: one army far over its general's limit, a few small armies, no army group, most
/// divisions outside every army. The lane builds the command structure itself in that hour:
/// unassigned divisions are folded into armies, the over-limit army spills, the armies are
/// grouped, and the line gets holders, all in one batch.
#[test]
fn first_hour_on_a_start_the_lane_has_never_seen_builds_the_command_structure() {
    let pic = synth::line_picture(10, 200, 3.0);
    let body = |n: &str| pic.body(n).cloned().unwrap_or(Value::Null);
    let mut rows = pic.extra_of("hoi4_supply").next().cloned().unwrap();
    let ids: Vec<(String, Value)> = rows["divisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["id"].as_str().unwrap().to_string(), r["state_id"].clone()))
        .collect();
    // the game's own order of battle: 40 in one army (limit 24), 3 armies of 4, the rest unassigned
    let mut armies = vec![json!({"army": "Army 1", "army_group": null, "commander": "A", "division_limit": 24,
        "divisions": ids[..40].iter().map(|d| d.0.clone()).collect::<Vec<_>>(), "plan": []})];
    for k in 0..3 {
        let part = &ids[40 + 4 * k..44 + 4 * k];
        armies.push(json!({"army": format!("Army {}", k + 2), "army_group": null, "commander": format!("B{k}"),
            "division_limit": 24, "divisions": part.iter().map(|d| d.0.clone()).collect::<Vec<_>>(), "plan": []}));
    }
    let unassigned: Vec<String> = ids[52..].iter().map(|d| d.0.clone()).collect();
    for r in rows["divisions"].as_array_mut().unwrap() {
        let i = ids.iter().position(|d| d.0 == r["id"].as_str().unwrap()).unwrap();
        r["army"] = match i {
            0..=39 => json!("Army 1"),
            40..=51 => json!(format!("Army {}", (i - 40) / 4 + 2)),
            _ => Value::Null,
        };
    }
    let mut sections = json!({"wars": body("wars"), "battles": body("battles"),
        "armies": {"armies": armies, "army_groups": [], "unassigned": unassigned}});
    sections["clock"] = json!({"player": synth::PLAYER, "speed": 5, "paused": false});
    let graph = pic.extra_of("hoi4_province_graph").next().cloned().unwrap();
    let game = Game::new(3_000, sections, vec![("hoi4_supply", rows), ("hoi4_province_graph", graph)]);
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let rep = core.hour(&game, &json!({}), "L").unwrap().expect("a new hour");
    let batches = game.batches();
    assert_eq!(batches.len(), 1);
    let orders = batches[0]["orders"].as_array().unwrap().clone();
    let tools: Vec<&str> = orders.iter().filter_map(|o| o["tool"].as_str()).collect();
    eprintln!("[units-core] unseen start: {} orders {:?}", rep.sent, {
        let mut t = tools.clone();
        t.sort_unstable();
        t.dedup();
        t
    });
    assert!(tools.contains(&"hoi4_army_assign"), "unassigned divisions folded into armies: {tools:?}");
    assert!(tools.contains(&"hoi4_army_detach"), "the over-limit army spills: {tools:?}");
    assert!(tools.contains(&"hoi4_army_group_create"), "armies grouped: {tools:?}");
    assert!(tools.iter().any(|t| *t == "hoi4_army_move" || *t == "hoi4_army_front"), "the line gets holders: {tools:?}");
    // no order names an army the game does not have
    let known: Vec<String> = (1..=4).map(|k| format!("Army {k}")).collect();
    for o in &orders {
        for k in ["army", "source", "target", "into"] {
            if let Some(a) = o["args"][k].as_str() {
                assert!(known.iter().any(|n| n == a), "{o}");
            }
        }
    }
}
