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
    for k in pic.sections.keys() {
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
}

impl StartGame {
    fn from_fixture() -> StartGame {
        let f: Value = serde_json::from_str(include_str!("fixtures/clean_start_1939.json")).unwrap();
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
            // the in-process kinds of the batch (image_route BATCH_ORDERS, the ones this lane uses)
            batch_kinds: vec!["hoi4_army_move", "hoi4_army_front", "hoi4_army_detach", "hoi4_army_plan", "hoi4_army_merge",
                "hoi4_army_group_create", "hoi4_army_commander", "hoi4_naval_invasion"],
        }
    }

    fn sections(&self) -> Value {
        let armies = self.armies.borrow();
        let army_of = self.army_of.borrow();
        let rows: Vec<Value> = self
            .state_of
            .iter()
            .map(|(d, s)| json!({"id": d, "army": army_of[d], "state": s, "province": null, "strength": 1.0,
                "organisation_ratio": 1.0, "supply_percent": 100.0, "combat": null}))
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
                json!({"army": name, "army_group": null, "commander": null, "division_limit": 24, "divisions": divs,
                    "states": states, "plan": []})
            })
            .collect();
        let unassigned: Vec<&String> = army_of.iter().filter(|(_, a)| a.is_none()).map(|(d, _)| d).collect();
        json!({"clock": {"player": self.player, "speed": 5, "paused": false},
            "armies": {"armies": list, "army_groups": [], "unassigned": unassigned},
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
            "hoi4_army_merge" => {
                let (Some(from), Some(into)) = (args["source"].as_str(), args["target"].as_str()) else { return "NotApplied" };
                let mut armies = self.armies.borrow_mut();
                let Some(divs) = armies.remove(from) else { return "NotApplied" };
                let mut army_of = self.army_of.borrow_mut();
                for d in &divs {
                    army_of.insert(d.clone(), Some(into.to_string()));
                }
                armies.entry(into.to_string()).or_default().extend(divs);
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
                out.extend(a["orders"].as_array().unwrap().iter().filter(|o| o["tool"] == tool).map(|o| o["args"].clone()));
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
                    let result = if status == "Verified" { "applied" } else { "refused" };
                    // posted now, judged on the next snapshot
                    self.verdicts.borrow_mut().push(json!({"id": o["id"], "tool": tool, "result": result,
                        "code": if result == "refused" { json!("action_not_applied") } else { Value::Null }}));
                    results.push(json!({"id": o["id"], "tool": tool, "result": "pending"}));
                }
                Ok(json!({"posted": results.len(), "results": results}))
            }
            "hoi4_army_create" | "hoi4_army_assign" | "hoi4_army_fallback" => {
                assert!(args["lease_token"].is_string() && args["request_id"].is_string(), "sent alone with lease and request id");
                Ok(json!({"status": self.apply(name, args)}))
            }
            _ => Err(Error::new("unknown_tool", name)),
        }
    }
}

/// The live 1939 bed's first hours as a regression scenario (from its saved records: the clean
/// start's own armies and wars reads). On the game's own start (no army, 122 divisions in 22 states,
/// all unassigned) the lane creates one army per state, each order once; the orders without an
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
    for k in 0..8 {
        *game.hour.borrow_mut() = 60_791_051 + k;
        let rep = core.hour(&game, &plan, "L").unwrap().expect("a new hour");
        eprintln!("[units-core 1939 start] {}", rep.json());
        assert!(rep.faults.is_empty(), "hour {k}: {:?}", rep.faults);
        assert_eq!(rep.unreceipted, 0);
        reports.push(rep);
    }
    // hour one: an army created in every state holding unassigned divisions, each sent alone
    let creates = game.sent("hoi4_army_create");
    assert_eq!(creates.len(), 22, "one create per state");
    let states: BTreeSet<u64> = creates.iter().map(|a| a["state_id"].as_u64().unwrap()).collect();
    assert_eq!(states.len(), 22, "each state once");
    assert_eq!(reports[0].alone, 22);
    assert_eq!(reports[0].sent, 22, "sent counts receipts");
    assert!(game.sent("hoi4_army_assign").is_empty(), "no assign with no army to assign into");
    // every division is in an army; no order is pending at the end; orders were judged
    assert!(game.army_of.borrow().values().all(Option::is_some));
    assert_eq!(core.pending(), 0, "every order judged");
    assert!(reports.iter().map(|r| r.judged).sum::<usize>() > 0, "batch verdicts read");
    // the structure follows: 22 small armies for 122 divisions at a limit of 24 are merged
    assert!(!game.sent("hoi4_army_merge").is_empty(), "merges follow the created armies");
    assert!(game.armies.borrow().len() < 22);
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
                "hoi4_snapshot" => Ok(json!({"date_raw": h, "image": {"generation": h}, "sections": {
                    "clock": {"counter": h, "changed": true, "body": {"player": "P", "speed": 5}},
                    "orders": {"counter": h, "changed": true, "body": {"verdicts": []}}}})),
                "hoi4_orders" => {
                    let rows: Vec<Value> = if self.answer_rows {
                        args["orders"].as_array().unwrap().iter().map(|o| json!({"id": o["id"], "result": "pending"})).collect()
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
            "one"
        }
        fn sections(&self) -> &[&'static str] {
            &["clock"]
        }
        fn due(&self, _: &crate::exec_core::Picture, _: &dyn crate::exec_core::Memory) -> bool {
            true
        }
        fn decide(&mut self, p: &crate::exec_core::Picture, _: &dyn crate::exec_core::Memory, _: &Value,
            _: &[crate::exec_core::Outcome], _: &[crate::exec_core::Assumption]) -> crate::exec_core::Decision {
            let mut o = crate::exec_core::Order::new("one", format!("o{}", p.hour), "hoi4_army_move", json!({"army": "A"}));
            o.objects = vec![format!("x:{}", p.hour)];
            crate::exec_core::Decision { orders: if p.hour == 1 { vec![o] } else { vec![] }, ..Default::default() }
        }
    }
    // no result row: not counted as sent, a fault at once
    let g = Mute { hour: RefCell::new(1), answer_rows: false };
    let mut core = Core::new("t", None);
    core.add_lane(Box::new(One));
    let rep = core.hour(&g, &json!({}), "L").unwrap().unwrap();
    assert_eq!(rep.sent, 0);
    assert_eq!(rep.unreceipted, 1);
    assert!(rep.faults.iter().any(|f| f.starts_with("no_receipt:hoi4_army_move")), "{:?}", rep.faults);
    // a receipt but never a verdict: a fault two pictures later
    let g = Mute { hour: RefCell::new(1), answer_rows: true };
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
    assert!(faults.iter().any(|f| f.starts_with("order_unanswered:hoi4_army_move")), "{faults:?}");
    assert!(core.mem.contains_key("fault:order_unanswered:hoi4_army_move"));
}
