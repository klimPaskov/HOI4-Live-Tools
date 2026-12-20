//! The unit lane through the executor core (exec_loop::Core) against a fake game server: the
//! snapshot answers from a queue, the extra reads from a map, `hoi4_orders` applies everything.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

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
        self.replies
            .borrow()
            .get(name)
            .cloned()
            .ok_or_else(|| Error::new("unknown_tool", name))
    }
}

impl Game {
    fn new(hour: GameHour, sections: Value, replies: Vec<(&str, Value)>) -> Game {
        Game {
            hour: RefCell::new((hour, sections)),
            replies: RefCell::new(
                replies
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            calls: RefCell::new(Vec::new()),
        }
    }
    fn batches(&self) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_orders")
            .map(|(_, a)| a.clone())
            .collect()
    }
}

fn fixture(name: &str) -> (Value, Value) {
    let f: Value = serde_json::from_str(include_str!("fixtures/declaration_1940.json")).unwrap();
    let m = f["moments"][name].clone();
    let sections = json!({"clock": {"player": m["player"], "speed": 4, "paused": false},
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
    let game = Game::new(
        1_000,
        sections.clone(),
        vec![
            ("hoi4_supply", supply.clone()),
            ("hoi4_province_graph", graph),
        ],
    );
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    core.mem.insert("intent:guard:FRA".into(), json!(990));
    let rep = core
        .hour(&game, &json!({}), "L")
        .unwrap()
        .expect("a new hour");
    assert!(rep.lanes_run.contains(&"units"));
    let fra = core
        .mem
        .get("units:coverage:FRA")
        .cloned()
        .expect("coverage published");
    assert!(fra["missing"].as_i64().unwrap() > 0, "{fra}");
    assert_eq!(fra["held"], false);
    // the core's stop-gap stood down: no core guard order
    let batches = game.batches();
    assert_eq!(batches.len(), 1, "one batch in the hour");
    let orders = batches[0]["orders"].as_array().unwrap().clone();
    assert!(orders
        .iter()
        .all(|o| !o["id"].as_str().unwrap_or("").starts_with("guard:")));
    // divisions go west: some order of the hour names a French border state
    let west: Vec<&Value> = orders
        .iter()
        .filter(|o| {
            o["tool"] == "hoi4_army_move"
                && [4201, 4202, 9781, 9782]
                    .contains(&o["args"]["province_id"].as_i64().unwrap_or(0))
        })
        .collect();
    assert!(!west.is_empty(), "{orders:?}");

    // the divisions arrived: enough of them stand in the French border states
    let sections2 = sections.clone();
    let mut supply2 = supply.clone();
    let need: i64 = fra["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s[3].as_i64().unwrap())
        .max()
        .unwrap_or(1);
    let rows = supply2["divisions"].as_array_mut().unwrap();
    for (i, r) in rows.iter_mut().enumerate() {
        if (i as i64) < 2 * need + 2 {
            let s = if i % 2 == 0 { 42 } else { 978 };
            r["state_id"] = json!(s);
        }
    }
    *game.hour.borrow_mut() = (1_001, sections2);
    game.replies
        .borrow_mut()
        .insert("hoi4_supply".into(), supply2);
    core.hour(&game, &json!({}), "L")
        .unwrap()
        .expect("the next hour");
    let fra2 = core.mem.get("units:coverage:FRA").cloned().unwrap();
    assert_eq!(fra2["missing"], 0, "{fra2}");
    assert_eq!(fra2["held"], true);
}

/// One hour of a 300-division war through the core: one batch, nothing repeated the next hour.
#[test]
fn an_hour_with_300_divisions_goes_out_as_one_batch() {
    let pic = synth::line_picture_against(25, 300, 3.0, "ENE");
    let body = |n: &str| pic.body(n).cloned().unwrap_or(Value::Null);
    let mut sections = json!({});
    for k in pic.sections.keys() {
        sections[k] = body(k);
    }
    sections["clock"] = json!({"player": synth::PLAYER, "speed": 4, "paused": false});
    let supply = pic.extra_of("hoi4_supply").next().cloned().unwrap();
    let graph = pic.extra_of("hoi4_province_graph").next().cloned().unwrap();
    let game = Game::new(
        2_000,
        sections.clone(),
        vec![("hoi4_supply", supply), ("hoi4_province_graph", graph)],
    );
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let t = std::time::Instant::now();
    let rep = core
        .hour(&game, &json!({}), "L")
        .unwrap()
        .expect("a new hour");
    let ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!("[units-core] 300 divisions: {} orders in {} batch(es), {ms:.1} ms (debug build), deferred {}, refused {}",
        rep.sent, game.batches().len(), rep.deferred, rep.refused);
    assert!(rep.sent > 0);
    assert_eq!(game.batches().len(), 1);
    // the next hour, the same picture: the lane repeats nothing
    *game.hour.borrow_mut() = (2_001, sections);
    let rep2 = core
        .hour(&game, &json!({}), "L")
        .unwrap()
        .expect("the next hour");
    let first: Vec<Value> = game.batches()[0]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| json!([o["tool"], o["args"]]))
        .collect();
    if let Some(b) = game.batches().get(1) {
        for o in b["orders"].as_array().unwrap() {
            assert!(
                !first.contains(&json!([o["tool"], o["args"]])),
                "repeated {o}"
            );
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
    let pic = synth::line_picture_against(10, 200, 3.0, "ENE");
    let body = |n: &str| pic.body(n).cloned().unwrap_or(Value::Null);
    let mut rows = pic.extra_of("hoi4_supply").next().cloned().unwrap();
    let ids: Vec<(String, Value)> = rows["divisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["id"].as_str().unwrap().to_string(), r["state_id"].clone()))
        .collect();
    // the game's own order of battle: 40 in one army (limit 24), 3 armies of 4, the rest unassigned
    let mut armies = vec![
        json!({"army": "Army 1", "army_group": null, "commander": "A", "division_limit": 24,
        "divisions": ids[..40].iter().map(|d| d.0.clone()).collect::<Vec<_>>(), "plan": []}),
    ];
    for k in 0..3 {
        let part = &ids[40 + 4 * k..44 + 4 * k];
        armies.push(json!({"army": format!("Army {}", k + 2), "army_group": null, "commander": format!("B{k}"),
            "division_limit": 24, "divisions": part.iter().map(|d| d.0.clone()).collect::<Vec<_>>(), "plan": []}));
    }
    let unassigned: Vec<String> = ids[52..].iter().map(|d| d.0.clone()).collect();
    for r in rows["divisions"].as_array_mut().unwrap() {
        let i = ids
            .iter()
            .position(|d| d.0 == r["id"].as_str().unwrap())
            .unwrap();
        r["army"] = match i {
            0..=39 => json!("Army 1"),
            40..=51 => json!(format!("Army {}", (i - 40) / 4 + 2)),
            _ => Value::Null,
        };
    }
    let mut sections = json!({"wars": body("wars"), "battles": body("battles"),
        "armies": {"armies": armies, "army_groups": [], "unassigned": unassigned}});
    sections["clock"] = json!({"player": synth::PLAYER, "speed": 4, "paused": false});
    let graph = pic.extra_of("hoi4_province_graph").next().cloned().unwrap();
    let game = Game::new(
        3_000,
        sections,
        vec![("hoi4_supply", rows), ("hoi4_province_graph", graph)],
    );
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let rep = core
        .hour(&game, &json!({}), "L")
        .unwrap()
        .expect("a new hour");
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
    // folded into an army with room, or (beside the over-limit army) into a new army: never
    // assigned to the full one (layout::divisions_beside_a_full_army_never_fold_into_it)
    assert!(
        tools.contains(&"hoi4_army_assign") || tools.contains(&"hoi4_army_create"),
        "unassigned divisions folded into armies: {tools:?}"
    );
    // the group forms first (it has priority over reshaping its armies): the group in this hour,
    // the over-limit army's spill on a later pass
    assert!(
        tools.contains(&"hoi4_army_group_create"),
        "armies grouped first: {tools:?}"
    );
    // the group names the armies as they will stand: in the hour the structure reshapes them it
    // waits for the read that shows the reshaping (a live bed: a group of an army merged in the
    // same pass was refused army_unknown); a group in this hour names no reshaped army
    let reshaped: Vec<&str> = orders
        .iter()
        .filter(|o| o["tool"] == "hoi4_army_merge" || o["tool"] == "hoi4_army_detach")
        .flat_map(|o| ["army", "source", "target", "into"].map(|k| o["args"][k].as_str()))
        .flatten()
        .collect();
    for o in orders
        .iter()
        .filter(|o| o["tool"] == "hoi4_army_group_create")
    {
        assert!(
            o["args"]["armies"]
                .as_array()
                .unwrap()
                .iter()
                .all(|a| !reshaped.contains(&a.as_str().unwrap())),
            "{o}"
        );
    }
    // the line's holders: in the first hour, or in the next when the structure reshapes the
    // armies first (a merged or filled army gets its orders once the reshaping is sent)
    game.hour.borrow_mut().0 += 1;
    let _ = core.hour(&game, &json!({}), "L").unwrap();
    let second: Vec<String> = game
        .batches()
        .iter()
        .skip(1)
        .flat_map(|b| b["orders"].as_array().cloned().unwrap_or_default())
        .filter_map(|o| o["tool"].as_str().map(str::to_string))
        .collect();
    assert!(
        tools
            .iter()
            .any(|t| *t == "hoi4_army_move" || *t == "hoi4_army_front")
            || second
                .iter()
                .any(|t| t == "hoi4_army_move" || t == "hoi4_army_front"),
        "the line gets holders: {tools:?} then {second:?}"
    );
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

/// A fake game holding the clean 1939 start's own order of battle, answering as the server does:
/// `hoi4_orders` runs only the kinds with an in-process route and refuses the rest `ui_route_only`;
/// a batch order answers `pending` and its verdict comes in the next snapshot's `orders` section
/// (delivered once); an order sent alone answers with its receipt. `hoi4_army_create` makes an
/// army of the unassigned divisions in the state; `hoi4_army_merge` folds one army into another.
struct StartGame {
    hour: RefCell<GameHour>,
    player: String,
    wars: Value,
    /// army name -> division ids
    armies: RefCell<BTreeMap<String, Vec<String>>>,
    /// division id -> state
    state_of: BTreeMap<String, u64>,
    /// division id -> army (None: unassigned)
    army_of: RefCell<BTreeMap<String, Option<String>>>,
    /// verdicts waiting for the next snapshot
    verdicts: RefCell<Vec<Value>>,
    calls: RefCell<Vec<(String, Value)>>,
    batch_kinds: Vec<&'static str>,
    /// army -> its army group (a group's marshal limit is 5 armies)
    group_of: RefCell<BTreeMap<String, String>>,
}

impl StartGame {
    fn from_fixture() -> StartGame {
        let f: Value =
            serde_json::from_str(include_str!("fixtures/clean_start_1939.json")).unwrap();
        let mut state_of = BTreeMap::new();
        let mut army_of = BTreeMap::new();
        for r in f["divisions"]["divisions"].as_array().unwrap() {
            let id = r["id"].as_str().unwrap().to_string();
            state_of.insert(id.clone(), r["state"].as_u64().unwrap());
            army_of.insert(id, None);
        }
        StartGame {
            hour: RefCell::new(60_791_051),
            player: f["player"].as_str().unwrap().to_string(),
            wars: f["wars"].clone(),
            armies: RefCell::new(BTreeMap::new()),
            state_of,
            army_of: RefCell::new(army_of),
            verdicts: RefCell::new(Vec::new()),
            calls: RefCell::new(Vec::new()),
            group_of: RefCell::new(BTreeMap::new()),
            // the in-process kinds of the batch (image_route BATCH_ORDERS, the ones this lane uses)
            batch_kinds: vec![
                "hoi4_army_move",
                "hoi4_army_front",
                "hoi4_army_detach",
                "hoi4_army_plan",
                "hoi4_army_merge",
                "hoi4_army_group_create",
                "hoi4_army_commander",
                "hoi4_naval_invasion",
            ],
        }
    }

    fn sections(&self) -> Value {
        let armies = self.armies.borrow();
        let army_of = self.army_of.borrow();
        let group_of = self.group_of.borrow();
        let rows: Vec<Value> = self
            .state_of
            .iter()
            .map(|(d, s)| {
                json!({"id": d, "army": army_of[d], "state": s, "province": null, "strength": 1.0,
                "organisation_ratio": 1.0, "supply_percent": 100.0, "combat": null})
            })
            .collect();
        let list: Vec<Value> = armies
            .iter()
            .map(|(name, divs)| {
                let mut states = serde_json::Map::new();
                for d in divs {
                    let k = self.state_of[d].to_string();
                    let n = states.get(&k).and_then(Value::as_u64).unwrap_or(0);
                    states.insert(k, json!(n + 1));
                }
                json!({"army": name, "army_group": group_of.get(name), "commander": null, "division_limit": 24, "divisions": divs,
                    "states": states, "plan": []})
            })
            .collect();
        let unassigned: Vec<&String> = army_of
            .iter()
            .filter(|(_, a)| a.is_none())
            .map(|(d, _)| d)
            .collect();
        json!({"clock": {"player": self.player, "speed": 4, "paused": false},
            "armies": {"armies": list, "army_groups": group_of.values().collect::<BTreeSet<_>>().into_iter()
                .map(|g| json!({"army_group": g, "army_limit": 5, "field_marshal": null, "plan": []})).collect::<Vec<_>>(),
                "unassigned": unassigned},
            "wars": self.wars, "battles": {"list": []}, "divisions": {"divisions": rows},
            "orders": {"verdicts": std::mem::take(&mut *self.verdicts.borrow_mut())}})
    }

    /// Runs one order on the model; the receipt status.
    fn apply(&self, tool: &str, args: &Value) -> &'static str {
        match tool {
            "hoi4_army_create" => {
                let s = args["state_id"].as_u64().unwrap();
                let mut army_of = self.army_of.borrow_mut();
                let here: Vec<String> = army_of
                    .iter()
                    .filter(|(d, a)| a.is_none() && self.state_of[*d] == s)
                    .map(|(d, _)| d.clone())
                    .collect();
                if here.is_empty() {
                    return "NotApplied";
                }
                let mut armies = self.armies.borrow_mut();
                let name = format!("Army {}", armies.len() + 1);
                for d in &here {
                    army_of.insert(d.clone(), Some(name.clone()));
                }
                armies.insert(name, here);
                "Verified"
            }
            "hoi4_army_assign" => {
                // the state's unassigned divisions into the named army (by command, wherever it stands)
                let (Some(s), Some(into)) = (args["state_id"].as_u64(), args["army"].as_str())
                else {
                    return "NotApplied";
                };
                let mut army_of = self.army_of.borrow_mut();
                let mut armies = self.armies.borrow_mut();
                let Some(dst) = armies.get_mut(into) else {
                    return "NotApplied";
                };
                let here: Vec<String> = army_of
                    .iter()
                    .filter(|(d, a)| a.is_none() && self.state_of[*d] == s)
                    .map(|(d, _)| d.clone())
                    .collect();
                if here.is_empty() {
                    return "NotApplied";
                }
                for d in &here {
                    army_of.insert(d.clone(), Some(into.to_string()));
                }
                dst.extend(here);
                "Verified"
            }
            "hoi4_army_detach" => {
                let (Some(from), Some(into)) = (args["army"].as_str(), args["into"].as_str())
                else {
                    return "NotApplied";
                };
                let ids: Vec<String> = args["divisions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|d| d.as_str().unwrap().to_string())
                    .collect();
                let mut armies = self.armies.borrow_mut();
                if !armies.contains_key(into) {
                    return "NotApplied";
                }
                let Some(src) = armies.get_mut(from) else {
                    return "NotApplied";
                };
                src.retain(|d| !ids.contains(d));
                armies.get_mut(into).unwrap().extend(ids.iter().cloned());
                let mut army_of = self.army_of.borrow_mut();
                for d in &ids {
                    army_of.insert(d.clone(), Some(into.to_string()));
                }
                "Verified"
            }
            "hoi4_army_group_create" => {
                let names: Vec<String> = args["armies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_string())
                    .collect();
                let mut g = self.group_of.borrow_mut();
                let name = match args["group"].as_str() {
                    Some(x) => x.to_string(),
                    None => format!(
                        "Army Group {}",
                        g.values().collect::<BTreeSet<_>>().len() + 1
                    ),
                };
                for a in names {
                    g.insert(a, name.clone());
                }
                "Verified"
            }
            "hoi4_army_merge" => {
                let (Some(from), Some(into)) = (args["source"].as_str(), args["target"].as_str())
                else {
                    return "NotApplied";
                };
                let mut armies = self.armies.borrow_mut();
                let Some(divs) = armies.remove(from) else {
                    return "NotApplied";
                };
                let mut army_of = self.army_of.borrow_mut();
                for d in &divs {
                    army_of.insert(d.clone(), Some(into.to_string()));
                }
                armies.entry(into.to_string()).or_default().extend(divs);
                self.group_of.borrow_mut().remove(from);
                "Verified"
            }
            _ => "Verified",
        }
    }

    fn sent(&self, tool: &str) -> Vec<Value> {
        let mut out = Vec::new();
        for (n, a) in self.calls.borrow().iter() {
            if n == tool {
                out.push(a.clone());
            }
            // in a batch only the kinds with an in-process route reach the game
            if n == "hoi4_orders" && self.batch_kinds.contains(&tool) {
                out.extend(
                    a["orders"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|o| o["tool"] == tool)
                        .map(|o| o["args"].clone()),
                );
            }
        }
        out
    }
}

impl Tools for StartGame {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls.borrow_mut().push((name.into(), args.clone()));
        let h = *self.hour.borrow();
        match name {
            "hoi4_snapshot" => {
                let secs = self.sections();
                let mut sections = json!({});
                for (k, v) in secs.as_object().unwrap() {
                    sections[k] = json!({"counter": h, "changed": true, "body": v});
                }
                Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": sections}))
            }
            "hoi4_orders" => {
                let mut results = Vec::new();
                for o in args["orders"].as_array().unwrap() {
                    let tool = o["tool"].as_str().unwrap();
                    if !self.batch_kinds.contains(&tool) {
                        results.push(json!({"id": o["id"], "tool": tool, "result": "refused", "code": "ui_route_only"}));
                        continue;
                    }
                    let status = self.apply(tool, &o["args"]);
                    let result = if status == "Verified" {
                        "applied"
                    } else {
                        "refused"
                    };
                    // posted now, judged on the next snapshot
                    self.verdicts.borrow_mut().push(json!({"id": o["id"], "tool": tool, "result": result,
                        "code": if result == "refused" { json!("action_not_applied") } else { Value::Null }}));
                    results.push(json!({"id": o["id"], "tool": tool, "result": "pending"}));
                }
                Ok(json!({"posted": results.len(), "results": results}))
            }
            "hoi4_army_create" | "hoi4_army_assign" | "hoi4_army_fallback" => {
                assert!(
                    args["lease_token"].is_string() && args["request_id"].is_string(),
                    "sent alone with lease and request id"
                );
                Ok(json!({"status": self.apply(name, args)}))
            }
            _ => Err(Error::new("unknown_tool", name)),
        }
    }
}

/// The live 1939 bed's first hours as a regression scenario (from its saved records: the clean
/// start's own armies and wars reads). On the game's own start (no army, 122 divisions in 22 states,
/// all unassigned) the lane creates only the armies the layout lacks, the rest join them, each order once; the orders without an
/// in-process batch route go alone in the same hour with a receipt each; the core judges every
/// order (verdicts from the snapshot's orders section), no fault is raised, and the command
/// structure follows from the armies the game made.
#[test]
fn the_clean_1939_start_creates_armies_once_and_every_order_is_judged() {
    let game = StartGame::from_fixture();
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let plan = json!({});
    let mut reports = Vec::new();
    for k in 0..72 {
        *game.hour.borrow_mut() = 60_791_051 + k;
        let rep = core.hour(&game, &plan, "L").unwrap().expect("a new hour");
        eprintln!("[units-core 1939 start] {}", rep.json());
        assert!(rep.faults.is_empty(), "hour {k}: {:?}", rep.faults);
        assert_eq!(rep.unreceipted, 0);
        reports.push(rep);
    }
    // hour one: armies only for what the layout lacks (122 divisions at 24 an army: 6), at most
    // the day's bound of creations, the biggest stacks first; the other states' divisions join
    // the standing armies by command once they stand, never a new army each
    let creates = game.sent("hoi4_army_create");
    assert!(
        creates.len() <= 6,
        "creates {} for 6 armies wanted",
        creates.len()
    );
    let states: BTreeSet<u64> = creates
        .iter()
        .map(|a| a["state_id"].as_u64().unwrap())
        .collect();
    assert_eq!(states.len(), creates.len(), "each state once");
    assert!(
        reports[0].sent <= 2,
        "the day's bound in hour one: {}",
        reports[0].sent
    );
    assert!(
        !game.sent("hoi4_army_assign").is_empty(),
        "the other states' divisions join standing armies"
    );
    // every division is in an army; no order is pending at the end; orders were judged
    assert!(game.army_of.borrow().values().all(Option::is_some));
    assert_eq!(core.pending(), 0, "every order judged");
    assert!(
        reports.iter().map(|r| r.judged).sum::<usize>() > 0,
        "batch verdicts read"
    );
    assert!(game.armies.borrow().len() <= 6);
    // A live 1939 war bed ended with 2 of 3 armies over their limit and a declaration bed with an army outside every group:
    // after three days no army is over its general's limit and every army is in a group of at
    // most five
    for (name, divs) in game.armies.borrow().iter() {
        assert!(
            divs.len() <= 24,
            "{name} holds {} at a limit of 24",
            divs.len()
        );
    }
    let group_of = game.group_of.borrow();
    let armies: Vec<String> = game
        .armies
        .borrow()
        .iter()
        .filter(|(_, d)| !d.is_empty())
        .map(|(n, _)| n.clone())
        .collect();
    assert!(
        armies.iter().all(|a| group_of.contains_key(a)),
        "every army in a group: {armies:?} {group_of:?}"
    );
    let mut per: BTreeMap<&String, usize> = BTreeMap::new();
    for a in &armies {
        *per.entry(&group_of[a]).or_default() += 1;
    }
    assert!(per.values().all(|n| *n <= 5), "{per:?}");
    // no order went twice
    for tool in ["hoi4_army_create", "hoi4_army_merge"] {
        let all: Vec<String> = game.sent(tool).iter().map(Value::to_string).collect();
        let uniq: BTreeSet<&String> = all.iter().collect();
        assert_eq!(uniq.len(), all.len(), "{tool} repeated: {all:?}");
    }
}

/// The core's invariant: an order counted as sent has a receipt; an order with none, or one that
/// two newer pictures neither judged nor showed, raises a fault row.
#[test]
fn an_order_without_a_receipt_or_a_verdict_raises_a_fault() {
    struct Mute {
        hour: RefCell<GameHour>,
        answer_rows: bool,
    }
    impl Tools for Mute {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let h = *self.hour.borrow();
            match name {
                "hoi4_snapshot" => Ok(
                    json!({"date_raw": h, "image": {"generation": h}, "sections": {
                    "clock": {"counter": h, "changed": true, "body": {"player": "P", "speed": 4}},
                    "orders": {"counter": h, "changed": true, "body": {"verdicts": []}}}}),
                ),
                "hoi4_orders" => {
                    let rows: Vec<Value> = if self.answer_rows {
                        args["orders"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|o| json!({"id": o["id"], "result": "pending"}))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    Ok(json!({"posted": 0, "results": rows}))
                }
                _ => Err(Error::new("unknown_tool", name)),
            }
        }
    }
    struct One;
    impl crate::exec_core::Lane for One {
        fn name(&self) -> &'static str {
            "units"
        }
        fn sections(&self) -> &[&'static str] {
            &["clock"]
        }
        fn due(&self, _: &crate::exec_core::Picture, _: &dyn crate::exec_core::Memory) -> bool {
            true
        }
        fn decide(
            &mut self,
            p: &crate::exec_core::Picture,
            _: &dyn crate::exec_core::Memory,
            _: &Value,
            _: &[crate::exec_core::Outcome],
            _: &[crate::exec_core::Assumption],
        ) -> crate::exec_core::Decision {
            let mut o = crate::exec_core::Order::new(
                "units",
                format!("o{}", p.hour),
                "hoi4_army_move",
                json!({"army": "A"}),
            );
            o.objects = vec![format!("x:{}", p.hour)];
            crate::exec_core::Decision {
                orders: if p.hour == 1 { vec![o] } else { vec![] },
                ..Default::default()
            }
        }
    }
    // no result row: not counted as sent, a fault at once
    let g = Mute {
        hour: RefCell::new(1),
        answer_rows: false,
    };
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(One));
    let rep = core.hour(&g, &json!({}), "L").unwrap().unwrap();
    assert_eq!(rep.sent, 0);
    assert_eq!(rep.unreceipted, 1);
    assert!(
        rep.faults
            .iter()
            .any(|f| f.starts_with("no_receipt:hoi4_army_move")),
        "{:?}",
        rep.faults
    );
    // a receipt but never a verdict: a fault two pictures later
    let g = Mute {
        hour: RefCell::new(1),
        answer_rows: true,
    };
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(One));
    let rep = core.hour(&g, &json!({}), "L").unwrap().unwrap();
    assert_eq!(rep.sent, 1);
    assert!(rep.faults.is_empty());
    let mut faults = Vec::new();
    for h in 2..=3 {
        *g.hour.borrow_mut() = h;
        faults.extend(core.hour(&g, &json!({}), "L").unwrap().unwrap().faults);
    }
    assert!(
        faults
            .iter()
            .any(|f| f.starts_with("order_unanswered:hoi4_army_move")),
        "{faults:?}"
    );
    assert!(core
        .mem
        .contains_key("fault:order_unanswered:hoi4_army_move"));
}

/// The live 1939 Poland bed at war (14 days at war, no attack order) as a regression scenario
/// through the core: the war hour as the game read it (six fresh armies on the Polish border, no
/// front, no plan). The game model applies fronts, offensives and plan execution to the armies
/// read; verdicts come from the orders section one picture later.
struct WarGame {
    hour: RefCell<GameHour>,
    f: Value,
    armies: RefCell<Value>,
    verdicts: RefCell<Vec<Value>>,
    sent: RefCell<Vec<(GameHour, String, Value)>>,
    next_order: RefCell<i64>,
    /// the receipt is already final at the post (the live in-process tools read the game back at
    /// once: Verified at the post), so no verdict follows in a later picture
    final_receipt: bool,
    /// the game's speed (internal 0..4): the core's clock writes set it, the module's answer reads it back
    speed: RefCell<u8>,
}

impl WarGame {
    fn new() -> WarGame {
        let f: Value = serde_json::from_str(include_str!("fixtures/poland_war_1939.json")).unwrap();
        WarGame {
            hour: RefCell::new(60_791_157),
            armies: RefCell::new(f["armies"].clone()),
            f,
            verdicts: RefCell::new(Vec::new()),
            sent: RefCell::new(Vec::new()),
            next_order: RefCell::new(1),
            final_receipt: false,
            speed: RefCell::new(4),
        }
    }
    fn apply(&self, tool: &str, args: &Value) -> bool {
        let mut armies = self.armies.borrow_mut();
        // an army group's lines go into the group's plan; its execute runs every army of it
        let group = args["army"].as_str().unwrap_or("").to_string();
        if let Some(gi) = armies["army_groups"]
            .as_array()
            .and_then(|g| g.iter().position(|x| x["army_group"] == group.as_str()))
        {
            let mut n = self.next_order.borrow_mut();
            *n += 1;
            let plan = &mut armies["army_groups"][gi]["plan"];
            match tool {
                "hoi4_army_front" => plan.as_array_mut().unwrap().push(json!({"id": *n, "kind": "front", "line": {"states": args["own_states"]}, "offensives": []})),
                "hoi4_army_offensive" => {
                    let Some(front) = plan.as_array_mut().unwrap().iter_mut().find(|o| o["kind"] == "front") else { return false };
                    front["offensives"].as_array_mut().unwrap().push(json!({"id": *n, "kind": "offensive", "target": {"states": [args["state_id"]]}}));
                }
                "hoi4_army_plan" => {
                    if plan.as_array().unwrap().is_empty() {
                        return false;
                    }
                    for a in armies["armies"].as_array_mut().unwrap().iter_mut().filter(|a| a["army_group"] == group.as_str()) {
                        a["plan_executing"] = args["execute"].clone();
                    }
                }
                _ => {}
            }
            return true;
        }
        let Some(a) = armies["armies"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|a| a["army"] == args["army"])
        else {
            return false;
        };
        let mut n = self.next_order.borrow_mut();
        *n += 1;
        match tool {
            "hoi4_army_front" => {
                a["plan"].as_array_mut().unwrap().push(json!({"id": *n, "kind": "front", "line": {"states": args["own_states"]}, "offensives": []}));
                true
            }
            "hoi4_army_offensive" => {
                let Some(front) = a["plan"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|o| o["kind"] == "front")
                else {
                    return false;
                };
                front["offensives"].as_array_mut().unwrap().push(json!({"id": *n, "kind": "offensive", "target": {"states": [args["state_id"]]}}));
                true
            }
            "hoi4_army_plan" => {
                if a["plan"].as_array().unwrap().is_empty() {
                    return false;
                }
                a["plan_executing"] = args["execute"].clone();
                true
            }
            _ => true,
        }
    }
}

impl Tools for WarGame {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let h = *self.hour.borrow();
        match name {
            "hoi4_snapshot" => {
                let secs = json!({"clock": {"player": "GER", "speed": *self.speed.borrow(), "paused": false},
                    "armies": self.armies.borrow().clone(), "wars": self.f["wars"], "battles": {"list": []},
                    "divisions": self.f["divisions"],
                    "orders": {"verdicts": std::mem::take(&mut *self.verdicts.borrow_mut())}});
                let mut sections = json!({});
                for (k, v) in secs.as_object().unwrap() {
                    sections[k] = json!({"counter": h, "changed": true, "body": v});
                }
                Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": sections}))
            }
            "hoi4_orders" => {
                let mut results = Vec::new();
                for o in args["orders"].as_array().unwrap() {
                    let tool = o["tool"].as_str().unwrap();
                    self.sent
                        .borrow_mut()
                        .push((h, tool.to_string(), o["args"].clone()));
                    let ok = self.apply(tool, &o["args"]);
                    let verdict = json!({"id": o["id"], "tool": tool,
                        "result": if ok { "applied" } else { "refused" }, "code": if ok { Value::Null } else { json!("army_has_no_front") }});
                    if self.final_receipt {
                        // final at the send, and handed over once more in the next orders section
                        let mut again = verdict.clone();
                        again["at_send"] = json!(true);
                        self.verdicts.borrow_mut().push(again);
                        results.push(verdict);
                    } else {
                        self.verdicts.borrow_mut().push(verdict);
                        results.push(json!({"id": o["id"], "tool": tool, "result": "pending"}));
                    }
                }
                Ok(json!({"posted": results.len(), "results": results}))
            }
            "hoi4_time" if args.get("speed").is_some() => {
                *self.speed.borrow_mut() = args["speed"].as_u64().unwrap_or(4) as u8;
                Ok(json!({"receipt": {"status": "Verified"}, "route": "module",
                    "clock": {"speed": *self.speed.borrow(), "paused": false}}))
            }
            _ => Ok(json!({"status": "Verified"})),
        }
    }
}

#[test]
fn at_war_every_border_army_gets_a_front_an_offensive_and_executes_within_two_days() {
    let game = WarGame::new();
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let plan = json!({});
    let mut judged = 0;
    for k in 0..48 {
        *game.hour.borrow_mut() = 60_791_157 + k;
        let rep = core.hour(&game, &plan, "L").unwrap().expect("a new hour");
        assert!(rep.faults.is_empty(), "hour {k}: {:?}", rep.faults);
        judged += rep.judged;
    }
    let sent = game.sent.borrow();
    let first = |tool: &str| {
        sent.iter()
            .filter(|s| s.1 == tool)
            .map(|s| s.0 - 60_791_157)
            .min()
    };
    eprintln!("[units-core poland war] first front +{:?} offensive +{:?} execute +{:?}; judged {judged}; sent {:?}",
        first("hoi4_army_front"), first("hoi4_army_offensive"), first("hoi4_army_plan"),
        sent.iter().map(|s| (s.0 - 60_791_157, s.1.as_str())).collect::<Vec<_>>());
    // the war's first hour, or the next when the structure moves divisions in the first (the
    // remnant filled: the armies it touches get their lines once the reshaping is sent)
    assert!(
        first("hoi4_army_front").is_some_and(|h| h <= 1),
        "fronts in the war's first hours"
    );
    // THE GROUP ON THE BORDER HOLDS THE WESTERN COVER (its read is mixed, and this game never
    // applies the split the structure orders): never a group front on it; once the split is not
    // shown within its settle, its attacking armies attack by fronts of their own, the cover stays
    let settle = 24;
    assert!(
        first("hoi4_army_offensive").is_some_and(|h| h <= settle + 2),
        "offensives once the split is not shown within its settle"
    );
    assert!(
        first("hoi4_army_plan").is_some_and(|h| h <= settle + 2),
        "the plan executes within the first day's wait"
    );
    let armies = game.armies.borrow();
    let g = &armies["army_groups"][0];
    assert!(
        g["plan"].as_array().unwrap().is_empty(),
        "no group front on a group holding a cover: {:?}",
        g["plan"]
    );
    for a in armies["armies"].as_array().unwrap() {
        assert!(
            a["divisions"].as_array().unwrap().len()
                <= a["division_limit"].as_u64().unwrap() as usize
        );
        if a["army_group"] != g["army_group"] || a["divisions"].as_array().unwrap().is_empty() {
            continue;
        }
        let offensives = a["plan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["offensives"].as_array().map_or(0, |v| v.len()))
            .sum::<usize>();
        if a["army"] == "Army 2" {
            assert!(
                a["plan"].as_array().unwrap().is_empty() && a["plan_executing"] != json!(true),
                "the cover stands: {a:?}"
            );
        } else {
            assert_eq!(a["plan_executing"], json!(true), "{} attacks", a["army"]);
            assert_eq!(
                offensives, 1,
                "{} attacks by one offensive of its own",
                a["army"]
            );
        }
    }
    // nothing sent twice
    let fronts: Vec<&Value> = sent
        .iter()
        .filter(|s| s.1 == "hoi4_army_front")
        .map(|s| &s.2["army"])
        .collect();
    let uniq: BTreeSet<String> = fronts.iter().map(|v| v.to_string()).collect();
    assert_eq!(uniq.len(), fronts.len(), "one front per army or group");
    assert!(judged > 0);
    assert_eq!(core.pending(), 0);
}

/// The live answers of three 1939 beds judged nothing (sent 56, 35, 40; judged 0) with no fault:
/// every receipt was already final at the post (the in-process tools read the game back at once
/// and answer Verified), so no order waited for a verdict and the loop counted only its pending
/// list. The server now hands each result final at the send over once more in the orders section
/// (`at_send: true`): the core counts it as judged and records the verdict.
#[test]
fn receipts_final_at_the_post_are_judged_from_their_at_send_verdicts() {
    let mut game = WarGame::new();
    game.final_receipt = true;
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(UnitsCoreLane::default()));
    let (mut sent, mut settled, mut judged) = (0, 0, 0);
    for k in 0..30 {
        *game.hour.borrow_mut() = 60_791_157 + k;
        let rep = core
            .hour(&game, &json!({}), "L")
            .unwrap()
            .expect("a new hour");
        assert!(rep.faults.is_empty(), "hour {k}: {:?}", rep.faults);
        sent += rep.sent;
        settled += rep.settled_at_send;
        judged += rep.judged;
        assert!(rep.json()["settled_at_send"].is_number());
    }
    assert!(sent > 0);
    assert_eq!(settled, sent, "every receipt final at the post");
    assert_eq!(judged, settled, "each handed over once and judged");
    assert_eq!(core.pending(), 0);
    // every army attacks but the western cover held in the mixed group (it stands, no plan)
    assert!(game.armies.borrow()["armies"]
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["plan_executing"] == json!(true)
            || (a["army"] == "Army 2" && a["plan"].as_array().unwrap().is_empty())));
}
